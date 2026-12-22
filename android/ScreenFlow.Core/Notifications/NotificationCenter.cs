namespace ScreenFlow.Core.Notifications;

/// <summary>O que aconteceu com um aviso postado.</summary>
public enum NotificationPostOutcome
{
    /// <summary>Entrada nova.</summary>
    Added,
    /// <summary>Entrou numa entrada que já existia (mesma conversa): o contador subiu e a prévia é a mais recente.</summary>
    Grouped,
    /// <summary>Mesmo Id com texto diferente: a entrada foi trocada e voltou a ser não lida.</summary>
    Updated,
    /// <summary>Já tinha esse Id (aviso repetido): nada mudou.</summary>
    Duplicate,
}

public readonly record struct NotificationPostResult(NotificationPostOutcome Outcome, NotificationRecord? Record)
{
    /// <summary>Vale mostrar som ou pop-up para este aviso (não era repetido).</summary>
    public bool IsNew => Outcome != NotificationPostOutcome.Duplicate;
}

/// <summary>
/// (1.8.0) A central de notificações: o histórico de tudo que avisou (mensagens, menções, amizades, pedidos, chamadas,
/// arquivos, versões). Pode ser usada de qualquer thread. Limite de som e de pop-up nunca descarta um aviso daqui: o
/// registro sempre entra e conta nas não lidas.
/// </summary>
public sealed class NotificationCenter
{
    public const int DefaultMaxEntries = 500;
    private const int MaxSeenIds = 2000;
    private const int MaxTitle = 120;
    private const int MaxBody = 240;
    private const int MaxName = 80;

    private readonly object _gate = new();
    private readonly int _max;
    private readonly List<NotificationRecord> _items = []; // mais novo primeiro
    private readonly HashSet<string> _seen = new(StringComparer.Ordinal);
    private readonly Queue<string> _seenOrder = new();

    public NotificationCenter(int maxEntries = DefaultMaxEntries)
    {
        _max = Math.Max(1, maxEntries);
    }

    public int MaxEntries => _max;

    /// <summary>Algo mudou (entrou, foi lido, saiu...). Pode vir de qualquer thread, fora do bloqueio da central.</summary>
    public event Action? Changed;

    public int Count { get { lock (_gate) return _items.Count; } }

    /// <summary>Total de avisos não lidos (um grupo de 5 mensagens conta 5).</summary>
    public int UnreadCount { get { lock (_gate) return _items.Where(n => !n.Read).Sum(n => n.Count); } }

    /// <summary>Entradas não lidas (um grupo conta 1).</summary>
    public int UnreadEntries { get { lock (_gate) return _items.Count(n => !n.Read); } }

    /// <summary>Não lidas de um destino (uma conversa, um canal).</summary>
    public int UnreadFor(NotificationTarget target)
    {
        lock (_gate) return _items.Where(n => !n.Read && n.Target.SameDestination(target)).Sum(n => n.Count);
    }

    /// <summary>Cópias das entradas, da mais nova para a mais antiga.</summary>
    public IReadOnlyList<NotificationRecord> Snapshot()
    {
        lock (_gate) return _items.Select(n => n.Clone()).ToList();
    }

    public NotificationRecord? Get(string id)
    {
        lock (_gate) return _items.FirstOrDefault(n => n.Id == id)?.Clone();
    }

    public bool Contains(string id)
    {
        lock (_gate) return _items.Any(n => n.Id == id);
    }

    /// <summary>
    /// Carrega o que estava guardado (sem avisar ninguém). Entradas repetidas e acima do limite ficam de fora; um pedido
    /// crítico antigo não está mais pendente (o app fechou), então volta resolvido.
    /// </summary>
    public void Load(IEnumerable<NotificationRecord> stored)
    {
        lock (_gate)
        {
            _items.Clear();
            _seen.Clear();
            _seenOrder.Clear();
            foreach (var raw in stored.OrderByDescending(n => n.Time))
            {
                var item = Clean(raw);
                if (item is null || _items.Any(n => n.Id == item.Id)) continue;
                if (item.Critical && !item.Resolved) { item.Resolved = true; item.Read = true; }
                _items.Add(item);
                RememberSeen(item.Id);
            }
            Trim();
        }
        Changed?.Invoke();
    }

    /// <summary>
    /// Publica um aviso. Mesmo Id: repetido (ignora) ou atualizado. Com <see cref="NotificationRecord.GroupKey"/> igual ao de
    /// uma entrada ainda não lida, vira parte dela. Sempre entra no histórico, exceto o repetido.
    /// </summary>
    public NotificationPostResult Post(NotificationRecord record)
    {
        var item = Clean(record) ?? throw new ArgumentException("O aviso precisa de um Id.", nameof(record));
        NotificationPostResult result;
        lock (_gate)
        {
            var existing = _items.FindIndex(n => n.Id == item.Id);
            if (existing >= 0)
            {
                var old = _items[existing];
                if (old.GroupKey is not null || (old.Title == item.Title && old.Body == item.Body && old.Kind == item.Kind && old.Resolved == item.Resolved)) return new(NotificationPostOutcome.Duplicate, null);
                _items.RemoveAt(existing);
                _items.Insert(0, item);
                result = new(NotificationPostOutcome.Updated, item.Clone());
            }
            else if (_seen.Contains(item.Id)) return new(NotificationPostOutcome.Duplicate, null);
            else if (FindGroup(item) is { } group)
            {
                var entry = _items[group];
                entry.Count = (int)Math.Min(int.MaxValue / 2, (long)entry.Count + item.Count);
                entry.Title = item.Title;
                entry.Body = item.Body;
                entry.SenderName = item.SenderName ?? entry.SenderName;
                entry.SenderId = item.SenderId ?? entry.SenderId;
                entry.Time = item.Time > entry.Time ? item.Time : entry.Time;
                entry.Read = false;
                _items.RemoveAt(group);
                _items.Insert(0, entry);
                RememberSeen(item.Id);
                result = new(NotificationPostOutcome.Grouped, entry.Clone());
            }
            else
            {
                _items.Insert(0, item);
                result = new(NotificationPostOutcome.Added, item.Clone());
            }
            RememberSeen(item.Id);
            Trim();
        }
        Changed?.Invoke();
        return result;
    }

    public bool MarkRead(string id)
    {
        lock (_gate)
        {
            var item = _items.FirstOrDefault(n => n.Id == id);
            if (item is null || item.Read) return false;
            item.Read = true;
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Abrir a conversa (ou o canal) marca como lidas as notificações dela. Devolve quantas entradas mudaram.</summary>
    public int MarkReadByTarget(NotificationTarget target)
    {
        var changed = 0;
        lock (_gate)
        {
            foreach (var item in _items)
            {
                if (item.Read || !item.Target.SameDestination(target)) continue;
                item.Read = true;
                changed++;
            }
        }
        if (changed > 0) Changed?.Invoke();
        return changed;
    }

    public int MarkAllRead()
    {
        var changed = 0;
        lock (_gate)
        {
            foreach (var item in _items)
            {
                if (item.Read) continue;
                item.Read = true;
                changed++;
            }
        }
        if (changed > 0) Changed?.Invoke();
        return changed;
    }

    /// <summary>Tira um aviso (a pessoa dispensou, ou o aviso perdeu o sentido). Pode publicar o mesmo Id depois.</summary>
    public bool Remove(string id)
    {
        lock (_gate)
        {
            var index = _items.FindIndex(n => n.Id == id);
            if (index < 0) return false;
            _items.RemoveAt(index);
            _seen.Remove(id);
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Limpa tudo, menos os pedidos críticos ainda pendentes (<paramref name="keepPendingCritical"/>).</summary>
    public int Clear(bool keepPendingCritical = true)
    {
        int removed;
        lock (_gate)
        {
            removed = _items.RemoveAll(n => !(keepPendingCritical && n.IsPendingCritical));
            _seen.Clear();
            _seenOrder.Clear();
            foreach (var item in _items) RememberSeen(item.Id);
        }
        if (removed > 0) Changed?.Invoke();
        return removed;
    }

    /// <summary>
    /// Um pedido crítico deixou de estar pendente (a chamada foi atendida, o controle foi liberado ou negado, o pedido
    /// expirou): fica no histórico como lido e passa a poder ser apagado.
    /// </summary>
    public bool Resolve(string id, string? body = null)
    {
        lock (_gate)
        {
            var item = _items.FirstOrDefault(n => n.Id == id);
            if (item is null || item.Resolved) return false;
            item.Resolved = true;
            item.Read = true;
            if (body is not null) item.Body = Cut(body, MaxBody);
        }
        Changed?.Invoke();
        return true;
    }

    private int? FindGroup(NotificationRecord item)
    {
        if (item.GroupKey is null || item.Critical) return null;
        var index = _items.FindIndex(n => !n.Read && !n.Critical && n.GroupKey == item.GroupKey);
        return index >= 0 ? index : null;
    }

    private void RememberSeen(string id)
    {
        if (!_seen.Add(id)) return;
        _seenOrder.Enqueue(id);
        while (_seenOrder.Count > MaxSeenIds)
        {
            var old = _seenOrder.Dequeue();
            if (!_items.Any(n => n.Id == old)) _seen.Remove(old);
        }
    }

    /// <summary>Passou do limite: sai o mais antigo, menos pedido crítico pendente.</summary>
    private void Trim()
    {
        while (_items.Count > _max)
        {
            var index = _items.FindLastIndex(n => !n.IsPendingCritical);
            if (index < 0) return;
            _seen.Remove(_items[index].Id);
            _items.RemoveAt(index);
        }
    }

    private static NotificationRecord? Clean(NotificationRecord source)
    {
        if (string.IsNullOrWhiteSpace(source.Id)) return null;
        var item = source.Clone();
        item.Id = Cut(item.Id.Trim(), 160);
        item.Title = Cut(item.Title, MaxTitle);
        item.Body = Cut(item.Body, MaxBody);
        item.SenderName = item.SenderName is null ? null : Cut(item.SenderName, MaxName);
        item.Channel = item.Channel is null ? null : Cut(item.Channel, MaxName);
        item.GroupKey = string.IsNullOrWhiteSpace(item.GroupKey) ? null : Cut(item.GroupKey, 200);
        item.Time = item.Time.Kind == DateTimeKind.Utc ? item.Time : item.Time.ToUniversalTime();
        item.Count = Math.Max(1, item.Count);
        if (NotificationRecord.IsCriticalKind(item.Kind)) item.Critical = true;
        if (item.Resolved) item.Read = true;
        return item;
    }

    private static string Cut(string? text, int max)
    {
        if (string.IsNullOrEmpty(text)) return string.Empty;
        if (text.Length <= max) return text;
        var length = char.IsHighSurrogate(text[max - 1]) ? max - 1 : max;
        return text[..length] + "…";
    }
}
