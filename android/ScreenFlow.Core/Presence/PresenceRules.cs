using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.Presence;

/// <summary>(1.7.0) As regras do status: quando o app põe "Ausente" sozinho e o que cada status silencia.</summary>
public static class PresenceRules
{
    public const int MinIdleMinutes = 1;
    public const int MaxIdleMinutes = 240;
    public const int DefaultIdleMinutes = 10;

    /// <summary>Limita os minutos de inatividade (0 = nunca por inatividade).</summary>
    public static int CleanIdleMinutes(int minutes) => minutes <= 0 ? 0 : Math.Clamp(minutes, MinIdleMinutes, MaxIdleMinutes);

    /// <summary>
    /// O status que vale agora. Só o Disponível vira Ausente sozinho (quem escolheu Não perturbar ou Invisível não é
    /// mexido), e não vira enquanto a pessoa está ocupada sem teclado nem mouse (na voz, transmitindo).
    /// </summary>
    public static UserStatus Effective(UserStatus chosen, TimeSpan idleFor, int idleMinutes, bool busy)
    {
        if (chosen != UserStatus.Available) return chosen;
        var minutes = CleanIdleMinutes(idleMinutes);
        if (minutes == 0 || busy) return UserStatus.Available;
        return idleFor >= TimeSpan.FromMinutes(minutes) ? UserStatus.Idle : UserStatus.Available;
    }

    /// <summary>Não perturbar: sem som nem aviso de mensagem neste PC.</summary>
    public static bool SilencesNotifications(UserStatus status) => status == UserStatus.DoNotDisturb;

    /// <summary>
    /// A atividade que vai para os outros: só com a opção ligada, e nunca com o status Invisível (a pessoa não quer
    /// ser vista) nem sem nome.
    /// </summary>
    public static string? PublishedActivity(bool showActivity, UserStatus status, string? detected)
        => showActivity && status != UserStatus.Invisible && !string.IsNullOrWhiteSpace(detected) ? detected : null;
}

public enum NoticeSource { DirectMessage, ChannelMessage, PersonLive, Mention, FriendRequest, FriendAccepted, RemoteControl, Call, MissedCall, FileReceived }

/// <summary>
/// (1.7.0) Se um evento da sala vira som, aviso na tela e notificação do Windows. <see cref="Quiet"/> (1.8.0): o aviso
/// aparece de forma discreta (sem som nem destaque); é o caso dos pedidos críticos com Não perturbar ligado.
/// </summary>
public readonly record struct NoticeDecision(bool Sound, bool Toast, bool Quiet = false)
{
    public static NoticeDecision None => new(false, false);
}

/// <summary>(1.8.0) As preferências de aviso (vêm das configurações) numa coisa só, para a política ser testável.</summary>
public readonly record struct NotificationPreferences(
    bool Direct = true, bool Channel = true, bool Live = true, bool Friends = true,
    bool MessageSounds = true, bool FriendSounds = true, bool CriticalSounds = true)
{
    public static NotificationPreferences Default => new(true, true, true, true, true, true, true);
}

public static class NotificationPolicy
{
    /// <summary>Pedidos que esperam resposta (controle remoto, chamada): passam pelo Não perturbar e nunca são limitados.</summary>
    public static bool IsCritical(NoticeSource source) => source is NoticeSource.RemoteControl or NoticeSource.Call;

    /// <summary>
    /// Não perturbar corta som e aviso de tudo, MENOS pedido de controle remoto e chamada: esses aparecem sempre, só que
    /// de forma discreta (sem som, <see cref="NoticeDecision.Quiet"/>), porque quem pediu espera resposta e a pessoa
    /// precisa poder ver. Fora do Não perturbar, cada tipo pode ser desligado; o som segue "som de mensagem" (mensagens e
    /// menções), o de amizade e o dos pedidos. Uma menção avisa mesmo com "mensagens dos canais" desligado (foi dirigida a
    /// você), mas o canal silenciado já nem chega aqui. O aviso sempre vai para a central, haja o que houver.
    /// </summary>
    public static NoticeDecision Decide(NoticeSource source, UserStatus status, NotificationPreferences prefs)
    {
        var dnd = PresenceRules.SilencesNotifications(status);
        if (IsCritical(source)) return dnd ? new NoticeDecision(false, true, Quiet: true) : new NoticeDecision(prefs.CriticalSounds, true);
        if (dnd) return NoticeDecision.None;
        return source switch
        {
            NoticeSource.DirectMessage => new NoticeDecision(prefs.MessageSounds, prefs.Direct),
            NoticeSource.ChannelMessage => new NoticeDecision(prefs.MessageSounds, prefs.Channel),
            NoticeSource.Mention => new NoticeDecision(prefs.MessageSounds, true),
            NoticeSource.PersonLive => new NoticeDecision(false, prefs.Live),
            NoticeSource.FriendRequest or NoticeSource.FriendAccepted => new NoticeDecision(prefs.Friends && prefs.FriendSounds, prefs.Friends),
            NoticeSource.FileReceived or NoticeSource.MissedCall => new NoticeDecision(false, true),
            _ => NoticeDecision.None,
        };
    }

    /// <summary>A forma antiga (1.7.0), sem as preferências novas.</summary>
    public static NoticeDecision Decide(NoticeSource source, UserStatus status, bool notifyDirect, bool notifyChannel, bool notifyLive, bool messageSounds)
        => Decide(source, status, new NotificationPreferences(notifyDirect, notifyChannel, notifyLive, true, messageSounds));

    /// <summary>De onde vem o aviso de cada tipo da central (null: só fica na central, sem som nem pop-up: versão, firewall).</summary>
    public static NoticeSource? SourceOf(Notifications.NotificationKind kind) => kind switch
    {
        Notifications.NotificationKind.DirectMessage => NoticeSource.DirectMessage,
        Notifications.NotificationKind.ChannelMessage => NoticeSource.ChannelMessage,
        Notifications.NotificationKind.Mention => NoticeSource.Mention,
        Notifications.NotificationKind.FriendRequest => NoticeSource.FriendRequest,
        Notifications.NotificationKind.FriendAccepted => NoticeSource.FriendAccepted,
        Notifications.NotificationKind.RemoteControlRequest => NoticeSource.RemoteControl,
        Notifications.NotificationKind.IncomingCall => NoticeSource.Call,
        Notifications.NotificationKind.MissedCall => NoticeSource.MissedCall,
        Notifications.NotificationKind.PersonLive => NoticeSource.PersonLive,
        Notifications.NotificationKind.FileReceived => NoticeSource.FileReceived,
        _ => null,
    };
}
