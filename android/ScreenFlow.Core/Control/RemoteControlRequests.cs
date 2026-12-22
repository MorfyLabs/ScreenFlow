namespace ScreenFlow.Core.Control;

/// <summary>
/// (Segurança) Um pedido de controle remoto, como chegou a quem transmite. <paramref name="Scopes"/> é o que a pessoa pediu
/// (só uma sugestão: quem transmite escolhe o que libera). <paramref name="Address"/> é o IP da conexão, quando há.
/// <paramref name="IdentityVerified"/>: a identidade foi conferida pela assinatura (membro do servidor); senão o nome é só o
/// que a pessoa digitou.
/// </summary>
public sealed record RemoteControlRequest(Guid ViewerId, string Name, RemoteControlScope Scopes, DateTimeOffset At, string? Address, bool IdentityVerified);

/// <summary>O que aconteceu no registro do controle remoto.</summary>
public enum RemoteControlAction
{
    Requested,
    Granted,
    Revoked,
    Denied,
    /// <summary>O pedido ficou sem resposta até o prazo (<see cref="RemoteControlRequests.PendingTimeout"/>).</summary>
    RequestExpired,
    /// <summary>A liberação tinha prazo e ele acabou.</summary>
    GrantExpired,
    /// <summary>Tecla de pânico ou "Cortar tudo agora".</summary>
    CutAll,
}

/// <summary>Uma linha do registro: quando, quem, o quê (escopos) e o que aconteceu.</summary>
public sealed record RemoteControlLogEntry(DateTimeOffset At, Guid ViewerId, string Name, RemoteControlScope Scopes, RemoteControlAction Action);

/// <summary>O que fazer com um pedido que acabou de chegar.</summary>
public enum RequestOutcome
{
    /// <summary>Pedido novo: avisa quem transmite.</summary>
    New,
    /// <summary>Repetido (a mesma pessoa, ou o mesmo nome depois de reconectar, ainda dentro do prazo): atualiza sem avisar de novo.</summary>
    Duplicate,
    /// <summary>Quem transmite recusou há pouco: o pedido nem aparece, e a pessoa recebe "recusado" de novo.</summary>
    Blocked,
}

/// <summary>
/// (Segurança) Os pedidos de controle remoto de quem transmite: os que esperam resposta (expiram em
/// <see cref="PendingTimeout"/>), quem foi recusado (não pode pedir de novo por <see cref="DenyCooldown"/>) e o registro de
/// pedidos, liberações, cortes e recusas (os últimos <see cref="MaxHistory"/>). Não liga nada sozinho: só guarda e decide se
/// um pedido é novo. A hora vem de quem chama (o relógio do app; os testes passam a hora que quiserem).
/// </summary>
/// <remarks>Não é seguro entre threads: o app usa só na thread da interface.</remarks>
public sealed class RemoteControlRequests
{
    public static readonly TimeSpan PendingTimeout = TimeSpan.FromMinutes(2);
    /// <summary>Quem foi recusado espera isto para pedir de novo (1.8.3: 5 s; antes 60 s).</summary>
    public static readonly TimeSpan DenyCooldown = TimeSpan.FromSeconds(5);
    /// <summary>
    /// Quem pede de novo (sem ter sido recusado: ignorado, ou só clicando outra vez) avisa quem transmite de novo se já passou isto
    /// desde o último aviso. Dentro desse prazo o pedido entra calado: é o que impede encher a tela de avisos (1.8.3: 5 s; antes 2 min).
    /// </summary>
    public static readonly TimeSpan RenotifyInterval = TimeSpan.FromSeconds(5);
    public const int MaxHistory = 200;
    public const int MaxPending = 64;

    private readonly List<RemoteControlRequest> _pending = [];
    private readonly List<RemoteControlLogEntry> _history = [];
    private readonly Dictionary<Guid, DateTimeOffset> _deniedIds = [];
    private readonly Dictionary<string, DateTimeOffset> _deniedNames = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<Guid, DateTimeOffset> _notifiedIds = [];
    private readonly Dictionary<string, DateTimeOffset> _notifiedNames = new(StringComparer.OrdinalIgnoreCase);

    /// <summary>Os pedidos esperando resposta, do mais antigo para o mais novo.</summary>
    public IReadOnlyList<RemoteControlRequest> Pending => [.. _pending];

    /// <summary>O registro, do mais antigo para o mais novo.</summary>
    public IReadOnlyList<RemoteControlLogEntry> History => [.. _history];

    public RemoteControlRequest? Find(Guid viewerId) => _pending.FirstOrDefault(r => r.ViewerId == viewerId);

    /// <summary>
    /// Chegou um pedido. Do mesmo viewer, substitui o anterior sem avisar de novo; do mesmo nome (quem reconecta ganha outro id)
    /// dentro de <see cref="RenotifyInterval"/> do último aviso, entra na lista sem avisar de novo (passado o intervalo, avisa de novo,
    /// mesmo sem ter sido recusado); de quem foi recusado há menos
    /// de <see cref="DenyCooldown"/>, é barrado.
    /// </summary>
    public RequestOutcome Submit(RemoteControlRequest request)
    {
        var now = request.At;
        Prune(now);
        var person = PersonKey(request);
        if (IsBlocked(request.ViewerId, person, now)) return RequestOutcome.Blocked;
        var index = _pending.FindIndex(r => r.ViewerId == request.ViewerId);
        // Quem reconectou (id novo, mesmo nome) aparece na lista, mas sem um aviso novo dentro do prazo.
        var repeated = (_notifiedIds.TryGetValue(request.ViewerId, out var byId) && now - byId < RenotifyInterval)
                       || (person.Length > 0 && _notifiedNames.TryGetValue(person, out var byName) && now - byName < RenotifyInterval);
        if (index >= 0)
        {
            // A hora do primeiro pedido vale para o prazo (pedir de novo não estica a espera para sempre).
            _pending[index] = request with { At = _pending[index].At };
            if (repeated) return RequestOutcome.Duplicate;
            // Pediu de novo depois do intervalo e ainda sem resposta: o aviso aparece de novo.
            _notifiedIds[request.ViewerId] = now;
            if (person.Length > 0) _notifiedNames[person] = now;
            Record(now, request.ViewerId, request.Name, request.Scopes, RemoteControlAction.Requested);
            return RequestOutcome.New;
        }
        if (_pending.Count >= MaxPending) _pending.RemoveAt(0);
        _pending.Add(request);
        if (repeated) return RequestOutcome.Duplicate;
        _notifiedIds[request.ViewerId] = now;
        if (person.Length > 0) _notifiedNames[person] = now;
        Record(now, request.ViewerId, request.Name, request.Scopes, RemoteControlAction.Requested);
        return RequestOutcome.New;
    }

    /// <summary>
    /// (Revisão 1.8.0) Quem é "a mesma pessoa" para juntar pedidos e para a recusa valer depois de reconectar: o nome só basta
    /// quando a identidade foi conferida; sem isso, nome e endereço juntos (senão um impostor com o mesmo nome entraria calado
    /// como repetido, e recusá-lo bloquearia a pessoa de verdade).
    /// </summary>
    public static string PersonKey(RemoteControlRequest request)
        => request.Name.Length == 0 ? string.Empty : request.IdentityVerified ? $"id:{request.Name}" : $"{request.Name}@{request.Address}";

    /// <summary>Esta pessoa (pelo id ou pela <see cref="PersonKey"/>) foi recusada há menos de <see cref="DenyCooldown"/>.</summary>
    public bool IsBlocked(Guid viewerId, string name, DateTimeOffset now)
        => (_deniedIds.TryGetValue(viewerId, out var until) && now < until)
           || (name.Length > 0 && _deniedNames.TryGetValue(name, out var byName) && now < byName);

    /// <summary>Quem transmite liberou: o pedido sai da espera e a liberação entra no registro.</summary>
    public void Approve(Guid viewerId, string name, RemoteControlScope scopes, DateTimeOffset now)
    {
        var person = Find(viewerId) is { } pending ? PersonKey(pending) : string.Empty;
        _pending.RemoveAll(r => r.ViewerId == viewerId);
        // Liberou: uma recusa anterior a esta pessoa não vale mais, e um pedido depois de um corte avisa de novo.
        _deniedIds.Remove(viewerId);
        _notifiedIds.Remove(viewerId);
        if (person.Length > 0)
        {
            _deniedNames.Remove(person);
            _notifiedNames.Remove(person);
        }
        Record(now, viewerId, name, scopes, RemoteControlAction.Granted);
    }

    /// <summary>
    /// Quem transmite recusou: o pedido sai da espera e a pessoa (pelo id e pelo nome) não pode pedir de novo por
    /// <see cref="DenyCooldown"/>. Devolve o pedido recusado (null se não havia pedido; a recusa vale assim mesmo).
    /// </summary>
    public RemoteControlRequest? Deny(Guid viewerId, string name, DateTimeOffset now)
    {
        var request = Find(viewerId);
        _pending.RemoveAll(r => r.ViewerId == viewerId);
        var until = now + DenyCooldown;
        _deniedIds[viewerId] = until;
        var who = request?.Name ?? name;
        if (request is not null && PersonKey(request) is { Length: > 0 } person) _deniedNames[person] = until;
        Record(now, viewerId, who, request?.Scopes ?? RemoteControlScope.None, RemoteControlAction.Denied);
        return request;
    }

    /// <summary>A pessoa saiu da transmissão: o pedido dela some (a recusa continua valendo pelo nome).</summary>
    public bool Forget(Guid viewerId) => _pending.RemoveAll(r => r.ViewerId == viewerId) > 0;

    /// <summary>Uma linha no registro (liberações, cortes e prazos vencidos vêm de quem usa o controle).</summary>
    public void Record(DateTimeOffset at, Guid viewerId, string name, RemoteControlScope scopes, RemoteControlAction action)
    {
        _history.Add(new RemoteControlLogEntry(at, viewerId, name, scopes, action));
        if (_history.Count > MaxHistory) _history.RemoveRange(0, _history.Count - MaxHistory);
    }

    /// <summary>
    /// Chamado a cada segundo: os pedidos sem resposta há <see cref="PendingTimeout"/> saem (e entram no registro). Devolve
    /// os que expiraram agora.
    /// </summary>
    public IReadOnlyList<RemoteControlRequest> Tick(DateTimeOffset now)
    {
        var expired = _pending.Where(r => now - r.At >= PendingTimeout).ToList();
        foreach (var request in expired)
        {
            _pending.Remove(request);
            Record(now, request.ViewerId, request.Name, request.Scopes, RemoteControlAction.RequestExpired);
        }
        Prune(now);
        return expired;
    }

    /// <summary>A transmissão acabou: os pedidos somem (o registro e as recusas ficam).</summary>
    public void ClearPending() => _pending.Clear();

    private void Prune(DateTimeOffset now)
    {
        foreach (var id in _deniedIds.Where(p => now >= p.Value).Select(p => p.Key).ToList()) _deniedIds.Remove(id);
        foreach (var name in _deniedNames.Where(p => now >= p.Value).Select(p => p.Key).ToList()) _deniedNames.Remove(name);
        foreach (var id in _notifiedIds.Where(p => now - p.Value >= PendingTimeout).Select(p => p.Key).ToList()) _notifiedIds.Remove(id);
        foreach (var name in _notifiedNames.Where(p => now - p.Value >= PendingTimeout).Select(p => p.Key).ToList()) _notifiedNames.Remove(name);
    }
}
