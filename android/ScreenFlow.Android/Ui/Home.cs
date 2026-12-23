using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Media;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

internal static class Rows
{
    /// <summary>Um computador ao vivo (só o que respondeu na rede ou está na sala agora).</summary>
    public static void Live(Page page, Kit k, LinearLayout column, LiveComputer live)
    {
        var mode = live.Target.Mode;
        var icon = mode switch { StreamMode.Camera => Resource.Drawable.ic_camera, StreamMode.AudioOnly => Resource.Drawable.ic_music, _ => Resource.Drawable.ic_screen };
        var gradient = mode switch { StreamMode.Camera => k.P.CameraGradient, StreamMode.AudioOnly => k.P.PartyGradient, _ => k.P.LiveGradient };
        var detail = string.Join(" · ", new[] { live.Detail, live.Network, live.Viewers > 0 ? $"{live.Viewers} assistindo" : null, live.PinRequired ? "pede PIN" : null }.Where(s => !string.IsNullOrEmpty(s)));
        k.Item(column, k.IconTile(icon, gradient, solid: true), live.Target.Name, detail, k.Badge("AO VIVO", k.P.Live), () => page.Host.Watch(live.Target));
    }

    public static void Saved(Page page, Kit k, LinearLayout column, SavedComputer computer)
    {
        var core = ScreenFlowApp.Instance.Core;
        View star = k.IconButton(Resource.Drawable.ic_star, computer.Favorite ? "Tirar dos favoritos" : "Favoritar",
            () => core.Computers.Edit(computer, c => c.Favorite = !c.Favorite), computer.Favorite ? k.P.Amber : k.P.TextSubtle, size: 40);
        var used = computer.LastUsed is { } when ? $" · usado {when.LocalDateTime:dd/MM HH:mm}" : "";
        k.Item(column, k.IconTile(Resource.Drawable.ic_computer, k.P.CameraGradient), computer.Title, $"{computer.Host}:{computer.Port}{used}", star,
            () => page.Host.Watch(new WatchTarget(computer.Host, computer.Port, computer.Title)),
            () => k.Menu(computer.Title,
                ("Renomear", async () => { if (await k.Prompt("Nome do computador", "Nome", computer.Title) is { } name) core.Computers.Edit(computer, c => c.Alias = name.Length == 0 ? null : name); }),
                ("Copiar endereço", () => page.Host.Copy("Endereço", $"{computer.Host}:{computer.Port}")),
                ("Remover da lista", () => core.Computers.Remove(computer))));
    }

    public static async Task Manual(Page page, Kit k)
    {
        var text = await k.Prompt("Conectar por endereço", "192.168.0.10 ou nome:porta", type: InputTypes.TextVariationUri | InputTypes.ClassText,
            message: "O endereço aparece no ScreenFlow do computador, na tela de transmitir.", ok: "Conectar");
        if (string.IsNullOrEmpty(text)) return;
        if (text.StartsWith("screenflow:", StringComparison.OrdinalIgnoreCase)) { page.Host.OpenLink(text); return; }
        if (ComputerFinder.Parse(text) is not { } target) { k.Say("Endereço", "Não entendi esse endereço. Use IP ou nome, com a porta se não for a padrão."); return; }
        page.Host.Watch(target);
    }
}

public sealed class HomePage : ScrollPage
{
    public override int Tab => 0;
    protected override Topic Watches => Topic.Computers | Topic.Live | Topic.Settings;

    protected override void Build(LinearLayout column)
    {
        var hour = DateTime.Now.Hour;
        K.Heading(column, hour is >= 5 and < 12 ? "Bom dia" : hour is >= 12 and < 18 ? "Boa tarde" : "Boa noite", Core.Settings.DeviceName);

        // O cartão principal: o degradê do tema escurecido, para o texto branco ler bem em qualquer cor.
        uint Deep(uint c, double t) => MobileThemes.Mix(c, 0xFF070A14, t);
        var brand = K.P.BrandGradient;
        var hero = new FrameLayout(Host) { Background = new GlassDrawable([Deep(brand[0], 0.52), Deep(brand[1], 0.64), Deep(brand[^1], 0.70)], K.P.AccentGradient, [K.Dp(28)], K.Dp(1.2)), ClipToOutline = true };
        var mark = K.Icon(Resource.Drawable.logo_body, 0xFFFFFFFF);
        mark.Alpha = 0.09f;
        hero.AddView(mark, new FrameLayout.LayoutParams(K.Dp(190), K.Dp(158), GravityFlags.Top | GravityFlags.End) { TopMargin = K.Dp(-22), RightMargin = K.Dp(-46) });
        var inside = K.Column(22);
        inside.AddView(K.Text("Assistir um\ncomputador", 25, 0xFFFFFFFF, "InterDisplay-Bold"));
        inside.AddView(K.Text("Os PCs que estão transmitindo na sua rede aparecem sozinhos.", 14, 0xD9FFFFFF), K.Gap(8));
        inside.AddView(K.Button("Ver computadores", () => Host.Go(1), ButtonKind.Primary, Resource.Drawable.ic_computer), K.Gap(20));
        var address = K.Row(K.Icon(Resource.Drawable.ic_link, 0xFFFFFFFF, 18));
        address.SetGravity(GravityFlags.Center);
        address.SetMinimumHeight(K.Dp(48));
        address.AddView(K.Bold("Conectar por endereço", 14, 0xFFFFFFFF), new LinearLayout.LayoutParams(-2, -2) { LeftMargin = K.Dp(9) });
        address.Background = K.Box(0x1FFFFFFF, 16, 0x33FFFFFF);
        K.Clickable(address, () => _ = Rows.Manual(this, K), 16);
        inside.AddView(address, K.Gap(10));
        hero.AddView(inside);
        column.AddView(hero, K.Gap(18));

        View Tile(int icon, uint[] gradient, string title, string detail, Action open)
        {
            var card = K.Card(click: open);
            card.AddView(K.IconTile(icon, gradient, 44));
            card.AddView(K.Bold(title, 15), K.Gap(14));
            var text = K.Muted(detail, 12);
            text.SetMaxLines(1);
            card.AddView(text, K.Gap(2));
            return card;
        }
        column.AddView(K.Even(
            Tile(Resource.Drawable.ic_screen, K.P.AccentGradient, "Transmitir", "Tela ou câmera", () => Host.Push(new TransmitPage())),
            Tile(Resource.Drawable.ic_chat, K.P.PartyGradient, "Salas", "Chat e voz", () => Host.Go(3))), K.Gap(12));
        column.AddView(K.Even(
            Tile(Resource.Drawable.ic_people, K.P.LiveGradient, "Amigos", "Conversas", () => Host.Push(new FriendsPage())),
            Tile(Resource.Drawable.ic_file, K.P.CameraGradient, "Arquivos", "Recebidos", () => Host.Push(new FilesPage()))), K.Gap(10));

        K.Section(column, "Ao vivo agora");
        var live = Core.Computers.Now();
        if (live.Count == 0) K.Empty(column, Core.Computers.Scanning ? "Procurando…" : "Ninguém transmitindo agora", "Abra o ScreenFlow no PC, comece a transmitir e deixe os dois na mesma rede.", Resource.Drawable.ic_screen);
        foreach (var computer in live.Take(4)) Rows.Live(this, K, column, computer);

        var saved = Core.Settings.Computers.Where(c => c.Favorite || c.LastUsed is not null).OrderByDescending(c => c.Favorite).ThenByDescending(c => c.LastUsed).Take(4).ToList();
        if (saved.Count > 0)
        {
            K.Section(column, "Favoritos e recentes");
            foreach (var computer in saved) Rows.Saved(this, K, column, computer);
        }

    }
}

public sealed class ComputersPage : ScrollPage
{
    private string _filter = "todos";
    public override int Tab => 1;
    protected override Topic Watches => Topic.Computers | Topic.Settings;

    public override void Shown() => Core.Computers.Rescan();

    protected override void Build(LinearLayout column)
    {
        K.Heading(column, "Computadores", "Seus PCs", "Encontrados na rede local, na sala e os que você salvou.");
        column.AddView(K.Even(
            K.Button(Core.Computers.Scanning ? "Procurando…" : "Procurar", () => { Core.Computers.Rescan(); Refresh(); }, ButtonKind.Secondary, Resource.Drawable.ic_refresh),
            K.Button("Por endereço", () => _ = Rows.Manual(this, K), ButtonKind.Primary, Resource.Drawable.ic_add)), K.Gap(14));
        TextView Filter(string id, string text) => K.Chip(text, _filter == id, () => { _filter = id; Refresh(); });
        column.AddView(K.Chips(Filter("todos", "Todos"), Filter("aovivo", "Ao vivo"), Filter("favoritos", "Favoritos"), Filter("recentes", "Recentes")), K.Gap(12));

        var live = Core.Computers.Now();
        if (_filter is "todos" or "aovivo")
        {
            K.Section(column, "Ao vivo agora");
            if (live.Count == 0) K.Empty(column, Core.Computers.Scanning ? "Procurando na rede…" : "Nenhum PC transmitindo respondeu",
                "Confira se o PC está transmitindo, na mesma rede Wi-Fi (ou VPN) e liberado no firewall. Redes de convidados costumam isolar os aparelhos.", Resource.Drawable.ic_computer);
            foreach (var computer in live) Rows.Live(this, K, column, computer);
        }
        if (_filter == "aovivo") return;
        var saved = Core.Settings.Computers.AsEnumerable();
        if (_filter == "favoritos") saved = saved.Where(c => c.Favorite);
        if (_filter == "recentes") saved = saved.Where(c => c.LastUsed is not null).OrderByDescending(c => c.LastUsed);
        else saved = saved.OrderByDescending(c => c.Favorite).ThenBy(c => c.Title, StringComparer.CurrentCultureIgnoreCase);
        var list = saved.ToList();
        K.Section(column, "Salvos");
        if (list.Count == 0) K.Empty(column, "Nada salvo ainda", "Os computadores em que você se conectar ficam aqui. Toque e segure para renomear ou remover.", Resource.Drawable.ic_star);
        foreach (var computer in list) Rows.Saved(this, K, column, computer);
        if (Core.Computers.LastScan is { } scan) column.AddView(K.Muted($"Última busca: {scan.LocalDateTime:HH:mm:ss}"), K.Gap(14));
    }
}
