using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using ScreenFlow.Core.Diagnostics;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

public enum IcePairState { Frozen, Waiting, InProgress, Succeeded, Failed }

public enum IceState { New, Checking, Connected, Disconnected, Failed, Closed }

/// <summary>Por que o ICE não achou caminho, em termos que a tela consegue explicar.</summary>
public enum IceFailure
{
    None,
    /// <summary>O outro lado não mandou candidatos (sinalização não chegou ou ele não tem rede).</summary>
    NoRemoteCandidates,
    /// <summary>Nenhum par possível: um lado só tem IPv4, o outro só IPv6, e não há relay para traduzir.</summary>
    NoCommonFamily,
    /// <summary>Todas as verificações expiraram: NAT/firewall descartou os pacotes (típico de NAT simétrico dos dois lados ou CGNAT sem relay).</summary>
    ChecksTimedOut,
    /// <summary>Era conectado e parou de responder por 30 s (RFC 7675).</summary>
    ConsentLost,
}

/// <summary>Opções do agente. Os padrões seguem o RFC 8445 com tempos curtos (tempo real: tela, áudio, voz).</summary>
public sealed class IceAgentOptions
{
    /// <summary>Intervalo entre verificações novas (Ta, RFC 8445 §14.2). 20 ms com poucos pares é bem abaixo dos limites de ritmo.</summary>
    public TimeSpan Pacing { get; init; } = TimeSpan.FromMilliseconds(20);
    public TimeSpan CheckRto { get; init; } = TimeSpan.FromMilliseconds(200);
    public int CheckAttempts { get; init; } = 6;
    /// <summary>Quanto esperar depois do primeiro par válido para comparar os outros antes de nomear (quem controla).</summary>
    public TimeSpan NominationWindow { get; init; } = TimeSpan.FromMilliseconds(400);
    public TimeSpan ConsentInterval { get; init; } = TimeSpan.FromSeconds(5);
    public TimeSpan ConsentTimeout { get; init; } = TimeSpan.FromSeconds(30);
    /// <summary>Mantém os outros pares válidos medidos, para trocar de caminho se o atual piorar.</summary>
    public TimeSpan BackupProbeInterval { get; init; } = TimeSpan.FromSeconds(10);
    public int MaxPairs { get; init; } = 64;
    public int MaxRemoteCandidates { get; init; } = 24;
}

/// <summary>Medidas de um par: RTT (atual, mínimo, médio, máximo), jitter, perda.</summary>
public sealed class IcePathMetrics
{
    private readonly object _gate = new();
    private double _ewma = -1, _min = double.MaxValue, _max, _sum, _jitter, _last = -1;
    private long _samples, _sent, _lost;

    public void Sent() { lock (_gate) _sent++; }
    public void Lost() { lock (_gate) _lost++; }

    public void Rtt(double ms)
    {
        lock (_gate)
        {
            _samples++;
            _sum += ms;
            _min = Math.Min(_min, ms);
            _max = Math.Max(_max, ms);
            _ewma = _ewma < 0 ? ms : _ewma * 0.8 + ms * 0.2;
            // Jitter como no RTP (RFC 3550 §6.4.1): média móvel da diferença entre medidas seguidas.
            if (_last >= 0) _jitter += (Math.Abs(ms - _last) - _jitter) / 16;
            _last = ms;
        }
    }

    public IcePathSnapshot Snapshot()
    {
        lock (_gate)
            return new IcePathSnapshot(_ewma < 0 ? null : _ewma, _samples == 0 ? null : _min, _samples == 0 ? null : _sum / _samples, _samples == 0 ? null : _max,
                _samples < 2 ? null : _jitter, _sent == 0 ? null : 100.0 * _lost / _sent, _samples, _sent);
    }
}

public sealed record IcePathSnapshot(double? RttMs, double? MinMs, double? AvgMs, double? MaxMs, double? JitterMs, double? LossPercent, long Samples, long Sent);

/// <summary>Um par candidato: base local (socket direto ou uma alocação TURN) e candidato remoto.</summary>
public sealed class IcePair
{
    internal IcePair(IceCandidate local, TurnAllocation? relay, IceCandidate remote)
    {
        Local = local;
        Relay = relay;
        Remote = remote;
    }

    public IceCandidate Local { get; }
    public TurnAllocation? Relay { get; }
    public IceCandidate Remote { get; internal set; }
    public IcePairState State { get; internal set; } = IcePairState.Frozen;
    public bool Nominated { get; internal set; }
    internal bool NominatedByPeer { get; set; }
    internal bool Valid => State == IcePairState.Succeeded;
    internal long LastResponse { get; set; }
    internal int ConsecutiveLosses { get; set; }
    internal int InFlight;
    internal IPEndPoint? LastMapped { get; set; }
    public IcePathMetrics Metrics { get; } = new();
    public bool UsesRelay => Relay is not null || Remote.Type == IceCandidateType.Relayed;
    public AddressFamily Family => Remote.Endpoint.AddressFamily;
    internal ulong Priority(IceRole role) => role == IceRole.Controlling ? IceCandidate.PairPriority(Local.Priority, Remote.Priority) : IceCandidate.PairPriority(Remote.Priority, Local.Priority);

    internal string Foundation => Local.Foundation + ":" + Remote.Foundation;

    public PathKind Path => UsesRelay
        ? Family == AddressFamily.InterNetworkV6 ? PathKind.RelayIpv6 : PathKind.RelayIpv4
        : Family == AddressFamily.InterNetworkV6 ? PathKind.Ipv6Direct : PathKind.Ipv4Direct;

    public override string ToString() => $"{Local.Type}{(Relay is null ? "" : "(relay)")} → {Remote.Type} {Privacy.Mask(Remote.Endpoint)} [{State}]";
}

/// <summary>
/// Agente ICE completo para um componente UDP (RFC 8445): pares a partir dos candidatos, lista de verificações com ritmo,
/// verificações STUN autenticadas (USERNAME, PRIORITY, ICE-CONTROLLING/CONTROLLED, MESSAGE-INTEGRITY, FINGERPRINT), verificações
/// disparadas, candidatos peer-reflexivos, resolução de conflito de papel (487), nomeação regular feita por quem controla depois de
/// medir os pares válidos, renomeação (o controlado segue a última nomeação) e consentimento (RFC 7675). O par escolhido só existe
/// depois de uma resposta autenticada pelo próprio par; candidato achado não é caminho.
/// </summary>
/// <remarks>
/// Os candidatos de host compartilham um só socket (o do túnel, em IPv6 dual-stack): para o envio, a base de cada família é o
/// próprio socket e o sistema escolhe o endereço de origem pela tabela de rotas. Por isso os pares são formados por base (direto
/// em cada família, ou cada relay) e não por endereço de host, o que corresponde à poda de pares redundantes do RFC 8445 §6.1.2.4.
/// </remarks>
public sealed class IceAgent : IStunRequestHandler, IDisposable
{
    private readonly IceTransport _mux;
    private readonly IceAgentOptions _options;
    private readonly List<IceCandidate> _local;
    private readonly IReadOnlyList<TurnAllocation> _relays;
    private readonly List<IceCandidate> _remote = [];
    private readonly List<IcePair> _pairs = [];
    private readonly Queue<IcePair> _triggered = new();
    private readonly HashSet<string> _failedFoundations = [];
    private readonly object _gate = new();
    private readonly CancellationTokenSource _stop = new();
    private readonly TaskCompletionSource<IcePair?> _firstSelection = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly IDisposable _registration;
    private string? _remoteUfrag;
    private string? _remotePassword;
    private long _firstValidAt;
    private long _startedAt;
    private Task? _loop;
    private IcePair? _selected;
    private IceRole _role;
    private IceState _state = IceState.New;
    private int _betterStreak;
    private long _streakSamples;
    private IcePair? _streakPair;
    private readonly HashSet<IcePair> _nominateNext = [];

    public IceAgent(IceTransport mux, IceRole role, IReadOnlyList<IceCandidate> localCandidates, IReadOnlyList<TurnAllocation> relays, IceAgentOptions? options = null)
    {
        _mux = mux;
        _role = role;
        _local = localCandidates.ToList();
        _relays = relays;
        _options = options ?? new IceAgentOptions();
        LocalUfrag = RandomToken(6);
        LocalPassword = RandomToken(24);
        TieBreaker = BitConverter.ToUInt64(RandomNumberGenerator.GetBytes(8));
        _registration = mux.RegisterHandler(LocalUfrag, this);
    }

    public string LocalUfrag { get; }
    public string LocalPassword { get; }
    public ulong TieBreaker { get; }
    public IceRole Role { get { lock (_gate) return _role; } }
    public IceState State { get { lock (_gate) return _state; } }
    public IceFailure Failure { get; private set; }
    public IReadOnlyList<IceCandidate> LocalCandidates => _local;
    public IcePair? Selected { get { lock (_gate) return _selected; } }

    /// <summary>O par escolhido mudou (primeira escolha, troca de caminho ou perda). null = sem caminho.</summary>
    public event Action<IcePair?>? SelectionChanged;

    public IReadOnlyList<IcePair> Pairs { get { lock (_gate) return _pairs.ToList(); } }

    /// <summary>As credenciais e os candidatos do outro lado (vindos da sinalização, já autenticados por ela).</summary>
    public void SetRemote(string ufrag, string password, IEnumerable<IceCandidate> candidates)
    {
        if (ufrag.Length is < 4 or > 64 || password.Length is < 22 or > 128) throw new ArgumentException("Credenciais ICE inválidas.");
        lock (_gate)
        {
            _remoteUfrag = ufrag;
            _remotePassword = password;
            foreach (var candidate in candidates.Take(_options.MaxRemoteCandidates)) AddRemoteLocked(candidate);
        }
    }

    /// <summary>Começa as verificações e espera o primeiro par escolhido (null se nenhum funcionou no prazo).</summary>
    public async Task<IcePair?> ConnectAsync(TimeSpan timeout, CancellationToken cancellation)
    {
        lock (_gate)
        {
            if (_loop is null)
            {
                _startedAt = Stopwatch.GetTimestamp();
                _state = IceState.Checking;
                if (_remote.Count == 0) Failure = IceFailure.NoRemoteCandidates;
                UnfreezeInitialLocked();
                _loop = Task.Run(() => Loop(_stop.Token));
            }
        }
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellation, _stop.Token);
        linked.CancelAfter(timeout);
        try { return await _firstSelection.Task.WaitAsync(linked.Token).ConfigureAwait(false); }
        catch (OperationCanceledException)
        {
            lock (_gate)
            {
                if (_selected is null)
                {
                    if (Failure == IceFailure.None)
                        Failure = _remote.Count == 0 ? IceFailure.NoRemoteCandidates : _pairs.Count == 0 ? IceFailure.NoCommonFamily : IceFailure.ChecksTimedOut;
                    if (_state == IceState.Checking) _state = IceState.Failed;
                }
                return _selected;
            }
        }
    }

    // ───────────────────────── Pares ─────────────────────────

    private void AddRemoteLocked(IceCandidate candidate)
    {
        if (_remote.Any(r => r.Endpoint.Equals(candidate.Endpoint)) || _remote.Count >= _options.MaxRemoteCandidates) return;
        // A sinalização não é confiável: nada de mandar verificações para loopback, multicast, link-local etc. deste PC.
        if (candidate.Endpoint.Port == 0 || !IceCandidate.IsAcceptableRemote(candidate.Endpoint.Address) && !IsLocalNetwork(candidate.Endpoint.Address)) return;
        _remote.Add(candidate);
        foreach (var (local, relay) in BasesFor(candidate.Endpoint.AddressFamily))
        {
            if (_pairs.Count >= _options.MaxPairs) break;
            if (_pairs.Any(p => p.Relay == relay && p.Remote.Endpoint.Equals(candidate.Endpoint))) continue;
            _pairs.Add(new IcePair(local, relay, candidate));
        }
        // Relay só fala com endereços permitidos: abre a permissão para o candidato novo (sem esperar).
        foreach (var relay in _relays.Where(r => r.RelayedEndpoints.Any(e => e.AddressFamily == candidate.Endpoint.AddressFamily)))
            _ = relay.PermitAsync([candidate.Endpoint.Address], _stop.Token);
    }

    /// <summary>As bases que alcançam essa família: o socket direto (candidato de host/srflx de maior prioridade) e cada relay com endereço dela.</summary>
    private IEnumerable<(IceCandidate Local, TurnAllocation? Relay)> BasesFor(AddressFamily family)
    {
        var direct = _local.Where(c => c.Type is IceCandidateType.Host or IceCandidateType.ServerReflexive && c.Endpoint.AddressFamily == family)
            .OrderByDescending(c => c.Priority).FirstOrDefault();
        var dualSocket = _mux.LocalEndPoint.AddressFamily == AddressFamily.InterNetworkV6;
        if (direct is null && (family == AddressFamily.InterNetwork || dualSocket) && !_local.Any(c => c.Endpoint.AddressFamily == family && c.Type == IceCandidateType.Relayed))
        {
            // Sem candidato anunciado nessa família (ex.: IPv4 só atrás de CGNAT sem STUN): ainda dá para tentar daqui; o NAT cria o mapeamento.
            direct = null;
        }
        if (direct is not null) yield return (direct, null);
        foreach (var relay in _relays)
            foreach (var relayed in relay.RelayedEndpoints.Where(e => e.AddressFamily == family))
                if (_local.FirstOrDefault(c => c.Type == IceCandidateType.Relayed && c.Endpoint.Equals(relayed)) is { } candidate)
                    yield return (candidate, relay);
    }

    /// <summary>Estado inicial (RFC 8445 §6.1.2.6): um par por fundação começa esperando, o resto congelado.</summary>
    private void UnfreezeInitialLocked()
    {
        foreach (var group in _pairs.Where(p => p.State == IcePairState.Frozen).GroupBy(p => p.Foundation))
            group.OrderByDescending(p => p.Priority(_role)).First().State = IcePairState.Waiting;
    }

    // ───────────────────────── Laço de verificações ─────────────────────────

    private async Task Loop(CancellationToken cancellation)
    {
        var lastConsent = Stopwatch.GetTimestamp();
        var lastBackup = Stopwatch.GetTimestamp();
        while (!cancellation.IsCancellationRequested)
        {
            try { await Task.Delay(_options.Pacing, cancellation).ConfigureAwait(false); }
            catch (OperationCanceledException) { return; }
            IcePair? next = null;
            var nominate = false;
            lock (_gate)
            {
                if (_remotePassword is null) continue;
                if (_triggered.Count > 0)
                {
                    next = _triggered.Dequeue();
                    nominate = _nominateNext.Remove(next) && _role == IceRole.Controlling;
                }
                else
                {
                    next = _pairs.Where(p => p.State == IcePairState.Waiting).OrderByDescending(p => p.Priority(_role)).FirstOrDefault();
                    if (next is null)
                    {
                        next = _pairs.Where(p => p.State == IcePairState.Frozen).OrderByDescending(p => p.Priority(_role)).FirstOrDefault();
                        if (next is not null) next.State = IcePairState.Waiting;
                    }
                }
                if (next is not null) next.State = next.State == IcePairState.Succeeded ? IcePairState.Succeeded : IcePairState.InProgress;

                // Quem controla nomeia o melhor par válido depois da janela de comparação (ou já, se nada mais está pendente).
                if (next is null && _role == IceRole.Controlling && _selected is null && _firstValidAt != 0)
                {
                    var pending = _pairs.Any(p => p.State is IcePairState.InProgress or IcePairState.Waiting or IcePairState.Frozen);
                    if (!pending || Stopwatch.GetElapsedTime(_firstValidAt) >= _options.NominationWindow)
                    {
                        next = Best();
                        nominate = next is not null && !next.Nominated;
                    }
                }
                if (next is null && _selected is not null)
                {
                    if (Stopwatch.GetElapsedTime(lastConsent) >= Jitter(_options.ConsentInterval))
                    {
                        lastConsent = Stopwatch.GetTimestamp();
                        next = _selected;
                    }
                    else if (Stopwatch.GetElapsedTime(lastBackup) >= _options.BackupProbeInterval)
                    {
                        lastBackup = Stopwatch.GetTimestamp();
                        foreach (var backup in _pairs.Where(p => p.Valid && p != _selected)) _triggered.Enqueue(backup);
                    }
                    CheckConsentLocked();
                    if (_role == IceRole.Controlling) nominate = ConsiderSwitchLocked(ref next);
                }
                if (next is null && _selected is null && _pairs.Count > 0 && _pairs.All(p => p.State == IcePairState.Failed) && Failure == IceFailure.None)
                    Failure = IceFailure.ChecksTimedOut;
            }
            if (next is not null) _ = Check(next, nominate, cancellation);
        }
    }

    private TimeSpan Jitter(TimeSpan interval) => interval * (0.8 + Random.Shared.NextDouble() * 0.4);

    /// <summary>O melhor par válido: direto antes de relay; entre eles, o menor RTT medido (prioridade desempata).</summary>
    private IcePair? Best()
        => _pairs.Where(p => p.Valid && p.ConsecutiveLosses < 2)
            .OrderBy(p => p.UsesRelay ? 1 : 0)
            .ThenBy(p => p.Metrics.Snapshot().RttMs ?? double.MaxValue)
            .ThenByDescending(p => p.Priority(_role))
            .FirstOrDefault();

    /// <summary>
    /// Troca de caminho com histerese (só quem controla): o atual parou de responder, ou é relay e apareceu um direto válido, ou
    /// outro direto ficou pelo menos 30% e 15 ms mais rápido em 3 medidas novas seguidas (não 3 voltas do laço sobre a mesma medida).
    /// </summary>
    private bool ConsiderSwitchLocked(ref IcePair? next)
    {
        if (_selected is null || next is not null) return false;
        var best = Best();
        if (best is null || best == _selected) { _betterStreak = 0; _streakPair = null; return false; }
        var current = _selected.Metrics.Snapshot().RttMs ?? double.MaxValue;
        var snapshot = best.Metrics.Snapshot();
        var candidate = snapshot.RttMs ?? double.MaxValue;
        string? reason = null;
        if (_selected.ConsecutiveLosses >= 3 && best.ConsecutiveLosses == 0) reason = "o caminho atual parou de responder";
        else if (_selected.UsesRelay && !best.UsesRelay) reason = "apareceu um caminho direto";
        else if (!best.UsesRelay && candidate < current * 0.7 && current - candidate >= 15)
        {
            if (_streakPair != best) { _streakPair = best; _betterStreak = 0; _streakSamples = snapshot.Samples; }
            else if (snapshot.Samples > _streakSamples) { _streakSamples = snapshot.Samples; _betterStreak++; }
            if (_betterStreak >= 3) reason = "outro caminho ficou mais rápido";
        }
        else { _betterStreak = 0; _streakPair = null; }
        if (reason is null) return false;
        _betterStreak = 0;
        _streakPair = null;
        Log.Info($"Rede privada: trocando de caminho ({reason}): {_selected.Path} → {best.Path}.");
        next = best;
        return true;
    }

    private void CheckConsentLocked()
    {
        if (_selected is null || _selected.LastResponse == 0) return;
        if (Stopwatch.GetElapsedTime(_selected.LastResponse) < _options.ConsentTimeout) return;
        // RFC 7675: sem resposta por 30 s, o consentimento acabou. Tenta outro par válido antes de desistir.
        var lost = _selected;
        lost.State = IcePairState.Failed;
        lost.Nominated = false;
        var backup = _pairs.Where(p => p.Valid && p != lost && Stopwatch.GetElapsedTime(p.LastResponse) < _options.ConsentTimeout).OrderBy(p => p.UsesRelay ? 1 : 0).FirstOrDefault();
        _selected = null;
        // Sem par escolhido não é "conectado": volta a verificar até alguém nomear outro par (ou desiste).
        _state = IceState.Checking;
        if (backup is null)
        {
            _state = IceState.Disconnected;
            Failure = IceFailure.ConsentLost;
            Log.Info("Rede privada: o outro lado parou de responder (consentimento ICE expirou).");
            Raise(null);
        }
        else if (_role == IceRole.Controlling) _triggered.Enqueue(backup);
    }

    // ───────────────────────── Verificação de um par ─────────────────────────

    private async Task Check(IcePair pair, bool nominate, CancellationToken cancellation)
    {
        // Uma transação por par de cada vez: a retransmissão já cobre a perda.
        if (Interlocked.Exchange(ref pair.InFlight, 1) == 1)
        {
            // Uma nomeação não pode se perder porque havia uma verificação de consentimento em andamento: tenta de novo.
            if (nominate) lock (_gate) { _nominateNext.Add(pair); _triggered.Enqueue(pair); }
            return;
        }
        try { await CheckOnce(pair, nominate, cancellation).ConfigureAwait(false); }
        finally { Volatile.Write(ref pair.InFlight, 0); }
    }

    private async Task CheckOnce(IcePair pair, bool nominate, CancellationToken cancellation)
    {
        string ufrag, password;
        IceRole role;
        lock (_gate)
        {
            if (_remoteUfrag is null || _remotePassword is null) return;
            ufrag = _remoteUfrag;
            password = _remotePassword;
            role = _role;
        }
        var builder = new StunBuilder(StunMethod.Binding, StunClass.Request)
            .AddString(StunAttribute.Username, $"{ufrag}:{LocalUfrag}")
            .AddUInt32(StunAttribute.Priority, IceCandidate.ComputePriority(IceCandidateType.PeerReflexive, (int)((pair.Local.Priority >> 8) & 0xFFFF)))
            .AddUInt64(role == IceRole.Controlling ? StunAttribute.IceControlling : StunAttribute.IceControlled, TieBreaker);
        if (nominate && role == IceRole.Controlling) builder.AddFlag(StunAttribute.UseCandidate);
        var request = builder.Build(StunMessage.ShortTermKey(password));
        var started = Stopwatch.GetTimestamp();
        pair.Metrics.Sent();
        var reply = await _mux.TransactAsync(request, pair.Remote.Endpoint, pair.Relay, _options.CheckRto,
            pair.Valid ? 3 : _options.CheckAttempts, cancellation).ConfigureAwait(false);
        if (cancellation.IsCancellationRequested) return;
        var rtt = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
        lock (_gate)
        {
            if (reply is not { } answer)
            {
                pair.Metrics.Lost();
                pair.ConsecutiveLosses++;
                if (!pair.Valid)
                {
                    pair.State = IcePairState.Failed;
                    _failedFoundations.Add(pair.Foundation);
                }
                return;
            }
            var response = answer.Message;
            if (!response.HasValidFingerprint() || !response.VerifyIntegrity(StunMessage.ShortTermKey(password))) return;
            if (response.Class == StunClass.Error)
            {
                if (response.GetError()?.Code == 487)
                {
                    // Conflito de papel (RFC 8445 §7.2.5.1): troca o papel e verifica de novo.
                    _role = role == IceRole.Controlling ? IceRole.Controlled : IceRole.Controlling;
                    pair.State = IcePairState.Waiting;
                    _triggered.Enqueue(pair);
                }
                else pair.State = pair.Valid ? pair.State : IcePairState.Failed;
                return;
            }
            pair.Metrics.Rtt(rtt);
            pair.ConsecutiveLosses = 0;
            var mappedNow = response.GetMappedAddress() is { } seen ? Normalize(seen) : null;
            if (pair == _selected && _role == IceRole.Controlling && !nominate && pair.LastMapped is { } before && mappedNow is not null && !before.Equals(mappedNow))
            {
                // O roteador trocou a porta (ou o endereço) deste lado: o outro lado só vai achar o caminho novo se nomearmos de novo.
                Log.Info("Rede privada: o endereço externo deste PC mudou; nomeando o caminho de novo.");
                _nominateNext.Add(pair);
                _triggered.Enqueue(pair);
            }
            if (mappedNow is not null) pair.LastMapped = mappedNow;
            pair.LastResponse = Stopwatch.GetTimestamp();
            var wasValid = pair.Valid;
            pair.State = IcePairState.Succeeded;
            if (!wasValid)
            {
                if (_firstValidAt == 0) _firstValidAt = Stopwatch.GetTimestamp();
                // Os pares congelados da mesma fundação podem ir (RFC 8445 §7.2.5.3.3).
                foreach (var frozen in _pairs.Where(p => p.State == IcePairState.Frozen && p.Foundation == pair.Foundation)) frozen.State = IcePairState.Waiting;
                if (response.GetMappedAddress() is { } mapped && !_local.Any(c => c.Endpoint.Equals(mapped)) && pair.Relay is null && _local.Count < 32)
                    _local.Add(new IceCandidate(IceCandidateType.PeerReflexive, Normalize(mapped),
                        IceCandidate.ComputePriority(IceCandidateType.PeerReflexive, 50000), IceCandidate.MakeFoundation(IceCandidateType.PeerReflexive, mapped.AddressFamily.ToString())));
            }
            if (nominate && role == IceRole.Controlling)
            {
                foreach (var other in _pairs) other.Nominated = false;
                pair.Nominated = true;
                Select(pair);
            }
            else if (_role == IceRole.Controlled && pair.NominatedByPeer) Select(pair);
        }
    }

    private void Select(IcePair pair)
    {
        if (_selected == pair) return;
        _selected = pair;
        // Os dados do túnel passam a seguir esse par: direto, pelo nosso relay (com canal: 4 bytes de cabeçalho) ou ao relay dele.
        _mux.SetRoute(pair.Remote.Endpoint, pair.Relay, pair.Remote.Type == IceCandidateType.Relayed);
        if (pair.Relay is { } relay) _ = relay.BindChannelAsync(pair.Remote.Endpoint, _stop.Token);
        _state = IceState.Connected;
        Failure = IceFailure.None;
        Log.Info($"Rede privada: caminho escolhido pelo ICE: {pair.Path} ({pair.Local.Type} → {pair.Remote.Type}, {pair.Metrics.Snapshot().RttMs:0.#} ms).");
        Raise(pair);
    }

    private void Raise(IcePair? pair)
    {
        if (pair is not null) _firstSelection.TrySetResult(pair);
        var handler = SelectionChanged;
        if (handler is not null) ThreadPool.QueueUserWorkItem(_ => handler(pair));
    }

    // ───────────────────────── Pedidos que chegam ─────────────────────────

    void IStunRequestHandler.OnBindingRequest(StunMessage request, IPEndPoint from, TurnAllocation? via)
    {
        if (!request.HasValidFingerprint() || !request.VerifyIntegrity(StunMessage.ShortTermKey(LocalPassword))) return;
        var username = request.GetString(StunAttribute.Username)!;
        var theirUfrag = username[(username.IndexOf(':') + 1)..];
        var priority = request.GetUInt32(StunAttribute.Priority);
        if (priority is null or 0) return;
        bool conflict = false;
        IcePair? pair;
        lock (_gate)
        {
            if (_remoteUfrag is not null && theirUfrag != _remoteUfrag) return;
            // Conflito de papel (RFC 8445 §7.3.1.1).
            if (_role == IceRole.Controlling && request.GetUInt64(StunAttribute.IceControlling) is { } theirs)
            {
                if (TieBreaker >= theirs) conflict = true;
                else _role = IceRole.Controlled;
            }
            else if (_role == IceRole.Controlled && request.GetUInt64(StunAttribute.IceControlled) is { } theirs2)
            {
                if (TieBreaker >= theirs2) _role = IceRole.Controlling;
                else conflict = true;
            }
            pair = conflict ? null : PairForIncoming(from, via, priority.Value);
            if (pair is not null && request.Has(StunAttribute.UseCandidate) && _role == IceRole.Controlled)
            {
                foreach (var other in _pairs) other.NominatedByPeer = false;
                pair.NominatedByPeer = true;
                if (pair.Valid) Select(pair);
            }
            if (pair is not null && _remotePassword is not null && pair.State != IcePairState.Succeeded && pair.State != IcePairState.InProgress)
            {
                pair.State = IcePairState.Waiting;
                _triggered.Enqueue(pair);
            }
            else if (pair is not null && pair.Valid && pair.NominatedByPeer && !pair.Nominated) _triggered.Enqueue(pair);
        }
        var response = conflict
            ? new StunBuilder(StunMethod.Binding, StunClass.Error, request.TransactionId).AddError(487, "Role Conflict")
            : new StunBuilder(StunMethod.Binding, StunClass.Success, request.TransactionId).AddXorAddress(StunAttribute.XorMappedAddress, from);
        _mux.SendVia(response.Build(StunMessage.ShortTermKey(LocalPassword)), from, via);
    }

    /// <summary>O par de quem mandou o pedido; se o endereço é novo, vira candidato peer-reflexivo (RFC 8445 §7.3.1.3).</summary>
    private IcePair? PairForIncoming(IPEndPoint from, TurnAllocation? via, uint priority)
    {
        from = Normalize(from);
        var existing = _pairs.FirstOrDefault(p => p.Relay == via && p.Remote.Endpoint.Equals(from));
        if (existing is not null) return existing;
        var remote = _remote.FirstOrDefault(r => r.Endpoint.Equals(from));
        if (remote is null)
        {
            if (_remote.Count >= _options.MaxRemoteCandidates || !IceCandidate.IsAcceptableRemote(from.Address) && !IsLocalNetwork(from.Address)) return null;
            remote = new IceCandidate(IceCandidateType.PeerReflexive, from, priority, IceCandidate.MakeFoundation(IceCandidateType.PeerReflexive, from.ToString()));
            _remote.Add(remote);
        }
        if (_pairs.Count >= _options.MaxPairs) return null;
        IceCandidate? local = via is null
            ? BasesFor(from.AddressFamily).FirstOrDefault(b => b.Relay is null).Local
            : _local.FirstOrDefault(c => c.Type == IceCandidateType.Relayed && via.RelayedEndpoints.Contains(c.Endpoint) && c.Endpoint.AddressFamily == from.AddressFamily);
        local ??= new IceCandidate(IceCandidateType.Host, new IPEndPoint(from.AddressFamily == AddressFamily.InterNetwork ? IPAddress.Any : IPAddress.IPv6Any, _mux.LocalEndPoint.Port),
            IceCandidate.ComputePriority(IceCandidateType.Host, 1000), "implicit");
        var pair = new IcePair(local, via, remote) { State = IcePairState.Waiting };
        _pairs.Add(pair);
        return pair;
    }

    private static bool IsLocalNetwork(IPAddress address) => ScreenFlow.Core.Network.LocalNetworks.IsPrivate(address) || address.IsIPv6UniqueLocal;

    private static IPEndPoint Normalize(IPEndPoint endpoint)
        => endpoint.Address.IsIPv4MappedToIPv6 ? new IPEndPoint(endpoint.Address.MapToIPv4(), endpoint.Port) : endpoint;

    /// <summary>ufrag e senha: base64 sem os caracteres que o ICE não aceita (só letras, números, "+" e "/").</summary>
    private static string RandomToken(int bytes)
    {
        var text = Convert.ToBase64String(RandomNumberGenerator.GetBytes(bytes)).TrimEnd('=');
        return text;
    }

    public void Dispose()
    {
        if (_stop.IsCancellationRequested) return;
        _stop.Cancel();
        _registration.Dispose();
        lock (_gate) _state = IceState.Closed;
        _firstSelection.TrySetResult(null);
    }
}
