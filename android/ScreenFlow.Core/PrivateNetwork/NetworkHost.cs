using System.Buffers;
using System.Collections.Concurrent;
using System.Net;
using System.Security.Cryptography;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork;

public sealed class HostOptions
{
    public required SpaceSigner Signer { get; init; }
    public required IDatagramTransport Transport { get; init; }
    public required IPacketDevice Device { get; init; }
    public required string NetworkName { get; init; }
    public required byte[] NetworkId { get; init; }
    public required LeaseTable Leases { get; init; }
    public MemberBook? Members { get; init; }
    public InviteBook? Invites { get; init; }
    public TimeProvider Time { get; init; } = TimeProvider.System;

    /// <summary>Endereços onde este host aceita conexão (rede local, IPv6 global, IPv4 público, porta mapeada) para o convite.</summary>
    public Func<IReadOnlyList<IPEndPoint>> Candidates { get; init; } = () => [];

    public TimeSpan KeepaliveInterval { get; init; } = TimeSpan.FromSeconds(15);
    public TimeSpan PingInterval { get; init; } = TimeSpan.FromSeconds(5);
    public TimeSpan PeerTimeout { get; init; } = TimeSpan.FromSeconds(45);
    public TimeSpan PendingMaxAge { get; init; } = TimeSpan.FromMinutes(10);

    /// <summary>Mostrar aos convidados o nome e o estado dos outros membros (sem endereços, a menos que possam falar entre si).</summary>
    public bool ShareMemberList { get; init; } = true;

    /// <summary>Quem diz se o endereço de um membro é direto ou por relay (o transporte do ICE). null = deduz pela família.</summary>
    public Ice.IPathClassifier? Paths { get; init; }

    /// <summary>O servidor de sinalização (wss://) que vai no convite para o P2P. null = convite sem P2P (SFN1, como antes).</summary>
    public Func<string?>? Rendezvous { get; init; }
}

/// <summary>
/// O lado do host da rede privada: atende os convidados, decide quem entra (convite + aprovação), roteia só o que é permitido e
/// mede de verdade cada membro. Não repassa a internet de ninguém: a rede virtual é uma rede roteada só do prefixo dela.
/// </summary>
public sealed class NetworkHost : IAsyncDisposable
{
    private sealed class HalfOpen
    {
        public required HandshakeResponder Responder { get; init; }
        public required IPEndPoint From { get; init; }
        public long Started { get; init; } = System.Diagnostics.Stopwatch.GetTimestamp();
    }

    private readonly HostOptions _o;
    private readonly ConcurrentDictionary<uint, HalfOpen> _halfOpen = new();
    private readonly ConcurrentDictionary<uint, PeerLink> _byIndex = new();
    private readonly Dictionary<string, PeerLink> _byMember = new(StringComparer.Ordinal);
    private readonly object _gate = new();
    private readonly SourceLimiter _limiter = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly List<Task> _tasks = [];
    private volatile bool _paused;
    private int _started;

    public NetworkHost(HostOptions options)
    {
        _o = options;
        Leases = options.Leases;
        Members = options.Members ?? new MemberBook(options.Leases);
        Invites = options.Invites ?? new InviteBook();
        Members.Changed += () => PeersChanged?.Invoke();
    }

    public LeaseTable Leases { get; }
    public MemberBook Members { get; }
    public InviteBook Invites { get; }
    public string HostFingerprint => Fingerprint.Display(_o.Signer.PublicKey);
    public string NetworkName => _o.NetworkName;

    /// <summary>Rede pausada: ninguém novo entra (quem já está continua até a pessoa encerrar).</summary>
    public bool Paused { get => _paused; set { _paused = value; PeersChanged?.Invoke(); } }

    public event Action? PeersChanged;
    public event Action<Member>? JoinRequested;

    public void Start()
    {
        if (Interlocked.Exchange(ref _started, 1) == 1) return;
        _tasks.Add(Task.Run(() => ReceiveLoop(_cts.Token)));
        _tasks.Add(Task.Run(() => DeviceLoop(_cts.Token)));
        _tasks.Add(Task.Run(() => MaintenanceLoop(_cts.Token)));
        Log.Info($"Rede privada \"{_o.NetworkName}\" aberta: prefixo {Leases.Prefix}, host {Ipv4Prefix.ToIPAddress(Leases.HostAddress)}, porta UDP {_o.Transport.LocalEndPoint.Port}.");
    }

    /// <summary>Cria um convite. null se o limite de convites ativos foi atingido ou os parâmetros são inválidos.</summary>
    public (Invite Invite, string Link)? CreateInvite(TimeSpan lifetime, int maxUses, bool requiresApproval)
    {
        var now = _o.Time.GetUtcNow();
        if (Invites.Create(now, lifetime, maxUses, requiresApproval) is not { } created) return null;
        var invite = new Invite(_o.NetworkId, created.Credential.Id, created.Credential.Secret, now + lifetime, _o.Signer.PublicKey, _o.NetworkName, _o.Candidates(), requiresApproval, _o.Rendezvous?.Invoke());
        return (invite, invite.Link(_o.Signer));
    }

    public bool Approve(string id)
    {
        if (!Members.Approve(id)) return false;
        Log.Info("Dispositivo aprovado na rede privada.");
        return true;
    }

    public bool Decline(string id) => Members.Decline(id);

    /// <summary>Corta o membro na hora: avisa, apaga a sessão e libera o endereço. As chaves dele nunca mais entram (a chave fica revogada).</summary>
    public bool Revoke(string id)
    {
        if (!Members.Revoke(id)) return false;
        Disconnect(id, "removed");
        Log.Info("Dispositivo revogado da rede privada.");
        return true;
    }

    public bool SetPermissions(string id, MemberPermissions permissions) => Members.SetPermissions(id, permissions);

    public IReadOnlyList<PeerStatus> Peers()
    {
        var result = new List<PeerStatus>();
        foreach (var member in Members.List())
        {
            PeerLink? link;
            lock (_gate) _byMember.TryGetValue(member.Id, out link);
            var online = link is { Confirmed: true } && link.SinceRx < _o.PeerTimeout && member.State == MemberState.Active;
            var state = member.State switch
            {
                MemberState.Pending => PeerState.WaitingApproval,
                MemberState.Revoked => PeerState.Revoked,
                _ => online ? PeerState.Online : PeerState.Offline,
            };
            result.Add(new PeerStatus(member.Id, member.Name, member.Fingerprint, state, member.Lease, online ? link!.Path : PathKind.None,
                online ? link!.RttMs : null, link?.LastSeen ?? (member.State == MemberState.Pending ? member.LastSeen : null), link?.BytesIn ?? 0, link?.BytesOut ?? 0, member.Permissions,
                FromInternet: online && link!.DirectFromInternet));
        }
        return result;
    }

    // --- receber ---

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
                Log.Warn($"Rede privada (host): erro ao tratar um pacote: {exception.GetType().Name}");
            }
        }
    }

    private void Handle(ReadOnlySpan<byte> datagram, IPEndPoint from, byte[] plain, byte[] scratch)
    {
        switch ((MessageType)datagram[0])
        {
            case MessageType.Hello: OnHello(datagram, from); break;
            case MessageType.Join: OnJoin(datagram, from); break;
            case MessageType.Data: OnData(datagram, from, plain, scratch); break;
        }
    }

    private void OnHello(ReadOnlySpan<byte> hello, IPEndPoint from)
    {
        // 1) barato: o MAC só bate para quem tem a chave pública do host (o convite); 2) limite por origem; 3) só então ECDH.
        if (!HandshakeResponder.CheckHello(hello, _o.Signer.PublicKey) || !_limiter.Allow(from.Address)) return;
        if (_halfOpen.Count >= 256) return;
        // Pausada: ainda responde (membros conhecidos precisam reconectar); quem decide é o Join.
        var agreed = NetProtocol.Negotiate(hello[1], hello[2]);
        if (agreed is null)
        {
            // Aviso (não autenticado, só uma dica): o convidado confere com a própria faixa antes de mostrar.
            Span<byte> notice = stackalloc byte[7];
            notice[0] = (byte)MessageType.Incompatible;
            hello.Slice(3, 4).CopyTo(notice[1..]);
            notice[5] = NetProtocol.Version;
            notice[6] = NetProtocol.MinVersion;
            _o.Transport.Send(notice, from);
            return;
        }
        uint index;
        do { index = (uint)RandomNumberGenerator.GetInt32(1, int.MaxValue); } while (_halfOpen.ContainsKey(index) || _byIndex.ContainsKey(index));
        var responder = HandshakeResponder.Begin(_o.Signer, hello, index, out var reply);
        if (responder is null) return;
        if (!_halfOpen.TryAdd(index, new HalfOpen { Responder = responder, From = from }))
        {
            responder.Dispose();
            return;
        }
        _o.Transport.Send(reply, from);
    }

    private void OnJoin(ReadOnlySpan<byte> join, IPEndPoint from)
    {
        if (join.Length < 5) return;
        var index = System.Buffers.Binary.BinaryPrimitives.ReadUInt32BigEndian(join[1..]);
        if (!_halfOpen.TryRemove(index, out var half)) return;
        using var responder = half.Responder;
        if (!half.From.Address.Equals(from.Address)) return; // o Join precisa vir de quem mandou o Hello
        var request = responder.OpenJoin(join);
        if (request is null) return;
        var decision = Decide(request, out var member);
        var result = responder.Complete(decision, _o.Time, out var session);
        _o.Transport.Send(result, from);
        if (session is null || member is null)
        {
            session?.Dispose();
            return;
        }
        Attach(member, session, from);
    }

    private JoinDecision Decide(JoinRequest request, out Member? member)
    {
        member = null;
        var now = _o.Time.GetUtcNow();
        var existing = Members.Find(request.GuestPublicKey);
        if (existing is { State: MemberState.Revoked }) return JoinDecision.Reject(JoinReason.Revoked);
        if (existing is null)
        {
            if (_paused) return JoinDecision.Reject(JoinReason.NetworkPaused);
            if (request.Invite is null || !Invites.TryRedeem(request.Invite, now, out var needsApproval)) return JoinDecision.Reject(JoinReason.InviteRejected);
            existing = Members.Admit(request.GuestPublicKey, request.DeviceName, needsApproval, now);
            if (existing is null) return JoinDecision.Reject(JoinReason.NetworkFull);
            Log.Info($"Novo dispositivo pediu para entrar na rede privada ({(existing.State == MemberState.Pending ? "aguardando aprovação" : "aceito pelo convite")}).");
            if (existing.State == MemberState.Pending) JoinRequested?.Invoke(existing);
        }
        existing.LastSeen = now;
        if (existing.State == MemberState.Pending) return JoinDecision.Wait();
        if (_paused && existing.State != MemberState.Active) return JoinDecision.Reject(JoinReason.NetworkPaused);
        member = existing;
        var peers = existing.Permissions.HasFlag(MemberPermissions.ReachPeers);
        return new JoinDecision(JoinStatus.Accepted, JoinReason.None, request.PeerVersion, existing.Lease, Leases.HostAddress, Leases.Prefix, NetProtocol.DefaultMtu, peers);
    }

    private void Attach(Member member, TunnelSession session, IPEndPoint from)
    {
        PeerLink link;
        lock (_gate)
        {
            if (_byMember.TryGetValue(member.Id, out var current))
            {
                // Refazer o handshake (reconexão ou troca de chaves): a sessão antiga ainda recebe um pouco, para não perder pacotes no caminho.
                _byIndex.TryRemove(current.Previous?.LocalIndex ?? 0, out _);
                current.Swap(session);
                current.Endpoint = from;
                current.Member = member;
                link = current;
            }
            else
            {
                link = new PeerLink(session, from, _o.Paths) { Member = member };
                _byMember[member.Id] = link;
            }
            _byIndex[session.LocalIndex] = link;
        }
        PeersChanged?.Invoke();
    }

    private void OnData(ReadOnlySpan<byte> datagram, IPEndPoint from, byte[] plain, byte[] scratch)
    {
        if (datagram.Length < TunnelSession.HeaderSize + 1 + TunnelSession.TagSize) return;
        var index = System.Buffers.Binary.BinaryPrimitives.ReadUInt32BigEndian(datagram[1..]);
        if (!_byIndex.TryGetValue(index, out var link)) return;
        if (!link.TryOpen(datagram, plain, out var kind, out var length)) return;
        var member = link.Member;
        if (member is not { State: MemberState.Active }) return;
        link.OnReceived(datagram.Length, from, _o.Time, out var first);
        if (first) PeersChanged?.Invoke();
        var payload = plain.AsSpan(0, length);
        switch (kind)
        {
            case InnerKind.IpPacket:
                switch (PacketRouter.HostInbound(payload, member, Leases, Members, out var target))
                {
                    case RouteAction.DeliverLocal: _o.Device.Write(payload); break;
                    case RouteAction.ForwardToPeer when target is not null: SendTo(target.Id, InnerKind.IpPacket, payload, scratch); break;
                }
                break;
            case InnerKind.Ping:
                link.Send(_o.Transport, InnerKind.Pong, payload, scratch);
                break;
            case InnerKind.Pong when length == 8:
                link.OnPong(System.Buffers.Binary.BinaryPrimitives.ReadUInt64BigEndian(payload));
                break;
            case InnerKind.Control:
                if (ControlMessages.TypeOf(payload) == "leave")
                {
                    Log.Info("Um membro saiu da rede privada.");
                    DropSession(member.Id);
                    PeersChanged?.Invoke();
                }
                break;
        }
    }

    private bool SendTo(string memberId, InnerKind kind, ReadOnlySpan<byte> payload, byte[] scratch)
    {
        PeerLink? link;
        lock (_gate) _byMember.TryGetValue(memberId, out link);
        return link is { Confirmed: true } && link.Send(_o.Transport, kind, payload, scratch);
    }

    // --- device ---

    private async Task DeviceLoop(CancellationToken cancellation)
    {
        var buffer = new byte[Math.Max(_o.Device.Mtu, 1500) + 64];
        var scratch = new byte[NetProtocol.MaxDatagram + 64];
        while (!cancellation.IsCancellationRequested)
        {
            try
            {
                var length = await _o.Device.ReadAsync(buffer, cancellation).ConfigureAwait(false);
                if (length <= 0) continue;
                var packet = buffer.AsSpan(0, length);
                if (PacketRouter.HostOutbound(packet, Members, out var target) == RouteAction.ForwardToPeer && target is not null)
                    SendTo(target.Id, InnerKind.IpPacket, packet, scratch);
            }
            catch (OperationCanceledException) { break; }
            catch (Exception exception)
            {
                Log.Warn($"Rede privada (host): erro no adaptador virtual: {exception.GetType().Name}");
                await Task.Delay(200, cancellation).ConfigureAwait(false);
            }
        }
    }

    // --- manutenção ---

    private async Task MaintenanceLoop(CancellationToken cancellation)
    {
        var scratch = new byte[NetProtocol.MaxDatagram + 64];
        var id8 = new byte[8];
        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(500));
        long lastPeers = 0;
        try
        {
            while (await timer.WaitForNextTickAsync(cancellation).ConfigureAwait(false))
            {
                foreach (var (index, half) in _halfOpen.ToArray())
                    if (System.Diagnostics.Stopwatch.GetElapsedTime(half.Started) > TimeSpan.FromSeconds(10) && _halfOpen.TryRemove(index, out var gone)) gone.Responder.Dispose();
                _limiter.Prune();
                Members.PurgePending(_o.Time.GetUtcNow(), _o.PendingMaxAge);
                List<(string Id, PeerLink Link)> links;
                lock (_gate) links = _byMember.Select(p => (p.Key, p.Value)).ToList();
                var sendPeers = System.Diagnostics.Stopwatch.GetElapsedTime(lastPeers) > TimeSpan.FromSeconds(10);
                if (sendPeers) lastPeers = System.Diagnostics.Stopwatch.GetTimestamp();
                foreach (var (id, link) in links)
                {
                    if (link.Previous is not null && System.Diagnostics.Stopwatch.GetElapsedTime(link.PreviousSince) > TimeSpan.FromSeconds(15))
                    {
                        lock (_gate) _byIndex.TryRemove(link.Previous.LocalIndex, out _);
                        link.DropPrevious();
                    }
                    if (!link.Confirmed) continue;
                    if (link.SinceRx > _o.PeerTimeout) continue; // fica "Offline" na lista; a sessão espera o convidado voltar
                    if (link.Session.Expired) continue;
                    if (link.SinceTx > _o.KeepaliveInterval) link.Send(_o.Transport, InnerKind.Keepalive, [], scratch);
                    if (link.PingDue(_o.PingInterval))
                    {
                        System.Buffers.Binary.BinaryPrimitives.WriteUInt64BigEndian(id8, link.NextPing());
                        link.Send(_o.Transport, InnerKind.Ping, id8, scratch);
                    }
                    if (sendPeers && _o.ShareMemberList) SendPeerList(link, id, scratch);
                }
            }
        }
        catch (OperationCanceledException) { }
    }

    private void SendPeerList(PeerLink link, string memberId, byte[] scratch)
    {
        var self = Members.List().FirstOrDefault(m => m.Id == memberId);
        if (self is null) return;
        var showAddress = self.Permissions.HasFlag(MemberPermissions.ReachPeers);
        var peers = Peers().Where(p => p.Id != memberId && p.State is PeerState.Online or PeerState.Offline)
            .Select(p => new RemotePeer(p.Name, p.State == PeerState.Online, showAddress ? p.Address : 0));
        link.Send(_o.Transport, InnerKind.Control, ControlMessages.Peers(peers), scratch);
    }

    private void Disconnect(string memberId, string notice)
    {
        PeerLink? link;
        lock (_gate) _byMember.TryGetValue(memberId, out link);
        if (link is null) return;
        var scratch = ArrayPool<byte>.Shared.Rent(NetProtocol.MaxDatagram);
        try
        {
            for (var i = 0; i < 3; i++) link.Send(_o.Transport, InnerKind.Control, ControlMessages.Simple(notice), scratch);
        }
        finally { ArrayPool<byte>.Shared.Return(scratch); }
        DropSession(memberId);
    }

    private void DropSession(string memberId)
    {
        PeerLink? link;
        lock (_gate)
        {
            if (!_byMember.Remove(memberId, out link)) return;
            _byIndex.TryRemove(link.Session.LocalIndex, out _);
            if (link.Previous is { } previous) _byIndex.TryRemove(previous.LocalIndex, out _);
        }
        link.DropPrevious();
        link.Session.Dispose();
    }

    /// <summary>Encerra a rede: avisa todos, fecha as sessões e solta o adaptador e a porta.</summary>
    public async ValueTask DisposeAsync()
    {
        if (_cts.IsCancellationRequested) return;
        List<string> ids;
        lock (_gate) ids = _byMember.Keys.ToList();
        foreach (var id in ids) Disconnect(id, "closed");
        _cts.Cancel();
        _o.Transport.Dispose();
        _o.Device.Dispose();
        try { await Task.WhenAll(_tasks).WaitAsync(TimeSpan.FromSeconds(5)).ConfigureAwait(false); }
        catch (Exception e) when (e is OperationCanceledException or TimeoutException) { }
        foreach (var half in _halfOpen.Values) half.Responder.Dispose();
        _halfOpen.Clear();
        _cts.Dispose();
        Log.Info("Rede privada encerrada.");
    }
}
