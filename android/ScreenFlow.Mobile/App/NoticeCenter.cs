using ScreenFlow.Core.Notifications;
using ScreenFlow.Core.Presence;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Mobile;

/// <summary>Um aviso que o Android deve mostrar agora.</summary>
public sealed record MobileNotice(NotificationRecord Record, bool Sound, bool Quiet, bool HideContent);

/// <summary>
/// A central de notificações. Decide com as mesmas regras do PC (Não perturbar, tipos desligados, canal silenciado) e guarda
/// tudo cifrado; quem mostra é o Android, por <see cref="Show"/>.
/// </summary>
public sealed class NoticeCenter : IDisposable
{
    private readonly AppCore _app;
    private readonly NotificationPersistence _persistence;

    internal NoticeCenter(AppCore app)
    {
        _app = app;
        var store = new NotificationStore(Path.Combine(app.Folder(""), NotificationStore.FileName), app.Settings.Secrets.Notifications!);
        Center.Load(store.Load());
        _persistence = new NotificationPersistence(Center, store);
        Center.Changed += () => app.Raise(Topic.Notices);
    }

    public NotificationCenter Center { get; } = new();
    public event Action<MobileNotice>? Show;

    /// <summary>Este aviso já foi lido ou resolvido: tira da bandeja.</summary>
    public event Action<string>? Hide;

    private void Post(NotificationRecord record)
    {
        record.Critical = NotificationRecord.IsCriticalKind(record.Kind);
        var result = Center.Post(record);
        if (!result.IsNew || result.Record is not { } posted) return;
        if (NotificationPolicy.SourceOf(record.Kind) is not { } source) return;
        var decision = NotificationPolicy.Decide(source, _app.Settings.Status, _app.Settings.Notices);
        if (decision.Toast) Show?.Invoke(new MobileNotice(posted, decision.Sound, decision.Quiet, !_app.Settings.NotifyPreview));
    }

    private static string Text(string text) => NotificationText.Preview(text, 160);

    internal void Message(ChatRoom room, RoomChatMessage message, bool mention) => Post(new NotificationRecord
    {
        Id = $"msg-{message.AuthorId:N}-{message.MessageId}", Kind = mention ? NotificationKind.Mention : NotificationKind.ChannelMessage,
        Title = $"{message.AuthorName} · #{room.TextName(message.ChannelName)}", Body = Text(Describe(message)), SenderName = message.AuthorName, SenderId = message.AuthorId,
        Target = NotificationTarget.ChannelOf(room.Space?.Id, message.ChannelName), GroupKey = $"canal-{room.Key}-{RoomChannels.Key(message.ChannelName)}",
    });

    internal void Direct(Guid peer, string name, DirectRecord record) => Post(new NotificationRecord
    {
        Id = $"dm-{peer:N}-{record.Id}", Kind = NotificationKind.DirectMessage, Title = name, Body = Text(DirectChat.Preview(record)), SenderName = name, SenderId = peer,
        Target = NotificationTarget.Direct(peer), GroupKey = $"dm-{peer:N}",
    });

    internal void FriendRequest(Guid peer, string name) => Post(new NotificationRecord
    { Id = $"amizade-{peer:N}", Kind = NotificationKind.FriendRequest, Title = "Pedido de amizade", Body = $"{name} quer ser seu amigo.", SenderName = name, SenderId = peer, Target = NotificationTarget.Friends });

    internal void FriendAccepted(Guid peer, string name) => Post(new NotificationRecord
    { Id = $"amigo-{peer:N}-{DateTime.UtcNow:yyyyMMdd}", Kind = NotificationKind.FriendAccepted, Title = name, Body = "Aceitou seu pedido de amizade.", SenderName = name, SenderId = peer, Target = NotificationTarget.Direct(peer) });

    internal void Live(ChatRoom room, Guid person, string name, string summary) => Post(new NotificationRecord
    {
        Id = $"aovivo-{person:N}-{DateTime.UtcNow:yyyyMMddHHmm}", Kind = NotificationKind.PersonLive, Title = $"{name} está ao vivo", Body = Text(summary), SenderName = name, SenderId = person,
        PeerId = person, ServerId = room.Space?.Id, GroupKey = $"aovivo-{person:N}",
    });

    internal void FileReceived(FileItem item) => Post(new NotificationRecord
    { Id = $"arquivo-{item.File.Share}", Kind = NotificationKind.FileReceived, Title = "Arquivo recebido", Body = Text(item.File.Name), SenderId = item.Author });

    internal void IncomingCall(CallSession session) => Post(new NotificationRecord
    {
        Id = CallId(session.Id), Kind = NotificationKind.IncomingCall, Title = session.PeerName, Body = session.Kind == CallKind.Room ? "Convidou você para uma sala privada" : "Chamada de voz",
        SenderName = session.PeerName, SenderId = session.Peer, Target = NotificationTarget.Direct(session.Peer),
    });

    internal void CallAnswered(CallSession session)
    {
        if (Center.Resolve(CallId(session.Id))) Hide?.Invoke(CallId(session.Id));
    }

    internal void CallEnded(CallRecord record)
    {
        Center.Resolve(CallId(record.Id), record.Description);
        Hide?.Invoke(CallId(record.Id));
        if (record.Result != CallResult.Missed) return;
        Post(new NotificationRecord
        { Id = $"perdida-{record.Id:N}", Kind = NotificationKind.MissedCall, Title = "Chamada perdida", Body = record.Name, SenderName = record.Name, SenderId = record.Peer, Target = NotificationTarget.Direct(record.Peer) });
    }

    public static string CallId(Guid call) => $"chamada-{call:N}";

    internal void Read(NotificationTarget target)
    {
        var gone = Center.Snapshot().Where(n => !n.Read && n.Target.SameDestination(target)).Select(n => n.Id).ToList();
        if (gone.Count == 0) return;
        Center.MarkReadByTarget(target);
        foreach (var id in gone) Hide?.Invoke(id);
    }

    private static string Describe(RoomChatMessage m) => m.Caption is { Length: > 0 } text ? text
        : m.Image is not null ? "📷 Imagem" : m.Voice is not null ? "🎤 Mensagem de voz" : m.Sticker is not null ? "Figurinha" : m.File is { } file ? $"📎 {file.Name}" : "Mensagem";

    public void Flush() => _persistence.Flush();
    public void Dispose() => _persistence.Dispose();
}
