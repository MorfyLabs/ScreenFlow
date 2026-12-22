using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.PrivateNetwork.Rendezvous;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

/// <summary>O que o P2P precisa do sistema: endereços locais, STUN de reserva, tempos. Nada de servidor embutido além dos STUN públicos que o ScreenFlow já usava.</summary>
public sealed record IceSettings
{
    public Func<IEnumerable<LocalAddress>> Locals { get; init; } = () => CandidateGatherer.EnumerateLocal();
    /// <summary>STUN usado quando o rendezvous não manda nenhum (os mesmos públicos que o diagnóstico já usava).</summary>
    public IReadOnlyList<(string Host, int Port)> FallbackStun { get; init; } = [];
    public Func<Ipv4Prefix?> OwnPrefix { get; init; } = () => null;
    public Func<string, CancellationToken, Task<IPAddress[]>> Resolve { get; init; } = Dns.GetHostAddressesAsync;
    public IceAgentOptions Agent { get; init; } = new();
    public TimeSpan StunTimeout { get; init; } = TimeSpan.FromMilliseconds(300);
    public TimeSpan AnswerTimeout { get; init; } = TimeSpan.FromSeconds(8);
    public TimeSpan ConnectTimeout { get; init; } = TimeSpan.FromSeconds(10);
    public int MaxHostSessions { get; init; } = 32;
}

public enum P2PStage
{
    /// <summary>Ainda não tentou.</summary>
    Idle,
    /// <summary>O convite não traz servidor de sinalização: só os endereços do convite (como antes do P2P).</summary>
    NoRendezvous,
    Signaling,
    WaitingAnswer,
    Gathering,
    Checking,
    Connected,
    Failed,
}

/// <summary>O estado do P2P em termos que a tela e o diagnóstico explicam: etapa, caminho real, NAT, problemas.</summary>
public sealed record P2PReport(
    P2PStage Stage,
    string Text,
    PathKind Path = PathKind.None,
    IceFailure Failure = IceFailure.None,
    RendezvousFailure Signaling = RendezvousFailure.None,
    NatBehavior Ipv4Nat = NatBehavior.Unknown,
    NatBehavior Ipv6Nat = NatBehavior.Unknown,
    int LocalCandidates = 0,
    int RemoteCandidates = 0,
    int Relays = 0,
    IReadOnlyList<string>? Problems = null,
    IcePathSnapshot? Metrics = null)
{
    public static readonly P2PReport Idle = new(P2PStage.Idle, "P2P ainda não tentado.");
}

/// <summary>Resolve os servidores STUN/TURN que o rendezvous mandou (nomes → endereços), na família que o socket alcança.</summary>
public static class IceServerResolver
{
    public static async Task<(IReadOnlyList<IPEndPoint> Stun, IReadOnlyList<TurnServer> Turn)> ResolveAsync(
        RvIceServers servers, IceSettings settings, bool dualSocket, CancellationToken cancellation)
    {
        var stunNames = servers.Stun.Select(TurnRestCredentials.ParseStunUrl).OfType<(string, int)>().ToList();
        if (stunNames.Count == 0) stunNames = settings.FallbackStun.ToList();
        var stun = new List<IPEndPoint>();
        foreach (var (host, port) in stunNames.Take(6))
            foreach (var address in await SafeResolve(settings, host, cancellation).ConfigureAwait(false))
                if (dualSocket || address.AddressFamily == AddressFamily.InterNetwork)
                    stun.Add(new IPEndPoint(address, port));
        var turn = new List<TurnServer>();
        foreach (var server in servers.Turn.Take(4))
        {
            if (TurnRestCredentials.ParseUrl(server.Url) is not var (host, port)) continue;
            // Um endereço por servidor TURN (IPv4 primeiro: a alocação dupla dá o IPv6 do relay mesmo assim).
            var addresses = await SafeResolve(settings, host, cancellation).ConfigureAwait(false);
            var address = addresses.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetwork)
                          ?? (dualSocket ? addresses.FirstOrDefault(a => a.AddressFamily == AddressFamily.InterNetworkV6) : null);
            if (address is not null) turn.Add(new TurnServer(new IPEndPoint(address, port), server.Username, server.Credential, server.Region));
        }
        return (stun.Distinct().ToList(), turn);
    }

    private static async Task<IPAddress[]> SafeResolve(IceSettings settings, string host, CancellationToken cancellation)
    {
        if (IPAddress.TryParse(host, out var literal)) return [literal];
        try
        {
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
            timeout.CancelAfter(TimeSpan.FromSeconds(3));
            return (await settings.Resolve(host, timeout.Token).ConfigureAwait(false)).Take(4).ToArray();
        }
        catch (Exception exception) when (exception is SocketException or OperationCanceledException && !cancellation.IsCancellationRequested)
        {
            Log.Debug($"Rede privada: não resolvi {host} ({exception.GetType().Name}).");
            return [];
        }
    }

    /// <summary>Os candidatos que vão no sinal (no máximo 16): um pouco de cada tipo, os de maior prioridade primeiro.</summary>
    public static IReadOnlyList<IceCandidate> ForSignal(IReadOnlyList<IceCandidate> candidates)
    {
        var relays = candidates.Where(c => c.Type == IceCandidateType.Relayed).Take(4).ToList();
        var rest = candidates.Where(c => c.Type != IceCandidateType.Relayed).OrderByDescending(c => c.Priority).Take(IceSignal.MaxCandidates - relays.Count);
        return [.. rest, .. relays];
    }
}

/// <summary>
/// O P2P do lado do convidado: pede à sinalização a sala do host do convite, junta os candidatos no socket do túnel, manda a
/// oferta assinada, confere a resposta (assinada pela chave do host <b>do convite</b>) e roda o ICE. Devolve o endereço do host
/// pelo caminho escolhido, que o <see cref="NetworkGuest"/> tenta antes dos endereços do convite.
/// </summary>
public sealed class P2PGuest : IAsyncDisposable
{
    private readonly IceTransport _mux;
    private readonly SpaceSigner _signer;
    private readonly IceSettings _settings;
    private readonly Func<Uri, byte[], CancellationToken, Task<ISignalingSession>> _connect;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private IceAgent? _agent;
    private IReadOnlyList<TurnAllocation> _relays = [];
    private byte[]? _hostKey;
    private volatile P2PReport _report = P2PReport.Idle;

    public P2PGuest(IceTransport mux, SpaceSigner signer, IceSettings settings, Func<Uri, byte[], CancellationToken, Task<ISignalingSession>>? connect = null)
    {
        _mux = mux;
        _signer = signer;
        _settings = settings;
        _connect = connect ?? (async (uri, key, ct) => await RendezvousClient.ConnectGuestAsync(uri, key, ct).ConfigureAwait(false));
    }

    public P2PReport Report => _agent is { Selected: { } pair } && _report.Stage == P2PStage.Connected
        ? _report with { Path = pair.Path, Metrics = pair.Metrics.Snapshot() }
        : _report;

    public event Action? Changed;

    private void SetReport(P2PReport report)
    {
        _report = report;
        Changed?.Invoke();
    }

    public async Task<IReadOnlyList<IPEndPoint>> FindAsync(Invite invite, CancellationToken cancellation)
    {
        if (invite.Rendezvous is not { } url || !Uri.TryCreate(url, UriKind.Absolute, out var server))
        {
            SetReport(new P2PReport(P2PStage.NoRendezvous, "O convite não tem servidor de sinalização: só os endereços do convite são tentados."));
            return [];
        }
        await _gate.WaitAsync(cancellation).ConfigureAwait(false);
        try
        {
            if (_agent is { State: IceState.Connected, Selected: { } current } && _hostKey is not null && _hostKey.AsSpan().SequenceEqual(invite.HostKey))
                return [current.Remote.Endpoint];
            CloseSession();
            return await Negotiate(invite, server, cancellation).ConfigureAwait(false);
        }
        finally { _gate.Release(); }
    }

    private async Task<IReadOnlyList<IPEndPoint>> Negotiate(Invite invite, Uri server, CancellationToken cancellation)
    {
        SetReport(new P2PReport(P2PStage.Signaling, "Conectando ao servidor de sinalização…"));
        ISignalingSession signaling;
        try { signaling = await _connect(server, invite.HostKey, cancellation).ConfigureAwait(false); }
        catch (Exception exception) when (exception is not RendezvousException and not OperationCanceledException)
        {
            SetReport(new P2PReport(P2PStage.Failed, $"Falha ao falar com o servidor de sinalização ({exception.GetType().Name}).", Signaling: RendezvousFailure.Unreachable));
            return [];
        }
        catch (RendezvousException exception)
        {
            SetReport(new P2PReport(P2PStage.Failed, exception.Failure == RendezvousFailure.HostOffline
                ? "O host não está conectado ao servidor de sinalização (o ScreenFlow dele está fechado ou sem internet)."
                : exception.Message, Signaling: exception.Failure));
            return [];
        }
        await using (signaling.ConfigureAwait(false))
        {
            SetReport(new P2PReport(P2PStage.Gathering, "Juntando endereços (STUN/TURN) pela porta do túnel…"));
            var dual = _mux.LocalEndPoint.AddressFamily == AddressFamily.InterNetworkV6;
            var (stun, turn) = await IceServerResolver.ResolveAsync(signaling.Ice, _settings, dual, cancellation).ConfigureAwait(false);
            var gathering = await IceGatherer.GatherAsync(_mux, _settings.Locals(), stun, turn, _settings.OwnPrefix(), cancellation, _settings.StunTimeout).ConfigureAwait(false);
            var agent = new IceAgent(_mux, IceRole.Controlling, gathering.Candidates, gathering.Relays, _settings.Agent);
            _agent = agent;
            _relays = gathering.Relays;
            _hostKey = invite.HostKey;
            var session = IceSignal.NewSessionId();
            var answer = new TaskCompletionSource<IceSignal>(TaskCreationOptions.RunContinuationsAsynchronously);
            signaling.Signal += (from, data) =>
            {
                if (from != "host" || IceSignal.TryDecode(data) is not { } decoded) return;
                var signal = decoded.Signal;
                // Só vale a resposta assinada pela chave do host do convite, para esta sessão, e recente.
                if (signal.Kind != IceSignalKind.Answer || !signal.SessionId.AsSpan().SequenceEqual(session)
                    || !signal.SenderKey.AsSpan().SequenceEqual(invite.HostKey) || !signal.IsFresh(DateTimeOffset.UtcNow)) return;
                answer.TrySetResult(signal);
            };
            var offer = new IceSignal(IceSignalKind.Offer, session, DateTimeOffset.UtcNow, agent.LocalUfrag, agent.LocalPassword,
                IceServerResolver.ForSignal(gathering.Candidates), _signer.PublicKey, invite.InviteId);
            SetReport(Progress(P2PStage.WaitingAnswer, "Esperando a resposta do host…", gathering, 0));
            try { await signaling.SendAsync("host", offer.Encode(_signer, IceSignal.InviteMacKey(invite.Secret)), cancellation).ConfigureAwait(false); }
            catch (RendezvousException exception)
            {
                SetReport(Progress(P2PStage.Failed, exception.Message, gathering, 0) with { Signaling = exception.Failure });
                return [];
            }
            IceSignal reply;
            try { reply = await answer.Task.WaitAsync(_settings.AnswerTimeout, cancellation).ConfigureAwait(false); }
            catch (TimeoutException)
            {
                SetReport(Progress(P2PStage.Failed, "O host não respondeu ao pedido de P2P (convite inválido ou vencido, ou ScreenFlow antigo no host).", gathering, 0));
                return [];
            }
            agent.SetRemote(reply.Ufrag, reply.Password, reply.Candidates);
            SetReport(Progress(P2PStage.Checking, "Testando caminhos (ICE)…", gathering, reply.Candidates.Count));
            var selected = await agent.ConnectAsync(_settings.ConnectTimeout, cancellation).ConfigureAwait(false);
            if (selected is null)
            {
                SetReport(Progress(P2PStage.Failed, Explain(agent.Failure, gathering), gathering, reply.Candidates.Count) with { Failure = agent.Failure });
                return [];
            }
            agent.SelectionChanged += pair =>
            {
                if (pair is null) SetReport(_report with { Stage = P2PStage.Failed, Text = "O caminho P2P parou de responder.", Failure = agent.Failure, Path = PathKind.None });
                else SetReport(_report with { Stage = P2PStage.Connected, Path = pair.Path });
            };
            SetReport(Progress(P2PStage.Connected, selected.UsesRelay ? "Conectado pelo relay (sem caminho direto possível)." : "Conectado direto (P2P).", gathering, reply.Candidates.Count)
                with { Path = selected.Path });
            return [selected.Remote.Endpoint];
        }
    }

    private static P2PReport Progress(P2PStage stage, string text, IceGathering gathering, int remote)
        => new(stage, text, Ipv4Nat: gathering.Ipv4Mapping, Ipv6Nat: gathering.Ipv6Mapping, LocalCandidates: gathering.Candidates.Count,
            RemoteCandidates: remote, Relays: gathering.Relays.Count, Problems: gathering.Problems);

    /// <summary>A frase da falha do ICE, com o que a coleta já sabia (NAT simétrico, sem relay, UDP bloqueado).</summary>
    public static string Explain(IceFailure failure, IceGathering gathering)
    {
        var relay = gathering.Relays.Count > 0;
        return failure switch
        {
            IceFailure.NoRemoteCandidates => "O host não mandou endereços (sem rede ou sinalização incompleta).",
            IceFailure.NoCommonFamily => "Um lado só tem IPv4 e o outro só IPv6, e não há relay para ligar os dois.",
            IceFailure.ChecksTimedOut when gathering.Ipv4Mapping == NatBehavior.Unknown && gathering.Ipv6Mapping == NatBehavior.Unknown && !relay
                => "Nenhum pacote UDP passou: a rede deste PC parece bloquear UDP, e não há relay disponível.",
            IceFailure.ChecksTimedOut when gathering.Ipv4Mapping == NatBehavior.EndpointDependent && !relay
                => "O NAT deste PC é simétrico (muda a porta por destino) e não há relay: sem caminho possível.",
            IceFailure.ChecksTimedOut when !relay => "Os testes de caminho não passaram nos NATs/firewalls dos dois lados, e não há relay configurado.",
            IceFailure.ChecksTimedOut => "Os testes de caminho não passaram, nem pelo relay.",
            IceFailure.ConsentLost => "O outro lado parou de responder.",
            _ => "Sem caminho P2P.",
        };
    }

    private void CloseSession()
    {
        _agent?.Dispose();
        _agent = null;
        foreach (var relay in _relays) relay.Dispose();
        _relays = [];
    }

    public ValueTask DisposeAsync()
    {
        CloseSession();
        return ValueTask.CompletedTask;
    }
}

/// <summary>
/// O P2P do lado do host: fica conectado ao rendezvous (reconectando com espera crescente), atende cada oferta autorizada (membro
/// ou convite válido, conferido pelo HMAC) com um agente ICE próprio e relays próprios, e responde assinando com a chave do host.
/// Ofertas sem autorização, velhas ou repetidas são ignoradas sem resposta.
/// </summary>
public sealed class P2PHost : IAsyncDisposable
{
    private sealed class Session(IceAgent agent, IReadOnlyList<TurnAllocation> relays) : IDisposable
    {
        public IceAgent Agent { get; } = agent;
        public void Dispose()
        {
            Agent.Dispose();
            foreach (var relay in relays) relay.Dispose();
        }
    }

    private readonly IceTransport _mux;
    private readonly SpaceSigner _signer;
    private readonly Func<IceSignal.Decoded, bool> _authorize;
    private readonly IceSettings _settings;
    private readonly Uri _server;
    private readonly Func<Uri, SpaceSigner, CancellationToken, Task<ISignalingSession>> _connect;
    private readonly ConcurrentDictionary<string, Session> _sessions = new();
    private readonly IceReplayGuard _replay = new();
    private readonly CancellationTokenSource _stop = new();
    private readonly SemaphoreSlim _offers = new(4, 4);
    private Task? _loop;
    private volatile bool _online;
    private volatile string _status = "Desligado.";

    public P2PHost(IceTransport mux, SpaceSigner signer, Func<IceSignal.Decoded, bool> authorize, IceSettings settings, Uri server,
        Func<Uri, SpaceSigner, CancellationToken, Task<ISignalingSession>>? connect = null)
    {
        _mux = mux;
        _signer = signer;
        _authorize = authorize;
        _settings = settings;
        _server = server;
        _connect = connect ?? (async (uri, s, ct) => await RendezvousClient.ConnectHostAsync(uri, s, ct).ConfigureAwait(false));
    }

    public bool SignalingOnline => _online;
    public string Status => _status;
    public int Sessions => _sessions.Count;
    public int ConnectedSessions => _sessions.Values.Count(s => s.Agent.State == IceState.Connected);
    public event Action? Changed;

    public void Start() => _loop ??= Task.Run(() => Loop(_stop.Token));

    private async Task Loop(CancellationToken cancellation)
    {
        var backoff = new Backoff(TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(60), seed: Environment.TickCount);
        while (!cancellation.IsCancellationRequested)
        {
            try
            {
                var signaling = await _connect(_server, _signer, cancellation).ConfigureAwait(false);
                await using (signaling.ConfigureAwait(false))
                {
                    _online = true;
                    _status = "Conectado ao servidor de sinalização.";
                    Changed?.Invoke();
                    backoff.Reset();
                    signaling.Signal += (from, data) => _ = HandleOffer(signaling, from, data, cancellation);
                    signaling.Left += who => { };
                    await signaling.Completion.WaitAsync(cancellation).ConfigureAwait(false);
                }
                _status = "A conexão com o servidor de sinalização caiu; reconectando.";
            }
            catch (OperationCanceledException) when (cancellation.IsCancellationRequested) { break; }
            catch (RendezvousException exception) { _status = exception.Message; }
            catch (Exception exception) { _status = $"Erro na sinalização: {exception.GetType().Name}."; }
            _online = false;
            Changed?.Invoke();
            try { await Task.Delay(backoff.Next(), cancellation).ConfigureAwait(false); }
            catch (OperationCanceledException) { break; }
        }
        _online = false;
    }

    private async Task HandleOffer(ISignalingSession signaling, string from, byte[] data, CancellationToken cancellation)
    {
        if (from == "host" || IceSignal.TryDecode(data) is not { } decoded) return;
        var offer = decoded.Signal;
        var now = DateTimeOffset.UtcNow;
        if (offer.Kind != IceSignalKind.Offer || !offer.IsFresh(now)) return;
        if (!_authorize(decoded))
        {
            Log.Debug("Rede privada: pedido de P2P sem convite válido nem chave de membro; ignorado.");
            return;
        }
        if (!_replay.FirstTime(offer.SessionId, IceSignalKind.Offer, now)) return;
        // Algumas ofertas por vez: juntar candidatos abre relay e faz STUN.
        if (!await _offers.WaitAsync(TimeSpan.FromSeconds(5), cancellation).ConfigureAwait(false)) return;
        try
        {
            var guestKey = Convert.ToHexString(offer.SenderKey);
            if (_sessions.TryRemove(guestKey, out var previous)) previous.Dispose();
            if (_sessions.Count >= _settings.MaxHostSessions)
            {
                // Sem vaga: libera as sessões que não estão conectadas antes de recusar.
                foreach (var (key, stale) in _sessions.Where(s => s.Value.Agent.State != IceState.Connected).ToList())
                    if (_sessions.TryRemove(key, out _)) stale.Dispose();
                if (_sessions.Count >= _settings.MaxHostSessions) return;
            }
            var dual = _mux.LocalEndPoint.AddressFamily == AddressFamily.InterNetworkV6;
            var (stun, turn) = await IceServerResolver.ResolveAsync(signaling.Ice, _settings, dual, cancellation).ConfigureAwait(false);
            var gathering = await IceGatherer.GatherAsync(_mux, _settings.Locals(), stun, turn, _settings.OwnPrefix(), cancellation, _settings.StunTimeout).ConfigureAwait(false);
            var agent = new IceAgent(_mux, IceRole.Controlled, gathering.Candidates, gathering.Relays, _settings.Agent);
            var session = new Session(agent, gathering.Relays);
            _sessions[guestKey] = session;
            agent.SetRemote(offer.Ufrag, offer.Password, offer.Candidates);
            var answer = new IceSignal(IceSignalKind.Answer, offer.SessionId, DateTimeOffset.UtcNow, agent.LocalUfrag, agent.LocalPassword,
                IceServerResolver.ForSignal(gathering.Candidates), _signer.PublicKey, null);
            await signaling.SendAsync(from, answer.Encode(_signer), cancellation).ConfigureAwait(false);
            _ = Watch(guestKey, session, cancellation);
            Changed?.Invoke();
        }
        catch (Exception exception) when (exception is RendezvousException or SocketException)
        {
            Log.Debug($"Rede privada: não deu para responder ao pedido de P2P ({exception.GetType().Name}).");
        }
        finally { _offers.Release(); }
    }

    /// <summary>Sessão que não conecta ou perde o caminho é descartada (relays liberados no servidor TURN).</summary>
    private async Task Watch(string guestKey, Session session, CancellationToken cancellation)
    {
        var selected = await session.Agent.ConnectAsync(_settings.ConnectTimeout + TimeSpan.FromSeconds(5), cancellation).ConfigureAwait(false);
        if (selected is null)
        {
            if (_sessions.TryRemove(new KeyValuePair<string, Session>(guestKey, session))) session.Dispose();
            Changed?.Invoke();
            return;
        }
        Changed?.Invoke();
        session.Agent.SelectionChanged += pair =>
        {
            if (pair is not null) return;
            if (_sessions.TryRemove(new KeyValuePair<string, Session>(guestKey, session))) session.Dispose();
            Changed?.Invoke();
        };
    }

    public async ValueTask DisposeAsync()
    {
        _stop.Cancel();
        if (_loop is not null) await _loop.ConfigureAwait(false);
        foreach (var session in _sessions.Values) session.Dispose();
        _sessions.Clear();
    }
}
