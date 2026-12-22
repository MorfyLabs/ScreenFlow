using System.Buffers;
using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Net;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork;

public sealed class GuestOptions
{
    public required SpaceSigner Signer { get; init; }
    public required IDatagramTransport Transport { get; init; }

    /// <summary>Cria a interface virtual depois que o host deu o endereço (no Windows, o adaptador Wintun com este IP e MTU).</summary>
    public required Func<JoinDecision, IPacketDevice> CreateDevice { get; init; }

    public string DeviceName { get; init; } = "Este PC";
    public TimeProvider Time { get; init; } = TimeProvider.System;

    /// <summary>As redes deste PC, para não aceitar um prefixo virtual que bate com uma delas.</summary>
    public Func<IReadOnlyList<Ipv4Prefix>> LocalNetworks { get; init; } = () => [];

    public TimeSpan KeepaliveInterval { get; init; } = TimeSpan.FromSeconds(15);
    public TimeSpan PingInterval { get; init; } = TimeSpan.FromSeconds(5);
    public TimeSpan PeerTimeout { get; init; } = TimeSpan.FromSeconds(45);
    public TimeSpan HandshakeTimeout { get; init; } = TimeSpan.FromSeconds(4);
    public TimeSpan EndpointStagger { get; init; } = TimeSpan.FromMilliseconds(300);

    /// <summary>Quem diz se o caminho até o host é direto ou por relay (o transporte do ICE). null = deduz pela família.</summary>
    public Ice.IPathClassifier? Paths { get; init; }

    /// <summary>
    /// Endereços do host achados fora do convite (o caminho que o ICE escolheu, já com a rota pronta no transporte). São tentados
    /// antes dos do convite. Lista vazia = sem ICE ou ICE sem caminho: segue com os endereços do convite, como antes.
    /// </summary>
    public Func<Invite, CancellationToken, Task<IReadOnlyList<IPEndPoint>>>? PreferredEndpoints { get; init; }
}

/// <summary>
/// O lado do convidado: confere o convite e o host, entra (ou espera a aprovação), cria o adaptador com o endereço que o host
/// deu e mantém o túnel (latência, troca de chaves, reconexão). Só o tráfego do prefixo da rede virtual passa por aqui.
/// </summary>
public sealed class NetworkGuest : IAsyncDisposable
{
    private sealed class Attempt
    {
        public required HandshakeInitiator Initiator { get; init; }
        public required IPEndPoint Endpoint { get; init; }
        public TaskCompletionSource<byte[]> Reply { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource<byte[]> Result { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
    }

    private readonly GuestOptions _o;
    private readonly ConcurrentDictionary<uint, Attempt> _attempts = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private readonly List<Task> _tasks = [];
    private PeerLink? _link;
    private JoinDecision? _lease;
    private IPacketDevice? _device;
    private Invite? _invite;
    private IPEndPoint? _lastGood;
    private int _rekeying;
    private volatile ConnectionState _state = ConnectionState.Stopped;
    private IReadOnlyList<RemotePeer> _remote = [];

    public NetworkGuest(GuestOptions options)
    {
        _o = options;
    }

    public ConnectionState State => _state;
    public JoinDecision? Lease => _lease;
    public Invite? Invite => _invite;
    public IReadOnlyList<RemotePeer> RemotePeers => _remote;
    public PathKind Path => _link?.Path ?? PathKind.None;
    public double? RttMs => _link?.RttMs;
    public long BytesIn => _link?.BytesIn ?? 0;
    public long BytesOut => _link?.BytesOut ?? 0;
    public string? HostFingerprint => _invite is null ? null : Fingerprint.Display(_invite.HostKey);

    public event Action? Changed;

    private void SetState(ConnectionState state)
    {
        if (_state == state) return;
        _state = state;
        Changed?.Invoke();
    }

    /// <summary>
    /// Entra na rede do convite. Tenta cada endereço do convite (um depois do outro, com um pequeno escalonamento), espera a
    /// aprovação do host se for o caso e só devolve <see cref="JoinOutcomeKind.Connected"/> depois que o primeiro pacote de dados
    /// do host chegou (caminho confirmado de verdade).
    /// </summary>
    public async Task<JoinOutcome> ConnectAsync(Invite invite, TimeSpan maxWait, CancellationToken cancellation)
    {
        if (_state != ConnectionState.Stopped && _state != ConnectionState.Refused) return new JoinOutcome(JoinOutcomeKind.Refused, Detail: "Já conectado.");
        _invite = invite;
        SetState(ConnectionState.Connecting);
        StartLoops();
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellation, _cts.Token);
        var deadline = System.Diagnostics.Stopwatch.GetTimestamp();
        var backoff = new Backoff(TimeSpan.FromMilliseconds(500), TimeSpan.FromSeconds(5), seed: 1);
        JoinOutcome last = new(JoinOutcomeKind.Unreachable);
        while (!linked.IsCancellationRequested)
        {
            last = await TryJoinOnce(invite, invite.Credential, linked.Token).ConfigureAwait(false);
            switch (last.Kind)
            {
                case JoinOutcomeKind.Connected:
                    return last;
                case JoinOutcomeKind.WaitingApproval:
                    SetState(ConnectionState.WaitingApproval);
                    break;
                case JoinOutcomeKind.Refused or JoinOutcomeKind.Incompatible or JoinOutcomeKind.HostMismatch or JoinOutcomeKind.PrefixConflict or JoinOutcomeKind.InvalidInvite:
                    SetState(ConnectionState.Refused);
                    return last;
            }
            if (System.Diagnostics.Stopwatch.GetElapsedTime(deadline) >= maxWait) break;
            try { await Task.Delay(last.Kind == JoinOutcomeKind.WaitingApproval ? TimeSpan.FromSeconds(2) : backoff.Next(), linked.Token).ConfigureAwait(false); }
            catch (OperationCanceledException) { break; }
        }
        if (_state != ConnectionState.Connected) SetState(last.Kind == JoinOutcomeKind.WaitingApproval ? ConnectionState.WaitingApproval : ConnectionState.Stopped);
        return last;
    }

    private async Task<JoinOutcome> TryJoinOnce(Invite invite, InviteCredential? credential, CancellationToken cancellation)
    {
        // O P2P (sinalização + ICE) corre em paralelo com os endereços do convite (LAN, IPv6, Radmin, Tailscale, porta mapeada): um
        // P2P lento ou fora do ar não pode atrasar um caminho que já funciona. É UMA rodada só: o primeiro host que responder com a
        // assinatura certa vence, e só ele recebe o pedido de entrada (o convite não é gasto duas vezes).
        var p2p = _o.PreferredEndpoints is { } find ? FindSafely(find, invite, cancellation) : Task.FromResult<IReadOnlyList<IPEndPoint>>([]);
        var direct = OrderEndpoints(invite.Endpoints).Distinct().ToList();
        if (direct.Count == 0 && p2p.IsCompleted && p2p.Result.Count == 0)
            return new JoinOutcome(JoinOutcomeKind.Unreachable, Detail: "O convite não tem endereço de contato.");
        var started = new List<Attempt>();
        try
        {
            using var round = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
            var replied = new TaskCompletionSource<Attempt>(TaskCreationOptions.RunContinuationsAsynchronously);
            var tried = new HashSet<IPEndPoint>();
            var sentAny = false;
            async Task SendTo(IEnumerable<IPEndPoint> endpoints)
            {
                foreach (var endpoint in endpoints)
                {
                    if (round.IsCancellationRequested || replied.Task.IsCompleted) return;
                    if (!tried.Add(endpoint)) continue;
                    var initiator = new HandshakeInitiator(_o.Signer, invite.HostKey, NewIndex(), _o.DeviceName, credential);
                    var attempt = new Attempt { Initiator = initiator, Endpoint = endpoint };
                    lock (started) started.Add(attempt);
                    _attempts[initiator.LocalIndex] = attempt;
                    _o.Transport.Send(initiator.CreateHello(), endpoint);
                    sentAny = true;
                    _ = attempt.Reply.Task.ContinueWith(t => { if (t.IsCompletedSuccessfully) replied.TrySetResult(attempt); }, TaskScheduler.Default);
                    await Task.Delay(_o.EndpointStagger, round.Token).ConfigureAwait(false);
                }
            }
            var senders = Task.Run(async () =>
            {
                try
                {
                    await SendTo(direct).ConfigureAwait(false);
                    // O caminho do ICE entra assim que existir (a rota no transporte já está pronta); a rodada dura até ele chegar
                    // e mais o tempo de handshake.
                    var found = await p2p.WaitAsync(round.Token).ConfigureAwait(false);
                    await SendTo(found).ConfigureAwait(false);
                }
                catch (OperationCanceledException) { }
                finally { try { round.CancelAfter(_o.HandshakeTimeout); } catch (ObjectDisposedException) { } }
            }, CancellationToken.None);
            Attempt winner;
            try { winner = await replied.Task.WaitAsync(round.Token).ConfigureAwait(false); }
            catch (OperationCanceledException)
            {
                cancellation.ThrowIfCancellationRequested();
                if (!sentAny) return new JoinOutcome(JoinOutcomeKind.Unreachable, Detail: "O convite não tem endereço de contato e o P2P não achou caminho.");
                return IncompatibleHint ?? new JoinOutcome(JoinOutcomeKind.Unreachable, Detail: "O host não respondeu.");
            }
            round.Token.ThrowIfCancellationRequested();
            if (!winner.Initiator.ProcessReply(winner.Reply.Task.Result))
                return new JoinOutcome(JoinOutcomeKind.HostMismatch, Detail: "Quem respondeu não é o host do convite (a assinatura não bate).");
            _o.Transport.Send(winner.Initiator.CreateJoin(), winner.Endpoint);
            byte[] result;
            using (var wait = CancellationTokenSource.CreateLinkedTokenSource(cancellation))
            {
                wait.CancelAfter(_o.HandshakeTimeout);
                try { result = await winner.Result.Task.WaitAsync(wait.Token).ConfigureAwait(false); }
                catch (OperationCanceledException)
                {
                    cancellation.ThrowIfCancellationRequested();
                    return new JoinOutcome(JoinOutcomeKind.Unreachable, Detail: "O host não terminou o handshake.");
                }
            }
            var decision = winner.Initiator.ProcessResult(result, _o.Time, out var session);
            if (decision is null) return new JoinOutcome(JoinOutcomeKind.HostMismatch, Detail: "Resposta inválida do host.");
            if (decision.Status == JoinStatus.Pending) return new JoinOutcome(JoinOutcomeKind.WaitingApproval, decision, decision.Reason);
            if (decision.Status == JoinStatus.Rejected || session is null)
                return new JoinOutcome(JoinOutcomeKind.Refused, decision, decision.Reason, RefusalText(decision.Reason));
            return await Establish(decision, session, winner.Endpoint, cancellation).ConfigureAwait(false);
        }
        finally
        {
            lock (started)
                foreach (var attempt in started)
                {
                    _attempts.TryRemove(attempt.Initiator.LocalIndex, out _);
                    attempt.Initiator.Dispose();
                }
        }
    }

    private JoinOutcome? IncompatibleHint;

    private static async Task<IReadOnlyList<IPEndPoint>> FindSafely(Func<Invite, CancellationToken, Task<IReadOnlyList<IPEndPoint>>> find, Invite invite, CancellationToken cancellation)
    {
        try { return await find(invite, cancellation).ConfigureAwait(false); }
        catch (OperationCanceledException) { return []; }
        catch (Exception exception)
        {
            Log.Warn($"Rede privada: o P2P falhou ({exception.GetType().Name}); seguindo com os endereços do convite.");
            return [];
        }
    }

    private async Task<JoinOutcome> Establish(JoinDecision decision, TunnelSession session, IPEndPoint via, CancellationToken cancellation)
    {
        if (decision.Prefix is { } prefix && PrefixPicker.FindConflict(prefix, _o.LocalNetworks()) is { } conflict)
        {
            session.Dispose();
            return new JoinOutcome(JoinOutcomeKind.PrefixConflict, decision, Detail: $"A rede virtual ({prefix}) conflita com uma rede deste PC ({conflict}).");
        }
        IPacketDevice device;
        try { device = _o.CreateDevice(decision); }
        catch (Exception exception)
        {
            session.Dispose();
            return new JoinOutcome(JoinOutcomeKind.Refused, decision, Detail: $"Não foi possível criar o adaptador virtual: {exception.Message}");
        }
        var link = new PeerLink(session, via, _o.Paths);
        lock (_gate)
        {
            _link?.Session.Dispose();
            _device?.Dispose();
            _link = link;
            _lease = decision;
            _device = device;
        }
        _lastGood = via;
        _tasks.Add(Task.Run(() => DeviceLoop(device, _cts.Token)));
        SetState(ConnectionState.Connecting);
        // O host só marca a sessão como "online" ao receber o primeiro pacote autenticado: manda um já, e espera o Pong dele.
        var scratch = ArrayPool<byte>.Shared.Rent(NetProtocol.MaxDatagram);
        try
        {
            for (var i = 0; i < 10 && !link.Confirmed && !cancellation.IsCancellationRequested; i++)
            {
                SendPing(link, scratch);
                try { await Task.Delay(300, cancellation).ConfigureAwait(false); } catch (OperationCanceledException) { break; }
            }
        }
        finally { ArrayPool<byte>.Shared.Return(scratch); }
        if (!link.Confirmed) return new JoinOutcome(JoinOutcomeKind.Unreachable, decision, Detail: "O host aceitou, mas nenhum pacote de dados chegou de volta.");
        SetState(ConnectionState.Connected);
        Log.Info($"Rede privada: conectado ({link.Path}) via {Privacy.Mask(via)}.");
        return new JoinOutcome(JoinOutcomeKind.Connected, decision);
    }

    private static string RefusalText(JoinReason reason) => reason switch
    {
        JoinReason.InviteRejected => "O convite não vale mais (expirou, foi revogado ou as vagas acabaram).",
        JoinReason.Revoked => "Este dispositivo foi removido da rede.",
        JoinReason.NetworkFull => "A rede está cheia.",
        JoinReason.NetworkPaused => "A rede está pausada pelo administrador.",
        JoinReason.Incompatible => "Versão do ScreenFlow incompatível com a rede.",
        JoinReason.DeclinedByHost => "O administrador recusou o pedido.",
        _ => "O host recusou a entrada.",
    };

    private IReadOnlyList<IPEndPoint> OrderEndpoints(IReadOnlyList<IPEndPoint> endpoints)
    {
        // O que funcionou da última vez primeiro; depois IPv6 (sem NAT), rede local, e o resto.
        int Score(IPEndPoint e) => _lastGood is { } g && g.Equals(e) ? 0
            : e.AddressFamily == System.Net.Sockets.AddressFamily.InterNetworkV6 ? 1
            : LocalNetworks.IsPrivate(e.Address) ? 2 : 3;
        return endpoints.OrderBy(Score).ToList();
    }

    private static uint NewIndex() => (uint)System.Security.Cryptography.RandomNumberGenerator.GetInt32(1, int.MaxValue);

    // --- laços ---

    private bool _loopsStarted;

    private void StartLoops()
    {
        lock (_gate)
        {
            if (_loopsStarted) return;
            _loopsStarted = true;
        }
        _tasks.Add(Task.Run(() => ReceiveLoop(_cts.Token)));
        _tasks.Add(Task.Run(() => MaintenanceLoop(_cts.Token)));
    }

    private async Task ReceiveLoop(CancellationToken cancellation)
    {
        var buffer = new byte[NetProtocol.MaxDatagram + 64];
        var plain = new byte[NetProtocol.MaxDatagram + 64];
        var scratch = new byte[NetProtocol.MaxDatagram + 64];
        while (!cancellation.IsCancellationRequested)
        {
            try
            {
                var (length, from) = await _o.Transport.ReceiveAsync(buffer, cancellation).ConfigureAwait(false);
                if (length is 0 or > NetProtocol.MaxDatagram) continue;
                Handle(buffer.AsSpan(0, length), from, plain, scratch);
            }
            catch (OperationCanceledException) { break; }
            catch (Exception exception)
            {
                Log.Warn($"Rede privada (convidado): erro ao tratar um pacote: {exception.GetType().Name}");
            }
        }
    }

    private void Handle(ReadOnlySpan<byte> datagram, IPEndPoint from, byte[] plain, byte[] scratch)
    {
        switch ((MessageType)datagram[0])
        {
            case MessageType.Reply when datagram.Length >= 10:
                if (_attempts.TryGetValue(BinaryPrimitives.ReadUInt32BigEndian(datagram[2..]), out var a) && a.Endpoint.Address.Equals(from.Address) && a.Endpoint.Port == from.Port)
                    a.Reply.TrySetResult(datagram.ToArray());
                break;
            case MessageType.Result when datagram.Length >= 5:
                if (_attempts.TryGetValue(BinaryPrimitives.ReadUInt32BigEndian(datagram[1..]), out var b) && b.Endpoint.Address.Equals(from.Address))
                    b.Result.TrySetResult(datagram.ToArray());
                break;
            case MessageType.Incompatible when datagram.Length == 7:
                if (_attempts.ContainsKey(BinaryPrimitives.ReadUInt32BigEndian(datagram[1..])) && NetProtocol.Negotiate(datagram[5], datagram[6]) is null)
                    IncompatibleHint = new JoinOutcome(JoinOutcomeKind.Incompatible, Detail: $"O host usa o protocolo {datagram[5]} (mínimo {datagram[6]}) e este ScreenFlow fala o {NetProtocol.Version}. Atualize o ScreenFlow.");
                break;
            case MessageType.Data:
                OnData(datagram, from, plain, scratch);
                break;
        }
    }

    private void OnData(ReadOnlySpan<byte> datagram, IPEndPoint from, byte[] plain, byte[] scratch)
    {
        PeerLink? link;
        JoinDecision? lease;
        lock (_gate) { link = _link; lease = _lease; }
        if (link is null || lease is null) return;
        if (!link.TryOpen(datagram, plain, out var kind, out var length)) return;
        link.OnReceived(datagram.Length, from, _o.Time, out var first);
        if (first) Changed?.Invoke();
        var payload = plain.AsSpan(0, length);
        switch (kind)
        {
            case InnerKind.IpPacket:
                if (PacketRouter.GuestInbound(payload, lease) == RouteAction.DeliverLocal) _device?.Write(payload);
                break;
            case InnerKind.Ping:
                link.Send(_o.Transport, InnerKind.Pong, payload, scratch);
                break;
            case InnerKind.Pong when length == 8:
                link.OnPong(BinaryPrimitives.ReadUInt64BigEndian(payload));
                if (_state is ConnectionState.Reconnecting) { SetState(ConnectionState.Connected); }
                break;
            case InnerKind.Control:
                switch (ControlMessages.TypeOf(payload))
                {
                    case "removed":
                        Log.Info("Este dispositivo foi removido da rede privada pelo administrador.");
                        Terminate(ConnectionState.Refused);
                        break;
                    case "closed":
                        Log.Info("A rede privada foi encerrada pelo administrador.");
                        Terminate(ConnectionState.Closed);
                        break;
                    case "peers":
                        if (ControlMessages.ParsePeers(payload) is { } peers) { _remote = peers; Changed?.Invoke(); }
                        break;
                }
                break;
        }
    }

    private void Terminate(ConnectionState state)
    {
        lock (_gate)
        {
            _link?.Session.Dispose();
            _link = null;
            _device?.Dispose();
            _device = null;
            _lease = null;
        }
        SetState(state);
    }

    private async Task DeviceLoop(IPacketDevice device, CancellationToken cancellation)
    {
        var buffer = new byte[Math.Max(device.Mtu, 1500) + 64];
        var scratch = new byte[NetProtocol.MaxDatagram + 64];
        while (!cancellation.IsCancellationRequested)
        {
            try
            {
                var length = await device.ReadAsync(buffer, cancellation).ConfigureAwait(false);
                if (length <= 0) continue;
                PeerLink? link;
                JoinDecision? lease;
                lock (_gate) { link = _link; lease = _lease; }
                if (link is null || lease is null || !ReferenceEquals(device, _device)) continue;
                var packet = buffer.AsSpan(0, length);
                if (PacketRouter.GuestOutbound(packet, lease) == RouteAction.SendToHost && link.Confirmed) link.Send(_o.Transport, InnerKind.IpPacket, packet, scratch);
            }
            catch (OperationCanceledException) { break; }
            catch (ObjectDisposedException) { break; }
            catch (Exception exception)
            {
                Log.Warn($"Rede privada (convidado): erro no adaptador virtual: {exception.GetType().Name}");
                try { await Task.Delay(200, cancellation).ConfigureAwait(false); } catch (OperationCanceledException) { break; }
            }
        }
    }

    private void SendPing(PeerLink link, byte[] scratch)
    {
        Span<byte> id = stackalloc byte[8];
        BinaryPrimitives.WriteUInt64BigEndian(id, link.NextPing());
        link.Send(_o.Transport, InnerKind.Ping, id, scratch);
    }

    private async Task MaintenanceLoop(CancellationToken cancellation)
    {
        var scratch = new byte[NetProtocol.MaxDatagram + 64];
        var backoff = new Backoff(TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(30));
        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(500));
        try
        {
            while (await timer.WaitForNextTickAsync(cancellation).ConfigureAwait(false))
            {
                PeerLink? link;
                lock (_gate) link = _link;
                if (link is null || _state is ConnectionState.Refused or ConnectionState.Closed or ConnectionState.Stopped) continue;
                // Continua a mandar ping mesmo sem resposta: se o caminho voltar sozinho (queda curta), a resposta devolve o estado.
                if (link.PingDue(_o.PingInterval)) SendPing(link, scratch);
                if (link.SinceTx > _o.KeepaliveInterval) link.Send(_o.Transport, InnerKind.Keepalive, [], scratch);
                if (link.Confirmed && link.SinceRx > _o.PeerTimeout)
                {
                    if (_state == ConnectionState.Connected) SetState(ConnectionState.Reconnecting);
                    if (Interlocked.CompareExchange(ref _rekeying, 1, 0) == 0) _ = Task.Run(() => ReconnectAsync(cancellation, backoff));
                    continue;
                }
                if (link.Session.NeedsRekey && Interlocked.CompareExchange(ref _rekeying, 1, 0) == 0) _ = Task.Run(() => RekeyAsync(cancellation));
            }
        }
        catch (OperationCanceledException) { }
    }

    /// <summary>Refaz o handshake só para trocar as chaves (o dispositivo já é membro: não precisa do convite).</summary>
    private async Task RekeyAsync(CancellationToken cancellation)
    {
        try
        {
            var invite = _invite;
            PeerLink? link;
            lock (_gate) link = _link;
            if (invite is null || link is null) return;
            var outcome = await RunHandshake(invite, cancellation).ConfigureAwait(false);
            if (outcome.session is not null && outcome.decision is { Status: JoinStatus.Accepted })
            {
                lock (_gate) { if (ReferenceEquals(_link, link)) link.Swap(outcome.session); else outcome.session.Dispose(); }
                Log.Debug("Rede privada: chaves trocadas.");
            }
            else if (outcome.decision is { Status: JoinStatus.Rejected, Reason: JoinReason.Revoked })
                Terminate(ConnectionState.Refused);
        }
        finally { Interlocked.Exchange(ref _rekeying, 0); }
    }

    private async Task ReconnectAsync(CancellationToken cancellation, Backoff backoff)
    {
        try
        {
            var invite = _invite;
            if (invite is null) return;
            var outcome = await RunHandshake(invite, cancellation).ConfigureAwait(false);
            if (outcome.session is not null && outcome.decision is { Status: JoinStatus.Accepted } decision)
            {
                lock (_gate)
                {
                    if (_link is { } link && _lease is { } current && current.LeaseAddress == decision.LeaseAddress) link.Swap(outcome.session);
                    else outcome.session.Dispose();
                }
                backoff.Reset();
            }
            else if (outcome.decision is { Status: JoinStatus.Rejected }) Terminate(ConnectionState.Refused);
            else await Task.Delay(backoff.Next(), cancellation).ConfigureAwait(false);
        }
        catch (OperationCanceledException) { }
        finally { Interlocked.Exchange(ref _rekeying, 0); }
    }

    private async Task<(JoinDecision? decision, TunnelSession? session)> RunHandshake(Invite invite, CancellationToken cancellation)
    {
        var endpoints = OrderEndpoints(invite.Endpoints);
        foreach (var endpoint in endpoints)
        {
            using var initiator = new HandshakeInitiator(_o.Signer, invite.HostKey, NewIndex(), _o.DeviceName, null);
            var attempt = new Attempt { Initiator = initiator, Endpoint = endpoint };
            _attempts[initiator.LocalIndex] = attempt;
            try
            {
                _o.Transport.Send(initiator.CreateHello(), endpoint);
                using var wait = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
                wait.CancelAfter(_o.HandshakeTimeout);
                byte[] reply;
                try { reply = await attempt.Reply.Task.WaitAsync(wait.Token).ConfigureAwait(false); }
                catch (OperationCanceledException) when (!cancellation.IsCancellationRequested) { continue; }
                if (!initiator.ProcessReply(reply)) continue;
                _o.Transport.Send(initiator.CreateJoin(), endpoint);
                byte[] result;
                try { result = await attempt.Result.Task.WaitAsync(wait.Token).ConfigureAwait(false); }
                catch (OperationCanceledException) when (!cancellation.IsCancellationRequested) { continue; }
                var decision = initiator.ProcessResult(result, _o.Time, out var session);
                if (decision is not null) return (decision, session);
            }
            finally { _attempts.TryRemove(initiator.LocalIndex, out _); }
        }
        return (null, null);
    }

    /// <summary>Sai da rede: avisa o host, apaga a sessão e solta o adaptador virtual.</summary>
    public async ValueTask DisposeAsync()
    {
        if (_cts.IsCancellationRequested) return;
        PeerLink? link;
        lock (_gate) link = _link;
        if (link is { Confirmed: true })
        {
            var scratch = ArrayPool<byte>.Shared.Rent(NetProtocol.MaxDatagram);
            try { for (var i = 0; i < 3; i++) link.Send(_o.Transport, InnerKind.Control, ControlMessages.Simple("leave"), scratch); }
            finally { ArrayPool<byte>.Shared.Return(scratch); }
        }
        _cts.Cancel();
        _o.Transport.Dispose();
        lock (_gate)
        {
            _link?.Session.Dispose();
            _device?.Dispose();
            _link = null;
            _device = null;
        }
        try { await Task.WhenAll(_tasks).WaitAsync(TimeSpan.FromSeconds(5)).ConfigureAwait(false); }
        catch (Exception e) when (e is OperationCanceledException or TimeoutException) { }
        foreach (var attempt in _attempts.Values) attempt.Initiator.Dispose();
        _attempts.Clear();
        _cts.Dispose();
        SetState(ConnectionState.Stopped);
    }
}
