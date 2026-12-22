using System.Collections.Concurrent;
using System.Net;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Infrastructure.Room;

/// <summary>
/// (1.6.0) O que o chat faz além de mandar mensagens: "fulano está digitando/gravando", excluir mensagens (as suas, ou as
/// dos outros com a permissão de apagar mensagens do servidor) e a enquete para expulsar alguém de um servidor.
/// </summary>
public sealed partial class NetworkRoom
{
    private static readonly TimeSpan DeleteRepeatInterval = TimeSpan.FromMilliseconds(700);
    private const int DeleteRepeats = 3;
    /// <summary>(1.7.0) Uma reação vale até 5 minutos depois de assinada (relógios um pouco fora também passam).</summary>
    private static readonly TimeSpan ReactionMaxAge = TimeSpan.FromMinutes(5);

    private readonly RateLimiter<Guid> _controlLimit = new(burst: 30, perSecond: 6);
    private readonly TypingSender _typingSender = new();
    private readonly ConcurrentQueue<(byte[] Packet, int Left, DateTimeOffset At)> _repeats = new();

    /// <summary>Quem está digitando ou gravando áudio agora (de todos os canais).</summary>
    public TypingTracker Typing { get; } = new();

    /// <summary>Quem está digitando mudou, ou um aviso venceu (chamado fora da thread da interface).</summary>
    public event Action? TypingChanged;

    /// <summary>Uma mensagem foi excluída por alguém (autor e id). Chamado fora da thread da interface.</summary>
    public event Action<Guid, ulong>? MessageDeleted;

    /// <summary>(1.7.0) Alguém reagiu a uma mensagem (autor e id). Chamado fora da thread da interface.</summary>
    public event Action<Guid, ulong>? ReactionsChanged;

    /// <summary>(1.7.0) As reações às mensagens (só na memória; não voltam para quem entra depois).</summary>
    public ReactionBook Reactions { get; } = new();

    /// <summary>As mensagens que esta sala guarda agora (de todos os canais).</summary>
    public IReadOnlyList<RoomChatMessage> ChatMessages => _history.All();

    /// <summary>As enquetes de expulsão deste servidor.</summary>
    public KickPollBook Polls { get; } = new();

    /// <summary>Identidade que assina as exclusões e os avisos de controle deste PC.</summary>
    public SpaceSigner? ControlSigner { get; set; }

    /// <summary>Chave pública já fixada para um membro conhecido deste servidor (null em salas comuns).</summary>
    public Func<Guid, byte[]?>? KnownMemberKey { get; init; }

    /// <summary>A chave com que este PC assina os votos das enquetes (a mesma dos cargos). Null: não vota.</summary>
    public SpaceSigner? PollSigner { get; set; }

    // ───────────────────────── Digitando ─────────────────────────

    /// <summary>
    /// Avisa a sala que você está digitando ou gravando no canal (ou parou, com <see cref="ChatActivity.None"/>). Pode ser
    /// chamado a cada tecla: só manda quando muda e de poucos em poucos segundos.
    /// </summary>
    public void SetActivity(ChatActivity activity, string? channel)
    {
        var now = DateTimeOffset.UtcNow;
        // Ao parar, avisa no canal em que estava (o aviso antigo some sozinho se este se perder).
        var target = activity == ChatActivity.None ? _typingSender.LastChannel : channel;
        if (!_typingSender.ShouldSend(activity, channel, now)) return;
        var packet = RoomPacket.ChatControl(SelfId, new TypingNotice(activity, target));
        SendToMany(packet, _peers.All().Where(p => RoomChannels.IsDefaultText(target) || p.Presence.SupportsChannels).ToList());
    }

    private void StoppedTyping()
    {
        if (_typingSender.Last != ChatActivity.None) SetActivity(ChatActivity.None, null);
    }

    // ───────────────────────── Excluir ─────────────────────────

    /// <summary>
    /// Exclui a mensagem para todo mundo: as suas sempre; as dos outros só com <see cref="SpacePermission.ManageMessages"/>
    /// no servidor (e nunca as do dono). Devolve por que não deu, ou null.
    /// </summary>
    public string? DeleteMessage(Guid author, ulong messageId)
    {
        if (!CanDelete(SelfId, author)) return "Você não pode excluir esta mensagem.";
        if (ControlSigner is not { } signer) return "A identidade de assinatura ainda não está disponível.";
        var pending = _outbox.IsPending(author, messageId);
        var removed = RemoveMessage(author, messageId);
        if (!removed && !pending) return "Esta mensagem já não está no histórico.";
        _outbox.Cancel(author, messageId);
        Reactions.Forget(author, messageId);
        var signature = signer.Sign(ChatControlSigning.DeleteStatement(SelfId, author, messageId));
        var packet = RoomPacket.ChatControl(SelfId, new DeleteNotice(author, messageId, signature));
        SendToMany(packet, _peers.All().ToList());
        // O pacote pode se perder (UDP): repete mais algumas vezes.
        _repeats.Enqueue((packet, DeleteRepeats - 1, DateTimeOffset.UtcNow + DeleteRepeatInterval));
        MessageDeleted?.Invoke(author, messageId);
        return null;
    }

    /// <summary>A mensagem ainda está sendo entregue a alguém (dá para cancelar o envio).</summary>
    public bool IsDelivering(Guid author, ulong messageId) => _outbox.IsPending(author, messageId);

    /// <summary><paramref name="actor"/> pode excluir a mensagem de <paramref name="author"/>.</summary>
    public bool CanDelete(Guid actor, Guid author)
    {
        if (actor == author) return true;
        if (Governance is not { } governance) return false;
        var state = governance.State;
        // Quem tem o poder apaga a mensagem de qualquer um, menos a do dono (que só o dono apaga).
        return state.Can(actor, SpacePermission.ManageMessages) && (!state.IsOwner(author) || state.IsOwner(actor));
    }

    private bool RemoveMessage(Guid author, ulong messageId) => _history.Remove(author, messageId) is not null;

    // ───────────────────────── Reações ─────────────────────────

    /// <summary>
    /// Reage à mensagem com o emoji de número <paramref name="emoji"/> (de <see cref="ChatReactionSet"/>), ou tira a reação se
    /// já era sua. Devolve por que não deu, ou null.
    /// </summary>
    public string? ToggleReaction(Guid author, ulong messageId, int emoji)
    {
        if (!ChatReactionSet.IsValid(emoji)) return "Esta reação não existe.";
        if (ControlSigner is not { } signer) return "A identidade de assinatura ainda não está disponível.";
        if (!_history.Contains(author, messageId)) return "Esta mensagem já não está no histórico.";
        var add = !Reactions.Has(author, messageId, emoji, SelfId);
        // A hora vai assinada e sempre cresce: quem recebe ignora um pacote igual ou mais velho (repetido por alguém).
        var time = Math.Max(DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(), Reactions.LastStamp(author, messageId, emoji, SelfId) + 1);
        if (!Reactions.Set(author, messageId, emoji, SelfId, add, time)) return "Esta mensagem já tem reações demais deste tipo.";
        var signature = signer.Sign(ChatControlSigning.ReactionStatement(SelfId, author, messageId, (byte)emoji, add, time));
        SendToMany(RoomPacket.ChatControl(SelfId, new ReactionNotice(author, messageId, (byte)emoji, add, time, signature)), _peers.All().ToList());
        ReactionsChanged?.Invoke(author, messageId);
        return null;
    }

    // ───────────────────────── Enquete de expulsão ─────────────────────────

    /// <summary>Quantos membros cadastrados e com permissão podem votar (contagem igual em todos os PCs).</summary>
    public int PollEligible(Guid target)
        => Governance is { } governance ? KickPolls.EligibleVoterCount(governance.State, target) : 0;

    /// <summary>Abre uma enquete para expulsar <paramref name="target"/> (e já vota "sim"). Devolve por que não deu, ou null.</summary>
    public string? StartKickPoll(Guid target)
    {
        if (Governance is not { } governance || PollSigner is not { } signer) return "As enquetes só existem nos servidores.";
        var now = DateTimeOffset.UtcNow;
        var state = governance.State;
        if (!KickPolls.CanStart(state, SelfId, target)) return "Você não pode abrir uma enquete contra esta pessoa.";
        var eligible = PollEligible(target);
        if (eligible < KickPolls.MinEligible) return $"Precisa de pelo menos {KickPolls.MinEligible} pessoas que possam votar (sem contar quem seria expulso).";
        if (eligible > KickPolls.MaxEligibleVoters)
            return $"A enquete exige maioria comprovável e suporta até {KickPolls.MaxEligibleVoters} eleitores. Neste servidor, use a permissão Expulsar.";
        if (state.KeyOf(SelfId) is not { } registered || !registered.AsSpan().SequenceEqual(signer.PublicKey))
            return "Sua chave ainda não está cadastrada nos cargos do servidor.";
        var id = Guid.NewGuid();
        var started = now.ToUnixTimeMilliseconds();
        var signature = signer.Sign(KickPolls.StartData(governance.Tag, id, target, started, eligible, SelfId));
        if (Polls.Start(state, SelfId, id, target, started, eligible, now) is not { } poll)
            return "Já existe uma enquete contra esta pessoa, ou você abriu outra há pouco (espere uns minutos).";
        SendToMany(RoomPacket.ChatControl(SelfId, new PollStartNotice(id, target, started, eligible, signature)), _peers.All().ToList());
        CastVote(poll, yes: true);
        return null;
    }

    /// <summary>Vota numa enquete aberta. Devolve por que não deu, ou null.</summary>
    public string? VotePoll(Guid pollId, bool yes)
    {
        if (Polls.Find(pollId) is not { } poll || !poll.IsOpen(DateTimeOffset.UtcNow)) return "Esta enquete já acabou.";
        if (poll.HasVoted(SelfId)) return "Você já votou.";
        if (Governance is not { } governance || !KickPolls.CanVote(governance.State, SelfId, poll.Target)) return "Você não pode votar nesta enquete.";
        return CastVote(poll, yes) ? null : "Não deu para registrar o voto.";
    }

    private bool CastVote(KickPoll poll, bool yes)
    {
        if (Governance is not { } governance || PollSigner is not { } signer) return false;
        var now = DateTimeOffset.UtcNow;
        var vote = KickPolls.SignVote(signer, governance.Tag, poll, SelfId, yes);
        if (!Polls.Vote(governance.State, governance.Tag, poll.Id, SelfId, poll.Started, yes, vote.Key, vote.Signature, now)) return false;
        SendToMany(RoomPacket.ChatControl(SelfId, new PollVoteNotice(poll.Id, poll.Target, poll.Started, yes, vote.Key, vote.Signature)), _peers.All().ToList());
        FinishPoll(poll, now);
        return true;
    }

    /// <summary>Se a enquete é sua e já passou, assina a expulsão com os votos como prova e manda para todos.</summary>
    private void FinishPoll(KickPoll poll, DateTimeOffset now)
    {
        if (poll.Initiator != SelfId || poll.Resolved || !poll.Passed || Governance is not { } governance || PollSigner is not { } signer) return;
        if (KickPolls.BuildEntry(governance.Tag, signer, poll, now) is not { } entry) return;
        if (governance.Merge([entry], now) == 0)
        {
            Log.Warn("Enquete de expulsão: os cargos não aceitaram a expulsão.");
            return;
        }
        PublishGovernance([entry]);
        Polls.Resolve(poll);
        Log.Info($"Enquete de expulsão: {poll.Target:N} saiu do servidor por {poll.Yes} votos.");
    }

    // ───────────────────────── Enquetes de administração (1.8.3) ─────────────────────────

    /// <summary>As enquetes de administração em andamento neste servidor.</summary>
    public AdminPollBook AdminBook { get; } = new();

    /// <summary>Quantas pessoas podem votar nesta enquete (conta igual em todos os PCs).</summary>
    public int AdminEligible(AdminActionSpec spec)
        => Governance is { } governance ? AdminPolls.EligibleVoterCount(governance.State, spec) : 0;

    /// <summary>Abre uma enquete de administração (e já vota "sim"). Devolve por que não deu, ou null.</summary>
    public string? StartAdminPoll(AdminActionSpec spec, string text = "")
    {
        if (Governance is not { } governance || PollSigner is not { } signer) return "As enquetes só existem nos servidores.";
        var now = DateTimeOffset.UtcNow;
        var state = governance.State;
        if ((AdminPolls.CanStart(state, SelfId, spec) ?? AdminPolls.CheckText(state, spec, text)) is { } refused) return refused;
        if (state.KeyOf(SelfId) is not { } registered || !registered.AsSpan().SequenceEqual(signer.PublicKey))
            return "Sua chave ainda não está cadastrada nos cargos do servidor.";
        var eligible = AdminEligible(spec);
        var id = Guid.NewGuid();
        var started = now.ToUnixTimeMilliseconds();
        var startSignature = signer.Sign(AdminPolls.StartData(governance.Tag, id, spec, started, eligible, SelfId));
        var vote = new AdminVote(true, signer.Sign(AdminPolls.VoteData(governance.Tag, id, spec, started, SelfId, true)));
        if (AdminBook.Start(state, governance.Tag, SelfId, id, spec, started, eligible, vote, now, out var problem, text) is not { } poll) return problem;
        SendToMany(RoomPacket.ChatControl(SelfId, new AdminPollStartNotice(id, spec, started, eligible, startSignature, vote.Signature, AdminPolls.NeedsText(spec.Action) ? text.Trim() : string.Empty)), _peers.All().ToList());
        FinishAdminPoll(poll, now);
        return null;
    }

    /// <summary>Vota numa enquete de administração aberta. Devolve por que não deu, ou null.</summary>
    public string? VoteAdminPoll(Guid pollId, bool yes)
    {
        var now = DateTimeOffset.UtcNow;
        if (AdminBook.Find(pollId) is not { } poll || !poll.IsOpen(now)) return "Esta enquete já acabou.";
        if (poll.HasVoted(SelfId)) return "Você já votou.";
        if (Governance is not { } governance || PollSigner is not { } signer || !AdminPolls.CanVote(governance.State, SelfId, poll.Spec)) return "Você não pode votar nesta enquete.";
        var vote = AdminPolls.SignVote(signer, governance.Tag, poll, SelfId, yes);
        if (!AdminBook.Vote(governance.State, governance.Tag, poll.Id, SelfId, poll.Started, vote, now)) return "Não deu para registrar o voto.";
        SendToMany(RoomPacket.ChatControl(SelfId, new AdminPollVoteNotice(poll.Id, poll.Started, yes, vote.Signature)), _peers.All().ToList());
        FinishAdminPoll(poll, now);
        return null;
    }

    /// <summary>Se a enquete é sua e passou, assina o resultado (com os votos como prova) e manda para todos.</summary>
    private void FinishAdminPoll(AdminPoll poll, DateTimeOffset now)
    {
        if (poll.Initiator != SelfId || poll.Resolved || !poll.Passed || Governance is not { } governance || PollSigner is not { } signer) return;
        if (poll.Spec.Action == AdminAction.TransferOwner)
        {
            if (governance.TransferByPoll(signer, SelfId, poll, now, out var transferProblem) is null)
            {
                Log.Warn($"Enquete de troca de dono: não valeu ({transferProblem}).");
                return;
            }
            PublishCharters();
        }
        else
        {
            if (governance.ApplyPoll(signer, SelfId, poll, now, out var problem) is not { } entry)
            {
                Log.Warn($"Enquete de administração: não valeu ({problem}).");
                return;
            }
            PublishGovernance([entry]);
        }
        AdminBook.Resolve(poll);
        Log.Info($"Enquete de administração ({poll.Spec.Action}) passou: {poll.YesPoints} de {poll.TotalPoints} pontos.");
    }

    /// <summary>No fim do prazo, fecha o empate que o dono ganhou e as enquetes que não deram certo.</summary>
    private void AdminPollTick(DateTimeOffset now)
    {
        foreach (var poll in AdminBook.All)
            if (!poll.Resolved && poll.Initiator == SelfId && poll.Passed) FinishAdminPoll(poll, now);
    }

    // ───────────────────────── Receber ─────────────────────────

    private void OnChatControl(Guid sender, ReadOnlySpan<byte> body, IPEndPoint from, DateTimeOffset now)
    {
        if (_peers.Touch(sender, from, now) is not { } peer || !_controlLimit.TryTake(sender, now)) return;
        if (!RoomPacket.TryReadChatControl(body, out var message)) return;
        switch (message)
        {
            case TypingNotice typing:
                if (Typing.Update(sender, peer.Presence.Name, typing.Activity, typing.Channel, now)) TypingChanged?.Invoke();
                break;
            case DeleteNotice delete:
                if (SpaceSigner.DecodePublicKey(peer.Presence.SigningKey) is not { } publicKey) return;
                if (Governance is { } deleteGovernance)
                {
                    if (KnownMemberKey?.Invoke(sender) is not { } pinned || !pinned.AsSpan().SequenceEqual(publicKey)) return;
                    if (sender != delete.Author
                        && (deleteGovernance.State.KeyOf(sender) is not { } registered || !registered.AsSpan().SequenceEqual(publicKey))) return;
                }
                if (!SpaceSigner.Verify(publicKey, ChatControlSigning.DeleteStatement(sender, delete.Author, delete.MessageId), delete.Signature)) return;
                if (!CanDelete(sender, delete.Author)) return;
                RemoveMessage(delete.Author, delete.MessageId);
                _outbox.Cancel(delete.Author, delete.MessageId);
                MessageDeleted?.Invoke(delete.Author, delete.MessageId);
                break;
            case ReactionNotice reaction:
                // (1.7.0) Assinada por quem reagiu (com a chave fixada do membro, nos servidores), recente e numa mensagem que existe.
                if (SpaceSigner.DecodePublicKey(peer.Presence.SigningKey) is not { } reactorKey) return;
                if (Governance is not null && (KnownMemberKey?.Invoke(sender) is not { } pinnedKey || !pinnedKey.AsSpan().SequenceEqual(reactorKey))) return;
                if (Math.Abs(now.ToUnixTimeMilliseconds() - reaction.Time) > (long)ReactionMaxAge.TotalMilliseconds) return;
                if (!_history.Contains(reaction.Author, reaction.MessageId)) return;
                if (!SpaceSigner.Verify(reactorKey, ChatControlSigning.ReactionStatement(sender, reaction.Author, reaction.MessageId, reaction.Emoji, reaction.Add, reaction.Time),
                        reaction.Signature)) return;
                if (Reactions.Set(reaction.Author, reaction.MessageId, reaction.Emoji, sender, reaction.Add, reaction.Time))
                    ReactionsChanged?.Invoke(reaction.Author, reaction.MessageId);
                break;
            case StageHandNotice hand:
                OnStageHand(sender, peer, hand, now);
                break;
            case PingNotice ping:
                OnPing(peer, ping);
                break;
            case StageGrantNotice grant:
                OnStageGrant(sender, peer, grant, now);
                break;
            case AdminPollStartNotice adminStart when Governance is { } adminGovernance:
            {
                if (!AdminPolls.VerifyStart(adminGovernance.Tag, adminGovernance.State, sender, adminStart.PollId, adminStart.Spec, adminStart.Started, adminStart.Eligible, adminStart.StartSignature, adminStart.Text)) return;
                AdminBook.Start(adminGovernance.State, adminGovernance.Tag, sender, adminStart.PollId, adminStart.Spec, adminStart.Started, adminStart.Eligible,
                    new AdminVote(true, adminStart.VoteSignature), now, out _, adminStart.Text);
                break;
            }
            case AdminPollVoteNotice adminVote when Governance is { } adminGovernance:
                if (AdminBook.Vote(adminGovernance.State, adminGovernance.Tag, adminVote.PollId, sender, adminVote.Started, new AdminVote(adminVote.Yes, adminVote.Signature), now)
                    && AdminBook.Find(adminVote.PollId) is { } adminPoll)
                    FinishAdminPoll(adminPoll, now);
                break;
            case PollStartNotice start when Governance is { } governance:
                if (!KickPolls.VerifyStart(governance.Tag, governance.State, sender, start)) return;
                Polls.Start(governance.State, sender, start.PollId, start.Target, start.Started, start.Eligible, now);
                break;
            case PollVoteNotice vote when Governance is { } governance:
                if (Polls.Vote(governance.State, governance.Tag, vote.PollId, sender, vote.Started, vote.Yes, vote.Key, vote.Signature, now)
                    && Polls.Find(vote.PollId) is { } poll)
                    FinishPoll(poll, now);
                break;
        }
    }

    /// <summary>A cada 100 ms: repete as exclusões e tira os avisos de "digitando" vencidos.</summary>
    private void ChatControlTick(DateTimeOffset now)
    {
        var due = _repeats.Count;
        for (var i = 0; i < due && _repeats.TryDequeue(out var item); i++)
        {
            if (now < item.At) { _repeats.Enqueue(item); continue; }
            SendToMany(item.Packet, _peers.All().ToList());
            if (item.Left > 1) _repeats.Enqueue((item.Packet, item.Left - 1, now + DeleteRepeatInterval));
        }
        if (Typing.Expire(now)) TypingChanged?.Invoke();
        StageTick(now);
        PingTick(now);
        AdminPollTick(now);
        RestrictionTick(now);
    }

    // ───────────────────────── Ping da voz (1.7.2) ─────────────────────────

    private static readonly TimeSpan PingInterval = TimeSpan.FromSeconds(2);
    /// <summary>Sem resposta por este tempo, o ping da pessoa some (a conexão com ela caiu ou ela é de uma versão antiga).</summary>
    private static readonly TimeSpan PingStale = TimeSpan.FromSeconds(8);
    private readonly ConcurrentDictionary<Guid, (double Ms, DateTimeOffset At)> _pings = new();
    private DateTimeOffset _nextPing;

    /// <summary>
    /// O tempo de ida e volta até a pessoa (ms, suavizado), medido enquanto você está numa voz; null sem medida recente.
    /// Pelo servidor ScreenFlow, inclui o caminho pelo servidor (como o ping do Discord).
    /// </summary>
    public double? PingTo(Guid peer)
        => _pings.TryGetValue(peer, out var ping) && DateTimeOffset.UtcNow - ping.At < PingStale ? ping.Ms : null;

    /// <summary>Na voz: pergunta o ping a quem está numa voz desta sala, a cada 2 s.</summary>
    private void PingTick(DateTimeOffset now)
    {
        if (now < _nextPing) return;
        _nextPing = now + PingInterval;
        if (VoiceChannel is null) return;
        var targets = _peers.All().Where(p => p.Presence.InAnyVoice).ToList();
        if (targets.Count == 0) return;
        SendToMany(RoomPacket.ChatControl(SelfId, new PingNotice(false, System.Diagnostics.Stopwatch.GetTimestamp())), targets);
    }

    private void OnPing(RoomPeer peer, PingNotice ping)
    {
        if (!ping.Reply)
        {
            // Devolve a mesma marca, só para quem perguntou (o limite de avisos por pessoa já segura quem abusar).
            SendTo(RoomPacket.ChatControl(SelfId, new PingNotice(true, ping.Stamp)), peer);
            return;
        }
        var elapsed = System.Diagnostics.Stopwatch.GetElapsedTime(ping.Stamp);
        // Só vale uma marca que este PC mandou há pouco (uma resposta velha, repetida ou inventada fica de fora).
        if (elapsed < TimeSpan.Zero || elapsed > PingStale) return;
        var ms = elapsed.TotalMilliseconds;
        _pings.AddOrUpdate(peer.Id, (ms, DateTimeOffset.UtcNow),
            (_, old) => (DateTimeOffset.UtcNow - old.At < PingStale ? old.Ms * 0.6 + ms * 0.4 : ms, DateTimeOffset.UtcNow));
    }
}
