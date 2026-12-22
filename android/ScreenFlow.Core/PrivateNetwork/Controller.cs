using System.Net;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Quem a máquina é na rede privada neste momento. Uma rede por vez: ou hospeda uma, ou entra na de outra pessoa.</summary>
public enum NetworkRole { None, Host, Guest }

/// <summary>O que o controlador precisa do sistema (no Windows: UDP, Wintun e UPnP; nos testes: memória).</summary>
public interface INetworkPlatform
{
    /// <summary>Abre o socket UDP do túnel. Porta 0 = qualquer porta livre.</summary>
    IDatagramTransport OpenTransport(int port);

    /// <summary>Cria a interface virtual com o endereço dado dentro do prefixo. Lança se o sistema recusar.</summary>
    IPacketDevice OpenDevice(Ipv4Prefix prefix, uint address, int mtu);

    /// <summary>Os endereços que o convite anuncia (IPv6 estável, porta mapeada confirmada, IPv4 público, LAN), na ordem de tentativa.</summary>
    IReadOnlyList<IPEndPoint> InviteEndpoints(int port, IPEndPoint? mapped, Ipv4Prefix ownPrefix);

    /// <summary>Redes que este PC já usa (para o prefixo virtual não colidir com elas).</summary>
    IReadOnlyList<Ipv4Prefix> LocalNetworks();

    /// <summary>Tenta mapear a porta UDP no roteador (UPnP) e devolve o endereço público só se o mapeamento foi confirmado.</summary>
    Task<IPEndPoint?> MapPortAsync(int port, CancellationToken cancellation);

    /// <summary>Desfaz o mapeamento de porta (se houve) e para a renovação. Seguro de chamar sem mapeamento.</summary>
    Task ReleasePortAsync();

    /// <summary>O que aconteceu no último pedido de porta (protocolo, pedido/confirmado, tipo do WAN). Plataformas sem isso: NotTried.</summary>
    PortMappingStatus MappingStatus => PortMappingStatus.NotTried;
}

/// <summary>
/// O mapeamento de porta para a tela, sem IP completo: pedido x confirmado pelo roteador, WAN público x compartilhado (CGNAT) x privado,
/// e InternetPeerProven = algum convidado autenticado chegou DIRETO de um endereço da internet (não LAN, Radmin, Tailscale nem relay).
/// Isso comprova que a conexão direta de fora funciona, mas não que foi pela porta mapeada (o ICE também fura NAT): a tela diz
/// "conexão direta de fora comprovada", nunca "porta aberta".
/// </summary>
public sealed record PortMappingView(MappingProtocol Protocol, bool Requested, bool Confirmed, string? ExternalMasked, int ExternalPort, WanKind Wan, bool InternetPeerProven, string? Detail)
{
    public static PortMappingView From(PortMappingStatus status, bool internetPeerProven) => new(status.Protocol, status.Requested, status.Confirmed,
        status.ExternalAddress is null ? null : Privacy.Mask(status.ExternalAddress), status.ExternalPort, status.Wan, internetPeerProven, status.Detail);
}

public sealed record MemberView(
    string Id, string Name, string Fingerprint, PeerState State, string Address, PathKind Path, double? RttMs,
    DateTimeOffset? LastSeen, long BytesIn, long BytesOut, MemberPermissions Permissions,
    /// <summary>Conectado direto de um endereço da internet (não LAN, Radmin, Tailscale nem relay): comprova que o P2P direto funciona.</summary>
    bool FromInternet = false);

public sealed record InviteView(string Id, DateTimeOffset Created, DateTimeOffset Expires, int MaxUses, int Uses, bool Revoked, bool RequiresApproval, bool Valid);

public sealed record RemotePeerView(string Name, bool Online, string Address);

/// <summary>Tudo que a tela mostra, já em texto e sem segredos (nenhum token, chave privada ou segredo de convite).</summary>
public sealed record NetworkSnapshot(
    NetworkRole Role,
    string? NetworkName,
    string? Prefix,
    string? OwnAddress,
    string? HostFingerprint,
    ConnectionState Connection,
    PathKind Path,
    double? RttMs,
    long BytesIn,
    long BytesOut,
    bool Paused,
    int Port,
    bool PortMapped,
    IReadOnlyList<MemberView> Members,
    IReadOnlyList<InviteView> Invites,
    IReadOnlyList<RemotePeerView> RemotePeers,
    string? Notice = null,
    /// <summary>O endereço do anfitrião dentro da rede virtual: é ele que os outros recursos do ScreenFlow (servidor, sala, transmissão) usam para chegar no anfitrião.</summary>
    string? HostAddress = null,
    /// <summary>O estado do P2P (sinalização, ICE, NAT, caminho). null = sem P2P configurado.</summary>
    P2PView? P2P = null,
    /// <summary>O mapeamento de porta no roteador (só no anfitrião). null = não pedido.</summary>
    PortMappingView? Mapping = null)
{
    public static NetworkSnapshot Idle { get; } = new(NetworkRole.None, null, null, null, null, ConnectionState.Stopped, PathKind.None, null, 0, 0, false, 0, false, [], [], []);
}

/// <summary>
/// O P2P para a tela. Caminho e NAT vêm do que foi medido (ICE e STUN no socket do túnel), nunca de suposição: relay aparece como
/// relay. Server é só o nome do servidor de sinalização (sem caminho nem credencial).
/// </summary>
public sealed record P2PView(
    string? Server,
    bool SignalingOnline,
    string Status,
    Ice.P2PStage Stage,
    PathKind Path,
    Ice.NatBehavior Ipv4Nat,
    Ice.NatBehavior Ipv6Nat,
    int Sessions,
    int ConnectedSessions,
    int Relays,
    IReadOnlyList<string> Problems,
    double? RttMs,
    double? JitterMs,
    double? LossPercent);

public enum ControllerError { None, Busy, NoIdentity, PrefixUnavailable, DeviceFailed, InvalidInvite, NotHosting, NotFound, InviteLimit, Failed }

public sealed record ControllerResult(bool Ok, ControllerError Error = ControllerError.None, string? Message = null)
{
    public static readonly ControllerResult Success = new(true);
    public static ControllerResult Fail(ControllerError error, string message) => new(false, error, message);
}

public sealed record InviteCreated(bool Ok, string? Link, DateTimeOffset? Expires, string? Message);

public sealed record JoinResult(bool Ok, JoinOutcomeKind Outcome, string Message);

/// <summary>
/// O cérebro que o serviço do Windows hospeda: abre uma rede (anfitrião) ou entra na de outra pessoa (convidado),
/// e responde com o estado <b>medido</b>. Não conhece Windows: o sistema entra por <see cref="INetworkPlatform"/>, então
/// tudo aqui roda e é testado no Linux com adaptadores em memória. Uma rede por vez.
/// </summary>
public sealed class NetworkController : IAsyncDisposable
{
    private readonly INetworkPlatform _platform;
    private readonly NetworkStore _store;
    private readonly TimeProvider _time;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private SpaceSigner? _signer;

    private NetworkHost? _host;
    private IDatagramTransport? _hostTransport;
    private IDisposable? _autosave;
    private HostSettings? _hostSettings;
    private IPEndPoint? _mapped;
    private Ice.P2PHost? _hostP2P;

    private NetworkGuest? _guest;
    private IPacketDevice? _guestDevice;
    private Ice.P2PGuest? _guestP2P;

    /// <summary>Como o P2P junta endereços e quais STUN usa de reserva (os mesmos públicos do diagnóstico). Os testes trocam.</summary>
    public Ice.IceSettings IceSettings { get; init; } = new()
    {
        FallbackStun = Stun.DefaultServers.Select(s => s.Split(':')).Select(p => (p[0], int.Parse(p[1], System.Globalization.CultureInfo.InvariantCulture))).ToList(),
    };

    public NetworkController(INetworkPlatform platform, NetworkStore store, TimeProvider? time = null)
    {
        _platform = platform;
        _store = store;
        _time = time ?? TimeProvider.System;
    }

    public event Action? Changed;

    public NetworkRole Role => _host is not null ? NetworkRole.Host : _guest is not null ? NetworkRole.Guest : NetworkRole.None;

    private SpaceSigner Identity() => _signer ??= _store.LoadOrCreateIdentity();

    // ───────────────────────── anfitrião ─────────────────────────

    /// <summary>Abre a rede. <paramref name="prefix"/> null = escolhe um livre dentro de 10.0.0.0/8 (sem colidir com redes do PC e do Radmin/Tailscale).</summary>
    /// <param name="publicAddress">O IPv4 público que a pessoa informou (porta encaminhada no modem): entra no convite depois dos endereços já conhecidos.</param>
    /// <param name="useUpnp">Pedir ao roteador (UPnP) para abrir a porta UDP. Desligado por padrão: abrir porta no roteador é uma escolha da pessoa.</param>
    /// <param name="rendezvous">Servidor de sinalização do P2P (wss://): null = o salvo; "" = desligar o P2P.</param>
    public async Task<ControllerResult> StartHostAsync(string? name, Ipv4Prefix? prefix, int port, CancellationToken cancellation, bool useUpnp = false, System.Net.IPAddress? publicAddress = null,
        string? rendezvous = null)
    {
        await _gate.WaitAsync(cancellation).ConfigureAwait(false);
        try
        {
            if (Role != NetworkRole.None) return ControllerResult.Fail(ControllerError.Busy, "Já existe uma rede aberta neste PC. Feche-a antes de abrir outra.");
            SpaceSigner signer;
            try { signer = Identity(); }
            catch (IdentityUnreadableException e) { return ControllerResult.Fail(ControllerError.NoIdentity, e.Message); }

            var settings = _store.LoadHostSettings();
            var chosen = prefix ?? settings?.Prefix ?? PrefixPicker.Pick(_platform.LocalNetworks());
            if (chosen is not { } finalPrefix) return ControllerResult.Fail(ControllerError.PrefixUnavailable, "Não achei uma faixa de endereços livre para a rede virtual.");
            if (!IsAcceptablePrefix(finalPrefix, _platform.LocalNetworks(), out var why)) return ControllerResult.Fail(ControllerError.PrefixUnavailable, why);

            var cleanName = Invite.CleanNetworkName(name ?? settings?.NetworkName);
            var networkId = settings?.NetworkId ?? System.Security.Cryptography.RandomNumberGenerator.GetBytes(16);
            var wantedPort = settings?.Port is > 0 and < 65536 ? settings.Port : port;

            IDatagramTransport? transport = null;
            IPacketDevice? device = null;
            try
            {
                // O mesmo socket leva o túnel, o STUN, as verificações do ICE e o TURN (o NAT vê uma porta só).
                transport = new Ice.IceTransport(OpenPreferredTransport(wantedPort));
                var mux = (Ice.IceTransport)transport;
                var rendezvousUrl = rendezvous is null ? settings?.Rendezvous : rendezvous.Length == 0 ? null : rendezvous;
                if (rendezvousUrl is not null && !Invite.IsValidRendezvous(rendezvousUrl)) rendezvousUrl = null;
                var leases = new LeaseTable(finalPrefix);
                device = _platform.OpenDevice(finalPrefix, leases.HostAddress, NetProtocol.DefaultMtu);
                var members = new MemberBook(leases);
                var invites = new InviteBook();
                _store.LoadInto(invites);
                _store.LoadInto(members);
                var actualPort = transport.LocalEndPoint.Port;
                _mapped = useUpnp ? await _platform.MapPortAsync(actualPort, cancellation).ConfigureAwait(false) : null;
                var host = new NetworkHost(new HostOptions
                {
                    Signer = signer, Transport = transport, Device = device, NetworkName = cleanName, NetworkId = networkId, Leases = leases,
                    Members = members, Invites = invites, Time = _time, Paths = mux,
                    Candidates = () => CandidateGatherer.WithManualPublic(_platform.InviteEndpoints(actualPort, CurrentMapped(), finalPrefix), publicAddress, actualPort),
                    Rendezvous = () => rendezvousUrl,
                });
                if (rendezvousUrl is not null)
                {
                    var iceSettings = IceSettings with { OwnPrefix = () => finalPrefix };
                    _hostP2P = new Ice.P2PHost(mux, signer, decoded => AuthorizeOffer(members, invites, decoded), iceSettings, new Uri(rendezvousUrl));
                    _hostP2P.Changed += RaiseChanged;
                    _hostP2P.Start();
                }
                _hostSettings = new HostSettings(cleanName, networkId, finalPrefix, actualPort, settings?.Created ?? _time.GetUtcNow(), rendezvousUrl);
                _store.SaveHostSettings(_hostSettings);
                _autosave = _store.AutoSave(invites, members);
                host.PeersChanged += RaiseChanged;
                host.Start();
                _host = host;
                _hostTransport = transport;
                transport = null;
                device = null; // a posse passou para o host
            }
            catch (Exception e) when (e is not OperationCanceledException)
            {
                if (_hostP2P is { } started)
                {
                    _hostP2P = null;
                    started.Changed -= RaiseChanged;
                    await started.DisposeAsync().ConfigureAwait(false);
                }
                return ControllerResult.Fail(ControllerError.DeviceFailed, e.Message);
            }
            finally
            {
                device?.Dispose();
                transport?.Dispose();
            }
            RaiseChanged();
            return ControllerResult.Success;
        }
        finally { _gate.Release(); }
    }

    /// <summary>
    /// A porta UDP que o anfitrião tenta primeiro quando ninguém escolheu uma (e a rede nunca foi aberta): fixa, para o guia do modem poder
    /// mostrar o número antes de abrir a rede. Se estiver ocupada, o sistema escolhe outra (o convite e a tela mostram a porta real).
    /// </summary>
    public const int DefaultHostPort = 47820;

    private IDatagramTransport OpenPreferredTransport(int wanted)
    {
        if (wanted != 0) return _platform.OpenTransport(wanted);
        try { return _platform.OpenTransport(DefaultHostPort); }
        catch (Exception e) when (e is System.Net.Sockets.SocketException or IOException)
        {
            return _platform.OpenTransport(0);
        }
    }

    /// <summary>Prefixos aceitos: dentro de 10.0.0.0/8, tamanho entre /8 e /30 (a máscara que o serviço aceita) e sem colidir com redes do PC.</summary>
    public static bool IsAcceptablePrefix(Ipv4Prefix prefix, IEnumerable<Ipv4Prefix> localNetworks, out string reason)
    {
        reason = "";
        if (prefix.Length is < 8 or > 30) { reason = "A máscara da rede virtual precisa estar entre /8 e /30."; return false; }
        var ten = new Ipv4Prefix(0x0A000000, 8);
        if (!ten.Contains(prefix.Network) || !ten.Contains(prefix.Last)) { reason = "A rede virtual só pode usar endereços 10.x.x.x."; return false; }
        if (PrefixPicker.FindConflict(prefix, localNetworks) is { } conflict) { reason = $"A faixa {prefix} colide com uma rede deste PC ({conflict})."; return false; }
        return true;
    }

    public async Task<ControllerResult> StopHostAsync(bool forget)
    {
        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (_host is null) return ControllerResult.Fail(ControllerError.NotHosting, "Nenhuma rede aberta como anfitrião.");
            await TearDownHostAsync().ConfigureAwait(false);
            if (forget) _store.DeleteHost();
            RaiseChanged();
            return ControllerResult.Success;
        }
        finally { _gate.Release(); }
    }

    /// <summary>Quem pode pedir um caminho P2P: um membro ativo (pela chave) ou quem tem um convite válido (pelo HMAC do segredo).</summary>
    private bool AuthorizeOffer(MemberBook members, InviteBook invites, Ice.IceSignal.Decoded decoded)
    {
        var member = members.Find(decoded.Signal.SenderKey);
        if (member is { State: MemberState.Revoked }) return false;
        if (member is { State: MemberState.Active or MemberState.Pending }) return true;
        return decoded.Signal.InviteId is { } id && decoded.Mac is { } mac && invites.VerifyOfferMac(id, decoded.MacCoveredBody, mac, _time.GetUtcNow());
    }

    private async Task TearDownHostAsync()
    {
        if (_hostP2P is { } p2p)
        {
            _hostP2P = null;
            p2p.Changed -= RaiseChanged;
            await p2p.DisposeAsync().ConfigureAwait(false);
        }
        var host = _host;
        _host = null;
        if (host is not null)
        {
            host.PeersChanged -= RaiseChanged;
            await host.DisposeAsync().ConfigureAwait(false);
        }
        _autosave?.Dispose();
        _autosave = null;
        _hostTransport?.Dispose();
        _hostTransport = null;
        _mapped = null;
        try { await _platform.ReleasePortAsync().ConfigureAwait(false); }
        catch (Exception e) when (e is not OutOfMemoryException) { Log.Warn($"Rede privada: não consegui desfazer o mapeamento de porta ({e.GetType().Name})."); }
    }

    public InviteCreated CreateInvite(TimeSpan lifetime, int maxUses, bool requiresApproval)
    {
        if (_host is null) return new InviteCreated(false, null, null, "Abra a rede antes de criar um convite.");
        if (lifetime < TimeSpan.FromMinutes(1) || lifetime > TimeSpan.FromDays(30) || maxUses is < 1 or > 100)
            return new InviteCreated(false, null, null, "Validade de 1 minuto a 30 dias e de 1 a 100 usos.");
        var created = _host.CreateInvite(lifetime, maxUses, requiresApproval);
        if (created is null) return new InviteCreated(false, null, null, "Há convites demais ativos: revogue algum antes de criar outro.");
        RaiseChanged();
        return new InviteCreated(true, created.Value.Link, created.Value.Invite.Expires, null);
    }

    public ControllerResult RevokeInvite(string id)
        => _host is null ? ControllerResult.Fail(ControllerError.NotHosting, "Nenhuma rede aberta.")
            : _host.Invites.Revoke(id) ? Done() : ControllerResult.Fail(ControllerError.NotFound, "Convite não encontrado.");

    public ControllerResult RevokeAllInvites()
    {
        if (_host is null) return ControllerResult.Fail(ControllerError.NotHosting, "Nenhuma rede aberta.");
        _host.Invites.RevokeAll();
        return Done();
    }

    public ControllerResult Approve(string memberId) => OnHost(h => h.Approve(memberId));
    public ControllerResult Decline(string memberId) => OnHost(h => h.Decline(memberId));
    public ControllerResult RevokeMember(string memberId) => OnHost(h => h.Revoke(memberId));
    public ControllerResult SetPermissions(string memberId, MemberPermissions permissions) => OnHost(h => h.SetPermissions(memberId, permissions));

    public ControllerResult Pause(bool paused)
    {
        if (_host is null) return ControllerResult.Fail(ControllerError.NotHosting, "Nenhuma rede aberta.");
        _host.Paused = paused;
        return ControllerResult.Success;
    }

    private ControllerResult OnHost(Func<NetworkHost, bool> action)
    {
        if (_host is null) return ControllerResult.Fail(ControllerError.NotHosting, "Nenhuma rede aberta.");
        return action(_host) ? Done() : ControllerResult.Fail(ControllerError.NotFound, "Dispositivo não encontrado.");
    }

    private ControllerResult Done() { RaiseChanged(); return ControllerResult.Success; }

    // ───────────────────────── convidado ─────────────────────────

    /// <summary>Quanto o convidado espera, em segundo plano, o anfitrião aprovar (o anfitrião esquece pendentes depois de 10 min).</summary>
    public static readonly TimeSpan ApprovalWait = TimeSpan.FromMinutes(10);

    private CancellationTokenSource? _joinCancel;
    private Task? _joinWatcher;

    /// <summary>
    /// Entra na rede do convite. Devolve assim que o resultado é conhecido: conectado, recusado, inalcançável (depois de
    /// <paramref name="maxWait"/>) ou aguardando aprovação — neste caso a tentativa continua em segundo plano até o
    /// anfitrião aprovar, recusar ou a pessoa sair.
    /// </summary>
    public async Task<JoinResult> JoinAsync(string? inviteText, TimeSpan maxWait, CancellationToken cancellation)
    {
        await _gate.WaitAsync(cancellation).ConfigureAwait(false);
        try
        {
            if (Role != NetworkRole.None) return new JoinResult(false, JoinOutcomeKind.Refused, "Já existe uma rede aberta neste PC. Feche-a antes de entrar em outra.");
            _notice = null;
            var token = InviteLink.ExtractToken(inviteText);
            // Mensagem única: quem digita não descobre se o convite expirou, foi adulterado ou não existe.
            if (token is null || Invite.TryDecode(token, _time.GetUtcNow(), out var invite, allowLoopback: _store.AllowLoopback) != InviteError.None || invite is null)
                return new JoinResult(false, JoinOutcomeKind.InvalidInvite, "Convite inválido ou vencido.");
            SpaceSigner signer;
            try { signer = Identity(); }
            catch (IdentityUnreadableException e) { return new JoinResult(false, JoinOutcomeKind.Refused, e.Message); }

            var mux = new Ice.IceTransport(_platform.OpenTransport(0));
            var transport = mux;
            IPacketDevice? device = null;
            var p2p = new Ice.P2PGuest(mux, signer, IceSettings);
            p2p.Changed += RaiseChanged;
            var guest = new NetworkGuest(new GuestOptions
            {
                Signer = signer, Transport = transport, DeviceName = Environment.MachineName, Time = _time,
                LocalNetworks = _platform.LocalNetworks, Paths = mux, PreferredEndpoints = p2p.FindAsync,
                CreateDevice = decision => device = _platform.OpenDevice(decision.Prefix ?? throw new InvalidOperationException("Resposta sem prefixo."), decision.LeaseAddress, decision.Mtu),
            });
            var approvalSeen = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            void Watch()
            {
                if (guest.State == ConnectionState.WaitingApproval) approvalSeen.TrySetResult();
                RaiseChanged();
            }
            guest.Changed += Watch;
            var joinCancel = new CancellationTokenSource();
            var connect = guest.ConnectAsync(invite, ApprovalWait, joinCancel.Token);

            // A espera pelo resultado: o que vier primeiro entre conectar/recusar, "aguardando aprovação" e o prazo de alcance.
            var limit = Task.Delay(maxWait, cancellation);
            var first = await Task.WhenAny(connect, approvalSeen.Task, limit).ConfigureAwait(false);
            if (!connect.IsCompleted && first == approvalSeen.Task)
            {
                _guest = guest;
                _guestDevice = device;
                _guestP2P = p2p;
                _joinCancel = joinCancel;
                _joinWatcher = FinishJoinAsync(guest, connect, joinCancel);
                RaiseChanged();
                return new JoinResult(true, JoinOutcomeKind.WaitingApproval, "Aguardando o anfitrião aprovar este PC.");
            }
            JoinOutcome outcome;
            if (connect.IsCompleted) outcome = await connect.ConfigureAwait(false);
            else
            {
                // Prazo esgotado (ou pedido cancelado) sem resposta do anfitrião.
                joinCancel.Cancel();
                try { await connect.ConfigureAwait(false); } catch (OperationCanceledException) { }
                cancellation.ThrowIfCancellationRequested();
                outcome = new JoinOutcome(JoinOutcomeKind.Unreachable);
            }
            if (outcome.Kind == JoinOutcomeKind.Connected)
            {
                _guest = guest;
                _guestDevice = device;
                _guestP2P = p2p;
                _joinCancel = joinCancel;
                RaiseChanged();
                return new JoinResult(true, JoinOutcomeKind.Connected, "Conectado.");
            }
            guest.Changed -= Watch;
            p2p.Changed -= RaiseChanged;
            var failedP2P = p2p.Report;
            await guest.DisposeAsync().ConfigureAwait(false);
            await p2p.DisposeAsync().ConfigureAwait(false);
            transport.Dispose();
            device?.Dispose();
            joinCancel.Dispose();
            var message = JoinMessage(outcome);
            // Explica em que etapa o P2P parou (sinalização, resposta do host, NAT, relay), sem esconder a falha.
            if (outcome.Kind == JoinOutcomeKind.Unreachable && failedP2P.Stage == Ice.P2PStage.Failed) message += " P2P: " + failedP2P.Text;
            _notice = outcome.Kind == JoinOutcomeKind.Unreachable && failedP2P.Stage == Ice.P2PStage.Failed ? message : _notice;
            return new JoinResult(false, outcome.Kind, message);
        }
        finally { _gate.Release(); }
    }

    /// <summary>Depois de "aguardando aprovação": espera o fim da tentativa e arruma o estado (conectou, ou foi recusado e libera tudo).</summary>
    private async Task FinishJoinAsync(NetworkGuest guest, Task<JoinOutcome> connect, CancellationTokenSource cancel)
    {
        JoinOutcome outcome;
        try { outcome = await connect.ConfigureAwait(false); }
        catch (OperationCanceledException) { return; } // a pessoa saiu: LeaveAsync cuida de tudo
        catch (Exception e)
        {
            outcome = new JoinOutcome(JoinOutcomeKind.Unreachable, Detail: e.Message);
        }
        if (outcome.Kind == JoinOutcomeKind.Connected) { RaiseChanged(); return; }
        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (!ReferenceEquals(_guest, guest)) return; // já saiu
            _notice = outcome.Kind == JoinOutcomeKind.WaitingApproval ? "O anfitrião não respondeu a tempo. Peça um convite novo." : JoinMessage(outcome);
            await TearDownGuestAsync().ConfigureAwait(false);
        }
        finally { _gate.Release(); }
        RaiseChanged();
    }

    private string? _notice;

    private static string JoinMessage(JoinOutcome outcome) => outcome.Kind switch
    {
        JoinOutcomeKind.Refused => outcome.Reason switch
        {
            JoinReason.Revoked => "O anfitrião revogou o acesso deste PC.",
            JoinReason.NetworkFull => "A rede está cheia.",
            JoinReason.NetworkPaused => "O anfitrião pausou a rede: ninguém novo entra por enquanto.",
            _ => "Convite inválido ou vencido.", // não revela se foi expirado, adulterado ou usado
        },
        JoinOutcomeKind.PrefixConflict => "A faixa de endereços da rede colide com uma rede deste PC. O anfitrião precisa trocar a faixa.",
        JoinOutcomeKind.Incompatible => "Esta versão do ScreenFlow não fala o mesmo protocolo que o anfitrião.",
        JoinOutcomeKind.HostMismatch => "O anfitrião que respondeu não é o do convite. Por segurança, não entrei.",
        JoinOutcomeKind.Unreachable => "Não consegui falar com o anfitrião por nenhum dos endereços do convite.",
        _ => "Não consegui entrar na rede.",
    };

    public async Task<ControllerResult> LeaveAsync()
    {
        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            if (_guest is null) return ControllerResult.Fail(ControllerError.NotFound, "Este PC não está em nenhuma rede.");
            await TearDownGuestAsync().ConfigureAwait(false);
            RaiseChanged();
            return ControllerResult.Success;
        }
        finally { _gate.Release(); }
    }

    private async Task TearDownGuestAsync()
    {
        var guest = _guest;
        _guest = null;
        _joinCancel?.Cancel();
        _joinCancel = null;
        if (guest is not null)
        {
            guest.Changed -= RaiseChanged;
            await guest.DisposeAsync().ConfigureAwait(false);
        }
        _guestDevice?.Dispose();
        _guestDevice = null;
        if (_guestP2P is { } p2p)
        {
            _guestP2P = null;
            p2p.Changed -= RaiseChanged;
            await p2p.DisposeAsync().ConfigureAwait(false);
        }
    }

    // ───────────────────────── estado ─────────────────────────

    public NetworkSnapshot Snapshot()
    {
        if (_host is { } host)
        {
            var prefix = host.Leases.Prefix;
            var members = host.Peers().Select(p => new MemberView(p.Id, p.Name, p.Fingerprint, p.State, p.Address == 0 ? "-" : Ipv4Prefix.ToIPAddress(p.Address).ToString(),
                p.Path, p.RttMs, p.LastSeen, p.BytesIn, p.BytesOut, p.Permissions, p.FromInternet)).ToList();
            var invites = host.Invites.List().Select(i => new InviteView(i.Id, i.Created, i.Expires, i.MaxUses, i.Uses, i.Revoked, i.RequiresApproval, i.IsValid(_time.GetUtcNow()))).ToList();
            return new NetworkSnapshot(NetworkRole.Host, host.NetworkName, prefix.ToString(), Ipv4Prefix.ToIPAddress(host.Leases.HostAddress).ToString(), host.HostFingerprint,
                ConnectionState.Connected, PathKind.None, null, 0, 0, host.Paused, _hostSettings?.Port ?? 0, CurrentMapped() is not null, members, invites, [],
                HostAddress: Ipv4Prefix.ToIPAddress(host.Leases.HostAddress).ToString(), P2P: HostP2PView(),
                Mapping: _platform.MappingStatus is { Requested: true } mapping
                    ? PortMappingView.From(mapping, members.Any(m => m.State == PeerState.Online && m.FromInternet))
                    : null);
        }
        if (_guest is { } guest)
        {
            var lease = guest.Lease;
            return new NetworkSnapshot(NetworkRole.Guest, guest.Invite?.NetworkName, lease?.Prefix?.ToString(), lease is null ? null : Ipv4Prefix.ToIPAddress(lease.LeaseAddress).ToString(),
                guest.HostFingerprint, guest.State, guest.Path, guest.RttMs, guest.BytesIn, guest.BytesOut, false, 0, false, [], [],
                guest.RemotePeers.Select(p => new RemotePeerView(p.Name, p.Online, Ipv4Prefix.ToIPAddress(p.Address).ToString())).ToList(),
                HostAddress: lease is { HostAddress: not 0 } ? Ipv4Prefix.ToIPAddress(lease.HostAddress).ToString() : null, P2P: GuestP2PView(guest));
        }
        return _notice is null ? NetworkSnapshot.Idle : NetworkSnapshot.Idle with { Notice = _notice };
    }

    /// <summary>
    /// O endereço mapeado que vale AGORA: depois de uma renovação que falhou ou de o roteador trocar a porta, o valor do início
    /// não serve mais (nem para o convite, nem para a tela). Plataformas que não informam o estado ficam com o valor do início.
    /// </summary>
    private IPEndPoint? CurrentMapped()
    {
        if (_mapped is null) return null;
        var status = _platform.MappingStatus;
        if (!status.Requested) return _mapped;
        return status.Announceable ? new IPEndPoint(status.ExternalAddress!, status.ExternalPort) : null;
    }

    private P2PView? HostP2PView()
    {
        if (_hostP2P is not { } p2p || _hostSettings?.Rendezvous is not { } url) return null;
        return new P2PView(ServerName(url), p2p.SignalingOnline, p2p.Status, p2p.SignalingOnline ? Ice.P2PStage.Connected : Ice.P2PStage.Signaling,
            PathKind.None, Ice.NatBehavior.Unknown, Ice.NatBehavior.Unknown, p2p.Sessions, p2p.ConnectedSessions, 0, [], null, null, null);
    }

    private P2PView? GuestP2PView(NetworkGuest guest)
    {
        if (_guestP2P is not { } p2p) return null;
        var report = p2p.Report;
        if (report.Stage == Ice.P2PStage.Idle) return null;
        return new P2PView(guest.Invite?.Rendezvous is { } url ? ServerName(url) : null, report.Signaling == Rendezvous.RendezvousFailure.None && report.Stage != Ice.P2PStage.NoRendezvous,
            report.Text, report.Stage, report.Path, report.Ipv4Nat, report.Ipv6Nat, 0, 0, report.Relays, report.Problems ?? [],
            report.Metrics?.RttMs, report.Metrics?.JitterMs, report.Metrics?.LossPercent);
    }

    private static string? ServerName(string url) => Uri.TryCreate(url, UriKind.Absolute, out var uri) ? uri.Host : null;

    private void RaiseChanged() => Changed?.Invoke();

    public async ValueTask DisposeAsync()
    {
        await _gate.WaitAsync().ConfigureAwait(false);
        try
        {
            await TearDownHostAsync().ConfigureAwait(false);
            await TearDownGuestAsync().ConfigureAwait(false);
        }
        finally { _gate.Release(); }
    }
}
