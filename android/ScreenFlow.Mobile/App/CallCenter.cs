using System.Security.Cryptography;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Mobile;

public sealed record CallRecord(Guid Id, Guid Peer, string Name, bool IsRoom, string? Title, bool Outgoing, DateTimeOffset Started, TimeSpan Duration, CallResult Result)
{
    public string Description => Result switch
    {
        CallResult.Completed => $"{(Outgoing ? "Feita" : "Recebida")} · {CallCenter.Clock(Duration)}",
        CallResult.Missed => "Perdida",
        CallResult.Declined => "Recusada",
        CallResult.Busy => "Ocupado",
        CallResult.NoAnswer => "Sem resposta",
        CallResult.Canceled => "Cancelada",
        _ => "Não conectou",
    };
}

/// <summary>
/// As chamadas de voz: o sinal vai pelas mensagens diretas e a voz num canal cifrado da sala em que os dois estão (o mesmo
/// protocolo do PC). Não há servidor global: só toca com o app aberto ou com "Continuar conectado" ligado.
/// </summary>
public sealed class CallCenter
{
    private readonly AppCore _app;
    private readonly CallController _controller;
    private readonly EncryptedHistory<CallRecord> _history;
    private readonly List<CallRecord> _records;
    private ChatRoom? _media;
    private bool _joined;
    private (ChatRoom Room, string? Channel)? _before;

    internal CallCenter(AppCore app)
    {
        _app = app;
        _controller = new CallController(app.Self, new DirectCallSignaling(app.Direct.Chat, Locate));
        var key = HKDF.DeriveKey(HashAlgorithmName.SHA256, app.Settings.Secrets.History!, 32, "ScreenFlow chamadas v1"u8.ToArray(), "historico"u8.ToArray());
        _history = new EncryptedHistory<CallRecord>(Path.Combine(app.Folder("diretas"), "chamadas.history"), key, keep: 200);
        _records = _history.Load(200).OrderByDescending(r => r.Started).ToList();
        _controller.Incoming += session => { app.Notices.IncomingCall(session); IncomingCall?.Invoke(session); app.Raise(Topic.Call); };
        _controller.Changed += session =>
        {
            if (session.State is not (CallState.Ringing or CallState.Calling)) app.Notices.CallAnswered(session);
            app.Raise(Topic.Call);
        };
        _controller.Finished += OnFinished;
        _controller.MediaJoinRequested += OnMediaJoin;
        _controller.MediaLeaveRequested += OnMediaLeave;
        _controller.SecretChanged += session => _media?.Room?.SetCallKey(session.Id, session.Secret);
    }

    public event Action<CallSession>? IncomingCall;
    public event Action<CallRecord>? Ended;
    public CallSession? Current => _controller.Current is { Machine.IsLive: true } live ? live : null;
    public IReadOnlyList<CallRecord> History => _records;
    public bool IsRinging => Current is { State: CallState.Ringing, Machine.Direction: CallDirection.Incoming };

    public static string Clock(TimeSpan t) => t.TotalHours >= 1 ? $"{(int)t.TotalHours}:{t.Minutes:00}:{t.Seconds:00}" : $"{t.Minutes:00}:{t.Seconds:00}";

    private CallLocation? Locate(Guid peer)
        => _app.Direct.Chat.Store.Find(peer)?.IdentityKey is { } key && _app.Direct.Route(peer, key) is { } room
            ? new CallLocation(room.Space is { Tag.Length: > 0 } space ? CallLocation.SpaceId(space.Tag) : null) : null;

    private ChatRoom? RoomOf(Guid? location) => location is null ? _app.Local
        : _app.Rooms.FirstOrDefault(r => r.Space is { Tag.Length: > 0 } space && CallLocation.SpaceId(space.Tag) == location);

    public string? Dial(Guid peer)
    {
        if (!_app.Direct.Chat.AllowsCalls(peer)) return "Só dá para ligar para amigos ou para quem você já conversou.";
        return _controller.Dial(peer, DateTimeOffset.UtcNow) switch
        {
            CallStartResult.Started => null,
            CallStartResult.AlreadyInCall => "Você já está numa chamada.",
            CallStartResult.NotReachable => $"{_app.Direct.NameOf(peer)} não está agora numa sala ou servidor em comum com você.",
            _ => "Não deu para começar a chamada.",
        };
    }

    public bool Accept() => _controller.Accept(DateTimeOffset.UtcNow);
    public bool Decline() => _controller.Decline(DateTimeOffset.UtcNow);
    public bool Hangup() => _controller.Hangup(DateTimeOffset.UtcNow);

    public string StateText(CallSession session) => session.State switch
    {
        CallState.Initializing => "Iniciando…",
        CallState.Calling => "Chamando…",
        CallState.Ringing => session.Machine.Direction == CallDirection.Incoming ? session.Kind == CallKind.Room ? "Convidou você para uma sala privada" : "Ligando para você" : "Tocando…",
        CallState.Accepted or CallState.Connecting => "Conectando a voz…",
        CallState.Connected => Clock(session.Machine.Duration(DateTimeOffset.UtcNow)),
        CallState.Reconnecting => "Reconectando… a outra pessoa saiu da sala",
        _ => "Chamada encerrada",
    };

    private async void OnMediaJoin(CallSession session)
    {
        try
        {
            var room = RoomOf(session.Space) ?? throw new InvalidOperationException("O servidor da chamada não está aberto neste aparelho.");
            _media = room;
            room.Room?.SetCallKey(session.Id, session.Secret);
            _before = _app.VoiceRoom is { } current && !CallChannels.IsCall(current.VoiceChannel) ? (current, current.VoiceChannel) : null;
            if (await _app.JoinVoiceAsync(room, session.Channel) is { } problem) throw new InvalidOperationException(problem);
            if (Current != session) { await _app.LeaveVoiceAsync(); return; }
            _joined = true;
            _controller.MediaJoined(DateTimeOffset.UtcNow);
        }
        catch (Exception exception)
        {
            Log.Warn($"A voz da chamada não abriu: {exception.Message}");
            _app.Tell(exception.Message);
            _controller.MediaFailed(DateTimeOffset.UtcNow);
        }
    }

    private async void OnMediaLeave(CallSession session)
    {
        try
        {
            _joined = false;
            var room = _media;
            _media = null;
            room?.Room?.ClearCallKey(session.Id);
            if (room?.VoiceChannel is { } channel && RoomChannels.SameName(channel, session.Channel)) await _app.LeaveVoiceAsync();
            if (_before is { } before && _app.Rooms.Contains(before.Room)) await _app.JoinVoiceAsync(before.Room, before.Channel);
            _before = null;
        }
        catch (Exception exception) { Log.Warn($"Saída da chamada: {exception.Message}"); }
    }

    private void OnFinished(CallSession session)
    {
        var record = new CallRecord(session.Id, session.Peer, session.PeerName, session.Kind == CallKind.Room, session.Title, session.Machine.Direction == CallDirection.Outgoing,
            session.Machine.Started, session.Machine.Duration(DateTimeOffset.UtcNow), session.Result);
        _records.Insert(0, record);
        if (_records.Count > 200) _records.RemoveAt(200);
        _history.Append(record);
        _app.Notices.CallEnded(record);
        Ended?.Invoke(record);
        _app.Raise(Topic.Call);
    }

    internal void Tick(DateTimeOffset now)
    {
        _controller.AcceptIncoming = _app.Settings.CallsAcceptIncoming;
        _controller.Tick(now);
        if (Current is not { } session) return;
        if (_joined && _media is { } room)
        {
            if (room.VoiceChannel is not { } channel || !RoomChannels.SameName(channel, session.Channel)) { _controller.Hangup(now); return; }
            _controller.VoiceMembers(room.VoiceMembers(session.Channel).Where(p => !p.Me).Select(p => p.Id).ToHashSet(), now);
        }
        _app.Raise(Topic.Call);
    }

    public void ClearHistory() { _records.Clear(); _history.Delete(); _app.Raise(Topic.Call); }
}
