namespace ScreenFlow.Core.Room;

/// <summary>Os estados de uma chamada (1.8.0).</summary>
public enum CallState
{
    Initializing,
    /// <summary>Você ligou e espera a outra pessoa receber.</summary>
    Calling,
    /// <summary>Está tocando (na outra pessoa, se você ligou; em você, se ligaram).</summary>
    Ringing,
    /// <summary>Atendida: falta a voz conectar.</summary>
    Accepted,
    Declined,
    Busy,
    NoAnswer,
    Canceled,
    /// <summary>Entrando no canal de voz da chamada.</summary>
    Connecting,
    Connected,
    /// <summary>A outra pessoa sumiu da sala; espera até <see cref="CallStateMachine.ReconnectTimeout"/>.</summary>
    Reconnecting,
    Ended,
    Failed,
}

public enum CallDirection
{
    Outgoing,
    Incoming,
}

/// <summary>
/// (1.8.0) A máquina de estados de uma chamada vista de um PC. Só transições válidas mudam o estado (devolvem true); o
/// resto devolve false e não muda nada (um Aceitar repetido, um Encerrar depois de Encerrada...). O tempo entra como
/// parâmetro: nada aqui lê o relógio.
/// </summary>
public sealed class CallStateMachine
{
    /// <summary>Quanto tempo toca (aqui e no outro PC) antes de virar "sem resposta".</summary>
    public static readonly TimeSpan RingTimeout = TimeSpan.FromSeconds(30);
    /// <summary>Quanto tempo a voz tem para conectar depois de atendida.</summary>
    public static readonly TimeSpan ConnectTimeout = TimeSpan.FromSeconds(20);
    /// <summary>Quanto tempo a chamada espera a pessoa voltar antes de falhar.</summary>
    public static readonly TimeSpan ReconnectTimeout = TimeSpan.FromSeconds(15);

    private DateTimeOffset _stateSince;

    public CallStateMachine(CallDirection direction, DateTimeOffset now)
    {
        Direction = direction;
        Started = now;
        _stateSince = now;
    }

    public CallDirection Direction { get; }
    public CallState State { get; private set; } = CallState.Initializing;
    public DateTimeOffset Started { get; }
    /// <summary>Quando a voz conectou pela primeira vez (null se nunca conectou).</summary>
    public DateTimeOffset? ConnectedAt { get; private set; }
    public DateTimeOffset? EndedAt { get; private set; }

    public bool IsTerminal => State is CallState.Declined or CallState.Busy or CallState.NoAnswer or CallState.Canceled or CallState.Ended or CallState.Failed;

    /// <summary>A chamada está em andamento (falando ou conectando): ocupa o PC, outras chamadas recebem "ocupado".</summary>
    public bool IsLive => !IsTerminal;

    /// <summary>A chamada já foi atendida (a voz conectou ou está conectando).</summary>
    public bool WasAnswered => ConnectedAt is not null || State is CallState.Accepted or CallState.Connecting or CallState.Connected or CallState.Reconnecting;

    /// <summary>Quanto tempo falaram: de quando a voz conectou até agora (ou até acabar). Zero se nunca conectou.</summary>
    public TimeSpan Duration(DateTimeOffset now)
    {
        if (ConnectedAt is not { } start) return TimeSpan.Zero;
        var span = (EndedAt ?? now) - start;
        return span < TimeSpan.Zero ? TimeSpan.Zero : span;
    }

    /// <summary>Quem liga: o convite saiu. Initializing → Calling.</summary>
    public bool Dial(DateTimeOffset now) => Direction == CallDirection.Outgoing && Move(CallState.Initializing, CallState.Calling, now);

    /// <summary>Quem é chamado: o convite chegou. Initializing → Ringing.</summary>
    public bool Receive(DateTimeOffset now) => Direction == CallDirection.Incoming && Move(CallState.Initializing, CallState.Ringing, now);

    /// <summary>O outro PC avisou que está tocando. Calling → Ringing.</summary>
    public bool RemoteRinging(DateTimeOffset now) => Direction == CallDirection.Outgoing && Move(CallState.Calling, CallState.Ringing, now);

    /// <summary>Você atendeu. Ringing → Accepted (só quem recebeu).</summary>
    public bool Accept(DateTimeOffset now) => Direction == CallDirection.Incoming && Move(CallState.Ringing, CallState.Accepted, now);

    /// <summary>A outra pessoa atendeu. Calling ou Ringing → Accepted (só quem ligou).</summary>
    public bool RemoteAccepted(DateTimeOffset now)
        => Direction == CallDirection.Outgoing && (Move(CallState.Calling, CallState.Accepted, now) || Move(CallState.Ringing, CallState.Accepted, now));

    /// <summary>Você recusou. Ringing → Declined.</summary>
    public bool Decline(DateTimeOffset now) => Direction == CallDirection.Incoming && Move(CallState.Ringing, CallState.Declined, now);

    /// <summary>A outra pessoa recusou. Calling ou Ringing → Declined.</summary>
    public bool RemoteDeclined(DateTimeOffset now)
        => Direction == CallDirection.Outgoing && (Move(CallState.Calling, CallState.Declined, now) || Move(CallState.Ringing, CallState.Declined, now));

    /// <summary>A outra pessoa já estava em outra chamada. Calling ou Ringing → Busy.</summary>
    public bool RemoteBusy(DateTimeOffset now)
        => Direction == CallDirection.Outgoing && (Move(CallState.Calling, CallState.Busy, now) || Move(CallState.Ringing, CallState.Busy, now));

    /// <summary>Você desistiu antes de atenderem. Calling ou Ringing → Canceled (só quem ligou).</summary>
    public bool Cancel(DateTimeOffset now)
        => Direction == CallDirection.Outgoing && (Move(CallState.Calling, CallState.Canceled, now) || Move(CallState.Ringing, CallState.Canceled, now));

    /// <summary>Quem ligou desistiu. Ringing → Canceled (só quem recebeu; vira chamada perdida).</summary>
    public bool RemoteCanceled(DateTimeOffset now) => Direction == CallDirection.Incoming && Move(CallState.Ringing, CallState.Canceled, now);

    /// <summary>Quem criou a sala privada: já entra conectando, sem tocar. Initializing → Connecting.</summary>
    public bool StartHosting(DateTimeOffset now) => Move(CallState.Initializing, CallState.Connecting, now);

    /// <summary>A voz da chamada começou a conectar. Accepted → Connecting.</summary>
    public bool MediaConnecting(DateTimeOffset now) => Move(CallState.Accepted, CallState.Connecting, now);

    /// <summary>A voz conectou (a outra pessoa está no canal). Accepted, Connecting ou Reconnecting → Connected.</summary>
    public bool MediaConnected(DateTimeOffset now)
    {
        if (State is not (CallState.Accepted or CallState.Connecting or CallState.Reconnecting)) return false;
        ConnectedAt ??= now;
        State = CallState.Connected;
        _stateSince = now;
        return true;
    }

    /// <summary>A outra pessoa sumiu do canal (ou da sala). Connected → Reconnecting.</summary>
    public bool PresenceLost(DateTimeOffset now) => Move(CallState.Connected, CallState.Reconnecting, now);

    /// <summary>A outra pessoa voltou. Reconnecting → Connected.</summary>
    public bool PresenceRestored(DateTimeOffset now) => State == CallState.Reconnecting && MediaConnected(now);

    /// <summary>Alguém encerrou (você ou a outra pessoa). Qualquer estado de chamada atendida → Ended; depois de acabada, false.</summary>
    public bool End(DateTimeOffset now)
    {
        if (State is not (CallState.Accepted or CallState.Connecting or CallState.Connected or CallState.Reconnecting)) return false;
        return Finish(CallState.Ended, now);
    }

    /// <summary>Deu errado (a voz não abriu, o microfone não funcionou...). Qualquer estado ainda aberto → Failed.</summary>
    public bool Fail(DateTimeOffset now) => !IsTerminal && Finish(CallState.Failed, now);

    /// <summary>
    /// Os tempos: o toque que passa de <see cref="RingTimeout"/> vira NoAnswer, a voz que não conecta em
    /// <see cref="ConnectTimeout"/> e a pessoa que não volta em <see cref="ReconnectTimeout"/> viram Failed. true se mudou.
    /// </summary>
    public bool Tick(DateTimeOffset now)
    {
        var waited = now - _stateSince;
        switch (State)
        {
            case CallState.Calling or CallState.Ringing when waited >= RingTimeout:
                return Finish(CallState.NoAnswer, now);
            case CallState.Accepted or CallState.Connecting when waited >= ConnectTimeout:
                return Finish(CallState.Failed, now);
            case CallState.Reconnecting when waited >= ReconnectTimeout:
                return Finish(CallState.Failed, now);
            default:
                return false;
        }
    }

    private bool Move(CallState from, CallState to, DateTimeOffset now)
    {
        if (State != from) return false;
        return IsFinal(to) ? Finish(to, now) : Set(to, now);
    }

    private bool Set(CallState to, DateTimeOffset now)
    {
        State = to;
        _stateSince = now;
        return true;
    }

    private bool Finish(CallState to, DateTimeOffset now)
    {
        EndedAt = now;
        return Set(to, now);
    }

    private static bool IsFinal(CallState state) => state is CallState.Declined or CallState.Busy or CallState.NoAnswer or CallState.Canceled or CallState.Ended or CallState.Failed;
}
