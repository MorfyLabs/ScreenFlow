using ScreenFlow.Core.Control;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Mobile.Tests;

public class ViewportTests
{
    private static VideoViewport Portrait() { var v = new VideoViewport(); v.Resize(1080, 2400); v.SetVideo(1920, 1080); return v; }

    [Fact]
    public void Letterbox_is_outside_the_video()
    {
        var v = Portrait();
        Assert.Null(v.ToVideo(540, 100));
        Assert.Equal((0.5, 0.5), v.ToVideo(540, 1200));
        var corner = v.ToVideo(0, v.Top)!.Value;
        Assert.Equal(0, corner.X, 4); Assert.Equal(0, corner.Y, 4);
    }

    [Fact]
    public void Zoom_keeps_the_point_under_the_fingers()
    {
        var v = Portrait();
        var before = v.ToVideo(300, 1200)!.Value;
        v.ZoomBy(3, 300, 1200);
        var after = v.ToVideo(300, 1200)!.Value;
        Assert.Equal(before.X, after.X, 3); Assert.Equal(3, v.Zoom, 3);
        var (x, y) = v.ToView(after.X, after.Y);
        Assert.Equal(300, x, 1f); Assert.Equal(1200, y, 1f);
    }

    [Fact]
    public void Pan_and_zoom_are_limited()
    {
        var v = Portrait();
        v.Pan(9999, 9999);
        Assert.Equal((0f, 0f), (v.PanX, v.PanY));
        v.ZoomBy(100, 540, 1200);
        Assert.Equal(VideoViewport.MaxZoom, v.Zoom);
        v.Pan(1e6f, 0);
        Assert.Equal(0, v.Left, 0.5f);
        v.ZoomBy(float.NaN, 0, 0);
        Assert.True(float.IsFinite(v.Left));
    }

    [Fact]
    public void Rotation_fits_again()
    {
        var v = Portrait();
        v.Resize(2400, 1080);
        Assert.Equal(1080, v.Height, 0.5f);
        v.SetFill(true);
        Assert.Equal(2400, v.Width, 0.5f);
    }
}

public class TouchTests
{
    private readonly List<RemoteInputEvent> _sent = [];
    private RemoteTouch Touch() => new(e => _sent.AddRange(e));

    [Fact]
    public void Pointer_never_leaves_the_screen()
    {
        var t = Touch();
        t.MoveBy(-1e6, 1e6, 1000, 500);
        Assert.Equal((ushort)0, _sent[^1].X); Assert.Equal(ushort.MaxValue, _sent[^1].Y);
    }

    [Fact]
    public void Held_keys_and_buttons_are_released_together()
    {
        var t = Touch();
        t.Key(PcKeys.Ctrl, true); t.Key(PcKeys.Ctrl, true); t.Button(RemoteInputEvent.MouseButtonLeft, true);
        Assert.Single(_sent, e => e.Kind == RemoteInputKind.Key);
        t.ReleaseAll();
        Assert.Equal(RemoteInputKind.ReleaseAll, _sent[^1].Kind);
        Assert.Empty(t.HeldKeys);
        _sent.Clear(); t.ReleaseAll();
        Assert.Empty(_sent);
    }

    [Fact]
    public void Shortcut_presses_in_order_and_releases_backwards()
    {
        var t = Touch();
        t.Press(PcKeys.Ctrl, 'C');
        Assert.Equal([(PcKeys.Ctrl, true), ((ushort)'C', true), ((ushort)'C', false), (PcKeys.Ctrl, false)], _sent.Select(e => (e.VirtualKey, e.Down)));
    }

    [Fact]
    public void Latched_modifier_stays_down_through_a_key()
    {
        var t = Touch();
        t.Key(PcKeys.Alt, true); _sent.Clear();
        t.Press(PcKeys.Alt, PcKeys.F4);
        Assert.Equal([PcKeys.F4, PcKeys.F4], _sent.Select(e => e.VirtualKey));
    }

    [Fact]
    public void Portuguese_text_has_keys()
    {
        foreach (var c in "Olá, você não abriu a transmissão? São 10%; ótimo! ÇÃO/ü\n") Assert.True(PcKeys.ForChar(c) is not null, $"sem tecla: {c}");
        Assert.Null(PcKeys.ForChar('漢'));
        Assert.Equal(2, PcKeys.ForChar('ã')!.Length);
    }

    [Fact]
    public void Scroll_accumulates_small_moves()
    {
        var t = Touch();
        t.Scroll(0, 4); Assert.Empty(_sent);
        t.Scroll(0, 4); t.Scroll(0, 4);
        var wheel = Assert.Single(_sent);
        Assert.Equal(RemoteInputKind.Wheel, wheel.Kind); Assert.True(wheel.Delta > 0); Assert.False(wheel.Horizontal);
    }
}

public class SettingsTests
{
    [Fact]
    public void Settings_survive_and_secrets_are_not_in_the_open()
    {
                try
        {
            var folder = Directory.CreateTempSubdirectory("sf-").FullName;
            var store = new MobileSettingsStore(folder);
            store.Current.Theme = MobileThemes.Ocean;
            store.Current.Secrets.Pin = "senha-do-pin";
            store.Current.Computers.Add(new SavedComputer { Host = "192.168.0.10", Alias = "Quarto", Favorite = true });
            store.Save();
            var text = File.ReadAllText(Path.Combine(folder, "settings.json"));
            Assert.DoesNotContain("senha-do-pin", text);
            var again = new MobileSettingsStore(folder);
            Assert.Equal((MobileThemes.Ocean, "senha-do-pin", "Quarto"), (again.Current.Theme, again.Current.Secrets.Pin, again.Current.Computers[0].Title));
            Assert.Equal(store.Current.InstanceId, again.Current.InstanceId);

            SecretProtection.Register(new Broken());
            var lost = new MobileSettingsStore(folder);
            Assert.True(lost.SecretsLost);
            Assert.Null(lost.Current.Secrets.Pin);
            Assert.True(File.Exists(Path.Combine(folder, "settings.json.sem-chave")));
        }
        finally { SecretProtection.Register(new Xor()); }
    }

    [Fact]
    public void Server_address_and_password_stay_saved_after_an_update()
    {
        var folder = Directory.CreateTempSubdirectory("sf-").FullName;
        var before = new MobileSettingsStore(folder);
        before.Current.ServerAddress = "vps.exemplo.com:47810";
        before.Current.Secrets.ServerPassword = "segredo-da-vps";
        before.Save();

        // Atualizar o app = abrir o mesmo arquivo com o código novo (a pasta de dados do app não é apagada).
        // Um arquivo gravado por versão antiga, sem campos que a nova tem, e com um campo que a nova não conhece mais:
        var path = Path.Combine(folder, "settings.json");
        var json = System.Text.Json.Nodes.JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        json["Settings"]!.AsObject().Remove("TransmitViaServer");
        json["Settings"]!.AsObject()["CampoDeUmaVersaoAntiga"] = 7;
        File.WriteAllText(path, json.ToJsonString());

        var after = new MobileSettingsStore(folder);
        Assert.False(after.SecretsLost);
        Assert.Equal("vps.exemplo.com:47810", after.Current.ServerAddress);
        Assert.Equal("segredo-da-vps", after.Current.Secrets.ServerPassword);
        Assert.Equal(before.Current.InstanceId, after.Current.InstanceId); // mesma identidade: os amigos ainda o reconhecem
    }

    [Fact]
    public void Damaged_file_starts_over_and_is_kept()
    {
        var folder = Directory.CreateTempSubdirectory("sf-").FullName;
        File.WriteAllText(Path.Combine(folder, "settings.json"), "{ quebrado");
        var store = new MobileSettingsStore(folder);
        Assert.Equal(MobileThemes.Dark, store.Current.Theme);
        Assert.True(File.Exists(Path.Combine(folder, "settings.json.ruim")));
    }

    [Fact]
    public void Absurd_values_are_fixed()
    {
        var s = new MobileSettings { StreamVolume = double.NaN, SendFps = 999, ControlPort = 80, Theme = "x", InstanceId = "", MaxViewers = -3 };
        s.Normalize();
        Assert.Equal((1d, 30, 47801, MobileThemes.Dark, 1), (s.StreamVolume, s.SendFps, s.ControlPort, s.Theme, s.MaxViewers));
        Assert.NotEqual(Guid.Empty, s.Id);
    }

    private sealed class Broken : ISecretProtector
    {
        public string Scheme => "teste";
        public byte[] Protect(byte[] data) => data;
        public byte[] Unprotect(byte[] data) => throw new InvalidOperationException("chave perdida");
    }
}

public class ThemeTests
{
    private static double Contrast(uint a, uint b) => Core.Settings.ColorThemes.Contrast(a, b);

    [Fact]
    public void Every_theme_is_readable()
    {
        foreach (var choice in MobileThemes.Choices)
            foreach (var accent in Core.Settings.ColorThemes.All.Select(t => (string?)t.Id).Append(null))
            {
                var p = MobileThemes.Resolve(choice.Id, true, accent);
                foreach (var mine in p.Mine) Assert.True(Contrast(p.Text, mine) >= 4.5, $"{choice.Id}/{accent}: minha mensagem");
                foreach (var back in new[] { p.Background, p.Surface, p.SurfaceRaised })
                {
                    Assert.True(Contrast(p.Text, back) >= 7, $"{choice.Id}/{accent}: texto");
                    Assert.True(Contrast(p.TextMuted, back) >= 4.5, $"{choice.Id}/{accent}: texto secundário");
                    Assert.True(Contrast(p.TextSubtle, back) >= 4.3, $"{choice.Id}/{accent}: texto fraco {Contrast(p.TextSubtle, back):0.0}");
                }
                Assert.True(Contrast(p.AccentText, p.Surface) >= 4.4, $"{choice.Id}/{accent}: destaque");
                Assert.True(Contrast(p.OnAccent, p.Accent) >= 4.5, $"{choice.Id}/{accent}: botão");
            }
    }

    [Fact]
    public void System_follows_android()
    {
        Assert.Equal(MobileThemes.Dark, MobileThemes.Resolve(MobileThemes.System, true).Id);
        Assert.Equal(MobileThemes.Light, MobileThemes.Resolve(MobileThemes.System, false).Id);
    }

    [Fact]
    public void Every_pc_color_repaints_the_whole_app_and_has_its_icon()
    {
        var dark = MobileThemes.Options(MobileThemes.Dark);
        Assert.Equal(12, dark.Count);
        Assert.Equal(12, dark.Select(o => MobileThemes.IconAlias(o.Mode, o.Color)).Distinct().Count());
        foreach (var mode in new[] { MobileThemes.Dark, MobileThemes.Light })
            Assert.Equal(10, Core.Settings.ColorThemes.All.Select(c => MobileThemes.Resolve(mode, true, c.Id).Background).Distinct().Count());
        foreach (var option in dark.Concat(MobileThemes.Options(MobileThemes.Light))) Assert.Contains(MobileThemes.IconAlias(option.Mode, option.Color), MobileThemes.IconAliases);
        // Sempre há exatamente um tema marcado, em qualquer combinação guardada.
        foreach (var theme in MobileThemes.Choices)
            foreach (var accent in Core.Settings.ColorThemes.All.Select(c => (string?)c.Id).Append(null))
                Assert.Single(MobileThemes.Options(theme.Id), o => MobileThemes.IsActive(o, theme.Id, accent));
    }
}

public class LinkTests
{
    [Theory]
    [InlineData("screenflow://assistir/192.168.0.5:47801", LinkKind.Computer)]
    [InlineData("screenflow://assistir/8.8.8.8:47801", LinkKind.Invalid)]
    [InlineData("screenflow://assistir/exemplo.com", LinkKind.Invalid)]
    [InlineData("screenflow://desligar/agora", LinkKind.Invalid)]
    [InlineData("screenflow://a@convite/SF2-AAAA", LinkKind.Invalid)]
    [InlineData("screenflow://convite/SF2-AAAA", LinkKind.Invalid)]
    [InlineData("https://exemplo.com", LinkKind.Invalid)]
    [InlineData("", LinkKind.None)]
    public void Only_known_links_pass(string text, LinkKind expected) => Assert.Equal(expected, InviteLinks.Parse(text).Kind);

    [Fact]
    public void Private_room_code_round_trips()
        => Assert.Equal(LinkKind.PrivateRoom, InviteLinks.Parse(InviteLinks.ForCode(Core.Room.RoomInvite.Create(Guid.NewGuid()).ToCode())).Kind);
}

public class ChatTextTests
{
    [Fact]
    public void Quote_survives_the_trip_and_plain_text_is_untouched()
    {
        Assert.Equal(("Ana", "vem jogar: agora?", "bora\nsim"), DirectQuote.Split(DirectQuote.Compose("Ana", "vem jogar: agora?", "bora\nsim")));
        Assert.Equal((null, "", "↪ sem citação"), DirectQuote.Split("↪ sem citação"));
        Assert.Equal((null, "", "oi"), DirectQuote.Split("oi"));
    }

    [Theory]
    [InlineData("😂", true)]
    [InlineData("❤️👍", true)]
    [InlineData("👨‍👩‍👧", true)]
    [InlineData("oi 😂", false)]
    [InlineData("123", false)]
    [InlineData("😂😂😂😂", false)]
    public void Big_emoji(string text, bool big) => Assert.Equal(big, ChatText.IsBigEmoji(text));

    [Fact]
    public void Times_in_the_list()
    {
        var now = new DateTime(2026, 12, 22, 20, 0, 0);
        Assert.Equal("09:05", ChatText.When(new DateTimeOffset(new DateTime(2026, 12, 22, 9, 5, 0)), now));
        Assert.Equal("Ontem", ChatText.When(new DateTimeOffset(new DateTime(2026, 12, 21, 23, 59, 0)), now));
        Assert.Equal("Sábado", ChatText.When(new DateTimeOffset(new DateTime(2026, 12, 19, 9, 0, 0)), now));
        Assert.Equal("1 de dezembro de 2026", ChatText.Day(new DateTime(2026, 12, 1), now));
    }
}
