using Android.Text;
using Android.Widget;
using ScreenFlow.Core.Room;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Como este celular alcança os outros: endereços, servidor ScreenFlow, sala privada e redes com senha.</summary>
public sealed class NetworkPage : ScrollPage
{
    public override int Tab => 2;
    protected override Topic Watches => Topic.Settings | Topic.Rooms;

    public static IEnumerable<(string Name, string Address)> Addresses()
    {
        var list = new List<(string, string)>();
        try
        {
            foreach (var adapter in System.Net.NetworkInformation.NetworkInterface.GetAllNetworkInterfaces())
            {
                if (adapter.OperationalStatus != System.Net.NetworkInformation.OperationalStatus.Up) continue;
                foreach (var address in adapter.GetIPProperties().UnicastAddresses)
                    if (address.Address.AddressFamily == System.Net.Sockets.AddressFamily.InterNetwork && !System.Net.IPAddress.IsLoopback(address.Address))
                        list.Add((Label(adapter.Name), address.Address.ToString()));
            }
        }
        catch (System.Net.NetworkInformation.NetworkInformationException) { }
        return list;
    }

    private static string Label(string adapter) => adapter.StartsWith("wlan") ? "Wi-Fi" : adapter.StartsWith("tun") ? "VPN"
        : adapter.StartsWith("rmnet") || adapter.StartsWith("ccmni") ? "Dados móveis" : adapter;

    protected override void Build(LinearLayout column)
    {
        K.Heading(column, "Rede", "Conexões", "Na mesma rede, tudo se encontra sozinho. De longe, use um servidor ScreenFlow ou uma VPN sua.");
        K.Section(column, "Endereços deste celular");
        var addresses = Addresses().ToList();
        if (addresses.Count == 0) K.Empty(column, "Sem rede", "Ligue o Wi-Fi ou a VPN.", Resource.Drawable.ic_network);
        foreach (var (name, address) in addresses)
            K.Item(column, K.IconTile(Resource.Drawable.ic_network, K.P.CameraGradient), address, name, click: () => Host.Copy("Endereço", address));
        if (Core.NetworkProblem is { } problem) K.Empty(column, "Problema na rede", problem);

        K.Section(column, "Servidor ScreenFlow");
        var server = Core.Settings.ServerAddress;
        var status = string.IsNullOrEmpty(server) ? "Não usado. Toque para informar o endereço do seu servidor."
            : Core.ServerProblem ?? (Core.Local.ServerStatus is { } state ? state.Text : Core.ServerControl is not null ? "Endereço encontrado" : "Procurando…");
        K.Item(column, K.IconTile(Resource.Drawable.ic_server, K.P.AccentGradient), string.IsNullOrEmpty(server) ? "Configurar servidor" : server, status, click: async () =>
        {
            var answer = await K.Form("Servidor ScreenFlow", "Deixe o endereço vazio para não usar.", "Salvar",
                ("endereço[:porta]", server ?? "", InputTypes.ClassText | InputTypes.TextVariationUri),
                ("senha (se tiver)", Core.Settings.Secrets.ServerPassword ?? "", InputTypes.ClassText | InputTypes.TextVariationPassword));
            if (answer is null) return;
            if (await Core.SetServerAsync(answer[0]?.Trim(), answer[1]) is { } error) K.Say("Servidor", error);
            Refresh();
        });
        if (!string.IsNullOrEmpty(server))
            K.Toggle(column, "Transmitir pelo servidor", "Quem está longe assiste através dele.", Core.Settings.TransmitViaServer, v => { Core.Settings.TransmitViaServer = v; Core.Save(); });

        K.Section(column, "Sala da rede");
        K.Toggle(column, "Entrar na sala da rede local", "Aparecer para quem está na mesma rede e ver quem está transmitindo.", Core.Settings.JoinLocalRoom, v => _ = Core.SetLocalRoomAsync(v));
        if (Core.PrivateRoom is { } room)
        {
            K.Item(column, K.IconTile(Resource.Drawable.ic_lock, K.P.PartyGradient), "Sala privada ligada", "Só quem tem o convite entra. Toque para opções.", click: () => K.Menu("Sala privada",
                ("Copiar convite", (Action)(() => Host.Copy("Convite", InviteLinks.ForCode(room.ToCode())))),
                ("Compartilhar convite", (Action)(() => Host.Share(InviteLinks.ForCode(room.ToCode())))),
                ("Sair da sala privada", (Action)(() => { Core.UsePrivateRoom(null); Refresh(); }))));
        }
        else
        {
            column.AddView(K.Even(
                K.Button("Sala privada", () => { var created = Core.CreatePrivateRoom(); Host.Copy("Convite", InviteLinks.ForCode(created.ToCode())); Refresh(); }, ButtonKind.Secondary, Resource.Drawable.ic_lock),
                K.Button("Usar convite", async () => { if (await K.Prompt("Convite", "screenflow://convite/…") is { Length: > 0 } text) Host.OpenLink(text.Contains("://") ? text : InviteLinks.ForCode(text)); }, ButtonKind.Secondary, Resource.Drawable.ic_link)), K.Gap(10));
        }

        K.Section(column, "Entrar numa rede com senha");
        K.Item(column, K.IconTile(Resource.Drawable.ic_add, K.P.AccentGradient), "Nome e senha da rede", "Os mesmos criados no PC (precisa estar na mesma rede, VPN ou servidor).", click: async () =>
        {
            var answer = await K.Form("Entrar numa rede", null, "Entrar", ("nome da rede", "", InputTypes.ClassText), ("senha", "", InputTypes.ClassText | InputTypes.TextVariationPassword));
            if (answer is null || string.IsNullOrWhiteSpace(answer[0])) return;
            Host.Toast("Procurando a rede…");
            var (joined, error) = await Core.JoinNetworkAsync(answer[0]!.Trim(), answer[1] ?? "");
            if (error is not null) K.Say("Rede", error);
            if (joined is not null) Host.Push(new RoomPage(joined));
        });
        K.Item(column, K.IconTile(Resource.Drawable.ic_chart, K.P.CameraGradient), "Diagnóstico", "Portas, permissões, encoders e registros", click: () => Host.Push(new DiagnosticsPage()));
    }
}
