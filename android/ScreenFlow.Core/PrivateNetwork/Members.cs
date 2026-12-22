using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace ScreenFlow.Core.PrivateNetwork;

public enum MemberState { Pending, Active, Revoked }

/// <summary>O que um membro pode alcançar pela rede virtual. Tudo começa negado: entrar na rede só dá acesso ao host.</summary>
[Flags]
public enum MemberPermissions
{
    None = 0,
    /// <summary>Falar com o host (transmitir, assistir, chat e arquivos continuam sujeitos às permissões do ScreenFlow).</summary>
    ReachHost = 1,
    /// <summary>Falar com os outros membros pelo IP virtual (o host repassa). Desligado por padrão.</summary>
    ReachPeers = 2,
}

public sealed class Member
{
    public required string Id { get; init; }
    public required byte[] PublicKey { get; init; }
    public string Name { get; set; } = "Dispositivo";
    public MemberState State { get; set; }
    public uint Lease { get; set; }
    public MemberPermissions Permissions { get; set; } = MemberPermissions.ReachHost;
    public DateTimeOffset FirstSeen { get; init; }
    public DateTimeOffset LastSeen { get; set; }

    public string Fingerprint => PrivateNetwork.Fingerprint.Display(PublicKey);
}

public sealed record InviteInfo(string Id, DateTimeOffset Created, DateTimeOffset Expires, int MaxUses, int Uses, bool Revoked, bool RequiresApproval)
{
    public bool IsValid(DateTimeOffset now) => !Revoked && Expires > now && Uses < MaxUses;
}

/// <summary>
/// Os convites emitidos pelo host. Só o hash do segredo é guardado; usar um convite conta uma vaga, e convite expirado,
/// revogado, esgotado ou inexistente dá a mesma resposta (sem como descobrir qual deles foi).
/// </summary>
public sealed class InviteBook
{
    private sealed class Entry
    {
        public required byte[] Id { get; init; }
        public required byte[] SecretHash { get; init; }
        public DateTimeOffset Created { get; init; }
        public DateTimeOffset Expires { get; init; }
        public int MaxUses { get; init; }
        public int Uses { get; set; }
        public bool Revoked { get; set; }
        public bool RequiresApproval { get; init; }
    }

    private readonly Dictionary<string, Entry> _entries = new(StringComparer.Ordinal);
    private readonly object _gate = new();
    public const int MaxEntries = 64;

    public event Action? Changed;

    /// <summary>Cria um convite. Devolve o identificador e o segredo (o segredo só existe aqui e no link).</summary>
    public (InviteInfo Info, InviteCredential Credential)? Create(DateTimeOffset now, TimeSpan lifetime, int maxUses, bool requiresApproval)
    {
        if (lifetime <= TimeSpan.Zero || lifetime > TimeSpan.FromDays(30) || maxUses is < 1 or > 100) return null;
        var id = RandomNumberGenerator.GetBytes(InviteCredential.IdBytes);
        var secret = RandomNumberGenerator.GetBytes(InviteCredential.SecretBytes);
        var entry = new Entry { Id = id, SecretHash = SHA256.HashData(secret), Created = now, Expires = now + lifetime, MaxUses = maxUses, RequiresApproval = requiresApproval };
        lock (_gate)
        {
            if (_entries.Count >= MaxEntries) Prune(now);
            if (_entries.Count >= MaxEntries) return null;
            _entries[Convert.ToHexString(id)] = entry;
        }
        Changed?.Invoke();
        return (ToInfo(entry), new InviteCredential(id, secret));
    }

    /// <summary>Usa uma vaga do convite. Falha (sem dizer por quê) se não existe, expirou, foi revogado, esgotou ou o segredo não bate.</summary>
    public bool TryRedeem(InviteCredential credential, DateTimeOffset now, out bool requiresApproval)
    {
        requiresApproval = false;
        if (credential.Id.Length != InviteCredential.IdBytes || credential.Secret.Length != InviteCredential.SecretBytes) return false;
        var hash = SHA256.HashData(credential.Secret);
        lock (_gate)
        {
            if (!_entries.TryGetValue(Convert.ToHexString(credential.Id), out var entry)) return false;
            var secretOk = CryptographicOperations.FixedTimeEquals(entry.SecretHash, hash);
            if (!secretOk || entry.Revoked || entry.Expires <= now || entry.Uses >= entry.MaxUses) return false;
            entry.Uses++;
            requiresApproval = entry.RequiresApproval;
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>
    /// Confere o HMAC que um convidado novo põe na oferta de P2P (chave = SHA256 do segredo do convite, que é o que o host guarda).
    /// Não gasta vaga: só prova que quem pede um caminho tem um convite válido, para estranhos não fazerem o host abrir relay e
    /// mandar verificações a qualquer endereço. A entrada de verdade continua pelo handshake.
    /// </summary>
    public bool VerifyOfferMac(ReadOnlySpan<byte> inviteId, ReadOnlySpan<byte> data, ReadOnlySpan<byte> mac, DateTimeOffset now)
    {
        if (inviteId.Length != InviteCredential.IdBytes || mac.Length != 32) return false;
        byte[] key;
        lock (_gate)
        {
            if (!_entries.TryGetValue(Convert.ToHexString(inviteId), out var entry) || entry.Revoked || entry.Expires <= now || entry.Uses >= entry.MaxUses) return false;
            key = entry.SecretHash;
        }
        return CryptographicOperations.FixedTimeEquals(HMACSHA256.HashData(key, data), mac);
    }

    public bool Revoke(string inviteId)
    {
        lock (_gate)
        {
            if (!_entries.TryGetValue(inviteId, out var entry) || entry.Revoked) return false;
            entry.Revoked = true;
        }
        Changed?.Invoke();
        return true;
    }

    public int RevokeAll()
    {
        var count = 0;
        lock (_gate)
            foreach (var entry in _entries.Values)
                if (!entry.Revoked) { entry.Revoked = true; count++; }
        if (count > 0) Changed?.Invoke();
        return count;
    }

    public IReadOnlyList<InviteInfo> List()
    {
        lock (_gate) return _entries.Values.OrderByDescending(e => e.Created).Select(ToInfo).ToList();
    }

    private void Prune(DateTimeOffset now)
    {
        foreach (var key in _entries.Where(p => p.Value.Revoked || p.Value.Expires <= now || p.Value.Uses >= p.Value.MaxUses).Select(p => p.Key).ToList())
            _entries.Remove(key);
    }

    private static InviteInfo ToInfo(Entry e) => new(Convert.ToHexString(e.Id), e.Created, e.Expires, e.MaxUses, e.Uses, e.Revoked, e.RequiresApproval);

    private sealed record Saved(string Id, string SecretHash, DateTimeOffset Created, DateTimeOffset Expires, int MaxUses, int Uses, bool Revoked, bool RequiresApproval);

    /// <summary>Estado para guardar em disco (hashes e contagens, nunca os segredos).</summary>
    public string Save()
    {
        lock (_gate)
            return JsonSerializer.Serialize(_entries.Values.Select(e => new Saved(Convert.ToHexString(e.Id), Convert.ToHexString(e.SecretHash), e.Created, e.Expires, e.MaxUses, e.Uses, e.Revoked, e.RequiresApproval)));
    }

    public void Load(string? json)
    {
        if (string.IsNullOrWhiteSpace(json) || json.Length > 200_000) return;
        try
        {
            var items = JsonSerializer.Deserialize<List<Saved>>(json, new JsonSerializerOptions { MaxDepth = 8 });
            lock (_gate)
            {
                _entries.Clear();
                foreach (var s in items?.Take(MaxEntries) ?? [])
                {
                    var id = Convert.FromHexString(s.Id);
                    var hash = Convert.FromHexString(s.SecretHash);
                    if (id.Length != InviteCredential.IdBytes || hash.Length != 32) continue;
                    _entries[s.Id.ToUpperInvariant()] = new Entry { Id = id, SecretHash = hash, Created = s.Created, Expires = s.Expires, MaxUses = s.MaxUses, Uses = s.Uses, Revoked = s.Revoked, RequiresApproval = s.RequiresApproval };
                }
            }
        }
        catch (Exception e) when (e is JsonException or FormatException) { }
    }
}

/// <summary>Os membros da rede (no host): quem entrou, quem espera aprovação, quem foi revogado, e o endereço de cada um.</summary>
public sealed class MemberBook
{
    private readonly Dictionary<string, Member> _members = new(StringComparer.Ordinal);
    private readonly object _gate = new();

    public MemberBook(LeaseTable leases)
    {
        Leases = leases;
    }

    public LeaseTable Leases { get; }

    public event Action? Changed;

    public Member? Find(ReadOnlySpan<byte> publicKey)
    {
        var id = Fingerprint.Id(publicKey);
        lock (_gate) return _members.TryGetValue(id, out var member) ? member : null;
    }

    public Member? FindByAddress(uint address)
    {
        lock (_gate) return _members.Values.FirstOrDefault(m => m.State == MemberState.Active && m.Lease == address);
    }

    public IReadOnlyList<Member> List()
    {
        lock (_gate) return _members.Values.OrderBy(m => m.FirstSeen).ToList();
    }

    public int ActiveOrPending { get { lock (_gate) return _members.Values.Count(m => m.State != MemberState.Revoked); } }

    /// <summary>Registra um dispositivo novo (convite já conferido). Ativo na hora ou esperando aprovação. null se a rede está cheia.</summary>
    public Member? Admit(byte[] publicKey, string name, bool needsApproval, DateTimeOffset now)
    {
        var id = Fingerprint.Id(publicKey);
        Member member;
        lock (_gate)
        {
            if (_members.TryGetValue(id, out var existing)) return existing;
            if (ActiveOrPending >= Leases.MaxMembers) return null;
            member = new Member { Id = id, PublicKey = publicKey, Name = name, State = needsApproval ? MemberState.Pending : MemberState.Active, FirstSeen = now, LastSeen = now };
            if (!needsApproval)
            {
                if (Leases.Lease(id) is not { } lease) return null;
                member.Lease = lease;
            }
            _members[id] = member;
        }
        Changed?.Invoke();
        return member;
    }

    public bool Approve(string id)
    {
        lock (_gate)
        {
            if (!_members.TryGetValue(id, out var member) || member.State != MemberState.Pending) return false;
            if (Leases.Lease(id) is not { } lease) return false;
            member.Lease = lease;
            member.State = MemberState.Active;
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Recusa um pedido pendente (some da lista, sem guardar nada do aparelho).</summary>
    public bool Decline(string id)
    {
        bool removed;
        lock (_gate) removed = _members.TryGetValue(id, out var member) && member.State == MemberState.Pending && _members.Remove(id);
        if (removed) Changed?.Invoke();
        return removed;
    }

    /// <summary>Revoga o dispositivo: a chave fica registrada como revogada (não volta com o mesmo convite) e o endereço é liberado.</summary>
    public bool Revoke(string id)
    {
        lock (_gate)
        {
            if (!_members.TryGetValue(id, out var member) || member.State == MemberState.Revoked) return false;
            member.State = MemberState.Revoked;
            member.Lease = 0;
            Leases.Release(id);
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Tira de vez da lista (inclusive os revogados), para a pessoa poder convidar o mesmo aparelho de novo.</summary>
    public bool Forget(string id)
    {
        bool removed;
        lock (_gate)
        {
            removed = _members.Remove(id, out _);
            if (removed) Leases.Release(id);
        }
        if (removed) Changed?.Invoke();
        return removed;
    }

    public bool SetPermissions(string id, MemberPermissions permissions)
    {
        lock (_gate)
        {
            if (!_members.TryGetValue(id, out var member)) return false;
            member.Permissions = permissions;
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Pedidos que ninguém aprovou há tempo demais somem.</summary>
    public int PurgePending(DateTimeOffset now, TimeSpan maxAge)
    {
        List<string> expired;
        lock (_gate)
        {
            expired = _members.Values.Where(m => m.State == MemberState.Pending && now - m.LastSeen > maxAge).Select(m => m.Id).ToList();
            foreach (var id in expired) _members.Remove(id);
        }
        if (expired.Count > 0) Changed?.Invoke();
        return expired.Count;
    }

    private sealed record Saved(string Id, string PublicKey, string Name, MemberState State, uint Lease, MemberPermissions Permissions, DateTimeOffset FirstSeen, DateTimeOffset LastSeen);

    /// <summary>Estado não secreto para guardar em disco (chaves públicas, nomes e endereços).</summary>
    public string Save()
    {
        lock (_gate)
            return JsonSerializer.Serialize(_members.Values.Select(m => new Saved(m.Id, Convert.ToBase64String(m.PublicKey), m.Name, m.State, m.Lease, m.Permissions, m.FirstSeen, m.LastSeen)));
    }

    public void Load(string? json)
    {
        if (string.IsNullOrWhiteSpace(json) || json.Length > 500_000) return;
        try
        {
            var items = JsonSerializer.Deserialize<List<Saved>>(json, new JsonSerializerOptions { MaxDepth = 8 });
            lock (_gate)
            {
                foreach (var s in items?.Take(256) ?? [])
                {
                    var key = Convert.FromBase64String(s.PublicKey);
                    if (key.Length != 65 || key[0] != 0x04 || Fingerprint.Id(key) != s.Id) continue;
                    var member = new Member { Id = s.Id, PublicKey = key, Name = HandshakeCodec.CleanName(s.Name), State = s.State, Permissions = s.Permissions, FirstSeen = s.FirstSeen, LastSeen = s.LastSeen };
                    if (s.State == MemberState.Active && !Leases.Restore(s.Id, s.Lease)) continue;
                    member.Lease = s.State == MemberState.Active ? s.Lease : 0;
                    _members[s.Id] = member;
                }
            }
        }
        catch (Exception e) when (e is JsonException or FormatException) { }
    }
}
