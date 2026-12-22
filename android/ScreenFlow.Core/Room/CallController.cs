namespace ScreenFlow.Core.Room;

/// <summary>Onde duas pessoas têm uma sala em comum: o servidor (por rede) ou, com null, a sala da rede.</summary>
public readonly record struct CallLocation(Guid? Space)
{
    /// <summary>
    /// O id de um servidor por rede igual nos dois PCs (o id guardado em cada PC é local): um resumo da etiqueta da chave do
    /// servidor, que é a mesma para todo mundo do servidor.
    /// </summary>
    public static Guid SpaceId(string tag)
        => new(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes("ScreenFlow chamada servidor v1|" + tag))[..16]);
}

/// <summary>
/// (1.8.0) Por onde os sinais de chamada vão e vêm. A implementação real de hoje são as mensagens privadas pela sala
/// ou servidor em comum (cifradas por par); não existe servidor de sinalização global. Quem quiser ligar pela internet
/// sem sala em comum precisa de outra implementação desta interface (veja docs/CHAMADAS.md).
/// </summary>
public interface ICallSignaling
{
    /// <summary>A pessoa é um contato que pode receber chamadas e está numa sala ou servidor em comum agora.</summary>
    bool CanCall(Guid peer);

    /// <summary>Em que sala ou servidor a pessoa está agora (null: em nenhum).</summary>
    CallLocation? Locate(Guid peer);

    /// <summary>A chave de chat privado que a pessoa anuncia (guardada no primeiro contato); null se não há.</summary>
    string? IdentityKeyOf(Guid peer);

    /// <summary>A chave de chat privado deste PC.</summary>
    string SelfKey { get; }

    string NameOf(Guid peer);

    /// <summary>Manda o sinal (efêmero: sem fila nem reenvio). false se a pessoa não está alcançável.</summary>
    bool Send(Guid peer, CallSignal signal);

    /// <summary>Chegou um sinal válido (não repetido nem expirado) de um contato.</summary>
    event Action<Guid, CallSignal>? SignalReceived;
}

public enum CallKind
{
    /// <summary>Ligação de uma pessoa para outra.</summary>
    Direct,
    /// <summary>Sala privada de voz com vários participantes convidados.</summary>
    Room,
}

public enum CallStartResult
{
    Started,
    AlreadyInCall,
    /// <summary>A pessoa não está numa sala ou servidor em comum (ou não é um contato).</summary>
    NotReachable,
    TooManyParticipants,
    /// <summary>Só o criador da sala privada convida e remove.</summary>
    NotTheHost,
    AlreadyInvited,
}

/// <summary>Como a chamada acabou, para o histórico.</summary>
public enum CallResult
{
    Completed,
    /// <summary>Tocou aqui e ninguém atendeu (ou quem ligou desistiu).</summary>
    Missed,
    Declined,
    Busy,
    /// <summary>Você ligou e ninguém atendeu.</summary>
    NoAnswer,
    Canceled,
    Failed,
}

public enum CallParticipantState
{
    Invited,
    Ringing,
    Joined,
    Declined,
    Busy,
    NoAnswer,
    Left,
    Removed,
}

/// <summary>Um convidado de uma sala privada, como o criador o vê.</summary>
public sealed class CallParticipant
{
    public required Guid Id { get; init; }
    public required string Name { get; init; }
    public required Guid InviteId { get; init; }
    public required DateTimeOffset InvitedAt { get; init; }
    public CallParticipantState State { get; internal set; } = CallParticipantState.Invited;
    public bool IsPending => State is CallParticipantState.Invited or CallParticipantState.Ringing;
    public bool IsActive => IsPending || State == CallParticipantState.Joined;
}

/// <summary>Uma chamada deste PC: a máquina de estados, o segredo de mídia, quem convidou e quem está na lista.</summary>
public sealed class CallSession
{
    private uint _sequence;
    private readonly List<CallParticipant> _participants = [];

    internal CallSession(CallKind kind, CallDirection direction, Guid id, Guid peer, string peerName, Guid? space, byte[] secret, string? title, bool isHost, DateTimeOffset now)
    {
        Kind = kind;
        Id = id;
        Peer = peer;
        PeerName = peerName;
        Space = space;
        Secret = secret;
        Title = title;
        IsHost = isHost;
        Machine = new CallStateMachine(direction, now);
    }

    public CallKind Kind { get; }
    public Guid Id { get; }
    /// <summary>Quem está do outro lado: a outra pessoa, ou (numa sala privada) quem criou.</summary>
    public Guid Peer { get; }
    public string PeerName { get; }
    public Guid? Space { get; }
    public string? Title { get; }
    /// <summary>Quem criou a sala privada (ou quem ligou numa chamada 1:1) é o dono: só ele convida e remove.</summary>
    public bool IsHost { get; }
    public byte[] Secret { get; internal set; }
    public CallStateMachine Machine { get; }
    public string Channel => CallChannels.For(Id);
    public CallState State => Machine.State;
    public IReadOnlyList<CallParticipant> Participants => _participants;
    /// <summary>Sua voz já entrou no canal da chamada.</summary>
    public bool SelfInVoice { get; internal set; }
    /// <summary>Foi o criador que tirou você da sala (e não que ela acabou).</summary>
    public bool Removed { get; internal set; }
    internal DateTimeOffset LastInvite { get; set; }
    internal int InviteSends { get; set; }
    internal CallSignal? PendingInvite { get; set; }

    public CallResult Result => Machine.State switch
    {
        CallState.Ended => CallResult.Completed,
        CallState.Declined => CallResult.Declined,
        CallState.Busy => CallResult.Busy,
        CallState.NoAnswer => Machine.Direction == CallDirection.Incoming ? CallResult.Missed : CallResult.NoAnswer,
        CallState.Canceled => Machine.Direction == CallDirection.Incoming ? CallResult.Missed : CallResult.Canceled,
        _ => CallResult.Failed,
    };

    internal uint NextSequence() => ++_sequence;

    internal CallParticipant? Find(Guid id) => _participants.FirstOrDefault(p => p.Id == id);

    internal void Add(CallParticipant participant) => _participants.Add(participant);

    internal void Drop(CallParticipant participant) => _participants.Remove(participant);
}

/// <summary>
/// (1.8.0) O coração das chamadas: uma chamada de cada vez neste PC. Liga a máquina de estados, os sinais
/// (<see cref="ICallSignaling"/>) e a voz (quem usa o controlador entra no canal quando ele pede, e avisa o que
/// acontece com a voz). Não lê o relógio: tudo recebe o horário. Não é thread-safe: use sempre da mesma thread.
/// </summary>
public sealed class CallController
{
    /// <summary>Quantas pessoas cabem numa sala privada (a voz é de todos para todos).</summary>
    public const int MaxRoomPeople = 8;

    /// <summary>Falso: ninguém toca aqui (quem liga recebe "ocupado").</summary>
    public bool AcceptIncoming { get; set; } = true;

    private static readonly TimeSpan InviteResend = TimeSpan.FromSeconds(2);
    private const int MaxInviteSends = 4;

    private readonly Guid _self;
    private readonly ICallSignaling _signaling;

    public CallController(Guid self, ICallSignaling signaling, Func<DateTimeOffset>? clock = null)
    {
        _self = self;
        _signaling = signaling;
        clock ??= () => DateTimeOffset.UtcNow;
        _signaling.SignalReceived += (peer, signal) => OnSignal(peer, signal, clock());
    }

    /// <summary>A chamada em andamento (null: nenhuma).</summary>
    public CallSession? Current { get; private set; }

    /// <summary>Alguém está ligando e tocou aqui (ainda não atendida).</summary>
    public event Action<CallSession>? Incoming;
    /// <summary>A chamada mudou de estado ou de participantes.</summary>
    public event Action<CallSession>? Changed;
    /// <summary>A chamada acabou (por qualquer motivo, inclusive a que nunca atendeu).</summary>
    public event Action<CallSession>? Finished;
    /// <summary>Hora de entrar no canal de voz da chamada (com o segredo).</summary>
    public event Action<CallSession>? MediaJoinRequested;
    /// <summary>Hora de sair do canal de voz (a chamada acabou ou você foi removido).</summary>
    public event Action<CallSession>? MediaLeaveRequested;
    /// <summary>O segredo da chamada mudou (o criador trocou): a cifra da voz precisa do novo.</summary>
    public event Action<CallSession>? SecretChanged;

    // ───────────────────────── Você começa ─────────────────────────

    /// <summary>Liga para um contato (chamada 1:1).</summary>
    public CallStartResult Dial(Guid peer, DateTimeOffset now)
    {
        if (Current is { Machine.IsLive: true }) return CallStartResult.AlreadyInCall;
        if (peer == _self || !_signaling.CanCall(peer) || _signaling.Locate(peer) is not { } where || _signaling.IdentityKeyOf(peer) is not { } key) return CallStartResult.NotReachable;
        var session = new CallSession(CallKind.Direct, CallDirection.Outgoing, CallSignal.NewCallId(), peer, _signaling.NameOf(peer), where.Space, CallSignal.NewSecret(), null, true, now);
        var invite = new CallSignal(CallAction.Invite, session.Id, session.NextSequence(), now, where.Space, session.Secret, Guid.Empty, peer, CallSignal.KeyHash(key));
        // A chamada já fica registrada antes de o convite sair: a resposta pode chegar durante o envio.
        session.Machine.Dial(now);
        session.PendingInvite = invite;
        session.LastInvite = now;
        session.InviteSends = 1;
        Current = session;
        if (!_signaling.Send(peer, invite))
        {
            if (Current == session) Current = null;
            return CallStartResult.NotReachable;
        }
        Changed?.Invoke(session);
        return CallStartResult.Started;
    }

    /// <summary>Cria uma sala privada de voz (você é o criador). Convide depois com <see cref="Invite"/>.</summary>
    public CallStartResult StartRoom(string? title, Guid? space, DateTimeOffset now)
    {
        if (Current is { Machine.IsLive: true }) return CallStartResult.AlreadyInCall;
        var clean = RoomPacket.CleanName(title ?? string.Empty);
        var session = new CallSession(CallKind.Room, CallDirection.Outgoing, CallSignal.NewCallId(), _self, "Você", space, CallSignal.NewSecret(),
            clean.Length == 0 ? null : TrimTitle(clean), true, now);
        session.Machine.StartHosting(now);
        Current = session;
        Changed?.Invoke(session);
        MediaJoinRequested?.Invoke(session);
        return CallStartResult.Started;
    }

    /// <summary>Convida um amigo para a sala privada (só o criador). O convite vale só para esta pessoa e expira.</summary>
    public CallStartResult Invite(Guid peer, DateTimeOffset now)
    {
        if (Current is not { Kind: CallKind.Room, IsHost: true, Machine.IsLive: true } session) return CallStartResult.NotTheHost;
        if (peer == _self || !_signaling.CanCall(peer) || _signaling.Locate(peer) is not { } where || _signaling.IdentityKeyOf(peer) is not { } key) return CallStartResult.NotReachable;
        if (where.Space != session.Space) return CallStartResult.NotReachable;
        if (session.Participants.Any(p => p.Id == peer && p.IsActive)) return CallStartResult.AlreadyInvited;
        if (session.Participants.Count(p => p.IsActive) + 1 >= MaxRoomPeople) return CallStartResult.TooManyParticipants;
        var invite = new CallSignal(CallAction.InviteRoom, session.Id, session.NextSequence(), now, session.Space, session.Secret, Guid.NewGuid(), peer,
            CallSignal.KeyHash(key), session.Title);
        var entry = new CallParticipant { Id = peer, Name = _signaling.NameOf(peer), InviteId = invite.InviteId, InvitedAt = now };
        // Quem foi convidado antes e já saiu (ou recusou) pode ser convidado de novo: a entrada antiga sai da lista. A entrada
        // existe antes de o convite sair, porque a resposta pode chegar durante o envio.
        var old = session.Find(peer);
        if (old is not null) session.Drop(old);
        session.Add(entry);
        if (!_signaling.Send(peer, invite))
        {
            session.Drop(entry);
            if (old is not null) session.Add(old);
            return CallStartResult.NotReachable;
        }
        Changed?.Invoke(session);
        return CallStartResult.Started;
    }

    /// <summary>Atende a chamada que está tocando.</summary>
    public bool Accept(DateTimeOffset now)
    {
        if (Current is not { Machine.Direction: CallDirection.Incoming } session || !session.Machine.Accept(now)) return false;
        Emit(session, session.Peer, CallAction.Accept, now, twice: true, inviteId: InviteOf(session));
        session.Machine.MediaConnecting(now);
        Changed?.Invoke(session);
        MediaJoinRequested?.Invoke(session);
        return true;
    }

    /// <summary>Recusa a chamada que está tocando.</summary>
    public bool Decline(DateTimeOffset now)
    {
        if (Current is not { Machine.Direction: CallDirection.Incoming } session || !session.Machine.Decline(now)) return false;
        Emit(session, session.Peer, CallAction.Decline, now, twice: true, inviteId: InviteOf(session));
        Finish(session);
        return true;
    }

    /// <summary>Desliga: desiste de uma chamada que ainda toca, encerra a que está falando, ou (na sala privada) sai ou, sendo o criador, encerra para todos.</summary>
    public bool Hangup(DateTimeOffset now)
    {
        if (Current is not { } session || session.Machine.IsTerminal) return false;
        var machine = session.Machine;
        if (session.Kind == CallKind.Room && session.IsHost)
        {
            if (!machine.End(now)) return false;
            foreach (var person in session.Participants.Where(p => p.IsActive)) Emit(session, person.Id, person.IsPending ? CallAction.Cancel : CallAction.End, now, twice: true);
            Finish(session);
            return true;
        }
        if (machine.Cancel(now)) Emit(session, session.Peer, CallAction.Cancel, now, twice: true);
        else if (machine.Decline(now)) Emit(session, session.Peer, CallAction.Decline, now, twice: true, inviteId: InviteOf(session));
        else if (machine.End(now)) Emit(session, session.Peer, session.Kind == CallKind.Room ? CallAction.Leave : CallAction.End, now, twice: true);
        else if (machine.Fail(now)) { }
        else return false;
        Finish(session);
        return true;
    }

    /// <summary>
    /// Tira alguém da sala privada (só o criador): ele recebe "removido", e o criador troca o segredo e manda o novo só
    /// aos que ficam. Quem foi tirado continua sem conseguir ouvir mesmo que entre no canal.
    /// </summary>
    public bool Remove(Guid peer, DateTimeOffset now)
    {
        if (Current is not { Kind: CallKind.Room, IsHost: true, Machine.IsLive: true } session || session.Find(peer) is not { IsActive: true } person) return false;
        person.State = CallParticipantState.Removed;
        Emit(session, peer, CallAction.Remove, now, twice: true);
        Rotate(session, now);
        Changed?.Invoke(session);
        return true;
    }

    /// <summary>Troca o segredo da sala (o criador) e manda o novo a quem ficou. Já é feito ao remover alguém.</summary>
    public void Rotate(CallSession session, DateTimeOffset now)
    {
        if (!session.IsHost || session.Kind != CallKind.Room) return;
        session.Secret = CallSignal.NewSecret();
        foreach (var person in session.Participants.Where(p => p.IsActive))
            Emit(session, person.Id, CallAction.Rekey, now, twice: false);
        SecretChanged?.Invoke(session);
    }

    // ───────────────────────── Voz e tempo ─────────────────────────

    /// <summary>Sua voz entrou no canal da chamada.</summary>
    public void MediaJoined(DateTimeOffset now)
    {
        if (Current is not { Machine.IsLive: true } session) return;
        session.SelfInVoice = true;
        Evaluate(session, null, now);
    }

    /// <summary>A voz não abriu (microfone, sala fechada...): a chamada falha e a outra pessoa é avisada.</summary>
    public void MediaFailed(DateTimeOffset now)
    {
        if (Current is not { Machine.IsLive: true } session) return;
        session.Machine.Fail(now);
        if (session.Kind == CallKind.Direct || !session.IsHost) Emit(session, session.Peer, session.Kind == CallKind.Room ? CallAction.Leave : CallAction.End, now, twice: true);
        Finish(session);
    }

    /// <summary>Quem está agora no canal da chamada (além de você). Chamado a cada mudança de presença e a cada segundo.</summary>
    public void VoiceMembers(IReadOnlySet<Guid> others, DateTimeOffset now)
    {
        if (Current is not { Machine.IsLive: true } session) return;
        Evaluate(session, others, now);
    }

    private void Evaluate(CallSession session, IReadOnlySet<Guid>? others, DateTimeOffset now)
    {
        var machine = session.Machine;
        // Quem precisa estar no canal para a chamada contar como conectada: a outra pessoa (1:1), alguém (convidado de sala)
        // ou ninguém (o criador da sala já está conectado sozinho, esperando os convidados).
        var present = session.Kind == CallKind.Direct ? others?.Contains(session.Peer) ?? false
            : session.IsHost || (others?.Count ?? 0) > 0;
        var changed = false;
        if (session.SelfInVoice && present && machine.State is CallState.Accepted or CallState.Connecting or CallState.Reconnecting) changed = machine.MediaConnected(now);
        else if (others is not null && !present && machine.State == CallState.Connected) changed = machine.PresenceLost(now);
        if (changed) Changed?.Invoke(session);
    }

    /// <summary>A cada segundo: tempos de toque, de conexão e de volta, e o reenvio do convite.</summary>
    public void Tick(DateTimeOffset now)
    {
        if (Current is not { } session || session.Machine.IsTerminal) return;
        var machine = session.Machine;
        if (session.PendingInvite is { } invite && machine.State == CallState.Calling && session.InviteSends < MaxInviteSends && now - session.LastInvite >= InviteResend)
        {
            session.LastInvite = now;
            session.InviteSends++;
            _signaling.Send(session.Peer, invite);
        }
        if (session.Kind == CallKind.Room && session.IsHost)
        {
            var timedOut = false;
            foreach (var person in session.Participants.Where(p => p.IsPending && now - p.InvitedAt >= CallStateMachine.RingTimeout))
            {
                person.State = CallParticipantState.NoAnswer;
                Emit(session, person.Id, CallAction.Cancel, now, twice: false);
                timedOut = true;
            }
            if (timedOut) Changed?.Invoke(session);
        }
        if (!machine.Tick(now)) return;
        if (machine.State == CallState.Failed) Emit(session, session.Peer, session.Kind == CallKind.Room ? CallAction.Leave : CallAction.End, now, twice: false);
        else if (machine.State == CallState.NoAnswer && machine.Direction == CallDirection.Outgoing) Emit(session, session.Peer, CallAction.Cancel, now, twice: false);
        Finish(session);
    }

    // ───────────────────────── Chegou um sinal ─────────────────────────

    /// <summary>Um sinal de <paramref name="peer"/> (já conferido contra repetição e validade pela camada de baixo).</summary>
    public void OnSignal(Guid peer, CallSignal signal, DateTimeOffset now)
    {
        if (signal.IsInvite)
        {
            OnInvite(peer, signal, now);
            return;
        }
        if (Current is not { } session || session.Id != signal.CallId) return;
        if (session.Machine.IsTerminal) return;
        if (session.IsHost) OnHostSignal(session, peer, signal, now);
        else OnGuestSignal(session, peer, signal, now);
    }

    private void OnInvite(Guid peer, CallSignal invite, DateTimeOffset now)
    {
        // Só vale se for para este PC (id e chave de chat privado): um convite para outra pessoa, ou com a chave errada, é descartado.
        if (!invite.IsFor(_self, _signaling.SelfKey)) return;
        if (Current is { } current && (current.Id == invite.CallId)) return;
        if (Current is { Machine.IsLive: true } || !AcceptIncoming)
        {
            // Já em outra chamada (ou sem receber chamadas): ocupado, sem tocar.
            _signaling.Send(peer, new CallSignal(CallAction.Busy, invite.CallId, 1, now, InviteId: invite.InviteId));
            return;
        }
        var room = invite.Action == CallAction.InviteRoom;
        var session = new CallSession(room ? CallKind.Room : CallKind.Direct, CallDirection.Incoming, invite.CallId, peer, _signaling.NameOf(peer), invite.Space,
            invite.Secret!, invite.Title, false, now);
        session.Machine.Receive(now);
        session.PendingInvite = invite;
        Current = session;
        Emit(session, peer, CallAction.Ringing, now, twice: false, inviteId: invite.InviteId);
        Changed?.Invoke(session);
        Incoming?.Invoke(session);
    }

    private void OnGuestSignal(CallSession session, Guid peer, CallSignal signal, DateTimeOffset now)
    {
        if (peer != session.Peer) return;
        var machine = session.Machine;
        switch (signal.Action)
        {
            case CallAction.Cancel:
                if (machine.RemoteCanceled(now)) Finish(session);
                break;
            case CallAction.End:
                if (machine.End(now)) Finish(session);
                break;
            case CallAction.Remove:
                if (machine.End(now) || machine.RemoteCanceled(now))
                {
                    session.Removed = true;
                    Finish(session);
                }
                break;
            case CallAction.Rekey when signal.Secret is not null && machine.State is not CallState.Initializing:
                session.Secret = signal.Secret;
                SecretChanged?.Invoke(session);
                Changed?.Invoke(session);
                break;
        }
    }

    private void OnHostSignal(CallSession session, Guid peer, CallSignal signal, DateTimeOffset now)
    {
        var machine = session.Machine;
        if (session.Kind == CallKind.Direct)
        {
            if (peer != session.Peer) return;
            switch (signal.Action)
            {
                case CallAction.Ringing:
                    if (machine.RemoteRinging(now)) Changed?.Invoke(session);
                    break;
                case CallAction.Accept:
                    if (machine.RemoteAccepted(now))
                    {
                        machine.MediaConnecting(now);
                        Changed?.Invoke(session);
                        MediaJoinRequested?.Invoke(session);
                    }
                    break;
                case CallAction.Decline:
                    if (machine.RemoteDeclined(now)) Finish(session);
                    break;
                case CallAction.Busy:
                    if (machine.RemoteBusy(now)) Finish(session);
                    break;
                case CallAction.End or CallAction.Leave:
                    if (machine.End(now)) Finish(session);
                    break;
            }
            return;
        }
        // Sala privada: só quem foi convidado responde, e cada convite vale uma vez só (o id do convite tem que ser o mesmo).
        if (session.Find(peer) is not { } person) return;
        if (signal.Action != CallAction.Leave && signal.InviteId != person.InviteId) return;
        switch (signal.Action)
        {
            case CallAction.Ringing when person.State == CallParticipantState.Invited:
                person.State = CallParticipantState.Ringing;
                break;
            case CallAction.Accept when person.IsPending && now - person.InvitedAt <= CallStateMachine.RingTimeout + TimeSpan.FromSeconds(5):
                person.State = CallParticipantState.Joined;
                break;
            case CallAction.Decline when person.IsPending:
                person.State = CallParticipantState.Declined;
                break;
            case CallAction.Busy when person.IsPending:
                person.State = CallParticipantState.Busy;
                break;
            case CallAction.Leave when person.IsActive:
                person.State = CallParticipantState.Left;
                break;
            default:
                return;
        }
        Changed?.Invoke(session);
    }

    // ───────────────────────── Detalhes ─────────────────────────

    private static string TrimTitle(string title)
    {
        while (System.Text.Encoding.UTF8.GetByteCount(title) > CallSignal.MaxTitleBytes) title = title[..^1];
        return title;
    }

    private static Guid InviteOf(CallSession session) => session.PendingInvite?.InviteId ?? Guid.Empty;

    private void Emit(CallSession session, Guid peer, CallAction action, DateTimeOffset now, bool twice, Guid inviteId = default)
    {
        if (peer == _self) return;
        // Os sinais de resposta e de fim vão duas vezes (números diferentes) por segurança contra perda de um pacote.
        for (var i = 0; i < (twice ? 2 : 1); i++)
        {
            var id = inviteId != Guid.Empty ? inviteId : session.Find(peer)?.InviteId ?? Guid.Empty;
            byte[]? secret = action == CallAction.Rekey ? session.Secret : null;
            _signaling.Send(peer, new CallSignal(action, session.Id, session.NextSequence(), now, null, secret, id));
        }
    }

    private void Finish(CallSession session)
    {
        if (Current == session) Current = null;
        MediaLeaveRequested?.Invoke(session);
        Changed?.Invoke(session);
        Finished?.Invoke(session);
    }
}
