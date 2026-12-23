using System.Net;
using ScreenFlow.Core;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Network;
using ScreenFlow.Infrastructure.Room;
using ScreenFlow.Infrastructure.Session;

namespace ScreenFlow.Mobile;

/// <summary>O que transmitir. <see cref="Room"/>: só para os membros deste servidor; null: para quem estiver na rede.</summary>
public sealed record LiveSetup(StreamMode Mode, IVideoSource? Video, Func<AudioProfile, IAudioSource>? Audio, IReadOnlyList<EncoderInfo> Encoders, CameraOverlay? Camera = null, ChatRoom? Room = null);

public sealed class PendingApproval(ApprovalRequest request)
{
    internal TaskCompletionSource<bool> Answer { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
    public Guid Id => request.Id;
    public string Name => request.Name;
    public string Address => request.Address;
}

/// <summary>A transmissão deste celular: começa, pausa, para, aprova quem quer assistir e mostra as medidas reais.</summary>
public sealed class LiveCenter
{
    private readonly AppCore _app;
    private readonly List<PendingApproval> _approvals = [];
    private HostSession? _session;
    private LiveSetup? _setup;
    private volatile ILiveMix? _mix;
    private bool _micMuted, _appSoundMuted;
    private IPAddress? _address;
    private IReadOnlyList<IPAddress> _others = [];
    private bool _busy;

    internal LiveCenter(AppCore app) => _app = app;

    public HostSession? Session => _session;
    public LiveSetup? Setup => _setup;
    public bool IsLive => _session is not null;
    public DateTimeOffset Started { get; private set; }
    public string Status { get; private set; } = "";
    public HostStatistics? Statistics { get; private set; }
    public IReadOnlyList<PendingApproval> Approvals => _approvals;
    public IReadOnlyList<ViewerInfo> Viewers => _session?.Viewers ?? [];
    public bool Paused => _session?.Paused == true;
    public IPAddress? Address => _address;
    public event Action<PendingApproval>? ApprovalRequested;
    public event Action<Guid>? ApprovalClosed;

    /// <summary>A transmissão acabou (o motivo, quando não foi a pessoa que parou).</summary>
    public event Action<string?>? Stopped;

    /// <summary>Quem executa os toques de quem controla (o aparelho instala; sem isto ninguém controla).</summary>
    public IRemoteTouch? Touch { get; set; }

    /// <summary>Alguém pediu para controlar o celular: responda com <see cref="AnswerControl"/>.</summary>
    public event Action<RemoteControlRequest>? ControlRequested;

    public IReadOnlyList<RemoteControlRequest> ControlRequests => _session?.ControlRequests ?? [];
    public string? ControllerName => _session?.ControllerName;
    public void AnswerControl(Guid id, bool allow) => _session?.AnswerControl(id, allow);
    public void CutControl() => _session?.CutControl();

    public static Resolution ResolutionOf(string label) => label switch { "480p" => new Resolution("480p", 854, 480), "1080p" => Resolution.P1080, _ => Resolution.P720 };

    public async Task<string?> StartAsync(LiveSetup setup)
    {
        if (_busy || _session is not null) { Release(setup); return "Você já está transmitindo."; }
        _busy = true;
        try
        {
            var settings = _app.Settings;
            var adapters = RadminNetwork.GetIPv4Adapters().Where(a => a.IsUp && !IPAddress.IsLoopback(a.Address) && !ComputerFinder.IsMobileData(a.Name)).OrderBy(a => a.Kind switch
            { NetworkKind.Local => 0, NetworkKind.Radmin => 1, NetworkKind.Tailscale => 2, _ => 3 }).ToList();
            if (adapters.Count == 0) { Release(setup); return "O celular não está em nenhuma rede local ou VPN. Conecte no Wi‑Fi do computador ou no Tailscale."; }
            var main = adapters[0];
            var others = adapters.Skip(1).Where(a => a.Kind != NetworkKind.Other).Select(a => a.Address).Distinct().ToList();
            var server = setup.Room is null && settings.TransmitViaServer && _app.Local.ViaServer && _app.ServerControl is { } control
                ? new ServerPublish(control.Address.ToString(), control.Port, settings.Secrets.ServerPassword, _app.Self) : null;
            var resolution = ResolutionOf(settings.SendResolution);
            var options = new HostOptions(settings.DeviceName, main.Address, main.Broadcast, settings.MediaPort, settings.ControlPort, settings.DiscoveryPort,
                settings.Secrets.Pin, settings.ApproveEachViewer, settings.MaxViewers, setup.Video, resolution, settings.SendFps, settings.SendBitrateKbps,
                settings.PreferHevc ? VideoCodec.Hevc : null, null, setup.Encoders, setup.Audio is not null, 128, settings.Adaptive, 10, 0, setup.Mode, settings.MusicBitrateKbps,
                Mixed(setup.Audio), setup.Camera, server, AnnounceTo, others,
                setup.Room?.Space?.Secret is { } secret ? StreamAccess.ServerAccess(secret, _app.Self) : null,
                setup.Room is { } room ? (member, key) => CheckMember(room, member, key) : null);
            var session = new HostSession(options) { ApprovalHandler = ApproveAsync, Identity = _app.Signer, Touch = Touch };
            session.ControlRequested += request => _app.Post(() => ControlRequested?.Invoke(request));
            session.ControlChanged += () => _app.Post(() => _app.Raise(Topic.Live));
            session.StatusChanged += text => _app.Post(() => { Status = text; _app.Raise(Topic.Live); });
            session.ViewersChanged += () => _app.Post(() => _app.Announce());
            session.StatisticsUpdated += stats => _app.Post(() => { Statistics = stats; _app.Raise(Topic.Live); });
            session.ServerChanged += () => _app.Post(() => _app.Announce());
            session.CaptureLost += message => _app.Post(async () => { if (_session == session) await StopAsync(message); });
            try { await Task.Run(session.Start); }
            catch { await session.DisposeAsync(); throw; }
            _session = session;
            _setup = setup;
            _address = main.Address;
            _others = others;
            Started = DateTimeOffset.UtcNow;
            _app.Announce();
            return null;
        }
        catch (Exception exception)
        {
            Log.Error("A transmissão não começou", exception);
            Release(setup);
            return exception.Message;
        }
        finally { _busy = false; }
    }

    private static void Release(LiveSetup setup)
    {
        setup.Video?.Dispose();
        setup.Camera?.Source.Dispose();
    }

    /// <summary>O Tailscale não repassa broadcast: o anúncio vai direto para quem está na sala.</summary>
    private IReadOnlyList<IPAddress> AnnounceTo() => _setup?.Room is not null ? [] : _app.Local.Room?.PeerAddresses ?? [];

    /// <summary>Só para membros: confere os cargos e se a chave é a que o servidor conhece da pessoa.</summary>
    private static string? CheckMember(ChatRoom room, Guid member, byte[] key)
    {
        var state = room.Rules;
        if (state.ActiveSanction(member, DateTimeOffset.UtcNow) is not null) return "Você não pode entrar neste servidor agora.";
        if (!state.Can(member, SpacePermission.ViewStreams)) return "Os cargos deste servidor não deixam você assistir.";
        var known = state.KeyOf(member) ?? room.PinnedKeyOf(member);
        return known is not null && !known.AsSpan().SequenceEqual(key) ? "A chave deste aparelho não é a que o servidor conhece para você." : null;
    }

    private Task<bool> ApproveAsync(ApprovalRequest request, CancellationToken token)
    {
        var pending = new PendingApproval(request);
        token.Register(() => pending.Answer.TrySetResult(false));
        _app.Post(() => { _approvals.Add(pending); ApprovalRequested?.Invoke(pending); _app.Raise(Topic.Live); });
        return Finish();

        async Task<bool> Finish()
        {
            var allowed = await pending.Answer.Task.ConfigureAwait(false);
            _app.Post(() => { _approvals.Remove(pending); ApprovalClosed?.Invoke(pending.Id); _app.Raise(Topic.Live); });
            return allowed;
        }
    }

    public void Answer(Guid id, bool allow) => _approvals.FirstOrDefault(a => a.Id == id)?.Answer.TrySetResult(allow);
    public void Kick(Guid viewer) => _session?.Kick(viewer);

    /// <summary>null quando a transmissão não captura o microfone (ou o som dos apps).</summary>
    public bool? MicrophoneMuted => _mix is { HasMicrophone: true } ? _micMuted : null;
    public bool? AppSoundMuted => _mix is { HasAppSound: true } ? _appSoundMuted : null;

    public void ToggleMicrophone()
    {
        _micMuted = !_micMuted;
        if (_mix is { } mix) mix.MicrophoneMuted = _micMuted;
        _app.Raise(Topic.Live);
    }

    public void ToggleAppSound()
    {
        _appSoundMuted = !_appSoundMuted;
        if (_mix is { } mix) mix.AppSoundMuted = _appSoundMuted;
        _app.Raise(Topic.Live);
    }

    /// <summary>A transmissão recria a captura quando precisa: cada uma nasce com o que a pessoa deixou mudo.</summary>
    private Func<AudioProfile, IAudioSource>? Mixed(Func<AudioProfile, IAudioSource>? capture)
    {
        _mix = null;
        _micMuted = _appSoundMuted = false;
        if (capture is null) return null;
        return profile =>
        {
            var source = capture(profile);
            if (source is ILiveMix mix)
            {
                mix.MicrophoneMuted = _micMuted;
                mix.AppSoundMuted = _appSoundMuted;
                _mix = mix;
                _app.Post(() => _app.Raise(Topic.Live));
            }
            return source;
        };
    }

    public void SetPaused(bool paused)
    {
        if (_session is not { } session) return;
        session.Paused = paused;
        _app.Raise(Topic.Live);
    }

    public void ApplyQuality()
    {
        _session?.ChangeQuality(ResolutionOf(_app.Settings.SendResolution), _app.Settings.SendFps, _app.Settings.Adaptive);
        _app.Raise(Topic.Live);
    }

    public async Task StopAsync(string? reason = null)
    {
        if (_session is not { } session) return;
        var setup = _setup;
        _session = null;
        _setup = null;
        _mix = null;
        _address = null;
        Statistics = null;
        Status = "";
        foreach (var pending in _approvals.ToList()) pending.Answer.TrySetResult(false);
        _app.Announce();
        Stopped?.Invoke(reason);
        try { await session.DisposeAsync(); } catch (Exception exception) { Log.Warn($"Fim da transmissão: {exception.Message}"); }
        if (setup is not null) Release(setup);
        if (reason is not null) _app.Tell(reason);
    }

    /// <summary>O que a sala vê. Uma transmissão só para um servidor não aparece nas outras salas.</summary>
    internal RoomLocalState Describe(RoomLocalState state, ChatRoom room)
    {
        if (_session is not { } session || (_setup?.Room is { } only && only != room)) return state;
        return state with
        {
            Live = true, LiveMode = session.Mode, LiveAudio = session.AudioEnabled, LiveCamera = session.HasCameraOverlay, Viewers = session.WatchingCount,
            PinRequired = !string.IsNullOrEmpty(_app.Settings.Secrets.Pin), LiveAddress = _address, LiveAddresses = _others, ControlPort = _app.Settings.ControlPort,
            LiveViaServer = !room.IsSpace && session.ServerState == ServerLinkState.Live, MembersOnly = _setup?.Room is not null,
        };
    }
}
