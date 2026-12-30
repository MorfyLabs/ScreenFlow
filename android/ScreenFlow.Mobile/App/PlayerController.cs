using ScreenFlow.Core.Control;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Session;

namespace ScreenFlow.Mobile;

/// <summary>Uma pergunta do player que só a pessoa responde.</summary>
public interface IPlayerPrompts
{
    Task<string?> AskPinAsync(string computer, bool wrong, bool serverPassword);
    Task<bool> ConfirmIdentityAsync(HostIdentityCheck check);
}

/// <summary>
/// Assistir um computador: a sessão sobrevive ao celular girar e à tela ser recriada. Junta o vídeo, o som, a mídia do PC e o
/// controle remoto, que só liga quando quem transmite aprova.
/// </summary>
public sealed class PlayerController : IAsyncDisposable
{
    private readonly AppCore _app;
    private readonly WatchTarget _target;
    private ViewerSession? _session;
    private bool _releasing;

    internal PlayerController(AppCore app, WatchTarget target)
    {
        _app = app;
        _target = target;
        Touch = new RemoteTouch(Send);
        ApplyControlSettings();
    }

    public WatchTarget Target => _target;
    public ViewerSession? Session => _session;
    public ConnectionState State { get; private set; } = ConnectionState.Idle;
    public string Message { get; private set; } = "";
    public ViewerStatistics? Statistics { get; private set; }
    public bool HasPicture { get; private set; }

    /// <summary>Em que etapa o vídeo parou (null: chegando, ou ainda dentro dos 4 s de paciência).</summary>
    public VideoStall? Stall { get; private set; }
    public bool HasCamera { get; private set; }
    public RemoteTouch Touch { get; }
    public string Title => _session?.HostName is { Length: > 0 } name ? name : _target.Name;
    public bool AudioOnly => (_session?.Config?.Mode ?? _target.Mode) == StreamMode.AudioOnly;
    public string? ControlNote { get; private set; }
    public bool WaitingControl { get; private set; }

    /// <summary>Como terminou o último comando de mídia (busca, por exemplo), em português; some sozinho.</summary>
    public string? MediaNote { get; private set; }
    public bool Controlling => _session?.ControlScope.HasFlag(RemoteControlScope.Mouse) == true || _session?.ControlScope.HasFlag(RemoteControlScope.Keyboard) == true;
    /// <summary>Só na conexão direta: pelo servidor o pedido não chega ao computador.</summary>
    public bool CanControl => ControlBlock is null;

    /// <summary>
    /// Por que não dá para controlar o PC agora (null: dá). O controle remoto usa o mesmo protocolo do app do PC, direto ou
    /// pelo servidor (2.0.3).
    /// </summary>
    public string? ControlBlock => ControlBlockFor(_target.ViaServer, _session?.IsSelfView == true, _session?.ControlAvailable == true, State == ConnectionState.Connected);

    public static string? ControlBlockFor(bool viaServer, bool selfView, bool hostSupports, bool connected)
        => selfView ? "Você está vendo a própria tela: não há o que controlar."
        : !connected ? "Espere conectar para pedir o controle."
        : !hostSupports ? (viaServer ? "Pelo servidor, o controle precisa do ScreenFlow 2.0.3 ou mais novo no computador e no servidor." : "Este computador não oferece controle remoto (atualize o ScreenFlow nele).")
        : null;

    /// <summary>O que o computador respondeu ao pedido, em português (o protocolo manda um código curto).</summary>
    public static string? ControlNoteText(string? note) => note switch
    {
        null or "" => null,
        ControlGrantMessage.NoteDenied => "A pessoa do computador recusou o controle.",
        ControlGrantMessage.NoteNotAllowed => "Seu cargo ou este aparelho não pode pedir controle remoto neste computador.",
        ControlGrantMessage.NoteNoGamepadDriver => "Mouse e teclado liberados. O controle de jogo precisa do driver no PC.",
        "key-changed" => "A resposta não veio da chave que este celular conhece deste computador. Nada foi enviado.",
        var other => other,
    };

    /// <summary>Quanto tempo o pedido espera a pessoa do computador responder antes de avisar que não houve resposta.</summary>
    public static TimeSpan ControlAnswerPatience { get; set; } = TimeSpan.FromSeconds(45);
    public string? Fingerprint => _session?.HostFingerprint;

    /// <summary>O controle foi dado, tirado ou recusado.</summary>
    public event Action? ControlChanged;

    /// <summary>Começa. As telas do Android dão o decoder (que desenha na Surface) e as perguntas.</summary>
    public void Start(Func<DecoderRequest, IVideoDecoder?> decoder, VideoCodec[] codecs, int maxWidth, int maxHeight, int maxFps, IPlayerPrompts prompts)
    {
        if (_session is not null) return;
        var room = _target.Room;
        var access = _target is { MembersOnly: true, Person: { } person } && room?.Space?.Secret is { } secret ? StreamAccess.ServerAccess(secret, person) : null;
        // As chaves que quem transmite teria nos meus servidores, para o caso de a presença não ter dito qual é.
        var keys = _target.Person is { } streamer
            ? _app.Rooms.Select(r => r.Space?.Secret).OfType<byte[]>().Select(s => StreamAccess.ServerAccess(s, streamer)).ToList()
            : null;
        var password = _target.ViaServer ? _app.Settings.Secrets.ServerPassword : null;
        var limit = _app.Settings.MaxVideoHeight;
        var options = new ViewerOptions(_target.Host, _target.Port, _app.Settings.DeviceName, password, (float)_app.Settings.StreamVolume, codecs,
            Math.Min(maxWidth, limit * 16 / 9), Math.Min(maxHeight, limit), maxFps, StreamId: _target.StreamId, ViaServer: _target.ViaServer, AlternateHosts: _target.Alternates, ServerAccess: access,
            MemberProof: access is null ? null : transcript => StreamAccess.CreateMemberProof(_app.Signer, _app.Self, transcript), ServerKeys: keys);
        var session = new ViewerSession(options)
        {
            OpenDecoder = decoder,
            Identity = _app.Signer,
            HostKeys = _app.HostKeys,
            ExpectedHostKey = _target is { Person: { } id, Room: { } known } ? known.SigningKeyOf(id) : null,
            PinProvider = wrong => prompts.AskPinAsync(_target.Name, wrong, _target.ViaServer),
            PasswordProvider = wrong => prompts.AskPinAsync(_target.Name, wrong, false),
            HostIdentityProvider = prompts.ConfirmIdentityAsync,
        };
        session.StateChanged += (state, message) => _app.Post(() =>
        {
            if (_session != session) return;
            State = state;
            Message = message;
            if (state != ConnectionState.Connected) { Statistics = null; Touch.Forget(); WaitingControl = false; }
            else if (!_target.ViaServer && session.HostName.Length > 0) _app.Computers.Remember(_target.Host, _target.Port, session.HostName);
            if (state is ConnectionState.Reconnecting or ConnectionState.Error or ConnectionState.Closed) { HasPicture = false; HasCamera = false; }
            if (state != ConnectionState.Connected) Stall = null;
            _app.Raise(Topic.Player);
        });
        session.FirstFrame += track => _app.Post(() => { if (track == VideoTrack.Main) HasPicture = true; else HasCamera = true; _app.Raise(Topic.Player); });
        session.StallChanged += stall => _app.Post(() => { if (_session != session) return; Stall = stall; _app.Raise(Topic.Player); });
        session.MediaResult += result => _app.Post(() =>
        {
            if (_session != session) return;
            MediaNote = MediaSeek.Describe(result.Outcome);
            _app.Raise(Topic.Player);
            _ = ClearMediaNoteAsync(session, MediaNote);
        });
        session.StatisticsUpdated += stats => _app.Post(() => { Statistics = stats; _app.Raise(Topic.Player); });
        session.ConfigChanged += _ => _app.Raise(Topic.Player);
        session.RemoteChanged += () => _app.Raise(Topic.Player);
        session.ControlChanged += (scope, message) => _app.Post(() =>
        {
            WaitingControl = false;
            if (scope == RemoteControlScope.None) Touch.Forget();
            ControlNote = ControlNoteText(message);
            ControlChanged?.Invoke();
            _app.Raise(Topic.Player);
        });
        _session = session;
        session.Start();
        _app.Raise(Topic.Player);
    }

    private void Send(IReadOnlyList<RemoteInputEvent> events)
    {
        if (_session is not { } session || (!Controlling && !_releasing)) return;
        foreach (var part in events.Chunk(RemoteInputCodec.MaxEventsPerPacket)) _ = session.SendControlInputAsync(part);
    }

    /// <summary>Pede o controle: nada é enviado até a pessoa do PC aceitar.</summary>
    public async Task<string?> RequestControlAsync()
    {
        if (_session is not { } session) return "O player não está conectado.";
        if (ControlBlock is { } block) return block;
        WaitingControl = true;
        ControlNote = "Esperando a pessoa do computador aceitar…";
        _app.Raise(Topic.Player);
        if (await session.RequestControlAsync(RemoteControlScope.Mouse | RemoteControlScope.Keyboard))
        {
            _ = AnswerTimeoutAsync(session);
            return null;
        }
        WaitingControl = false;
        ControlNote = null;
        _app.Raise(Topic.Player);
        return "O pedido não saiu. Tente de novo.";
    }

    private async Task ClearMediaNoteAsync(ViewerSession session, string note)
    {
        try { await Task.Delay(4000); } catch (OperationCanceledException) { return; }
        _app.Post(() => { if (_session == session && MediaNote == note) { MediaNote = null; _app.Raise(Topic.Player); } });
    }

    /// <summary>Sem resposta do computador: o pedido não fica "Pedindo…" para sempre.</summary>
    private async Task AnswerTimeoutAsync(ViewerSession session)
    {
        try { await Task.Delay(ControlAnswerPatience); }
        catch (OperationCanceledException) { return; }
        _app.Post(() =>
        {
            if (_session != session || !WaitingControl) return;
            WaitingControl = false;
            ControlNote = "O computador não respondeu. Peça para a pessoa aceitar o controle no PC e toque em Controlar de novo.";
            ControlChanged?.Invoke();
            _app.Raise(Topic.Player);
        });
    }

    public async Task ReleaseControlAsync()
    {
        _releasing = true;
        Touch.ReleaseAll();
        _releasing = false;
        WaitingControl = false;
        if (_session is { } session) await session.RequestControlAsync(RemoteControlScope.None);
        _app.Raise(Topic.Player);
    }

    /// <summary>Digita no PC. Devolve os caracteres que não têm tecla (emoji, por exemplo).</summary>
    public string Type(string text)
    {
        var missing = "";
        foreach (var c in text)
        {
            if (PcKeys.ForChar(c) is not { } strokes) { missing += c; continue; }
            foreach (var stroke in strokes) Touch.Press(stroke);
        }
        return missing;
    }

    public void ApplyControlSettings()
    {
        Touch.Speed = _app.Settings.PointerSpeed;
        Touch.ScrollSpeed = _app.Settings.ScrollSpeed;
        Touch.NaturalScroll = _app.Settings.NaturalScroll;
    }

    public void SetVolume(double volume)
    {
        _app.Settings.StreamVolume = Math.Clamp(volume, 0, 1);
        if (_session is { } session) session.Volume = (float)_app.Settings.StreamVolume;
        _app.Raise(Topic.Player);
    }

    public Task<bool> MediaAsync(string command) => _session?.SendMediaCommandAsync(command) ?? Task.FromResult(false);

    public async ValueTask DisposeAsync()
    {
        if (_session is not { } session) return;
        if (Controlling) await ReleaseControlAsync();
        _session = null;
        await session.DisposeAsync();
    }
}
