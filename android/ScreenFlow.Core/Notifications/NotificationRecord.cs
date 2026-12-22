using System.Text.Json.Serialization;

namespace ScreenFlow.Core.Notifications;

/// <summary>(1.8.0) O tipo de um aviso da central de notificações.</summary>
[JsonConverter(typeof(JsonStringEnumConverter))]
public enum NotificationKind
{
    DirectMessage,
    ChannelMessage,
    /// <summary>Mensagem de canal que cita você.</summary>
    Mention,
    FriendRequest,
    FriendAccepted,
    /// <summary>Alguém pediu para controlar este PC (crítico: espera resposta).</summary>
    RemoteControlRequest,
    /// <summary>Chamada tocando (crítico: espera resposta).</summary>
    IncomingCall,
    MissedCall,
    PersonLive,
    FileReceived,
    Update,
    System,
}

/// <summary>Para onde um aviso leva quando se clica nele.</summary>
[JsonConverter(typeof(JsonStringEnumConverter))]
public enum NotificationTargetType
{
    /// <summary>Só informa (ou quem criou o aviso guarda uma ação própria).</summary>
    None,
    /// <summary>Conversa privada com <see cref="NotificationRecord.PeerId"/>.</summary>
    Direct,
    /// <summary>Canal de texto (<see cref="NotificationRecord.ServerId"/> nulo: a sala da rede).</summary>
    Channel,
    /// <summary>A aba Pendente dos amigos.</summary>
    Friends,
    /// <summary>O pedido de controle remoto.</summary>
    RemoteControl,
    /// <summary>A chamada.</summary>
    Call,
    /// <summary>A tela de Atualizações.</summary>
    Updates,
}

/// <summary>Um destino (conversa, canal...) sem o resto do aviso: serve para marcar como lidas as notificações dele.</summary>
public readonly record struct NotificationTarget(NotificationTargetType Type, Guid? PeerId = null, Guid? ServerId = null, string? Channel = null)
{
    public static NotificationTarget None => new(NotificationTargetType.None);
    public static NotificationTarget Direct(Guid peer) => new(NotificationTargetType.Direct, PeerId: peer);
    public static NotificationTarget ChannelOf(Guid? server, string? channel) => new(NotificationTargetType.Channel, ServerId: server, Channel: channel);
    public static NotificationTarget Friends => new(NotificationTargetType.Friends);

    /// <summary>Mesmo lugar (canal: sem diferenciar maiúsculas; sem canal nos dois: o servidor todo).</summary>
    public bool SameDestination(NotificationTarget other)
        => Type == other.Type && Type != NotificationTargetType.None
           && PeerId == other.PeerId && ServerId == other.ServerId
           && string.Equals(Channel ?? string.Empty, other.Channel ?? string.Empty, StringComparison.OrdinalIgnoreCase);
}

/// <summary>
/// (1.8.0) Um aviso guardado na central. Só a prévia do texto vai aqui (nunca a mensagem inteira) e, com a opção de
/// privacidade ligada, nem ela. O <see cref="NotificationCenter"/> trabalha com cópias: mexer num objeto devolvido não
/// muda a central.
/// </summary>
public sealed class NotificationRecord
{
    /// <summary>Identificador de origem (ex.: "dm:{conversa}:{mensagem}"). Dois avisos com o mesmo Id são o mesmo aviso.</summary>
    public string Id { get; set; } = string.Empty;
    public NotificationKind Kind { get; set; }
    public string Title { get; set; } = string.Empty;
    /// <summary>A prévia (ou o texto curto do aviso).</summary>
    public string Body { get; set; } = string.Empty;
    public string? SenderName { get; set; }
    public Guid? SenderId { get; set; }
    /// <summary>Quando o aviso chegou (UTC); no agrupamento, a da mensagem mais recente.</summary>
    public DateTime Time { get; set; } = DateTime.UtcNow;
    public bool Read { get; set; }
    public NotificationTargetType TargetType { get; set; }
    public Guid? PeerId { get; set; }
    public Guid? ServerId { get; set; }
    public string? Channel { get; set; }
    /// <summary>Avisos com a mesma chave (e ainda não lidos) viram uma entrada só, com contador.</summary>
    public string? GroupKey { get; set; }
    /// <summary>Pedido que espera resposta (controle remoto, chamada): nunca é limitado nem apagado enquanto pendente.</summary>
    public bool Critical { get; set; }
    /// <summary>Quantos avisos esta entrada representa (agrupamento).</summary>
    public int Count { get; set; } = 1;
    /// <summary>Um aviso crítico que deixou de estar pendente (atendido, recusado, cancelado, expirado).</summary>
    public bool Resolved { get; set; }

    [JsonIgnore]
    public NotificationTarget Target
    {
        get => new(TargetType, PeerId, ServerId, Channel);
        set { TargetType = value.Type; PeerId = value.PeerId; ServerId = value.ServerId; Channel = value.Channel; }
    }

    /// <summary>Crítico e ainda esperando resposta.</summary>
    [JsonIgnore] public bool IsPendingCritical => Critical && !Resolved;

    public NotificationRecord Clone() => (NotificationRecord)MemberwiseClone();

    public static bool IsCriticalKind(NotificationKind kind) => kind is NotificationKind.RemoteControlRequest or NotificationKind.IncomingCall;

    /// <summary>Avisos que dizem respeito ao estado de agora (versão nova, firewall) não são guardados no disco.</summary>
    public static bool IsPersistentKind(NotificationKind kind) => kind is not (NotificationKind.Update or NotificationKind.System);
}
