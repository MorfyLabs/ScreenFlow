using Android.App;
using Android.Content;
using Android.OS;
using ScreenFlow.Core.Notifications;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone;

/// <summary>Os avisos do Android: um canal por assunto (a pessoa liga e desliga cada um nas configurações do sistema).</summary>
public static class Notifier
{
    public const string Calls = "chamadas", Messages = "mensagens", Social = "pessoas", Live = "ao_vivo", Other = "outros", Service = "servico", Quiet = "silencioso", Control = "controle";
    public const string ExtraId = "screenflow.notice", ExtraAction = "screenflow.action", ReplyKey = "resposta";

    public static void CreateChannels(Context context)
    {
        var manager = Manager(context);
        foreach (var (id, name, importance) in new[]
        {
            (Calls, "Chamadas", NotificationImportance.High), (Messages, "Mensagens e menções", NotificationImportance.High),
            (Social, "Pedidos de amizade", NotificationImportance.Default), (Live, "Quem está ao vivo", NotificationImportance.Default),
            (Other, "Arquivos e outros", NotificationImportance.Default), (Quiet, "Sem som", NotificationImportance.Low), (Service, "ScreenFlow em funcionamento", NotificationImportance.Low),
            (Control, "Pedidos de controle do celular", NotificationImportance.High),
        })
            manager.CreateNotificationChannel(new NotificationChannel(id, name, importance));
    }

    private static NotificationManager Manager(Context context) => (NotificationManager)context.GetSystemService(Context.NotificationService)!;

    private static PendingIntent Open(Context context, string id, string? action = null)
    {
        var intent = new Intent().SetClassName(context, "com.morfy3d.screenflow.MainActivity")!.AddFlags(ActivityFlags.SingleTop | ActivityFlags.NewTask)!
            .PutExtra(ExtraId, id)!.PutExtra(ExtraAction, action)!;
        return PendingIntent.GetActivity(context, (id + action).GetHashCode(), intent, PendingIntentFlags.UpdateCurrent | PendingIntentFlags.Immutable)!;
    }

    private static Android.App.Notification.Action Button(Context context, string id, string action, string title, bool reply = false)
    {
        var intent = new Intent(context, typeof(NoticeActionReceiver)).PutExtra(ExtraId, id)!.PutExtra(ExtraAction, action)!;
        var flags = PendingIntentFlags.UpdateCurrent | (reply && OperatingSystem.IsAndroidVersionAtLeast(31) ? PendingIntentFlags.Mutable : reply ? 0 : PendingIntentFlags.Immutable);
        var pending = PendingIntent.GetBroadcast(context, (id + action).GetHashCode(), intent, flags)!;
        var builder = new Android.App.Notification.Action.Builder(Android.Graphics.Drawables.Icon.CreateWithResource(context, Resource.Drawable.ic_stat), title, pending);
        if (reply) builder.AddRemoteInput(new Android.App.RemoteInput.Builder(ReplyKey).SetLabel("Responder").Build());
        return builder.Build()!;
    }

    public static void Show(Context context, MobileNotice notice)
    {
        var record = notice.Record;
        var channel = record.Kind switch
        {
            NotificationKind.IncomingCall or NotificationKind.MissedCall => Calls,
            _ when notice.Quiet || !notice.Sound => Quiet,
            NotificationKind.ChannelMessage or NotificationKind.DirectMessage or NotificationKind.Mention => Messages,
            NotificationKind.FriendRequest or NotificationKind.FriendAccepted => Social,
            NotificationKind.PersonLive => Live,
            _ => Other,
        };
        var body = notice.HideContent ? "Abra o ScreenFlow para ver." : record.Body;
        var builder = new Android.App.Notification.Builder(context, channel)
            .SetSmallIcon(Resource.Drawable.ic_stat)!.SetContentTitle(record.Count > 1 ? $"{record.Title} ({record.Count})" : record.Title)!.SetContentText(body)!
            .SetStyle(new Android.App.Notification.BigTextStyle().BigText(body))!.SetAutoCancel(true)!.SetContentIntent(Open(context, record.Id))!
            .SetVisibility(notice.HideContent ? NotificationVisibility.Secret : NotificationVisibility.Private)!;
        if (record.GroupKey is { } group) builder.SetGroup(group);
        if (record.Kind == NotificationKind.IncomingCall)
        {
            builder.SetCategory(Android.App.Notification.CategoryCall)!.SetOngoing(true)!.SetTimeoutAfter(60_000);
            builder.AddAction(Button(context, record.Id, "recusar", "Recusar"));
            builder.AddAction(new Android.App.Notification.Action.Builder(Android.Graphics.Drawables.Icon.CreateWithResource(context, Resource.Drawable.ic_call), "Atender", Open(context, record.Id, "atender")).Build());
        }
        if (record.Kind is NotificationKind.DirectMessage or NotificationKind.ChannelMessage or NotificationKind.Mention)
        {
            builder.AddAction(Button(context, record.Id, "responder", "Responder", reply: true));
            builder.AddAction(Button(context, record.Id, "lida", "Marcar como lida"));
        }
        Manager(context).Notify(record.GroupKey ?? record.Id, 1, builder.Build());
    }

    public static void Hide(Context context, string id)
    {
        var record = ScreenFlowApp.Instance.Core.Notices.Center.Snapshot().FirstOrDefault(n => n.Id == id);
        Manager(context).Cancel(record?.GroupKey ?? id, 1);
    }
}

/// <summary>Os botões dos avisos (responder, marcar como lida, recusar).</summary>
[BroadcastReceiver(Name = "com.morfy3d.screenflow.NoticeActionReceiver", Enabled = true, Exported = false)]
public sealed class NoticeActionReceiver : BroadcastReceiver
{
    public override void OnReceive(Context? context, Intent? intent)
    {
        if (context is null || intent?.GetStringExtra(Notifier.ExtraId) is not { } id) return;
        var core = ScreenFlowApp.Instance.Core;
        var action = intent.GetStringExtra(Notifier.ExtraAction);
        if (action == "recusar") { core.Calls.Decline(); Notifier.Hide(context, id); return; }
        if (core.Notices.Center.Snapshot().FirstOrDefault(n => n.Id == id) is not { } record) return;
        var target = record.Target;
        if (action == "responder")
        {
            var text = Android.App.RemoteInput.GetResultsFromIntent(intent)?.GetCharSequence(Notifier.ReplyKey)?.Trim();
            if (string.IsNullOrEmpty(text)) return;
            ScreenFlowApp.Instance.Connect();
            var problem = TargetOf.Peer(target) is { } peer ? core.Direct.Send(peer, text) : TargetOf.Channel(core, target) is { } channel ? Reply(channel.Room, channel.Channel, text) : "A conversa não está aberta.";
            if (problem is not null) { Android.Widget.Toast.MakeText(context, problem, Android.Widget.ToastLength.Long)!.Show(); }
        }
        if (TargetOf.Peer(target) is { } read) core.Direct.MarkRead(read);
        else if (TargetOf.Channel(core, target) is { } open) { var before = open.Room.Channel; open.Room.OpenChannel(open.Channel); if (before.Length > 0) open.Room.OpenChannel(before); }
        core.Notices.Center.MarkRead(id);
        Notifier.Hide(context, id);
    }

    private static string? Reply(ChatRoom room, string channel, string text)
    {
        var before = room.Channel;
        room.OpenChannel(channel);
        var problem = room.Send(text);
        if (before.Length > 0) room.OpenChannel(before);
        return problem;
    }
}

/// <summary>Traduz o destino de um aviso para a conversa.</summary>
public static class TargetOf
{
    public static Guid? Peer(NotificationTarget target) => target.Type == NotificationTargetType.Direct ? target.PeerId : null;

    public static (ChatRoom Room, string Channel)? Channel(AppCore core, NotificationTarget target)
    {
        if (target.Type != NotificationTargetType.Channel || target.Channel is not { } channel) return null;
        var room = target.ServerId is { } id ? core.Spaces.FirstOrDefault(s => s.Space!.Id == id) : core.Local;
        return room is null ? null : (room, channel);
    }
}
