namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.7.0) Quem levantou a mão no Palco e quem recebeu a palavra. A mão levantada é assinada por quem pede; a palavra é
/// assinada por quem modera (o dono, ou um cargo que pode expulsar: <see cref="StageRules"/>) e vale por pouco tempo,
/// então o PC de quem deu a palavra repete o aviso enquanto a pessoa continua no canal. Se ele sair, a palavra vence
/// sozinha. Só na memória: nada disto vai para o disco nem para o histórico dos cargos.
/// </summary>
public sealed class StageBook
{
    /// <summary>Uma mão levantada ou uma palavra dada vence se não for repetida neste tempo.</summary>
    public static readonly TimeSpan Life = TimeSpan.FromSeconds(90);

    /// <summary>De quanto em quanto tempo o PC de quem pede (ou de quem deu a palavra) repete o aviso.</summary>
    public static readonly TimeSpan RepeatEvery = TimeSpan.FromSeconds(25);

    /// <summary>Teto de entradas (hostil ou não, a memória não cresce sem limite).</summary>
    public const int MaxEntries = 256;

    private readonly object _gate = new();
    private readonly Dictionary<Guid, Entry> _hands = [];
    private readonly Dictionary<Guid, Entry> _grants = [];
    private readonly Dictionary<Guid, long> _handStamps = [];
    private readonly Dictionary<Guid, long> _grantStamps = [];

    private readonly record struct Entry(string Channel, DateTimeOffset Seen);

    /// <summary>
    /// Registra (<paramref name="raised"/>) ou baixa a mão de <paramref name="member"/> no canal. A hora assinada só pode
    /// crescer: um aviso igual ou mais velho (repetido por alguém) é ignorado. Devolve se algo mudou.
    /// </summary>
    public bool SetHand(Guid member, string channel, bool raised, long time, DateTimeOffset now)
    {
        if (member == Guid.Empty || string.IsNullOrEmpty(channel)) return false;
        lock (_gate)
        {
            if (_handStamps.TryGetValue(member, out var last) && time <= last) return false;
            if (!_handStamps.ContainsKey(member) && _handStamps.Count >= MaxEntries) return false;
            _handStamps[member] = time;
            if (!raised) return _hands.Remove(member);
            var changed = !_hands.TryGetValue(member, out var old) || old.Channel != channel;
            _hands[member] = new Entry(channel, now);
            return changed;
        }
    }

    /// <summary>
    /// Dá (<paramref name="allowed"/>) ou tira a palavra de <paramref name="speaker"/> no canal. Dar a palavra baixa a mão
    /// dele. Mesma regra da hora de <see cref="SetHand"/>. Devolve se algo mudou.
    /// </summary>
    public bool SetGrant(Guid speaker, string channel, bool allowed, long time, DateTimeOffset now)
    {
        if (speaker == Guid.Empty || string.IsNullOrEmpty(channel)) return false;
        lock (_gate)
        {
            if (_grantStamps.TryGetValue(speaker, out var last) && time <= last) return false;
            if (!_grantStamps.ContainsKey(speaker) && _grantStamps.Count >= MaxEntries) return false;
            _grantStamps[speaker] = time;
            if (!allowed) return _grants.Remove(speaker);
            var changed = !_grants.TryGetValue(speaker, out var old) || old.Channel != channel || now - old.Seen >= Life;
            _grants[speaker] = new Entry(channel, now);
            changed |= _hands.Remove(speaker);
            return changed;
        }
    }

    /// <summary>A hora do último aviso de palavra visto para <paramref name="speaker"/> (0 se nenhum).</summary>
    public long LastGrantStamp(Guid speaker)
    {
        lock (_gate) return _grantStamps.GetValueOrDefault(speaker);
    }

    /// <summary><paramref name="member"/> está com a mão levantada neste canal.</summary>
    public bool HasHand(Guid member, string? channel, DateTimeOffset now)
    {
        lock (_gate) return _hands.TryGetValue(member, out var entry) && entry.Channel == channel && now - entry.Seen < Life;
    }

    /// <summary><paramref name="member"/> recebeu a palavra neste canal (e ela ainda não venceu).</summary>
    public bool IsGranted(Guid member, string? channel, DateTimeOffset now)
    {
        lock (_gate) return _grants.TryGetValue(member, out var entry) && entry.Channel == channel && now - entry.Seen < Life;
    }

    /// <summary>Quem está com a mão levantada neste canal (para a fila de quem moderou).</summary>
    public IReadOnlyList<Guid> Hands(string? channel, DateTimeOffset now)
    {
        lock (_gate) return _hands.Where(h => h.Value.Channel == channel && now - h.Value.Seen < Life).Select(h => h.Key).ToArray();
    }

    /// <summary>Esquece as mãos e palavras vencidas. Devolve se algo saiu.</summary>
    public bool Expire(DateTimeOffset now)
    {
        lock (_gate)
        {
            var removed = Remove(_hands, now);
            return Remove(_grants, now) || removed;
        }

        static bool Remove(Dictionary<Guid, Entry> map, DateTimeOffset now)
        {
            var old = map.Where(e => now - e.Value.Seen >= Life).Select(e => e.Key).ToList();
            foreach (var key in old) map.Remove(key);
            return old.Count > 0;
        }
    }

    /// <summary>
    /// Esquece as horas assinadas mais velhas que <paramref name="cutoffMs"/>. Um aviso tão velho já seria recusado pela
    /// janela de hora de quem recebe, então a proteção contra repetição continua, e a memória não fica cheia para sempre
    /// (com o teto de <see cref="MaxEntries"/> cheio, gente nova não conseguiria mais levantar a mão).
    /// </summary>
    public void ForgetStampsBefore(long cutoffMs)
    {
        lock (_gate)
        {
            Forget(_handStamps, _hands, cutoffMs);
            Forget(_grantStamps, _grants, cutoffMs);
        }

        static void Forget(Dictionary<Guid, long> stamps, Dictionary<Guid, Entry> live, long cutoffMs)
        {
            foreach (var key in stamps.Where(s => s.Value < cutoffMs && !live.ContainsKey(s.Key)).Select(s => s.Key).ToList()) stamps.Remove(key);
        }
    }

    /// <summary>Esquece tudo (você saiu da voz ou mudou de canal).</summary>
    public void Clear()
    {
        lock (_gate)
        {
            _hands.Clear();
            _grants.Clear();
        }
    }
}
