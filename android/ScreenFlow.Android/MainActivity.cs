using Android.App;
using Android.Content;
using Android.Content.PM;
using Android.OS;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Security;
using ScreenFlow.Core.Settings;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Session;

namespace ScreenFlow.Android;

[Activity(Name = "com.morfy3d.screenflow.MainActivity", Label = "ScreenFlow", MainLauncher = true, Exported = true, Icon = "@mipmap/ic_launcher", Theme = "@android:style/Theme.DeviceDefault.NoActionBar",
    ConfigurationChanges = ConfigChanges.Orientation | ConfigChanges.ScreenSize | ConfigChanges.ScreenLayout | ConfigChanges.Keyboard | ConfigChanges.KeyboardHidden)]
public sealed class MainActivity : Activity, ISurfaceHolderCallback
{
    private const string Prefs = "screenflow";
    private const int DefaultPort = 47801;
    private readonly AndroidUpdater _updater = new();

    private sealed record ThemeOption(string Id, string Name, string Bg, string Surface, string Card, string Text, string Muted, string Accent, string Accent2, string Success, string Warning);
    private static readonly IReadOnlyList<ColorTheme> Themes = ColorThemes.All;

    private ThemeOption T => MakeTheme(ColorThemes.Resolve(_themeId), _darkTheme);
    private bool _darkTheme = true;
    private static string Hex(uint argb) => $"#{argb & 0x00FFFFFF:X6}";
    private ThemeOption MakeTheme(ColorTheme theme, bool dark)
    {
        var palette = ColorThemes.Palette(theme, dark);
        string Solid(string key, string fallback)
        {
            if (theme.Id == "menta") return fallback;
            return palette.Solids.TryGetValue(key, out var value) ? Hex(value) : fallback;
        }
        var accent = theme.Accent;
        if (theme.Id == "menta" && !dark) accent = 0xFF1FD99A;
        var accent2 = palette.Gradients.TryGetValue("AccentGradient", out var stops) && stops.Length > 1
            ? Hex(stops[1]) : "#22D3EE";
        return new ThemeOption(theme.Id, theme.Name,
            Solid("Background", dark ? "#090E1C" : "#E8EDF5"),
            Solid("Surface", dark ? "#101932" : "#FFFFFF"),
            Solid("SurfaceRaised", dark ? "#16213F" : "#F0F3F9"),
            Solid("Text", dark ? "#F2F6FF" : "#0D1426"),
            Solid("TextMuted", dark ? "#A9B4CF" : "#435069"),
            Hex(accent), accent2,
            dark ? "#2EE6A6" : "#0FA872",
            dark ? "#FFB547" : "#D98A00");
    }

    private FrameLayout _root = null!, _content = null!, _player = null!;
    private LinearLayout _shell = null!, _bottomNav = null!;
    private TextView _overlay = null!;
    private ImageView? _brandLogo;
    private global::Android.Graphics.Bitmap? _themedLogoBitmap;
    private TextView? _brandTitle, _brandSubtitle;
    private LinearLayout? _playerBar, _playerTimelineRow;
    private TextView? _playerMediaTitle, _playerMediaSubtitle, _playerPosition, _playerDuration, _playerStatusLabel;
    private Button? _playPauseButton, _skipBackButton, _skipForwardButton, _previousButton, _nextButton, _qualityButton, _muteButton;
    private SeekBar? _mediaSeekBar, _volumeSeekBar;
    private bool _syncingMediaSeek;
    private float _lastNonZeroVolume = 1f;
    private long _seekRequestId;
    private Handler? _playerHandler;
    private Action? _playerTick;
    private Action? _hidePlayerControlsAction;
    private TextView? _lanStatus;
    private LinearLayout? _lanHostList;
    private EditText? _ip, _port, _pin, _name;
    private ViewerSession? _session;
    private LanScanner? _scanner;
    private global::Android.Net.Wifi.WifiManager.MulticastLock? _multicast;
    private string? _streamId;
    private string _page = "home", _themeId = "menta";
    private TextView? _installedVersionLabel, _updateStatusLabel, _updateProgressLabel;
    private ProgressBar? _updateProgressBar;
    private Button? _updateCheckButton, _updateInstallButton;
    private AndroidUpdateInfo? _availableUpdate;
    private string? _downloadedUpdatePath;
    private bool _updateBusy;
    private global::Android.Graphics.Color C(string value) => global::Android.Graphics.Color.ParseColor(value);
    private global::Android.Graphics.Color Bg => ThemeColor("Background", T.Bg);
    private global::Android.Graphics.Color Surface => ThemeColor("Surface", T.Surface);
    private global::Android.Graphics.Color CardColor => ThemeColor("SurfaceRaised", T.Card);
    private global::Android.Graphics.Color Fg => ThemeColor("Text", T.Text);
    private global::Android.Graphics.Color Muted => ThemeColor("TextMuted", T.Muted);
    private global::Android.Graphics.Color Accent => C(T.Accent);
    private global::Android.Graphics.Color Accent2 => C(T.Accent2);
    private global::Android.Graphics.Color Success => C(T.Success);
    private global::Android.Graphics.Color Warning => C(T.Warning);

    private global::Android.Graphics.Color ThemeColor(string key, string fallback)
    {
        var theme = ColorThemes.Resolve(_themeId);
        if (theme.Id != "menta")
        {
            var palette = ColorThemes.Palette(theme, _darkTheme);
            if (palette.Solids.TryGetValue(key, out var argb))
                return global::Android.Graphics.Color.Argb((int)(argb >> 24), (int)((argb >> 16) & 255), (int)((argb >> 8) & 255), (int)(argb & 255));
        }
        return C(fallback);
    }

    protected override void OnCreate(Bundle? savedInstanceState)
    {
        base.OnCreate(savedInstanceState);
        var prefs = GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!;
        var legacyTheme = prefs.GetString("theme", null);
        _darkTheme = prefs.GetString("themeMode", legacyTheme == "light" ? "light" : "dark") != "light";
        _themeId = prefs.GetString("colorTheme", legacyTheme switch
        {
            "ocean" => "ciano",
            "violet" => "violeta",
            "screenflow" or "light" or null => "menta",
            _ => legacyTheme
        }) ?? "menta";
        if (!Themes.Any(x => x.Id == _themeId)) _themeId = "menta";

        _root = new FrameLayout(this);
        _shell = new LinearLayout(this) { Orientation = Orientation.Vertical };
        _shell.SetBackgroundColor(Bg);
        _shell.AddView(BuildHeader(), new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.WrapContent));
        _content = new FrameLayout(this);
        _shell.AddView(_content, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, 0, 1));
        _bottomNav = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        _bottomNav.SetGravity(GravityFlags.Center);
        _bottomNav.SetPadding(0, 0, 0, 0);
        _bottomNav.SetBackgroundColor(Surface);
        _shell.AddView(_bottomNav, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, Dp(66)));
        _root.AddView(_shell, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.MatchParent));

        _player = new FrameLayout(this) { Visibility = ViewStates.Gone };
        _player.SetBackgroundColor(global::Android.Graphics.Color.Black);
        var surface = new SurfaceView(this) { Clickable = true, Focusable = true };
        surface.Holder!.AddCallback(this);
        surface.Click += (_, _) => TogglePlayerControls();
        _player.AddView(surface, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.MatchParent));

        _overlay = Label("Conectando…", 12, global::Android.Graphics.Color.White, true);
        _overlay.SetShadowLayer(4, 0, 0, global::Android.Graphics.Color.Black);
        _overlay.SetPadding(Dp(10), Dp(6), Dp(10), Dp(6));
        _overlay.Visibility = ViewStates.Gone;
        _player.AddView(_overlay, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WrapContent, ViewGroup.LayoutParams.WrapContent, GravityFlags.Top | GravityFlags.Left));

        _playerBar = BuildPlayerControls();
        _playerBar.Visibility = ViewStates.Gone;
        var barParams = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.WrapContent, GravityFlags.Bottom);
        barParams.SetMargins(Dp(6), 0, Dp(6), Dp(6));
        _player.AddView(_playerBar, barParams);
        _root.AddView(_player, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.MatchParent));
        SetContentView(_root);

        ApplyWindowTheme();
        ShowPage("home");
        StartScanner();
    }

    private LinearLayout BuildHeader()
    {
        var header = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        header.SetGravity(GravityFlags.CenterVertical);
        header.SetPadding(Dp(17), Dp(13), Dp(17), Dp(12));
        _brandLogo = new ImageView(this);
        _brandLogo.SetImageResource(Resource.Mipmap.ic_launcher);
        _brandLogo.SetScaleType(ImageView.ScaleType.FitCenter);
        _brandLogo.SetPadding(Dp(4), Dp(4), Dp(4), Dp(4));
        _brandLogo.Background = LogoTile();
        header.AddView(_brandLogo, new LinearLayout.LayoutParams(Dp(43), Dp(43)) { RightMargin = Dp(10) });
        var brand = new LinearLayout(this) { Orientation = Orientation.Vertical };
        _brandTitle = Label("SCREENFLOW", 18, Fg, true);
        _brandTitle.LetterSpacing = .08f;
        _brandSubtitle = Label("REMOTE • STREAM • CONNECT", 9, Muted, true);
        brand.AddView(_brandTitle);
        brand.AddView(_brandSubtitle);
        header.AddView(brand, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1));
        var theme = SmallButton("◐ Aparência");
        theme.Click += (_, _) => ShowPage("themes");
        header.AddView(theme);
        return header;
    }

        private void ApplyWindowTheme()
    {
        Window!.SetStatusBarColor(Bg);
        Window.SetNavigationBarColor(Bg);
        Window.DecorView!.SystemUiVisibility = _darkTheme
            ? StatusBarVisibility.Visible
            : (StatusBarVisibility)View.SystemUiFlagLightStatusBar;
        _shell?.SetBackgroundColor(Bg);
        _bottomNav?.SetBackgroundColor(Surface);
        if (_brandLogo is not null) _brandLogo.Background = LogoTile();
        RefreshBrandLogo();
        _brandTitle?.SetTextColor(Fg);
        _brandSubtitle?.SetTextColor(Muted);
    }

        private global::Android.Graphics.Drawables.GradientDrawable LogoTile()
    {
        var tile = Rounded(Surface, 10);
        tile.SetStroke(Dp(2), Accent);
        return tile;
    }

    private void RefreshBrandLogo()
    {
        if (_brandLogo is null) return;
        // Mantém uma imagem válida mesmo se o processamento por tema falhar.
        _brandLogo.SetImageResource(Resource.Mipmap.ic_launcher);
        global::Android.Graphics.Bitmap? source = null;
        global::Android.Graphics.Bitmap? scaled = null;
        global::Android.Graphics.Bitmap? output = null;
        try
        {
            source = global::Android.Graphics.BitmapFactory.DecodeResource(Resources, Resource.Mipmap.ic_launcher);
            if (source is null) return;
            scaled = global::Android.Graphics.Bitmap.CreateScaledBitmap(source, 128, 128, true);
            var width = scaled.Width;
            var height = scaled.Height;

            // Amostra os quatro cantos reais. Isso funciona tanto para PNG com fundo transparente
            // quanto para a versão com tile sólido usada pelo ícone Android.
            var corners = new[]
            {
                new global::Android.Graphics.Color(scaled.GetPixel(0, 0)),
                new global::Android.Graphics.Color(scaled.GetPixel(width - 1, 0)),
                new global::Android.Graphics.Color(scaled.GetPixel(0, height - 1)),
                new global::Android.Graphics.Color(scaled.GetPixel(width - 1, height - 1))
            };
            var opaqueCorners = corners.Where(c => c.A > 180).ToArray();
            var hasSolidBackground = opaqueCorners.Length >= 3;
            var bgR = opaqueCorners.Length == 0 ? 0 : opaqueCorners.Average(c => (double)c.R);
            var bgG = opaqueCorners.Length == 0 ? 0 : opaqueCorners.Average(c => (double)c.G);
            var bgB = opaqueCorners.Length == 0 ? 0 : opaqueCorners.Average(c => (double)c.B);

            output = global::Android.Graphics.Bitmap.CreateBitmap(width, height, global::Android.Graphics.Bitmap.Config.Argb8888!);
            var foregroundPixels = 0;
            var accent = Accent;
            for (var y = 0; y < height; y++)
            for (var x = 0; x < width; x++)
            {
                var color = new global::Android.Graphics.Color(scaled.GetPixel(x, y));
                if (color.A < 8)
                {
                    output.SetPixel(x, y, global::Android.Graphics.Color.Transparent);
                    continue;
                }

                var distance = Math.Max(Math.Abs(color.R - bgR),
                    Math.Max(Math.Abs(color.G - bgG), Math.Abs(color.B - bgB)));
                if (hasSolidBackground && distance < 24)
                {
                    output.SetPixel(x, y, global::Android.Graphics.Color.Transparent);
                    continue;
                }

                var luminance = (color.R * 299 + color.G * 587 + color.B * 114) / 1000;
                // Traços escuros recebem o accent do tema; áreas brancas da marca permanecem brancas.
                var foreground = luminance >= 218 ? global::Android.Graphics.Color.White : accent;
                output.SetPixel(x, y, new global::Android.Graphics.Color(color.A, foreground.R, foreground.G, foreground.B));
                foregroundPixels++;
            }

            // Se a arte tiver uma composição diferente, não some com a logo: mantém o PNG original.
            if (foregroundPixels < 40) return;
            var previous = _themedLogoBitmap;
            _themedLogoBitmap = output;
            _brandLogo.SetImageBitmap(output);
            output = null;
            previous?.Recycle();
        }
        catch (Exception ex)
        {
            global::Android.Util.Log.Warn("ScreenFlow", $"Não foi possível aplicar a cor à logo: {ex.Message}");
            _brandLogo.SetImageResource(Resource.Mipmap.ic_launcher);
        }
        finally
        {
            output?.Recycle();
            if (scaled is not null && !ReferenceEquals(scaled, source)) scaled.Recycle();
            source?.Recycle();
        }
    }

    private void ShowPage(string page)
    {
        _page = page;
        _lanStatus = null; _lanHostList = null; _ip = null; _port = null; _pin = null; _name = null;
        _content.RemoveAllViews();
        _bottomNav.RemoveAllViews();
        Nav("⌂", "Início", "home");
        Nav("⌁", "Conexões", "connections");
        Nav("▣", "Mídia", "media");
        Nav("⚙", "Ajustes", "settings");

        var scroll = new ScrollView(this) { FillViewport = true };
        var body = new LinearLayout(this) { Orientation = Orientation.Vertical };
        body.SetPadding(Dp(18), Dp(12), Dp(18), Dp(24));
        scroll.AddView(body);
        _content.AddView(scroll, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.MatchParent));

        switch (page)
        {
            case "home": BuildHome(body); break;
            case "connections": BuildConnections(body); break;
            case "media": BuildMedia(body); break;
            case "themes": BuildThemes(body); break;
            case "settings": BuildSettings(body); break;
        }
    }

    private void Nav(string glyph, string label, string page)
    {
        var item = new LinearLayout(this) { Orientation = Orientation.Vertical };
        item.SetGravity(GravityFlags.Center);
        item.SetPadding(0, Dp(3), 0, Dp(3));
        item.SetMinimumHeight(Dp(60));
        var selected = _page == page;

        var icon = Label(glyph, 21, selected ? Accent : Muted, true);
        icon.Gravity = GravityFlags.Center;
        var caption = Label(label, 10, selected ? Fg : Muted, selected);
        caption.Gravity = GravityFlags.Center;
        caption.SetIncludeFontPadding(false);
        item.AddView(icon, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, Dp(27)));
        item.AddView(caption, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, Dp(18)));
        item.Click += (_, _) => ShowPage(page);
        _bottomNav.AddView(item, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MatchParent, 1));
    }

    private void BuildHome(LinearLayout body)
    {
        Title(body, "Sua central ScreenFlow", "Acesse seus PCs, transmissões e conexões.");
        var hero = Card(body);
        hero.AddView(Label("TUDO CONECTADO. DO SEU JEITO.", 11, Accent, true));
        hero.AddView(Label("Seu ScreenFlow no bolso.", 22, Fg, true), Top(8));
        hero.AddView(Label("Assista a transmissões do PC pela rede local ou por um endereço alcançável. Personalize a aparência com a paleta oficial.", 13, Muted), Top(7));
        var action = PrimaryButton("Encontrar computadores");
        action.Click += (_, _) => ShowPage("connections");
        hero.AddView(action, Top(13));

        Section(body, "Conectividade", "Estado detectado neste aparelho");
        var network = Card(body);
        network.AddView(Label(_scanner?.LocalAddress is { } ip ? $"Redes detectadas · {ip}" : "Aguardando endereços de rede", 14, Fg, true));
        network.AddView(Label("Busca automaticamente em Wi-Fi, Ethernet e interfaces VPN visíveis ao Android, testando a porta TCP 47801 e ouvindo anúncios UDP 47802.", 12, Muted), Top(5));
        var refresh = SmallButton("Atualizar busca");
        refresh.Click += (_, _) => _scanner?.Rescan();
        network.AddView(refresh, Top(9));

        Section(body, "Acesso rápido", "Seus módulos");
        Shortcut(body, "Conexões e rede", "LAN, IP manual, VPN externa e ScreenFlow Network.", "⌁", () => ShowPage("connections"));
        Shortcut(body, "Mídia e HDMI", "Captura externa, USB-C e transmissão mobile.", "▣", () => ShowPage("media"));
        Shortcut(body, "Temas", $"Tema atual: {T.Name}.", "✦", () => ShowPage("themes"));

        Section(body, "Status de recursos", "Disponibilidade real neste APK");
        var status = Card(body);
        Status(status, "Assistir transmissão do PC", "Disponível", Success);
        Status(status, "Descoberta LAN / IP manual", "Disponível", Success);
        Status(status, "Temas e preferências", "Disponível", Success);
        Status(status, "Rede privada SF-NET no Android", "Pendente", Warning);
        Status(status, "Transmitir tela do celular", "Pendente", Warning);
        Status(status, "Captura HDMI UVC", "Pendente", Warning);
    }

    private void BuildConnections(LinearLayout body)
    {
        Title(body, "Conexões", "Escolha um caminho de rede. O app só confirma conexão depois de estabelecer uma sessão real.");
        Section(body, "1 · Busca automática", "LAN, Wi-Fi, Ethernet e interfaces VPN conectadas");
        var lan = Card(body);
        _lanStatus = Label("Procurando computadores ScreenFlow…", 13, Muted);
        lan.AddView(_lanStatus);
        var rescan = SmallButton("Buscar em todas as redes");
        rescan.Click += (_, _) => _scanner?.Rescan();
        lan.AddView(rescan, Top(8));
        _lanHostList = new LinearLayout(this) { Orientation = Orientation.Vertical };
        lan.AddView(_lanHostList, Top(8));
        RenderHosts();

        Section(body, "2 · Conexão direta", "Use IP ou hostname alcançável pelo celular");
        var direct = Card(body);
        var prefs = GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!;
        _ip = Field(direct, "IP ou hostname do PC", prefs.GetString("host", ""), global::Android.Text.InputTypes.ClassText);
        _port = Field(direct, "Porta de controle", prefs.GetString("port", DefaultPort.ToString()), global::Android.Text.InputTypes.ClassNumber);
        _pin = Field(direct, "PIN (quando solicitado)", "", global::Android.Text.InputTypes.ClassNumber);
        _name = Field(direct, "Nome exibido", prefs.GetString("name", Build.Model ?? "Celular"), global::Android.Text.InputTypes.ClassText);
        var watch = PrimaryButton("Assistir transmissão");
        watch.Click += (_, _) => Connect(_ip.Text?.Trim() ?? "", int.TryParse(_port.Text, out var p) ? p : DefaultPort, _pin.Text);
        direct.AddView(watch, Top(11));

        Section(body, "3 · Radmin VPN / Tailscale", "A busca automática inclui rotas VPN visíveis ao Android");
        var vpn = Card(body);
        vpn.AddView(Label("Compatível como caminho IP", 14, Fg, true));
        vpn.AddView(Label("Com a VPN conectada, o ScreenFlow procura em todas as interfaces e rotas específicas que o Android expõe. Rotas Tailscale amplas (100.64.0.0/10) não são varridas por inteiro; se um peer não aparecer, use o IP virtual dele na conexão direta.", 12, Muted), Top(6));

        Section(body, "4 · ScreenFlow Network", "Rede privada nativa do ScreenFlow");
        var privateNet = Card(body);
        privateNet.AddView(Label("Cliente Android SF-NET ainda não disponível", 14, Warning, true));
        privateNet.AddView(Label("No Windows, a rede privada depende do serviço ScreenFlow.NetworkService, Wintun e do túnel SF-NET. O APK ainda não tem o cliente equivalente com Android VpnService, descoberta P2P e transporte compatível.", 12, Muted), Top(6));
        privateNet.AddView(Label("Não adianta só abrir o convite: o Android ainda não consegue entrar nessa rede de verdade. Se já houver uma rota IP externa instalada no celular, use a conexão direta acima.", 12, Muted), Top(6));
        Status(privateNet, "ICE / STUN / TURN mobile", "Não integrado", Warning);
        Status(privateNet, "Túnel virtual / VpnService", "Não integrado", Warning);
    }

    private void BuildMedia(LinearLayout body)
    {
        Title(body, "Mídia e dispositivos", "HDMI, USB-C, captura e compartilhamento de tela.");
        Section(body, "HDMI de entrada", "Receber vídeo de console, câmera ou computador");
        var hdmiIn = Card(body);
        hdmiIn.AddView(Label("Capturadora HDMI → USB UVC", 14, Fg, true));
        hdmiIn.AddView(Label("O celular normalmente não recebe vídeo HDMI por um cabo comum. É necessária uma capturadora USB UVC compatível com OTG. Esta versão ainda não tem o driver/decodificador UVC.", 12, Muted), Top(6));
        hdmiIn.AddView(Label(UsbSummary(), 12, Accent), Top(9));
        var usbRefresh = SmallButton("Verificar USB");
        usbRefresh.Click += (_, _) => { if (hdmiIn.ChildCount > 3 && hdmiIn.GetChildAt(3) is TextView text) text.Text = UsbSummary(); };
        hdmiIn.AddView(usbRefresh, Top(8));

        Section(body, "HDMI / USB-C de saída", "Espelhar o celular em TV ou monitor");
        var hdmiOut = Card(body);
        hdmiOut.AddView(Label("Depende do suporte físico do celular", 14, Fg, true));
        hdmiOut.AddView(Label("O aparelho precisa suportar DisplayPort Alt Mode ou uma solução de vídeo USB compatível. Alguns USB-C só carregam e transferem dados. O Android pode espelhar a tela pelo sistema quando o hardware permite.", 12, Muted), Top(6));

        Section(body, "Transmitir a tela do celular", "Enviar a tela Android para o ScreenFlow Desktop");
        var share = Card(body);
        share.AddView(Label("MediaProjection + encoder + protocolo ScreenFlow", 14, Fg, true));
        share.AddView(Label("Ainda falta implementar o serviço de captura, o encoder H.264/HEVC e a sessão host compatível com o protocolo do PC. O Android exige consentimento do sistema para cada sessão de captura.", 12, Muted), Top(6));
        var unavailable = SmallButton("Transmissão mobile ainda não disponível");
        unavailable.Enabled = false;
        share.AddView(unavailable, Top(9));

        Section(body, "USB / ADB / scrcpy", "Espelhamento do Android controlado pelo computador");
        var scrcpy = Card(body);
        scrcpy.AddView(Label("scrcpy roda no computador", 14, Fg, true));
        scrcpy.AddView(Label("A ferramenta espelha e controla o Android pelo PC via USB ou TCP/IP. Não é um modo do APK para conectar o celular ao ScreenFlow e não substitui a rede P2P.", 12, Muted), Top(6));
        var docs = SmallButton("Abrir documentação scrcpy");
        docs.Click += (_, _) => OpenUrl("https://github.com/Genymobile/scrcpy");
        scrcpy.AddView(docs, Top(8));

        Section(body, "Assistir ao PC", "Funcionalidade mobile disponível");
        var viewer = Card(body);
        viewer.AddView(Label("Viewer ScreenFlow", 14, Fg, true));
        viewer.AddView(Label("Vídeo H.264/HEVC pelo MediaCodec, áudio Opus e autenticação do host compartilhados com o desktop.", 12, Muted), Top(6));
        var go = PrimaryButton("Escolher PC para assistir");
        go.Click += (_, _) => ShowPage("connections");
        viewer.AddView(go, Top(9));
    }

    private void BuildThemes(LinearLayout body)
    {
        Title(body, "Aparência", "As mesmas 10 cores e modos claro/escuro do ScreenFlow para PC.");
        Section(body, "Modo de exibição", "O modo muda fundos, superfícies e contraste.");
        var mode = Card(body);
        var modeRow = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        var dark = PrimaryButton(_darkTheme ? "✓ Escuro" : "Escuro");
        var light = PrimaryButton(!_darkTheme ? "✓ Claro" : "Claro");
        dark.Click += (_, _) => SetDarkMode(true);
        light.Click += (_, _) => SetDarkMode(false);
        modeRow.AddView(dark, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1) { RightMargin = Dp(6) });
        modeRow.AddView(light, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1) { LeftMargin = Dp(6) });
        mode.AddView(modeRow);

        Section(body, "Cor de destaque", "A logo, os botões, os indicadores e os degradês acompanham a cor escolhida.");
        foreach (var theme in Themes)
        {
            var option = MakeTheme(theme, _darkTheme);
            var card = Card(body);
            var row = new LinearLayout(this) { Orientation = Orientation.Horizontal };
            row.SetGravity(GravityFlags.CenterVertical);
            var preview = new LinearLayout(this) { Orientation = Orientation.Horizontal };
            preview.SetGravity(GravityFlags.CenterVertical);
            preview.SetPadding(Dp(7), Dp(7), Dp(7), Dp(7));
            preview.Background = Rounded(C(option.Bg), 10);
            preview.AddView(new View(this) { Background = Rounded(C(option.Accent), 7) }, new LinearLayout.LayoutParams(Dp(17), Dp(29)) { RightMargin = Dp(4) });
            preview.AddView(new View(this) { Background = Rounded(C(option.Accent2), 7) }, new LinearLayout.LayoutParams(Dp(17), Dp(29)) { RightMargin = Dp(4) });
            preview.AddView(new View(this) { Background = Rounded(C(option.Surface), 7) }, new LinearLayout.LayoutParams(Dp(17), Dp(29)));
            row.AddView(preview, new LinearLayout.LayoutParams(Dp(84), Dp(43)) { RightMargin = Dp(10) });
            var labels = new LinearLayout(this) { Orientation = Orientation.Vertical };
            labels.AddView(Label(theme.Name, 14, Fg, true));
            labels.AddView(Label(theme.Id == "menta" ? "Padrão ScreenFlow" : $"Cor {theme.Name.ToLowerInvariant()}", 10, Muted));
            row.AddView(labels, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1));
            var apply = SmallButton(_themeId == theme.Id ? "Ativo" : "Aplicar", primary: _themeId != theme.Id);
            apply.Click += (_, _) => SetTheme(theme.Id);
            row.AddView(apply);
            card.AddView(row);
        }
        var note = Card(body);
        note.AddView(Label("A seleção fica salva no aparelho. A logo do aplicativo recebe o tom ativo, sem precisar trocar o arquivo do ícone.", 12, Muted));
    }

        private void BuildSettings(LinearLayout body)
    {
        Title(body, "Ajustes", "Preferências locais do aplicativo.");
        var prefs = GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!;
        var profile = Card(body);
        profile.AddView(Label("Perfil do dispositivo", 14, Fg, true));
        _name = Field(profile, "Nome exibido para outros dispositivos", prefs.GetString("name", Build.Model ?? "Celular"), global::Android.Text.InputTypes.ClassText);
        var save = PrimaryButton("Salvar nome");
        save.Click += (_, _) =>
        {
            prefs.Edit()!.PutString("name", _name.Text?.Trim() ?? "Celular")!.Apply();
            Toast.MakeText(this, "Nome salvo neste aparelho.", ToastLength.Short)!.Show();
        };
        profile.AddView(save, Top(9));

        Section(body, "Aparência", "Tema ativo");
        var appearance = Card(body);
        appearance.AddView(Label(T.Name, 14, Fg, true));
        var themes = SmallButton("Alterar tema");
        themes.Click += (_, _) => ShowPage("themes");
        appearance.AddView(themes, Top(8));

        Section(body, "Atualizações", "Baixe e instale a versão oficial diretamente pelo aplicativo.");
        var updates = Card(body);
        var installed = InstalledAppVersion();
        _installedVersionLabel = Label($"Versão instalada: {installed.Name} (código {installed.Code})", 12, Muted);
        updates.AddView(_installedVersionLabel);
        _updateStatusLabel = Label("Consulte o GitHub para verificar se existe uma versão mais recente.", 12, Fg);
        updates.AddView(_updateStatusLabel, Top(8));
        _updateProgressBar = new ProgressBar(this, null, global::Android.Resource.Attribute.ProgressBarStyleHorizontal)
        {
            Indeterminate = false,
            Max = 100,
            Progress = 0,
            Visibility = ViewStates.Gone
        };
        updates.AddView(_updateProgressBar, Top(7));
        _updateProgressLabel = Label("", 10, Muted);
        updates.AddView(_updateProgressLabel, Top(3));
        _updateCheckButton = PrimaryButton("Verificar atualizações");
        _updateCheckButton.Click += async (_, _) => await CheckForUpdatesAsync();
        updates.AddView(_updateCheckButton, Top(10));
        _updateInstallButton = SmallButton("Baixar e instalar", primary: true);
        _updateInstallButton.Visibility = ViewStates.Gone;
        _updateInstallButton.Click += async (_, _) => await DownloadAndInstallUpdateAsync();
        updates.AddView(_updateInstallButton, Top(8));
        updates.AddView(Label("A instalação é feita pelo instalador oficial do Android e exige sua confirmação. O aplicativo não desinstala a si mesmo; a atualização substitui a versão anterior e preserva os dados.", 11, Muted), Top(9));

        Section(body, "Sobre o ScreenFlow", "Aplicativo Android");
        var about = Card(body);
        about.AddView(Label("ScreenFlow Mobile", 14, Fg, true));
        about.AddView(Label("Esta versão assiste às transmissões do PC e descobre computadores na rede local. Transmissão da tela do celular, rede privada SF-NET/VpnService e captura HDMI UVC ainda exigem implementação nativa.", 12, Muted), Top(6));
        var repository = SmallButton("Abrir repositório");
        repository.Click += (_, _) => OpenUrl("https://github.com/Morfy3D/ScreenFlow");
        about.AddView(repository, Top(8));
    }

    private (long Code, string Name) InstalledAppVersion()
    {
        var info = PackageManager!.GetPackageInfo(PackageName!, PackageInfoFlags.MetaData)!;
        return (GetPackageVersionCode(info), info.VersionName ?? "desconhecida");
    }

    private static long GetPackageVersionCode(PackageInfo info)
    {
        return Build.VERSION.SdkInt >= BuildVersionCodes.P
            ? info.LongVersionCode
            : info.VersionCode;
    }

    private async Task CheckForUpdatesAsync()
    {
        if (_updateBusy || _updateStatusLabel is null) return;
        _updateBusy = true;
        _availableUpdate = null;
        _updateInstallButton!.Visibility = ViewStates.Gone;
        _updateCheckButton!.Enabled = false;
        _updateStatusLabel.Text = "Consultando a última release do GitHub…";
        _updateProgressBar!.Visibility = ViewStates.Gone;
        _updateProgressLabel!.Text = "";
        try
        {
            var update = await _updater.CheckLatestAsync();
            var installed = InstalledAppVersion();
            if (update.VersionCode <= installed.Code)
            {
                _updateStatusLabel.Text = $"Você já está atualizado. Versão instalada: {installed.Name}.";
                Toast.MakeText(this, "O ScreenFlow já está na versão mais recente.", ToastLength.Short)!.Show();
                return;
            }

            _availableUpdate = update;
            _updateStatusLabel.Text = $"Nova versão disponível: {update.VersionName} (código {update.VersionCode}).\nAPK: {update.ApkSize / 1024.0 / 1024.0:0.0} MB.";
            _updateInstallButton.Text = "Baixar e instalar " + update.VersionName;
            _updateInstallButton.Visibility = ViewStates.Visible;
            Toast.MakeText(this, "Há uma atualização disponível.", ToastLength.Short)!.Show();
        }
        catch (Exception exception)
        {
            _updateStatusLabel.Text = "Não foi possível verificar atualizações: " + exception.Message;
        }
        finally
        {
            _updateBusy = false;
            _updateCheckButton.Enabled = true;
        }
    }

    private async Task DownloadAndInstallUpdateAsync()
    {
        if (_updateBusy || _availableUpdate is null || _updateStatusLabel is null) return;
        _updateBusy = true;
        _updateInstallButton!.Enabled = false;
        _updateCheckButton!.Enabled = false;
        try
        {
            var update = _availableUpdate;
            var path = _downloadedUpdatePath;
            if (string.IsNullOrWhiteSpace(path) || !File.Exists(path))
            {
                _updateStatusLabel.Text = "Baixando APK oficial do GitHub…";
                _updateProgressBar!.Visibility = ViewStates.Visible;
                _updateProgressBar.Indeterminate = false;
                _updateProgressBar.Progress = 0;
                var destination = Path.Combine(CacheDir!.AbsolutePath, "ScreenFlow-Android-update.apk");
                var progress = new Progress<UpdateDownloadProgress>(value =>
                {
                    if (_updateProgressBar is null || _updateProgressLabel is null) return;
                    var percent = value.TotalBytes > 0 ? (int)Math.Clamp(value.ReceivedBytes * 100 / value.TotalBytes, 0, 100) : 0;
                    _updateProgressBar.Progress = percent;
                    _updateProgressLabel.Text = $"{value.ReceivedBytes / 1024.0 / 1024.0:0.0} / {value.TotalBytes / 1024.0 / 1024.0:0.0} MB";
                });
                path = await _updater.DownloadApkAsync(update, destination, progress);
                _downloadedUpdatePath = path;
            }

            _updateStatusLabel.Text = "Validando identidade e versão do APK…";
            var archive = PackageManager!.GetPackageArchiveInfo(path, PackageInfoFlags.MetaData);
            if (archive is null || !string.Equals(archive.PackageName, PackageName, StringComparison.Ordinal))
                throw new InvalidDataException("O APK baixado não pertence ao aplicativo ScreenFlow.");
            var archiveVersionCode = GetPackageVersionCode(archive);
            if (archiveVersionCode != update.VersionCode || !string.Equals(archive.VersionName, update.VersionName, StringComparison.Ordinal))
                throw new InvalidDataException("A versão interna do APK não corresponde aos metadados publicados.");

            var installed = InstalledAppVersion();
            if (archiveVersionCode <= installed.Code)
            {
                _updateStatusLabel.Text = "O APK publicado não é mais recente que a versão instalada.";
                return;
            }

            if (Build.VERSION.SdkInt >= BuildVersionCodes.O && !PackageManager.CanRequestPackageInstalls())
            {
                _updateStatusLabel.Text = "Permita que o ScreenFlow instale atualizações. Depois volte aqui e toque em Instalar atualização.";
                var settings = new Intent(global::Android.Provider.Settings.ActionManageUnknownAppSources,
                    global::Android.Net.Uri.Parse("package:" + PackageName));
                StartActivity(settings);
                _updateInstallButton.Text = "Instalar atualização";
                return;
            }

            BeginPackageInstall(path);
            _updateStatusLabel.Text = "APK validado. Confirme a atualização na janela do Android.";
            _updateProgressLabel!.Text = "O aplicativo será atualizado por cima da versão atual; seus dados serão mantidos.";
        }
        catch (Exception exception)
        {
            _updateStatusLabel.Text = "Falha ao preparar a atualização: " + exception.Message;
            _updateProgressLabel!.Text = "Nenhum aplicativo foi removido.";
        }
        finally
        {
            _updateBusy = false;
            _updateInstallButton.Enabled = true;
            _updateCheckButton.Enabled = true;
        }
    }

    private void BeginPackageInstall(string apkPath)
    {
        var installer = PackageManager!.PackageInstaller!;
        var parameters = new PackageInstaller.SessionParams(PackageInstallMode.FullInstall);
        parameters.SetAppPackageName(PackageName);
        parameters.SetSize(new FileInfo(apkPath).Length);
        var sessionId = installer.CreateSession(parameters);

        using (var session = installer.OpenSession(sessionId))
        using (var input = File.OpenRead(apkPath))
        using (var output = session.OpenWrite("base.apk", 0, input.Length))
        {
            input.CopyTo(output);
            session.Fsync(output);
        }

        var callback = new Intent(this, typeof(AndroidInstallStatusReceiver));
        var flags = PendingIntentFlags.UpdateCurrent;
        if (Build.VERSION.SdkInt >= BuildVersionCodes.S) flags |= PendingIntentFlags.Mutable;
        using var statusIntent = PendingIntent.GetBroadcast(this, sessionId, callback, flags);
        using var commitSession = installer.OpenSession(sessionId);
        commitSession.Commit(statusIntent.IntentSender);
    }


    private void Shortcut(LinearLayout parent, string title, string description, string glyph, Action action)
    {
        var card = Card(parent);
        var row = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        row.SetGravity(GravityFlags.CenterVertical);
        row.AddView(Label(glyph, 22, Accent, true), new LinearLayout.LayoutParams(Dp(40), ViewGroup.LayoutParams.WrapContent));
        var texts = new LinearLayout(this) { Orientation = Orientation.Vertical };
        texts.AddView(Label(title, 14, Fg, true));
        texts.AddView(Label(description, 11, Muted), Top(3));
        row.AddView(texts, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1));
        var open = SmallButton("Abrir");
        open.Click += (_, _) => action();
        row.AddView(open);
        card.AddView(row);
    }

    private void Title(LinearLayout body, string title, string subtitle)
    {
        body.AddView(Label(title, 24, Fg, true));
        body.AddView(Label(subtitle, 12, Muted), Top(5));
    }

    private void Section(LinearLayout body, string title, string subtitle)
    {
        body.AddView(Label(title, 16, Fg, true), Top(18));
        body.AddView(Label(subtitle, 11, Muted), Top(2));
    }

    private LinearLayout Card(LinearLayout parent)
    {
        var card = new LinearLayout(this) { Orientation = Orientation.Vertical };
        card.SetPadding(Dp(14), Dp(13), Dp(14), Dp(13));
        card.Background = Rounded(CardColor, 15);
        parent.AddView(card, Top(9));
        return card;
    }

    private void Status(LinearLayout parent, string label, string value, global::Android.Graphics.Color color)
    {
        var row = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        row.SetGravity(GravityFlags.CenterVertical);
        row.AddView(Label(label, 11, Fg), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1));
        row.AddView(Label(value, 11, color, true));
        parent.AddView(row, Top(7));
    }

    private void RefreshAndroidNetworkRoutes()
    {
        var scanner = _scanner;
        if (scanner is null) return;
        scanner.ClearAndroidRoutes();

        try
        {
            var connectivity = GetSystemService(ConnectivityService) as global::Android.Net.ConnectivityManager;
            var networks = connectivity?.GetAllNetworks();
            if (connectivity is null || networks is null) return;

            foreach (var network in networks)
            {
                try
                {
                    var properties = connectivity.GetLinkProperties(network);
                    if (properties is null) continue;
                    var capabilities = connectivity.GetNetworkCapabilities(network);
                    var isVpn = capabilities?.HasTransport(global::Android.Net.TransportType.Vpn) == true;
                    var isWifi = capabilities?.HasTransport(global::Android.Net.TransportType.Wifi) == true;
                    var interfaceName = properties.InterfaceName ?? "";
                    var defaultLabel = isVpn ? "VPN" : isWifi ? "Wi-Fi" : "Ethernet";

                    foreach (var route in properties.Routes)
                    {
                        var destination = route.Destination;
                        var address = destination?.Address;
                        if (address is not global::Java.Net.Inet4Address) continue;

                        var addressText = address.HostAddress;
                        if (string.IsNullOrWhiteSpace(addressText)) continue;
                        var label = addressText.StartsWith("100.", StringComparison.Ordinal)
                            || interfaceName.Contains("tailscale", StringComparison.OrdinalIgnoreCase)
                            ? "Tailscale"
                            : defaultLabel;

                        scanner.AddAndroidRoute(addressText, destination!.PrefixLength, label);
                    }
                }
                catch (Exception ex)
                {
                    global::Android.Util.Log.Debug("ScreenFlow", $"Não foi possível ler rotas de uma rede Android: {ex.Message}");
                }
            }
        }
        catch (Exception ex)
        {
            global::Android.Util.Log.Debug("ScreenFlow", $"Não foi possível enumerar rotas VPN/LAN: {ex.Message}");
        }
    }

    private void StartScanner()
    {
        try
        {
            var wifi = ApplicationContext!.GetSystemService(WifiService) as global::Android.Net.Wifi.WifiManager;
            _multicast = wifi?.CreateMulticastLock("screenflow");
            _multicast?.SetReferenceCounted(false);
            _multicast?.Acquire();
        }
        catch { }
        _scanner = new LanScanner();
        _scanner.Changed += () => RunOnUiThread(RenderHosts);
        RefreshAndroidNetworkRoutes();
        _scanner.Start();
        var timer = new Handler(Looper.MainLooper!);
        var refreshCounter = 0;
        void Tick()
        {
            if (!IsFinishing && !IsDestroyed)
            {
                RenderHosts();
                if (++refreshCounter >= 10)
                {
                    refreshCounter = 0;
                    RefreshAndroidNetworkRoutes();
                    _scanner?.Rescan();
                }
                timer.PostDelayed(Tick, 3000);
            }
        }
        timer.PostDelayed(Tick, 3000);
    }

    private void RenderHosts()
    {
        if (_lanHostList is null || _lanStatus is null || _scanner is null) return;
        var hosts = _scanner.Hosts;
        _lanHostList.RemoveAllViews();
        _lanStatus.Text = hosts.Count == 0
            ? $"Buscando automaticamente em todas as redes: {_scanner.LocalAddress}. PCs precisam responder na porta 47801."
            : $"{hosts.Count} computador(es) ScreenFlow encontrado(s) em LAN/VPN.";
        foreach (var host in hosts)
        {
            var row = new LinearLayout(this) { Orientation = Orientation.Horizontal };
            row.SetGravity(GravityFlags.CenterVertical);
            row.SetPadding(Dp(10), Dp(10), Dp(7), Dp(10));
            row.Background = Rounded(Surface, 12);
            row.AddView(new View(this) { Background = Rounded(host.Announced ? Success : Muted, 6) },
                new LinearLayout.LayoutParams(Dp(9), Dp(9)) { RightMargin = Dp(8) });
            var texts = new LinearLayout(this) { Orientation = Orientation.Vertical };
            texts.AddView(Label(host.Name, 12, Fg, true));
            texts.AddView(Label($"{host.Address}:{host.Port} · {host.NetworkName}{(host.PinRequired ? " · PIN" : "")}", 10, Muted));
            row.AddView(texts, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1));
            var watch = SmallButton("Assistir", primary: true);
            watch.Click += (_, _) =>
            {
                _streamId = host.Stream;
                if (host.PinRequired)
                    _ = Ask("PIN do PC", $"{host.Name} pede o PIN que aparece na transmissão.", true)
                        .ContinueWith(t => { if (t.Result is { Length: > 0 } pin) RunOnUiThread(() => Connect(host.Address, host.Port, pin)); });
                else Connect(host.Address, host.Port, null);
            };
            row.AddView(watch);
            _lanHostList.AddView(row, Top(7));
        }
    }

    private string UsbSummary()
    {
        try
        {
            var usb = GetSystemService(UsbService) as global::Android.Hardware.Usb.UsbManager;
            var devices = usb?.DeviceList?.Values;
            if (devices is null || !devices.Any()) return "Nenhum dispositivo USB conectado detectado. Uma capturadora UVC exige OTG.";
            return "USB detectado: " + string.Join(" · ", devices.Select(d => $"VID {d.VendorId:X4} / PID {d.ProductId:X4}")) + ". Captura UVC não integrada.";
        }
        catch (Exception e) { return $"Não foi possível consultar USB: {e.Message}"; }
    }

    private int DeviceMaxFps()
    {
        try
        {
            var refresh = WindowManager?.DefaultDisplay?.RefreshRate ?? 60f;
            var supported = Quality.FrameRates.Where(rate => rate <= refresh + 1f).ToArray();
            return supported.Length > 0 ? supported.Max() : 30;
        }
        catch { return 60; }
    }

    private void Connect(string host, int port, string? pin)
    {
        if (host.Length == 0) { Toast.MakeText(this, "Informe o IP ou hostname do PC.", ToastLength.Short)!.Show(); return; }
        if (port is <= 0 or >= 65536) port = DefaultPort;
        var prefs = GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!;
        var name = string.IsNullOrWhiteSpace(_name?.Text) ? prefs.GetString("name", Build.Model ?? "Celular") : _name?.Text?.Trim();
        prefs.Edit()!.PutString("host", host)!.PutString("port", port.ToString())!.PutString("name", name)!.Apply();
        var size = Resources!.DisplayMetrics!;
        var initialVolume = Math.Clamp(prefs.GetInt("viewerVolume", 100), 0, 100) / 100f;
        var options = new ViewerOptions(host, port, string.IsNullOrWhiteSpace(name) ? "Celular" : name!, string.IsNullOrWhiteSpace(pin) ? null : pin.Trim(),
            initialVolume, VideoDecoder.Supported(), Math.Max(size.WidthPixels, size.HeightPixels), Math.Min(size.WidthPixels, size.HeightPixels), DeviceMaxFps(), StreamId: _streamId);
        var session = new ViewerSession(options)
        {
            PinProvider = _ => Ask("PIN do PC", "O computador pediu um PIN.", true),
            HostIdentityProvider = check => Confirm(check),
            HostKeys = new PrefsHostKeys(GetSharedPreferences("hostkeys", global::Android.Content.FileCreationMode.Private)!),
        };
        session.StateChanged += (state, message) => RunOnUiThread(() =>
        {
            _overlay.Text = $"{state}: {message}";
            UpdatePlayerUi();
            if (state is ConnectionState.Error or ConnectionState.Closed) StopWatching();
        });
        session.StatisticsUpdated += stats => RunOnUiThread(() =>
        {
            _overlay.Text = $"{stats.Fps:0} FPS · {stats.LatencyMs:0} ms atraso · {stats.RoundTripMs:0} ms ping";
            UpdatePlayerUi();
        });
        session.RemoteChanged += () => RunOnUiThread(UpdatePlayerUi);
        session.ConfigChanged += _ => RunOnUiThread(UpdatePlayerUi);
        session.MediaResult += result => RunOnUiThread(() =>
        {
            if (_playerStatusLabel is not null)
                _playerStatusLabel.Text = $"Controle no PC: {result.Outcome} · {FormatTime(result.PositionSeconds)}";
            UpdatePlayerUi();
        });
        _session = session;
        _lastNonZeroVolume = initialVolume > 0 ? initialVolume : 1f;
        RequestedOrientation = ScreenOrientation.SensorLandscape;
        Window!.AddFlags(WindowManagerFlags.KeepScreenOn | WindowManagerFlags.Fullscreen);
        _shell.Visibility = ViewStates.Gone;
        _player.Visibility = ViewStates.Visible;
        HidePlayerControls();
        UpdatePlayerUi();
        StartPlayerRefresh();
        session.Start();
    }

    private LinearLayout BuildPlayerControls()
    {
        var panel = new LinearLayout(this) { Orientation = Orientation.Vertical };
        panel.SetPadding(Dp(14), Dp(10), Dp(14), Dp(9));
        var bg = new global::Android.Graphics.Drawables.GradientDrawable();
        bg.SetColor(global::Android.Graphics.Color.Argb(242, 8, 12, 24));
        bg.SetCornerRadius(Dp(17));
        bg.SetStroke(Dp(1), global::Android.Graphics.Color.Argb(105, 255, 255, 255));
        panel.Background = bg;

        // Linha 1: nome da transmissão e qualidade atual.
        var heading = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        heading.SetGravity(GravityFlags.CenterVertical);
        var info = new LinearLayout(this) { Orientation = Orientation.Vertical };
        _playerMediaTitle = Label("AO VIVO · ScreenFlow", 13, global::Android.Graphics.Color.White, true);
        _playerMediaSubtitle = Label("Aguardando dados da transmissão…", 10, global::Android.Graphics.Color.Rgb(175, 187, 205));
        info.AddView(_playerMediaTitle);
        info.AddView(_playerMediaSubtitle, Top(2));
        heading.AddView(info, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WrapContent, 1));
        _qualityButton = SmallButton("Qualidade");
        _qualityButton.SetMinWidth(Dp(132));
        _qualityButton.Click += (_, _) => { ShowPlayerControls(); ShowQualityPicker(); };
        heading.AddView(_qualityButton);
        panel.AddView(heading);

        // Linha 2: a linha do tempo só existe quando o PC fornece duração/faixa e permite seek.
        _playerTimelineRow = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        _playerTimelineRow.SetGravity(GravityFlags.CenterVertical);
        _playerPosition = Label("00:00", 10, global::Android.Graphics.Color.White, true);
        _playerDuration = Label("00:00", 10, global::Android.Graphics.Color.White, true);
        _playerTimelineRow.AddView(_playerPosition, new LinearLayout.LayoutParams(Dp(43), ViewGroup.LayoutParams.WrapContent));
        _skipBackButton = SmallButton("−10");
        _skipBackButton.Click += (_, _) => { ShowPlayerControls(); _ = SkipMediaAsync(-10); };
        _playerTimelineRow.AddView(_skipBackButton, new LinearLayout.LayoutParams(Dp(48), ViewGroup.LayoutParams.WrapContent) { LeftMargin = Dp(3), RightMargin = Dp(3) });
        _mediaSeekBar = new SeekBar(this) { Max = 1000, Progress = 0 };
        _mediaSeekBar.ProgressChanged += (_, e) =>
        {
            if (e.FromUser && _playerPosition is not null && _session?.Media is { } media)
            {
                ShowPlayerControls();
                var end = media.SeekEndSeconds > media.SeekStartSeconds ? media.SeekEndSeconds : media.DurationSeconds;
                var start = media.SeekStartSeconds;
                _playerPosition.Text = FormatTime(start + (end - start) * e.Progress / 1000.0);
            }
        };
        _mediaSeekBar.StopTrackingTouch += (_, _) => CommitMediaSeek();
        _playerTimelineRow.AddView(_mediaSeekBar, new LinearLayout.LayoutParams(0, Dp(36), 1));
        _skipForwardButton = SmallButton("+10");
        _skipForwardButton.Click += (_, _) => { ShowPlayerControls(); _ = SkipMediaAsync(10); };
        _playerTimelineRow.AddView(_skipForwardButton, new LinearLayout.LayoutParams(Dp(48), ViewGroup.LayoutParams.WrapContent) { LeftMargin = Dp(3), RightMargin = Dp(3) });
        _playerTimelineRow.AddView(_playerDuration, new LinearLayout.LayoutParams(Dp(43), ViewGroup.LayoutParams.WrapContent));
        panel.AddView(_playerTimelineRow, Top(6));

        // Linha 3: transporte centralizado. Play/pause local continua disponível mesmo se o PC não publicar mídia controlável.
        var transportRow = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        transportRow.SetGravity(GravityFlags.Center);
        var transport = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        transport.SetGravity(GravityFlags.Center);
        _previousButton = SmallButton("⏮");
        _previousButton.Click += (_, _) => { ShowPlayerControls(); _ = SendMediaCommandAsync(MediaCommandMessage.Previous); };
        _playPauseButton = SmallButton("Ⅱ", primary: true);
        _playPauseButton.SetMinWidth(Dp(58));
        _playPauseButton.Click += (_, _) => { ShowPlayerControls(); TogglePlayback(); };
        _nextButton = SmallButton("⏭");
        _nextButton.Click += (_, _) => { ShowPlayerControls(); _ = SendMediaCommandAsync(MediaCommandMessage.Next); };
        transport.AddView(_previousButton, new LinearLayout.LayoutParams(Dp(52), ViewGroup.LayoutParams.WrapContent) { RightMargin = Dp(7) });
        transport.AddView(_playPauseButton, new LinearLayout.LayoutParams(Dp(58), ViewGroup.LayoutParams.WrapContent));
        transport.AddView(_nextButton, new LinearLayout.LayoutParams(Dp(52), ViewGroup.LayoutParams.WrapContent) { LeftMargin = Dp(7) });
        transportRow.AddView(transport, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WrapContent, ViewGroup.LayoutParams.WrapContent));
        panel.AddView(transportRow, Top(3));

        _playerStatusLabel = Label("Reprodução local · pausa afeta somente este celular", 10,
            global::Android.Graphics.Color.Rgb(175, 187, 205));
        _playerStatusLabel.Gravity = GravityFlags.Center;
        _playerStatusLabel.SetSingleLine(true);
        _playerStatusLabel.Ellipsize = global::Android.Text.TextUtils.TruncateAt.End;
        panel.AddView(_playerStatusLabel, Top(2));

        // Linha 4: volume e ações, sem disputar espaço com os botões de transporte.
        var volumeRow = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        volumeRow.SetGravity(GravityFlags.CenterVertical);
        volumeRow.AddView(Label("🔊", 16, global::Android.Graphics.Color.White, true),
            new LinearLayout.LayoutParams(Dp(28), ViewGroup.LayoutParams.WrapContent));
        _volumeSeekBar = new SeekBar(this) { Max = 100, Progress = 100 };
        _volumeSeekBar.ProgressChanged += (_, e) =>
        {
            if (!e.FromUser || _session is null) return;
            ShowPlayerControls();
            var volume = e.Progress / 100f;
            _session.Volume = volume;
            if (volume > 0) _lastNonZeroVolume = volume;
            GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!.Edit()!.PutInt("viewerVolume", e.Progress)!.Apply();
        };
        volumeRow.AddView(_volumeSeekBar, new LinearLayout.LayoutParams(0, Dp(34), 1) { LeftMargin = Dp(4), RightMargin = Dp(5) });
        _muteButton = SmallButton("🔊");
        _muteButton.Click += (_, _) =>
        {
            ShowPlayerControls();
            if (_session is null) return;
            var next = _session.Volume > 0 ? 0f : _lastNonZeroVolume;
            if (_session.Volume > 0) _lastNonZeroVolume = _session.Volume;
            _session.Volume = next;
            if (_volumeSeekBar is not null) _volumeSeekBar.Progress = (int)Math.Round(next * 100);
            GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!.Edit()!.PutInt("viewerVolume", (int)Math.Round(next * 100))!.Apply();
        };
        volumeRow.AddView(_muteButton, new LinearLayout.LayoutParams(Dp(44), ViewGroup.LayoutParams.WrapContent) { LeftMargin = Dp(3) });
        var hide = SmallButton("⌄");
        hide.Click += (_, _) =>
        {
            HidePlayerControls();
            Toast.MakeText(this, "Toque no vídeo para mostrar os controles.", ToastLength.Short)!.Show();
        };
        volumeRow.AddView(hide, new LinearLayout.LayoutParams(Dp(44), ViewGroup.LayoutParams.WrapContent) { LeftMargin = Dp(4) });
        panel.AddView(volumeRow, Top(3));
        return panel;
    }

        private void TogglePlayerControls()
    {
        if (_playerBar is null) return;
        if (_playerBar.Visibility == ViewStates.Visible)
            HidePlayerControls();
        else
            ShowPlayerControls();
    }

    private void ShowPlayerControls()
    {
        if (_playerBar is null || _player.Visibility != ViewStates.Visible) return;
        _playerBar.Visibility = ViewStates.Visible;
        _overlay.Visibility = ViewStates.Visible;
        _playerHandler ??= new Handler(Looper.MainLooper!);
        _hidePlayerControlsAction ??= HidePlayerControls;
        _playerHandler.RemoveCallbacks(_hidePlayerControlsAction);
        _playerHandler.PostDelayed(_hidePlayerControlsAction, 5000);
    }

    private void HidePlayerControls()
    {
        if (_playerBar is not null) _playerBar.Visibility = ViewStates.Gone;
        if (_overlay is not null) _overlay.Visibility = ViewStates.Gone;
        if (_playerHandler is not null && _hidePlayerControlsAction is not null)
            _playerHandler.RemoveCallbacks(_hidePlayerControlsAction);
    }

        private void StartPlayerRefresh()
    {
        _playerHandler ??= new Handler(Looper.MainLooper!);
        _playerTick ??= () =>
        {
            if (_session is null || _player.Visibility != ViewStates.Visible) return;
            UpdatePlayerUi();
            _playerHandler?.PostDelayed(_playerTick, 500);
        };
        _playerHandler.PostDelayed(_playerTick, 250);
    }

    private void StopPlayerRefresh()
    {
        if (_playerHandler is not null && _playerTick is not null) _playerHandler.RemoveCallbacks(_playerTick);
        HidePlayerControls();
    }

    private static bool TryGetSeekRange(MediaStateMessage media, out double start, out double end)
    {
        start = Math.Max(0, media.SeekStartSeconds);
        end = media.SeekEndSeconds > start ? media.SeekEndSeconds : media.DurationSeconds;
        return media.Available && media.CanSeek && double.IsFinite(start) && double.IsFinite(end) && end > start;
    }

    private void UpdatePlayerUi()
    {
        var session = _session;
        if (session is null || _playerMediaTitle is null) return;
        var media = session.Media;
        var state = session.RemoteState;
        var config = session.Config;
        var hasMedia = session.RemoteAvailable && state.CanControlMedia && media.Available;
        _playerMediaTitle.Text = hasMedia
            ? (string.IsNullOrWhiteSpace(media.Title) ? media.AppName : media.Title)
            : $"AO VIVO · {session.HostName}";
        _playerMediaSubtitle!.Text = hasMedia
            ? $"{media.AppName}{(string.IsNullOrWhiteSpace(media.Artist) ? "" : " · " + media.Artist)}"
            : config is null ? "Transmissão do computador" : $"{config.Width}×{config.Height} · {config.Fps} FPS · {config.Codec}";

        // O app de origem do Windows é controlável apenas quando o host publica mídia e permite a ação.
        // Sem isso, play/pause atua localmente no decoder/áudio deste celular.
        var canControlMedia = hasMedia;
        var canSeek = canControlMedia && TryGetSeekRange(media, out _, out _);
        _playerTimelineRow!.Visibility = canSeek ? ViewStates.Visible : ViewStates.Gone;
        _skipBackButton!.Enabled = canSeek;
        _skipForwardButton!.Enabled = canSeek;
        _previousButton!.Visibility = canControlMedia && media.CanPrevious ? ViewStates.Visible : ViewStates.Invisible;
        _nextButton!.Visibility = canControlMedia && media.CanNext ? ViewStates.Visible : ViewStates.Invisible;
        _playPauseButton!.Enabled = true;
        _playPauseButton.Text = canControlMedia
            ? media.Playing ? "Ⅱ" : "▶"
            : session.PlaybackPaused ? "▶" : "Ⅱ";

        _qualityButton!.Enabled = session.RemoteAvailable && state.CanChangeQuality;
        var profile = config is not null
            ? $"{config.Width}×{config.Height} · {config.Fps} FPS"
            : state.Resolution.Length > 0 ? $"{state.Resolution} · {state.Fps} FPS" : "Qualidade";
        _qualityButton.Text = $"{profile}{(session.RemoteAvailable && !state.Adaptive ? " · fixa" : "")}";

        if (_volumeSeekBar is not null && !_volumeSeekBar.Pressed)
            _volumeSeekBar.Progress = (int)Math.Round(session.Volume * 100);
        if (_muteButton is not null) _muteButton.Text = session.Volume <= 0.001f ? "🔇" : "🔊";

        if (canSeek && _mediaSeekBar is not null && !_mediaSeekBar.Pressed)
        {
            TryGetSeekRange(media, out var start, out var end);
            var pos = Math.Clamp(session.MediaPosition, start, end);
            _mediaSeekBar.Progress = end > start ? (int)Math.Round((pos - start) / (end - start) * 1000) : 0;
            _playerPosition!.Text = FormatTime(pos);
            _playerDuration!.Text = media.Live ? "AO VIVO" : FormatTime(end);
        }

        if (_playerStatusLabel is not null)
        {
            if (session.PlaybackPaused && !canControlMedia)
                _playerStatusLabel.Text = "Pausado neste celular · os outros espectadores continuam ao vivo";
            else if (canControlMedia)
                _playerStatusLabel.Text = canSeek
                    ? "Controles do vídeo original no PC · afetam todos os espectadores"
                    : media.NoSeek ?? "Mídia do PC · este aplicativo não permite buscar";
            else
                _playerStatusLabel.Text = "Transmissão ao vivo · pausa local disponível · sem histórico para buscar";
        }
    }

        private static string FormatTime(double seconds)
    {
        var time = TimeSpan.FromSeconds(Math.Max(0, double.IsFinite(seconds) ? seconds : 0));
        return time.TotalHours >= 1 ? $"{(int)time.TotalHours}:{time.Minutes:00}:{time.Seconds:00}" : $"{(int)time.TotalMinutes:00}:{time.Seconds:00}";
    }

    private void CommitMediaSeek()
    {
        if (_session is not { } session || _mediaSeekBar is null) return;
        var media = session.Media;
        if (!session.RemoteAvailable || !session.RemoteState.CanControlMedia || !TryGetSeekRange(media, out var start, out var end)) return;
        var position = start + (end - start) * _mediaSeekBar.Progress / 1000.0;
        _ = SendMediaCommandAsync(MediaCommandMessage.Seek, position);
    }

    private void TogglePlayback()
    {
        if (_session is not { } session) return;
        var media = session.Media;
        var remote = session.RemoteAvailable && session.RemoteState.CanControlMedia && media.Available && media.CanPlayPause;
        if (remote)
        {
            _ = SendMediaCommandAsync(MediaCommandMessage.PlayPause);
            return;
        }

        session.PlaybackPaused = !session.PlaybackPaused;
        UpdatePlayerUi();
    }

    private async Task<bool> SendMediaCommandAsync(string command, double position = 0, double delta = 0)
    {
        var session = _session;
        if (session is null || !session.RemoteAvailable || !session.RemoteState.CanControlMedia || !session.Media.Available)
        {
            Toast.MakeText(this, "O PC não publicou uma mídia que possa ser controlada remotamente.", ToastLength.Short)!.Show();
            return false;
        }

        var requestId = Interlocked.Increment(ref _seekRequestId);
        var sentCommand = command;
        if (command == MediaCommandMessage.SkipBy && !session.HostConfirmsSeek)
        {
            // Compatibilidade com hosts antigos: mandam Seek direto, sem depender de MediaCommandResult.
            var media = session.Media;
            if (!TryGetSeekRange(media, out var start, out var end)) return false;
            position = Math.Clamp(session.MediaPosition + delta, start, end);
            sentCommand = MediaCommandMessage.Seek;
        }

        var ok = await session.SendMediaCommandAsync(sentCommand, position, requestId, delta);
        RunOnUiThread(() =>
        {
            if (_playerStatusLabel is not null)
                _playerStatusLabel.Text = ok
                    ? "Comando enviado ao PC · aguardando confirmação"
                    : "O PC recusou o comando ou não oferece esse controle";
            UpdatePlayerUi();
        });
        return ok;
    }

    private async Task SkipMediaAsync(double delta)
    {
        var session = _session;
        if (session is null) return;
        if (!TryGetSeekRange(session.Media, out _, out _))
        {
            Toast.MakeText(this, "A mídia do PC não oferece uma faixa de busca. Transmissão ao vivo sem DVR não pode voltar no tempo.", ToastLength.Short)!.Show();
            return;
        }
        await SendMediaCommandAsync(MediaCommandMessage.SkipBy, delta: delta);
    }

        private void ShowQualityPicker()
    {
        var session = _session;
        if (session is null || !session.RemoteAvailable || !session.RemoteState.CanChangeQuality)
        {
            Toast.MakeText(this, "O PC não liberou a alteração de qualidade.", ToastLength.Short)!.Show();
            return;
        }

        var state = session.RemoteState;
        var content = new LinearLayout(this) { Orientation = Orientation.Vertical };
        content.SetPadding(Dp(18), Dp(6), Dp(18), Dp(2));
        var scroll = new ScrollView(this) { FillViewport = true };
        scroll.AddView(content);

        string? selectedResolution = state.Resolution;
        var selectedFps = state.Fps;
        RemoteQuality? selectedCamera = null;

        if (state.CameraQualities.Length > 0)
        {
            content.AddView(Label("Perfil da câmera", 13, Fg, true));
            var group = new RadioGroup(this) { Orientation = Orientation.Vertical };
            foreach (var quality in state.CameraQualities)
            {
                var radio = new RadioButton(this) { Text = $"{quality.Resolution} · {quality.Fps} FPS" };
                radio.SetTextColor(Fg);
                if (quality.Resolution == state.Resolution && quality.Fps == state.Fps) radio.Checked = true;
                radio.CheckedChange += (_, e) => { if (e.IsChecked) selectedCamera = quality; };
                group.AddView(radio);
                if (selectedCamera is null && group.CheckedRadioButtonId == -1) { radio.Checked = true; selectedCamera = quality; }
            }
            content.AddView(group);
        }
        else
        {
            content.AddView(Label("Resolução", 13, Fg, true));
            var resolutions = new RadioGroup(this) { Orientation = Orientation.Horizontal };
            resolutions.SetPadding(0, Dp(3), 0, Dp(5));
            foreach (var resolution in state.Resolutions)
            {
                var radio = new RadioButton(this) { Text = resolution, Tag = resolution, TextSize = 12 };
                radio.SetTextColor(Fg);
                resolutions.AddView(radio);
                if (string.Equals(resolution, state.Resolution, StringComparison.OrdinalIgnoreCase)) radio.Checked = true;
                radio.CheckedChange += (_, e) => { if (e.IsChecked) selectedResolution = resolution; };
            }
            content.AddView(resolutions);

            content.AddView(Label("Taxa de quadros (FPS)", 13, Fg, true), Top(8));
            var rates = new RadioGroup(this) { Orientation = Orientation.Horizontal };
            rates.SetPadding(0, Dp(3), 0, Dp(5));
            foreach (var fps in state.FrameRates)
            {
                var radio = new RadioButton(this) { Text = fps.ToString(), Tag = fps, TextSize = 12 };
                radio.SetTextColor(Fg);
                rates.AddView(radio);
                if (fps == state.Fps) radio.Checked = true;
                radio.CheckedChange += (_, e) => { if (e.IsChecked) selectedFps = fps; };
            }
            content.AddView(rates);
        }

        var message = Label("Perfil manual/fixo. A alteração é aplicada no PC transmissor e pode afetar todos que estão assistindo.", 11, Muted);
        content.AddView(message, Top(8));
        var builder = new AlertDialog.Builder(this);
        builder.SetTitle("Qualidade da transmissão");
        builder.SetView(scroll);
        builder.SetNegativeButton("Cancelar", (_, _) => { });
        builder.SetPositiveButton("Aplicar", (_, _) =>
        {
            if (state.CameraQualities.Length > 0)
            {
                if (selectedCamera is not null) _ = ApplyQualityAsync(selectedCamera);
                else Toast.MakeText(this, "Selecione um perfil de câmera.", ToastLength.Short)!.Show();
            }
            else if (!string.IsNullOrWhiteSpace(selectedResolution) && selectedFps > 0)
            {
                _ = ApplyQualityAsync(new RemoteQuality(selectedResolution!, selectedFps));
            }
            else Toast.MakeText(this, "Selecione a resolução e o FPS.", ToastLength.Short)!.Show();
        });
        builder.Show();
    }

    private async Task ApplyQualityAsync(RemoteQuality quality)
    {
        var session = _session;
        if (session is null) return;
        // O usuário escolheu explicitamente o perfil. Não reativa o controle adaptativo automaticamente.
        var ok = await session.RequestQualityAsync(quality.Resolution, quality.Fps, adaptive: false);
        RunOnUiThread(() =>
        {
            Toast.MakeText(this, ok
                ? $"Perfil fixo solicitado: {quality.Resolution} · {quality.Fps} FPS."
                : "O PC recusou a alteração. Confira se os controles de quem assiste estão liberados.", ToastLength.Short)!.Show();
            UpdatePlayerUi();
        });
    }

        private void StopWatching()
    {
        StopPlayerRefresh();
        var session = _session;
        _session = null;
        if (session is not null) _ = session.DisposeAsync().AsTask();
        RequestedOrientation = ScreenOrientation.Unspecified;
        Window!.ClearFlags(WindowManagerFlags.KeepScreenOn | WindowManagerFlags.Fullscreen);
        _player.Visibility = ViewStates.Gone;
        _shell.Visibility = ViewStates.Visible;
        ShowPage("connections");
    }

    private void SetTheme(string id)
    {
        if (!Themes.Any(x => x.Id == id)) return;
        _themeId = id;
        GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!.Edit()!
            .PutString("colorTheme", id)!.PutString("themeMode", _darkTheme ? "dark" : "light")!.Apply();
        ApplyWindowTheme();
        ShowPage("themes");
        Toast.MakeText(this, $"Cor {T.Name} aplicada.", ToastLength.Short)!.Show();
    }

    private void SetDarkMode(bool dark)
    {
        _darkTheme = dark;
        GetSharedPreferences(Prefs, global::Android.Content.FileCreationMode.Private)!.Edit()!
            .PutString("colorTheme", _themeId)!.PutString("themeMode", dark ? "dark" : "light")!.Apply();
        ApplyWindowTheme();
        ShowPage("themes");
    }

    private void OpenUrl(string url)
    {
        try { StartActivity(new Intent(Intent.ActionView, global::Android.Net.Uri.Parse(url))); }
        catch { Toast.MakeText(this, "Não foi possível abrir o link.", ToastLength.Short)!.Show(); }
    }

        private Task<bool> Confirm(HostIdentityCheck check)
    {
        if (check.Decision is HostTrustDecision.Match or HostTrustDecision.New) return Task.FromResult(true);
        var result = new TaskCompletionSource<bool>();
        RunOnUiThread(() => new AlertDialog.Builder(this).SetTitle("Identidade do PC")!
            .SetMessage($"{check.HostName} ({check.Address})\nImpressão digital: {check.Fingerprint ?? "não informada"}\nAnterior: {check.PreviousFingerprint ?? "—"}\n\nA chave mudou. Conectar mesmo assim?")!
            .SetPositiveButton("Conectar", (_, _) => result.TrySetResult(true))!
            .SetNegativeButton("Cancelar", (_, _) => result.TrySetResult(false))!
            .SetOnCancelListener(new CancelListener(() => result.TrySetResult(false)))!.Show());
        return result.Task;
    }

    private Task<string?> Ask(string title, string message, bool numeric)
    {
        var result = new TaskCompletionSource<string?>();
        RunOnUiThread(() =>
        {
            var input = new EditText(this) { InputType = numeric ? global::Android.Text.InputTypes.ClassNumber : global::Android.Text.InputTypes.ClassText };
            new AlertDialog.Builder(this).SetTitle(title)!.SetMessage(message)!.SetView(input)!
                .SetPositiveButton("OK", (_, _) => result.TrySetResult(input.Text))!
                .SetNegativeButton("Cancelar", (_, _) => result.TrySetResult(null))!
                .SetOnCancelListener(new CancelListener(() => result.TrySetResult(null)))!.Show();
        });
        return result.Task;
    }

    private int Dp(int value) => (int)(value * Resources!.DisplayMetrics!.Density + .5f);
    private global::Android.Graphics.Drawables.GradientDrawable Rounded(global::Android.Graphics.Color color, int radius)
    {
        var d = new global::Android.Graphics.Drawables.GradientDrawable();
        d.SetColor(color); d.SetCornerRadius(Dp(radius)); return d;
    }
    private TextView Label(string text, float size, global::Android.Graphics.Color color, bool bold = false)
    {
        var label = new TextView(this) { Text = text, TextSize = size };
        label.SetTextColor(color);
        if (bold) label.SetTypeface(null, global::Android.Graphics.TypefaceStyle.Bold);
        return label;
    }
    private Button SmallButton(string text, bool primary = false)
    {
        var b = new Button(this) { Text = text, TextSize = 12, Background = primary ? Gradient() : Rounded(Surface, 11) };
        b.SetAllCaps(false); b.SetTextColor(primary ? global::Android.Graphics.Color.White : Accent);
        b.SetPadding(Dp(9), Dp(3), Dp(9), Dp(3)); b.SetMinimumHeight(Dp(37)); return b;
    }
    private Button PrimaryButton(string text)
    {
        var b = new Button(this) { Text = text, TextSize = 15, Background = Gradient() };
        b.SetAllCaps(false); b.SetTextColor(global::Android.Graphics.Color.White); b.SetPadding(Dp(12), Dp(8), Dp(12), Dp(8)); return b;
    }
    private global::Android.Graphics.Drawables.GradientDrawable Gradient()
    {
        var d = new global::Android.Graphics.Drawables.GradientDrawable(global::Android.Graphics.Drawables.GradientDrawable.Orientation.LeftRight!, [Accent.ToArgb(), Accent2.ToArgb()]);
        d.SetCornerRadius(Dp(13)); return d;
    }
    private EditText Field(LinearLayout parent, string hint, string? value, global::Android.Text.InputTypes type)
    {
        var e = new EditText(this) { Hint = hint, Text = value, InputType = type, Background = Rounded(Surface, 11) };
        e.SetSingleLine(true); e.SetTextColor(Fg); e.SetHintTextColor(Muted); e.SetPadding(Dp(12), Dp(9), Dp(12), Dp(9));
        parent.AddView(e, Top(8)); return e;
    }
    private LinearLayout.LayoutParams Top(int dp) => new(ViewGroup.LayoutParams.MatchParent, ViewGroup.LayoutParams.WrapContent) { TopMargin = Dp(dp) };

    public override void OnBackPressed()
    {
        if (_session is not null) StopWatching();
        else if (_page != "home") ShowPage("home");
        else base.OnBackPressed();
    }
    protected override void OnResume()
    {
        base.OnResume();
        if (_page == "settings" && _downloadedUpdatePath is not null && File.Exists(_downloadedUpdatePath)
            && Build.VERSION.SdkInt >= BuildVersionCodes.O && PackageManager!.CanRequestPackageInstalls())
        {
            if (_updateStatusLabel is not null) _updateStatusLabel.Text = "Permissão concedida. O APK já está baixado e pronto para instalar.";
            if (_updateInstallButton is not null) _updateInstallButton.Text = "Instalar atualização";
        }
    }

    protected override void OnDestroy()
    {
        StopPlayerRefresh();
        _scanner?.Dispose();
        try { _multicast?.Release(); } catch { }
        if (_session is not null) _ = _session.DisposeAsync().AsTask();
        _themedLogoBitmap?.Recycle();
        _themedLogoBitmap = null;
        base.OnDestroy();
    }
    public void SurfaceCreated(ISurfaceHolder holder) => VideoOutput.Surface = holder.Surface;
    public void SurfaceChanged(ISurfaceHolder holder, global::Android.Graphics.Format format, int width, int height) { }
    public void SurfaceDestroyed(ISurfaceHolder holder) => VideoOutput.Surface = null;

    private sealed class PrefsHostKeys(global::Android.Content.ISharedPreferences prefs) : IHostKeyStore
    {
        public byte[]? Find(string key) => prefs.GetString(key, null) is { Length: > 0 } value ? Convert.FromBase64String(value) : null;
        public void Pin(string key, byte[] publicKey) => prefs.Edit()!.PutString(key, Convert.ToBase64String(publicKey))!.Apply();
    }
    private sealed class CancelListener(Action action) : Java.Lang.Object, global::Android.Content.IDialogInterfaceOnCancelListener
    {
        public void OnCancel(global::Android.Content.IDialogInterface? dialog) => action();
    }
}