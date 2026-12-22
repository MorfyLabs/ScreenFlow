using System.Buffers.Binary;
using System.Text;

namespace ScreenFlow.Core.Room;

/// <summary>Um voto numa enquete de expulsão: a chave de assinatura de quem votou e a assinatura do voto.</summary>
public sealed record KickVote(bool Yes, byte[] Key, byte[] Signature);

/// <summary>Uma enquete de expulsão aberta neste PC (as regras estão em <see cref="KickPolls"/>).</summary>
public sealed class KickPoll
{
    private readonly Dictionary<Guid, KickVote> _votes = [];

    public KickPoll(Guid id, Guid target, Guid initiator, long started, int eligible, DateTimeOffset opened)
    {
        Id = id;
        Target = target;
        Initiator = initiator;
        Started = started;
        Eligible = Math.Clamp(eligible, 0, byte.MaxValue);
        Opened = opened;
    }

    public Guid Id { get; }
    public Guid Target { get; }
    public Guid Initiator { get; }
    /// <summary>Quando a enquete foi aberta (ms desde 1970, no relógio de quem abriu): entra na assinatura dos votos.</summary>
    public long Started { get; }
    public int Eligible { get; }
    /// <summary>Quando esta enquete apareceu neste PC (o prazo conta daqui).</summary>
    public DateTimeOffset Opened { get; }
    public bool Resolved { get; set; }

    public int Required => KickPolls.Required(Eligible);
    public int Yes { get { lock (_votes) return _votes.Values.Count(v => v.Yes); } }
    public int No { get { lock (_votes) return _votes.Values.Count(v => !v.Yes); } }
    public bool Passed => Yes >= Required;
    public bool IsOpen(DateTimeOffset now) => !Resolved && now - Opened < KickPolls.Window;

    public bool HasVoted(Guid voter) { lock (_votes) return _votes.ContainsKey(voter); }

    public KickVote? VoteOf(Guid voter) { lock (_votes) return _votes.GetValueOrDefault(voter); }

    internal bool Add(Guid voter, KickVote vote)
    {
        lock (_votes) return _votes.TryAdd(voter, vote);
    }

    /// <summary>Os votos "sim" (quem abriu primeiro).</summary>
    public IReadOnlyList<(Guid Voter, KickVote Vote)> YesVotes()
    {
        lock (_votes) return _votes.Where(p => p.Value.Yes).Select(p => (p.Key, p.Value)).OrderByDescending(p => p.Key == Initiator).ThenBy(p => p.Key).ToList();
    }
}

/// <summary>
/// (1.6.0) A enquete para expulsar alguém de um servidor. Quem abre precisa de <see cref="SpacePermission.StartKickPoll"/>,
/// quem vota de <see cref="SpacePermission.VoteKick"/>. Cada voto é assinado com a chave do servidor da pessoa (a mesma dos
/// cargos). Passando de metade das pessoas que podiam votar (no mínimo 2 votos), quem abriu assina a expulsão (por
/// <see cref="Duration"/>) e anexa os votos como prova; todo PC confere a prova com <see cref="CreateValidator"/>.
/// </summary>
/// <remarks>
/// Limite honesto: o servidor é uma sala com chave compartilhada, e a identidade de cada pessoa é só o id que ela diz ter.
/// Quem sabe a chave do servidor poderia inventar ids e chaves para votar mais de uma vez; a enquete protege de acidente e
/// de gente que só tem o poder de um voto, não de quem ataca de dentro. O dono nunca pode ser expulso por enquete.
/// </remarks>
public static class KickPolls
{
    /// <summary>Quanto tempo a enquete fica aberta para votar.</summary>
    public static readonly TimeSpan Window = TimeSpan.FromMinutes(2);

    /// <summary>Quanto tempo depois de aberta a expulsão ainda pode ser assinada (e valer como prova).</summary>
    public static readonly TimeSpan SignWindow = TimeSpan.FromMinutes(10);

    /// <summary>Por quanto tempo a pessoa fica fora.</summary>
    public static readonly TimeSpan Duration = TimeSpan.FromHours(1);

    /// <summary>Menos que isso de pessoas votando e não vale abrir enquete.</summary>
    public const int MinEligible = 3;

    /// <summary>Quantos votos cabem na prova (cada um tem 144 bytes e a prova tem no máximo 900).</summary>
    public const int MaxProofVotes = 6;

    /// <summary>Limite de eleitores para que a maioria real caiba na prova assinada (6 de 11).</summary>
    public const int MaxEligibleVoters = MaxProofVotes * 2 - 1;

    /// <summary>Quanto tempo uma pessoa espera para abrir outra enquete.</summary>
    public static readonly TimeSpan Cooldown = TimeSpan.FromMinutes(5);

    private const int CompactKeyBytes = SpaceSigner.PublicKeyBytes - 1;
    private const int VoteBytes = 16 + CompactKeyBytes + SpaceSigner.SignatureBytes;
    private const int ProofHeaderBytes = 2 + 16 + 8 + 1 + 1;

    /// <summary>Maioria absoluta. Enquetes com eleitorado maior que a prova comporta são recusadas.</summary>
    public static int Required(int eligible) => eligible > MaxEligibleVoters ? int.MaxValue : Math.Max(2, eligible / 2 + 1);

    /// <summary>O texto que cada voto assina (preso à etiqueta do servidor, à enquete, a quem vota e ao voto).</summary>
    public static byte[] VoteData(ReadOnlySpan<byte> tag, Guid pollId, Guid target, long started, Guid voter, bool yes)
    {
        var data = new byte[7 + tag.Length + 16 + 16 + 8 + 16 + 1];
        "SFPOLL1"u8.CopyTo(data);
        var offset = 7;
        tag.CopyTo(data.AsSpan(offset)); offset += tag.Length;
        pollId.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        target.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(offset), started); offset += 8;
        voter.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        data[offset] = (byte)(yes ? 1 : 0);
        return data;
    }

    public static KickVote SignVote(SpaceSigner signer, ReadOnlySpan<byte> tag, KickPoll poll, Guid voter, bool yes)
        => new(yes, signer.PublicKey, signer.Sign(VoteData(tag, poll.Id, poll.Target, poll.Started, voter, yes)));

    public static bool VerifyVote(ReadOnlySpan<byte> tag, KickPoll poll, Guid voter, KickVote vote)
        => SpaceSigner.Verify(vote.Key, VoteData(tag, poll.Id, poll.Target, poll.Started, voter, vote.Yes), vote.Signature);

    /// <summary>O que quem abre assina: servidor, id da enquete, alvo, autor, horário e número de pessoas elegíveis.</summary>
    public static byte[] StartData(ReadOnlySpan<byte> tag, Guid pollId, Guid target, long started, int eligible, Guid initiator)
    {
        var data = new byte[12 + tag.Length + 16 + 16 + 16 + 8 + 1];
        "SFPOLLSTART1"u8.CopyTo(data);
        var offset = 12;
        tag.CopyTo(data.AsSpan(offset)); offset += tag.Length;
        pollId.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        target.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        initiator.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(offset), started); offset += 8;
        data[offset] = (byte)Math.Clamp(eligible, 0, byte.MaxValue);
        return data;
    }

    /// <summary>Confere a abertura assinada e prova que o autor pode iniciar a enquete neste servidor.</summary>
    public static bool VerifyStart(ReadOnlySpan<byte> tag, SpaceGovernanceState state, Guid initiator, PollStartNotice start)
    {
        if (start.PollId == Guid.Empty || start.Target == Guid.Empty || start.Signature.Length != SpaceSigner.SignatureBytes
            || start.Eligible < MinEligible || start.Eligible > MaxEligibleVoters || start.Eligible != EligibleVoterCount(state, start.Target)
            || !CanStart(state, initiator, start.Target)) return false;
        if (state.KeyOf(initiator) is not { } key) return false;
        return SpaceSigner.Verify(key, StartData(tag, start.PollId, start.Target, start.Started, start.Eligible, initiator), start.Signature);
    }

    /// <summary>A quantidade determinística de membros cadastrados que podem votar (inclui o dono, exclui o alvo).</summary>
    public static int EligibleVoterCount(SpaceGovernanceState state, Guid target)
    {
        var count = state.Members.Keys.Count(member => CanVote(state, member, target));
        if (state.Charter is { } charter && CanVote(state, charter.Owner, target)) count++;
        return count;
    }

    /// <summary>
    /// O iniciador também precisa poder votar: a prova da expulsão inclui o voto inicial assinado. (Segurança) E o alvo não
    /// pode estar acima de quem abre (como nos cargos): sem isso, alguns ids cadastrados bastariam para tirar um moderador.
    /// </summary>
    public static bool CanStart(SpaceGovernanceState state, Guid initiator, Guid target)
        => initiator != target && !state.IsOwner(target) && state.Can(initiator, SpacePermission.StartKickPoll)
            && state.RankOf(target) <= state.RankOf(initiator) && CanVote(state, initiator, target);

    /// <summary>Somente membros com chave de assinatura registrada nos cargos podem votar; IDs inventados não contam.</summary>
    public static bool CanVote(SpaceGovernanceState state, Guid voter, Guid target)
        => voter != target && state.KeyOf(voter) is not null && state.Can(voter, SpacePermission.VoteKick);

    /// <summary>A prova que acompanha a expulsão: os votos "sim" assinados (null se ainda não passou).</summary>
    public static byte[]? BuildProof(KickPoll poll)
    {
        var yes = poll.YesVotes();
        if (yes.Count < poll.Required || yes.Count == 0 || yes[0].Voter != poll.Initiator) return null;
        var count = Math.Min(yes.Count, MaxProofVotes);
        var proof = new byte[ProofHeaderBytes + count * VoteBytes];
        proof[0] = (byte)'P';
        proof[1] = (byte)'1';
        poll.Id.TryWriteBytes(proof.AsSpan(2, 16), bigEndian: true, out _);
        BinaryPrimitives.WriteInt64BigEndian(proof.AsSpan(18), poll.Started);
        proof[26] = (byte)poll.Eligible;
        proof[27] = (byte)count;
        var offset = ProofHeaderBytes;
        for (var i = 0; i < count; i++)
        {
            yes[i].Voter.TryWriteBytes(proof.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
            yes[i].Vote.Key.AsSpan(1).CopyTo(proof.AsSpan(offset)); offset += CompactKeyBytes;
            yes[i].Vote.Signature.CopyTo(proof, offset); offset += SpaceSigner.SignatureBytes;
        }
        return proof;
    }

    /// <summary>Monta e assina a expulsão por enquete (null se a enquete não passou).</summary>
    public static GovernanceEntry? BuildEntry(ReadOnlySpan<byte> tag, SpaceSigner signer, KickPoll poll, DateTimeOffset now)
    {
        if (BuildProof(poll) is not { } proof) return null;
        var version = Math.Max(now.ToUnixTimeMilliseconds(), poll.Started);
        var until = version + (long)Duration.TotalMilliseconds;
        var payload = GovernancePayload.Sanction(new SpaceSanction(until, "Enquete de expulsão", proof));
        return GovernanceEntry.Create(tag, signer, GovernanceKind.Sanction, poll.Target.ToString("N"), version, poll.Initiator, payload);
    }

    /// <summary>
    /// A regra que todo PC usa para aceitar uma expulsão por enquete (determinística: só olha o registro, a expulsão e os
    /// cargos): a prova tem votos assinados suficientes de quem pode votar, e quem abriu pode abrir e assinou o registro.
    /// </summary>
    public static Func<GovernanceEntry, SpaceSanction, SpaceGovernanceState, bool> CreateValidator(byte[] tag)
        => (entry, sanction, state) => Validate(tag, entry, sanction, state);

    public static bool Validate(ReadOnlySpan<byte> tag, GovernanceEntry entry, SpaceSanction sanction, SpaceGovernanceState state)
    {
        if (entry.Kind != GovernanceKind.Sanction || entry.Target is not { } target) return false;
        // (1.8.3) Expulsão que veio de uma enquete de administração: outro formato de prova.
        if (sanction.Proof.Length > 0 && sanction.Proof[0] == 'A') return AdminPollEntries.ValidateKick(tag, entry, sanction, state);
        if (sanction.Lifted || sanction.IsPermanent || state.IsOwner(target) || entry.Author == target) return false;
        var length = sanction.Until - entry.Version;
        if (length <= 0 || length > (long)Duration.TotalMilliseconds + 1000) return false;
        var proof = sanction.Proof;
        if (proof.Length < ProofHeaderBytes || proof[0] != 'P' || proof[1] != '1') return false;
        var pollId = new Guid(proof.AsSpan(2, 16), bigEndian: true);
        var started = BinaryPrimitives.ReadInt64BigEndian(proof.AsSpan(18));
        int eligible = proof[26], count = proof[27];
        if (pollId == Guid.Empty || count == 0 || count > MaxProofVotes || proof.Length != ProofHeaderBytes + count * VoteBytes) return false;
        if (eligible < MinEligible || eligible > MaxEligibleVoters || eligible != EligibleVoterCount(state, target) || count < Required(eligible)) return false;
        if (entry.Version < started || entry.Version - started > (long)SignWindow.TotalMilliseconds) return false;
        var fake = new KickPoll(pollId, target, entry.Author, started, eligible, DateTimeOffset.UnixEpoch);
        var seen = new HashSet<Guid>();
        byte[]? authorKey = null;
        var offset = ProofHeaderBytes;
        for (var i = 0; i < count; i++, offset += VoteBytes)
        {
            var voter = new Guid(proof.AsSpan(offset, 16), bigEndian: true);
            var key = new byte[SpaceSigner.PublicKeyBytes];
            key[0] = 0x04;
            proof.AsSpan(offset + 16, CompactKeyBytes).CopyTo(key.AsSpan(1));
            var vote = new KickVote(true, key, proof.AsSpan(offset + 16 + CompactKeyBytes, SpaceSigner.SignatureBytes).ToArray());
            if (voter == Guid.Empty || !seen.Add(voter) || !CanVote(state, voter, target) || !SpaceSigner.IsValidPublicKey(key)) return false;
            // Voto sem chave previamente registrada para esse id é inválido (impede inventar usuários e chaves). 
            if (state.KeyOf(voter) is not { } known || !known.AsSpan().SequenceEqual(key)) return false;
            if (!VerifyVote(tag, fake, voter, vote)) return false;
            if (voter == entry.Author) authorKey = key;
        }
        // Quem abriu é um dos votos, pode abrir enquetes e assinou o registro.
        return authorKey is not null && CanStart(state, entry.Author, target) && entry.VerifyWith(tag, authorKey);
    }
}

/// <summary>
/// As enquetes de expulsão em andamento num servidor (só guarda e confere; quem manda pacotes e mostra na tela é o
/// app). Seguro para várias threads.
/// </summary>
public sealed class KickPollBook
{
    public const int MaxPolls = 8;
    private readonly object _gate = new();
    private readonly Dictionary<Guid, KickPoll> _polls = [];
    private readonly Dictionary<Guid, DateTimeOffset> _lastStart = [];

    /// <summary>Uma enquete mudou (nova, voto novo, passou ou acabou). Chamado fora do bloqueio.</summary>
    public event Action<KickPoll>? Changed;

    public IReadOnlyList<KickPoll> Open(DateTimeOffset now)
    {
        lock (_gate) return _polls.Values.Where(p => p.IsOpen(now)).OrderBy(p => p.Opened).ToList();
    }

    public KickPoll? Find(Guid id)
    {
        lock (_gate) return _polls.GetValueOrDefault(id);
    }

    /// <summary>Registra a enquete que alguém abriu. Null: não vale (sem permissão, alvo inválido, repetida, abertas demais).</summary>
    public KickPoll? Start(SpaceGovernanceState state, Guid initiator, Guid pollId, Guid target, long started, int eligible, DateTimeOffset now)
    {
        if (!KickPolls.CanStart(state, initiator, target) || eligible < KickPolls.MinEligible
            || eligible > KickPolls.MaxEligibleVoters || eligible != KickPolls.EligibleVoterCount(state, target) || pollId == Guid.Empty) return null;
        if ((DateTimeOffset.FromUnixTimeMilliseconds(Math.Clamp(started, 0, 253402300799999)) - now).Duration() > TimeSpan.FromMinutes(2)) return null;
        KickPoll poll;
        lock (_gate)
        {
            foreach (var old in _polls.Where(p => !p.Value.IsOpen(now) && now - p.Value.Opened > TimeSpan.FromMinutes(30)).Select(p => p.Key).ToList()) _polls.Remove(old);
            if (_polls.ContainsKey(pollId) || _polls.Count >= MaxPolls) return null;
            if (_polls.Values.Any(p => p.Target == target && p.IsOpen(now))) return null;
            if (_lastStart.TryGetValue(initiator, out var last) && now - last < KickPolls.Cooldown) return null;
            _lastStart[initiator] = now;
            poll = new KickPoll(pollId, target, initiator, started, eligible, now);
            _polls[pollId] = poll;
        }
        Changed?.Invoke(poll);
        return poll;
    }

    /// <summary>Soma um voto conferido (assinatura, permissão e chave). false: não valeu (repetido, fechada, sem permissão...).</summary>
    public bool Vote(SpaceGovernanceState state, ReadOnlySpan<byte> tag, Guid pollId, Guid voter, long started, bool yes, byte[] key, byte[] signature, DateTimeOffset now)
    {
        KickPoll? poll;
        lock (_gate) poll = _polls.GetValueOrDefault(pollId);
        if (poll is null || !poll.IsOpen(now) || poll.Started != started || !KickPolls.CanVote(state, voter, poll.Target)) return false;
        if (!SpaceSigner.IsValidPublicKey(key) || state.KeyOf(voter) is not { } known || !known.AsSpan().SequenceEqual(key)) return false;
        var vote = new KickVote(yes, key, signature);
        if (!KickPolls.VerifyVote(tag, poll, voter, vote) || !poll.Add(voter, vote)) return false;
        Changed?.Invoke(poll);
        return true;
    }

    /// <summary>Marca a enquete como encerrada (passou e a expulsão foi assinada).</summary>
    public void Resolve(KickPoll poll)
    {
        poll.Resolved = true;
        Changed?.Invoke(poll);
    }
}
