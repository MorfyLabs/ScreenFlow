namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.6.0) Quem está digitando ou gravando áudio em cada canal de texto. Cada aviso vale <see cref="Life"/>; quem parou
/// de mandar avisos some sozinho (a pessoa fechou o app, perdeu a rede...).
/// </summary>
public sealed class TypingTracker
{
    public static readonly TimeSpan Life = TimeSpan.FromSeconds(6);
    public const int MaxEntries = 256;

    private readonly object _gate = new();
    private readonly Dictionary<(Guid Id, string Channel), (string Name, ChatActivity Activity, DateTimeOffset Until)> _entries = [];

    private static string Key(string? channel) => RoomChannels.IsDefaultText(channel) ? string.Empty : (channel ?? string.Empty).ToLowerInvariant();

    /// <summary>Registra um aviso (None: a pessoa parou). true quando o que aparece mudou.</summary>
    public bool Update(Guid id, string name, ChatActivity activity, string? channel, DateTimeOffset now)
    {
        var key = (id, Key(channel));
        lock (_gate)
        {
            _entries.TryGetValue(key, out var current);
            if (activity == ChatActivity.None) return _entries.Remove(key);
            if (!_entries.ContainsKey(key) && _entries.Count >= MaxEntries) return false;
            _entries[key] = (name, activity, now + Life);
            return current.Name != name || current.Activity != activity || current.Until <= now;
        }
    }

    /// <summary>A pessoa mandou a mensagem (ou saiu): não está mais digitando.</summary>
    public bool Clear(Guid id)
    {
        lock (_gate)
        {
            var keys = _entries.Keys.Where(k => k.Id == id).ToList();
            foreach (var key in keys) _entries.Remove(key);
            return keys.Count > 0;
        }
    }

    /// <summary>Tira os avisos vencidos. true quando algo saiu.</summary>
    public bool Expire(DateTimeOffset now)
    {
        lock (_gate)
        {
            var old = _entries.Where(p => p.Value.Until <= now).Select(p => p.Key).ToList();
            foreach (var key in old) _entries.Remove(key);
            return old.Count > 0;
        }
    }

    /// <summary>Quem está fazendo algo no canal agora (por ordem de chegada do nome).</summary>
    public IReadOnlyList<(Guid Id, string Name, ChatActivity Activity)> Active(string? channel, DateTimeOffset now, Guid? except = null)
    {
        var key = Key(channel);
        lock (_gate)
            return _entries.Where(p => p.Key.Channel == key && p.Value.Until > now && p.Key.Id != except)
                .OrderBy(p => p.Value.Name, StringComparer.CurrentCultureIgnoreCase).ThenBy(p => p.Key.Id)
                .Select(p => (p.Key.Id, p.Value.Name, p.Value.Activity)).ToList();
    }

    /// <summary>"Fulano está digitando…", "Ana e Beto estão digitando…", "Fulano está gravando áudio…" (vazio sem ninguém).</summary>
    public static string Describe(IReadOnlyList<(Guid Id, string Name, ChatActivity Activity)> active)
    {
        if (active.Count == 0) return string.Empty;
        var recording = active.Where(a => a.Activity == ChatActivity.Recording).Select(a => a.Name).ToList();
        var typing = active.Where(a => a.Activity == ChatActivity.Typing).Select(a => a.Name).ToList();
        var parts = new List<string>();
        if (typing.Count > 0) parts.Add(Sentence(typing, "digitando"));
        if (recording.Count > 0) parts.Add(Sentence(recording, "gravando áudio"));
        return string.Join(" · ", parts);
    }

    private static string Sentence(List<string> names, string what) => names.Count switch
    {
        1 => $"{names[0]} está {what}…",
        2 => $"{names[0]} e {names[1]} estão {what}…",
        3 => $"{names[0]}, {names[1]} e {names[2]} estão {what}…",
        _ => $"Várias pessoas estão {what}…",
    };
}

/// <summary>Quando mandar o aviso "estou digitando": ao começar, a cada poucos segundos enquanto continua, e ao parar.</summary>
public sealed class TypingSender
{
    public static readonly TimeSpan Repeat = TimeSpan.FromSeconds(3);
    private ChatActivity _last;
    private string? _channel;
    private DateTimeOffset _at = DateTimeOffset.MinValue;

    /// <summary>true quando precisa mandar o aviso de <paramref name="activity"/> agora.</summary>
    public bool ShouldSend(ChatActivity activity, string? channel, DateTimeOffset now)
    {
        var same = _last == activity && string.Equals(_channel, channel, StringComparison.OrdinalIgnoreCase);
        if (activity == ChatActivity.None)
        {
            if (_last == ChatActivity.None) return false;
        }
        else if (same && now - _at < Repeat) return false;
        _last = activity;
        _channel = channel;
        _at = now;
        return true;
    }

    /// <summary>O canal em que o último aviso foi mandado (para avisar que parou no canal certo).</summary>
    public string? LastChannel => _channel;
    public ChatActivity Last => _last;
}
