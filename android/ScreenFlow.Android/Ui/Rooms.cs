using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Presence;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>A sala da rede e os servidores.</summary>
public sealed class RoomsPage : ScrollPage
{
    public override int Tab => 3;
    protected override Topic Watches => Topic.Rooms | Topic.Messages | Topic.Voice | Topic.Settings | Topic.Direct;
    private static bool _servers;
    private ConversationList? _talks;
    private string _drawn = "";

    // Na lista de conversas, só redesenha quando algo dela mudou: quem está digitando na busca não perde o campo.
    protected override void Refresh()
    {
        if (!_servers && _drawn == ConversationList.State()) return;
        base.Refresh();
    }


    protected override void Build(LinearLayout column)
    {
        int rooms = Core.VisibleRooms.Sum(r => r.Unread), direct = Core.Direct.Unread;
        void Show(bool servers) { _servers = servers; base.Refresh(); }
        column.AddView(K.Segments((direct > 0 ? $"Conversas  {direct}" : "Conversas", !_servers, () => Show(false), Resource.Drawable.ic_chat),
            (rooms > 0 ? $"Servidores  {rooms}" : "Servidores", _servers, () => Show(true), Resource.Drawable.ic_server)), K.Gap(6));
        _drawn = ConversationList.State();
        if (!_servers) { (_talks ??= new ConversationList(this, base.Refresh)).Build(column); return; }
        K.Section(column, "Seus servidores");
        if (!Core.VisibleRooms.Any()) K.Empty(column, "Nenhum servidor ainda", "Servidores aparecem aqui para quem recebeu o convite. Crie o seu ou toque em “Usar convite”.", Resource.Drawable.ic_server);
        foreach (var room in Core.VisibleRooms)
        {
            var icon = room.IconId is { } id ? Core.Blobs.Get(id) : null;
            var detail = !room.Running ? room.Problem ?? "Desconectado" : $"{room.Online} online" + (room.InVoice ? " · você está na voz" : "");
            K.Item(column, K.Avatar(room.Title, icon, 44, room.IsSpace ? null : K.P.AccentGradient), room.Title, detail,
                room.Unread > 0 ? K.Badge($"{room.Unread}", K.P.Accent) : null, () => Host.Push(new RoomPage(room)),
                room.IsSpace ? () => K.Menu(room.Title,
                    (room.Running ? "Desconectar" : "Conectar", () => _ = Core.SetConnectedAsync(room, !room.Running)),
                    ("Sair deste servidor", async () => { if (await K.Confirm("Sair do servidor?", "As mensagens dele saem deste celular.", "Sair")) await Core.RemoveSpaceAsync(room); })) : null);
        }
        column.AddView(K.Even(
            K.Button("Criar", async () =>
            {
                if (await K.Prompt("Nome do servidor", "Nome") is not { Length: > 0 } name) return;
                var (room, error) = Core.CreateSpace(name);
                if (error is not null) K.Say("Servidor", error);
                if (room is not null) Host.Push(new RoomPage(room));
            }, ButtonKind.Secondary, Resource.Drawable.ic_add),
            K.Button("Usar convite", async () => { if (await K.Prompt("Convite", "Cole o convite") is { Length: > 0 } code) Host.OpenLink(code.Contains("://") ? code : InviteLinks.ForCode(code)); }, ButtonKind.Primary, Resource.Drawable.ic_link)), K.Gap(18));
    }
}

/// <summary>Uma sala: canais, voz e quem está.</summary>
public sealed class RoomPage(ChatRoom room) : ScrollPage
{
    public override string Title => room.Title;
    public override string? Subtitle => room.Running ? $"{room.Online} online" : null;
    public override View Lead() => K.Avatar(room.Title, room.IconId is { } id ? Core.Blobs.Get(id) : null, 38, room.IsSpace ? null : K.P.AccentGradient);
    protected override Topic Watches => Topic.Rooms | Topic.Messages | Topic.Voice;

    protected override void Build(LinearLayout column)
    {
        if (!room.Running)
        {
            K.Empty(column, "Sala desligada", room.Problem ?? "Você desconectou desta sala.", Resource.Drawable.ic_network);
            column.AddView(K.Button("Conectar", () => _ = room.IsSpace ? Core.SetConnectedAsync(room, true) : Core.SetLocalRoomAsync(true)), K.Gap(12));
            return;
        }
        if (room.InviteCode is { } code)
            column.AddView(K.Even(K.Button("Copiar convite", () => Host.Copy("Convite", InviteLinks.ForCode(code)), ButtonKind.Secondary, Resource.Drawable.ic_link),
                K.Button("Compartilhar", () => Host.Share(InviteLinks.ForCode(code)), ButtonKind.Secondary, Resource.Drawable.ic_send)), K.Gap(4));

        K.Section(column, "Canais de texto");
        foreach (var channel in room.TextChannels)
            K.Item(column, K.IconTile(Resource.Drawable.ic_hash, K.P.AccentGradient, 38), channel.Title, channel.Notify switch { ChannelNotifyMode.All => null, var mode => "Avisos: " + NotifyText(mode) },
                channel.Unread > 0 ? K.Badge($"{channel.Unread}", K.P.Accent) : null,
                () => { room.OpenChannel(channel.Key); Host.Push(ChatPage.Channel(room)); },
                () => ChannelMenu(RoomChannelKind.Text, channel));
        Create(column, RoomChannelKind.Text, "Novo canal de texto");

        K.Section(column, "Canais de voz");
        foreach (var channel in room.VoiceChannels)
        {
            var members = room.VoiceMembers(channel.Name);
            var here = room.InVoice && RoomChannels.SameName(room.VoiceChannel!, channel.Name);
            K.Item(column, K.IconTile(Resource.Drawable.ic_headset, here ? K.P.AccentGradient : K.P.CameraGradient, 38, here), channel.Title,
                members.Count == 0 ? "Ninguém" : string.Join(", ", members.Select(m => m.Name + (m.Speaking ? " 🔊" : m.Muted ? " (mudo)" : ""))),
                here ? K.Badge("VOCÊ", K.P.Success) : null,
                async () =>
                {
                    if (here) return;
                    if (!await Host.Ensure(Android.Manifest.Permission.RecordAudio, "Para falar no canal de voz, o ScreenFlow precisa usar o microfone.")) return;
                    await Host.EnsureNotifications();
                    if (await Core.JoinVoiceAsync(room, channel.Name) is { } problem) K.Say("Voz", problem);
                },
                () => ChannelMenu(RoomChannelKind.Voice, channel));
        }
        Create(column, RoomChannelKind.Voice, "Novo canal de voz");
        if (room.InVoice)
        {
            column.AddView(K.Even(
                K.Button(Core.Muted ? "Ativar microfone" : "Silenciar", () => { Core.SetMuted(!Core.Muted); Refresh(); }, ButtonKind.Secondary, Core.Muted ? Resource.Drawable.ic_mic_off : Resource.Drawable.ic_mic),
                K.Button("Sair da voz", () => _ = Core.LeaveVoiceAsync(), ButtonKind.Danger, Resource.Drawable.ic_call_end)), K.Gap(12));
        }

        var people = room.People();
        K.Section(column, $"Pessoas ({people.Count})");
        foreach (var person in people)
        {
            var avatar = person.AvatarId is { } id ? Core.Blobs.Get(id) : null;
            K.Item(column, K.Avatar(person.Name, avatar, online: true), person.Me ? person.Name + " (você)" : person.Name, person.Detail,
                person.Live ? K.Badge("AO VIVO", K.P.Live) : null, person.Me ? () => Host.Push(new ProfilePage()) : () => PersonMenu(person));
        }
    }

    private static string NotifyText(ChannelNotifyMode mode) => mode switch { ChannelNotifyMode.All => "todas", ChannelNotifyMode.MentionsOnly => "só menções", _ => "silenciado" };

    private void Create(LinearLayout column, RoomChannelKind kind, string text)
    {
        if (!room.Can(SpacePermission.ManageChannels)) return;
        column.AddView(K.Button(text, async () =>
        {
            if (await K.Prompt(text, "Nome") is not { Length: > 0 } name) return;
            if (room.CreateChannel(kind, name) is { } problem) K.Say("Canal", problem);
        }, ButtonKind.Ghost, Resource.Drawable.ic_add), K.Gap(4));
    }

    private void ChannelMenu(RoomChannelKind kind, ChannelView channel)
    {
        var items = new List<(string, Action)>();
        if (kind == RoomChannelKind.Text)
        {
            foreach (var mode in Enum.GetValues<ChannelNotifyMode>())
                items.Add(($"{(channel.Notify == mode ? "● " : "")}Avisos: {NotifyText(mode)}", () => { room.SetNotifyMode(channel.Key, mode); Refresh(); }));
        }
        if (channel.CanDelete)
        {
            items.Add(("Renomear", async () => { if (await K.Prompt("Renomear canal", "Nome", channel.Name) is { Length: > 0 } name && room.RenameChannel(kind, channel.Name, name) is { } problem) K.Say("Canal", problem); }));
            items.Add(("Apagar canal", async () => { if (await K.Confirm("Apagar canal?", channel.Title, "Apagar") && room.DeleteChannel(kind, channel.Name) is { } problem) K.Say("Canal", problem); }));
        }
        if (items.Count > 0) K.Menu(channel.Title, items.ToArray());
    }

    private void PersonMenu(PersonView person)
    {
        var items = new List<(string, Action)>
        {
            ("Mensagem", () => { if (Core.Direct.Open(person.Id, person.Name) is { } problem) K.Say("Mensagem", problem); else Host.Push(ChatPage.Direct(person.Id)); }),
            ("Ligar", () => _ = Host.CallAsync(person.Id)),
            ("Adicionar amigo", () => { if (Core.Direct.RequestFriend(person.Id) is { } problem) K.Say("Amizade", problem); else Host.Toast("Pedido enviado."); }),
        };
        if (person.Live && room.Peer(person.Id) is { } peer)
            items.Insert(0, ("Assistir", () => Host.Watch(new WatchTarget(peer.WatchAddress.ToString(), peer.Presence.ControlPort, person.Name, person.Id, room, Mode: peer.Presence.LiveMode))));
        items.Add(("Volume da voz", () =>
        {
            K.Sheet("Volume da voz", null, (column, _) => K.Slider(column, person.Name, 0, 2, Core.Settings.PeerVolumes.GetValueOrDefault(person.Id.ToString("N"), 1), v => $"{v:P0}", v => Core.SetPeerVolume(person.Id, v))).Show();
        }));
        var blocked = Core.Settings.Blocked.ContainsKey(person.Id.ToString("N")) || Core.Settings.Blocked.ContainsKey(person.Id.ToString());
        items.Add((blocked ? "Desbloquear" : "Bloquear", async () =>
        {
            if (!blocked && !await K.Confirm("Bloquear?", $"Você não recebe mais nada de {person.Name}.", "Bloquear")) return;
            Core.Block(person.Id, person.Name, !blocked);
        }));
        K.Menu(person.Name, items.ToArray());
    }
}
