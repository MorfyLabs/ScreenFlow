using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Room;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>A lista de conversas: amigos, quem já conversou com você e quem está na rede agora.</summary>
public sealed class ConversationList(Page page, Action refresh)
{
    private string _search = "", _filter = "Todas";
    private MainActivity Host => page.Host;
    private Kit K => Host.Kit;
    private static AppCore Core => ScreenFlowApp.Instance.Core;

    /// <summary>O que a lista mostra: se não mudou, não precisa redesenhar (quem está digitando na busca não perde o campo).</summary>
    public static string State() => string.Join("|", Core.Direct.Conversations().Select(c => $"{c.Peer:N}{c.Name}{c.Avatar}{c.Online}{c.Friend}{c.Unread}{c.Last?.Id}{c.Last?.State}{c.KeyChanged}"))
        + string.Join("|", Core.Direct.Contacts.Where(c => c.Friend == FriendState.Incoming).Select(c => c.Id)) + Core.VisibleRooms.Sum(r => r.Unread);

    public void Build(LinearLayout column)
    {
        var list = K.Column();
        var search = K.Input("Pesquisar", _search, InputTypes.ClassText);
        search.SetPadding(K.Dp(46), K.Dp(8), K.Dp(16), K.Dp(8));
        search.SetSingleLine(true);
        search.TextChanged += (_, _) => { _search = search.Text ?? ""; Fill(list); };
        var field = new FrameLayout(Host);
        field.AddView(search, new FrameLayout.LayoutParams(-1, -2));
        field.AddView(K.Icon(Resource.Drawable.ic_search, K.P.TextSubtle, 20), new FrameLayout.LayoutParams(K.Dp(20), K.Dp(20), GravityFlags.CenterVertical) { LeftMargin = K.Dp(16) });
        column.AddView(field, K.Gap(14));
        column.AddView(K.Chips(new[] { "Todas", "Não lidas", "Amigos", "Online" }.Select(f => K.Chip(f, _filter == f, () => { _filter = f; refresh(); })).ToArray()), K.Gap(10));

        foreach (var request in Core.Direct.Contacts.Where(c => c.Friend == FriendState.Incoming))
        {
            var card = K.Card(column, top: 12);
            card.AddView(K.Bold($"{request.Name} quer ser seu amigo"));
            card.AddView(K.Even(
                K.Button("Recusar", () => { Core.Direct.Chat.EndFriend(request.Id, DateTimeOffset.UtcNow); refresh(); }, ButtonKind.Secondary),
                K.Button("Aceitar", () => { Core.Direct.Chat.AcceptFriend(request.Id, DateTimeOffset.UtcNow); refresh(); }, ButtonKind.Primary, Resource.Drawable.ic_check)), K.Gap(10));
        }
        column.AddView(list, K.Gap(8));
        Fill(list);
    }

    private void Fill(LinearLayout list)
    {
        list.RemoveAllViews();
        var all = Core.Direct.Conversations();
        var shown = all.Where(c => _search.Length == 0 || c.Name.Contains(_search, StringComparison.CurrentCultureIgnoreCase) || c.Last?.Text.Contains(_search, StringComparison.CurrentCultureIgnoreCase) == true)
            .Where(c => _filter switch { "Não lidas" => c.Unread > 0, "Amigos" => c.Friend == FriendState.Friends, "Online" => c.Online, _ => true }).ToList();
        if (shown.Count == 0)
        {
            if (all.Count == 0) K.Empty(list, "Nenhuma conversa ainda", "Amigos e quem estiver com o ScreenFlow aberto na sua rede ou nos seus servidores aparecem aqui.", Resource.Drawable.ic_people);
            else K.Empty(list, "Nada por aqui", "Nenhuma conversa com esse filtro.", Resource.Drawable.ic_search);
            return;
        }
        var talks = shown.Where(c => c.Last is not null).ToList();
        foreach (var talk in talks) list.AddView(Row(talk));
        var others = shown.Where(c => c.Last is null).ToList();
        if (others.Count == 0) return;
        K.Section(list, "Conversar com");
        foreach (var person in others) list.AddView(Row(person));
    }

    private View Row(Conversation c)
    {
        var row = K.Row();
        row.SetPadding(K.Dp(6), K.Dp(9), K.Dp(6), K.Dp(9));
        var photo = K.Avatar(c.Name, c.Avatar is { } id ? Core.Blobs.Get(id) : null, 52, online: c.Online);
        ((LinearLayout.LayoutParams)photo.LayoutParameters!).RightMargin = K.Dp(13);
        row.AddView(photo);
        var texts = K.Column();
        var top = K.Row();
        var name = K.Bold(c.Name, 16);
        name.SetMaxLines(1);
        name.Ellipsize = TextUtils.TruncateAt.End;
        top.AddView(name, Kit.Weight());
        if (c.Last is { } last) top.AddView(K.Text(ChatText.When(last.Time, DateTime.Now), 12, c.Unread > 0 ? K.P.AccentText : K.P.TextMuted, c.Unread > 0 ? "Inter-SemiBold" : "Inter-Regular"));
        texts.AddView(top);
        var bottom = K.Row();
        if (c is { Mine: true, Last: { } mine })
        {
            var state = mine.State switch { DirectState.Delivered => Ticks.Delivered, DirectState.Sent => Ticks.Sent, _ => Ticks.Waiting };
            var ticks = new ImageView(Host);
            ticks.SetImageDrawable(new TicksDrawable(state, state == Ticks.Delivered ? K.P.AccentText : K.P.TextMuted, K.Dp(100) / 100f));
            bottom.AddView(ticks, new LinearLayout.LayoutParams(-2, -2) { RightMargin = K.Dp(5) });
        }
        var preview = c.KeyChanged ? "⚠ A identidade desta pessoa mudou"
            : c.Last is { } m ? DirectChat.Preview(m with { Text = DirectQuote.Split(m.Text).Text })
            : c.Friend == FriendState.Friends ? "Amigo · toque para conversar" : c.Friend == FriendState.Outgoing ? "Pedido de amizade enviado" : "Na sua rede ou servidor agora";
        var detail = K.Text(preview, 14, c.Unread > 0 ? K.P.Text : K.P.TextMuted);
        detail.SetMaxLines(1);
        detail.Ellipsize = TextUtils.TruncateAt.End;
        bottom.AddView(detail, Kit.Weight());
        if (c.Unread > 0)
        {
            var count = K.Text(c.Unread > 99 ? "99+" : $"{c.Unread}", 11.5, K.P.OnAccent, "Inter-Bold");
            count.Gravity = GravityFlags.Center;
            count.SetMinWidth(K.Dp(21));
            count.SetPadding(K.Dp(6), 0, K.Dp(6), 0);
            count.Background = K.Gradient(K.P.AccentGradient, 11);
            bottom.AddView(count, new LinearLayout.LayoutParams(-2, K.Dp(21)) { LeftMargin = K.Dp(8) });
        }
        texts.AddView(bottom, K.Gap(4));
        row.AddView(texts, Kit.Weight());
        K.Clickable(row, () =>
        {
            if (Core.Direct.Open(c.Peer, c.Name) is { } problem) K.Say(c.Name, problem);
            else Host.Push(ChatPage.Direct(c.Peer));
        }, 18);
        row.LongClick += (_, _) => K.Menu(c.Name,
            ("Ligar", () => _ = Host.CallAsync(c.Peer)),
            ("Dados do contato", () => { if (Core.Direct.Open(c.Peer, c.Name) is { } problem) K.Say(c.Name, problem); else Host.Push(new ContactPage(c.Peer)); }),
            ("Apagar conversa", async () => { if (await K.Confirm("Apagar conversa?", "Só neste celular.", "Apagar")) Core.Direct.Delete(c.Peer); }));
        row.ContentDescription = $"{c.Name}, {(c.Online ? "online" : "offline")}, {preview}" + (c.Unread > 0 ? $", {c.Unread} não lidas" : "");
        return row;
    }
}

public sealed class FriendsPage : ScrollPage
{
    private ConversationList? _list;
    public override string Title => "Conversas";
    protected override Topic Watches => Topic.Direct | Topic.Rooms;
    private string _drawn = "";
    protected override void Refresh() { if (_drawn != ConversationList.State()) base.Refresh(); }
    protected override void Build(LinearLayout column) { _drawn = ConversationList.State(); (_list ??= new ConversationList(this, base.Refresh)).Build(column); }
}

/// <summary>Os dados de uma pessoa: foto, ligar, amizade, código de segurança.</summary>
public sealed class ContactPage(Guid peer) : ScrollPage
{
    public override string Title => "Dados do contato";
    protected override Topic Watches => Topic.Direct | Topic.Rooms;

    protected override void Build(LinearLayout column)
    {
        var contact = Core.Direct.Contacts.FirstOrDefault(c => c.Id == peer);
        var name = Core.Direct.NameOf(peer);
        var online = Core.Direct.IsOnline(peer);
        var head = K.Column();
        head.SetGravity(GravityFlags.CenterHorizontal);
        head.AddView(K.Avatar(name, contact?.Avatar is { } id ? Core.Blobs.Get(id) : null, 124));
        var title = K.Text(name, 25, K.P.Text, "InterDisplay-Bold");
        title.Gravity = GravityFlags.Center;
        head.AddView(title, K.Gap(14));
        var status = K.Text(online ? "online" : "offline", 14, online ? K.P.AccentText : K.P.TextMuted, "Inter-Medium");
        status.Gravity = GravityFlags.Center;
        head.AddView(status, K.Gap(4));
        column.AddView(head, K.Gap(10));

        View Tile(int icon, string text, Action action)
        {
            var tile = K.Column();
            tile.SetGravity(GravityFlags.CenterHorizontal);
            tile.SetPadding(0, K.Dp(14), 0, K.Dp(12));
            tile.Background = K.Glass(18);
            tile.AddView(K.Icon(icon, K.P.AccentText, 24));
            var label = K.Text(text, 13, K.P.Text, "Inter-Medium");
            label.Gravity = GravityFlags.Center;
            tile.AddView(label, K.Gap(7));
            K.Press(tile);
            K.Clickable(tile, action, 18);
            return tile;
        }
        column.AddView(K.Even(
            Tile(Resource.Drawable.ic_chat, "Mensagem", () => { Host.Pop(); if (!Host.InChat) Host.Push(ChatPage.Direct(peer)); }),
            Tile(Resource.Drawable.ic_call, "Ligar", () => _ = Host.CallAsync(peer))), K.Gap(20));

        K.Section(column, "Amizade");
        var friend = contact?.Friend ?? FriendState.None;
        K.Item(column, K.IconTile(Resource.Drawable.ic_people, K.P.PartyGradient),
            friend switch { FriendState.Friends => "Vocês são amigos", FriendState.Outgoing => "Pedido enviado", FriendState.Incoming => "Pediu para ser seu amigo", _ => "Adicionar aos amigos" },
            friend switch { FriendState.Friends => "Toque para desfazer", FriendState.Incoming => "Toque para aceitar", FriendState.Outgoing => "Esperando a resposta", _ => "Amigos ficam sempre na sua lista" },
            click: async () =>
            {
                if (friend == FriendState.Friends) { if (await K.Confirm("Desfazer a amizade?", name, "Desfazer")) Core.Direct.Chat.EndFriend(peer, DateTimeOffset.UtcNow); }
                else if (friend == FriendState.Incoming) Core.Direct.Chat.AcceptFriend(peer, DateTimeOffset.UtcNow);
                else if (friend == FriendState.None && Core.Direct.RequestFriend(peer) is { } problem) K.Say("Amizade", problem);
                Refresh();
            });

        if (Core.Direct.Chat.SafetyCode(peer) is { } code)
        {
            K.Section(column, "Criptografia");
            K.Item(column, K.IconTile(Resource.Drawable.ic_lock, K.P.AccentGradient), "Código de segurança", $"{code}\nCompare com o que aparece no aparelho da pessoa: se for igual, ninguém está no meio.", click: () => Host.Copy("Código de segurança", code));
        }
        column.AddView(K.Button("Apagar a conversa", async () => { if (await K.Confirm("Apagar conversa?", "Só neste celular.", "Apagar")) { Core.Direct.Delete(peer); Host.Go(3); } }, ButtonKind.Secondary, Resource.Drawable.ic_trash), K.Gap(24));
        column.AddView(K.Button($"Bloquear {name}", async () => { if (await K.Confirm($"Bloquear {name}?", "A pessoa não consegue mais mandar mensagem nem ligar. Dá para desfazer em Configurações, Privacidade.", "Bloquear")) { Core.Block(peer, name, true); Host.Go(3); } }, ButtonKind.Danger), K.Gap(10));
    }
}
