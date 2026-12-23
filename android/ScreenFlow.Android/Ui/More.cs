using Android.Content;
using Android.Content.PM;
using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

public sealed class MorePage : ScrollPage
{
    public override int Tab => 4;
    protected override Topic Watches => Topic.Direct | Topic.Notices;

    protected override void Build(LinearLayout column)
    {
        K.Heading(column, "Mais", "Seu ScreenFlow");
        var card = K.Card(click: () => Host.Push(new ProfilePage()), top: 0);
        var photo = K.Avatar(Core.Settings.DeviceName, Core.Settings.AvatarId is { } id ? Core.Blobs.Get(id) : null, 56, K.P.AccentGradient);
        ((LinearLayout.LayoutParams)photo.LayoutParameters!).RightMargin = K.Dp(14);
        var who = K.Row(photo);
        var names = K.Column();
        names.AddView(K.Text(Core.Settings.DeviceName, 18, K.P.Text, "InterDisplay-Bold"));
        names.AddView(K.Muted(Core.Settings.CustomStatus.Length > 0 ? Core.Settings.CustomStatus : "Ver e editar o perfil", 13), K.Gap(2));
        who.AddView(names, Kit.Weight());
        who.AddView(K.Icon(Resource.Drawable.ic_chevron, K.P.TextSubtle, 20));
        card.AddView(who);
        column.AddView(card, K.Gap(18));
        K.Section(column, "Conversas e arquivos");
        void Add(int icon, uint[] gradient, string title, string detail, Func<Page> page, int badge = 0)
            => K.Item(column, K.IconTile(icon, gradient), title, detail, badge > 0 ? K.Badge($"{badge}", K.P.Accent) : null, () => Host.Push(page()));
        Add(Resource.Drawable.ic_people, K.P.PartyGradient, "Conversas", "Amigos e quem está na rede", () => new FriendsPage(), Core.Direct.Unread);
        Add(Resource.Drawable.ic_call, K.P.AccentGradient, "Chamadas", "Histórico de voz", () => new CallsPage());
        Add(Resource.Drawable.ic_file, K.P.CameraGradient, "Arquivos", "Recebidos e enviados", () => new FilesPage());
        Add(Resource.Drawable.ic_screen, K.P.LiveGradient, "Transmitir este celular", "Tela, câmera ou música", () => new TransmitPage());
        Add(Resource.Drawable.ic_bell, K.P.PartyGradient, "Notificações", "Central de avisos", () => new NoticesPage(), Core.Notices.Center.Snapshot().Count(n => !n.Read));
        K.Section(column, "Aplicativo");
        Add(Resource.Drawable.ic_palette, K.P.AccentGradient, "Temas", "Todas as cores do ScreenFlow do PC", () => new ThemesPage());
        Add(Resource.Drawable.ic_settings, K.P.CameraGradient, "Configurações", "Vídeo, áudio, conexão, privacidade", () => new SettingsPage());
        Add(Resource.Drawable.ic_chart, K.P.AccentGradient, "Diagnóstico", "Estado real do app e registros", () => new DiagnosticsPage());
    }
}

public sealed class CallsPage : ScrollPage
{
    public override string Title => "Chamadas";
    protected override Topic Watches => Topic.Call;

    protected override void Build(LinearLayout column)
    {
        var history = Core.Calls.History.OrderByDescending(c => c.Started).ToList();
        if (history.Count == 0) K.Empty(column, "Nenhuma chamada", "Ligue para alguém pela conversa ou pela sala. Só há chamada de voz (vídeo ainda não existe no ScreenFlow).", Resource.Drawable.ic_call);
        foreach (var call in history)
            K.Item(column, K.IconTile(Resource.Drawable.ic_call, K.P.AccentGradient), call.Title ?? call.Name,
                $"{(call.Outgoing ? "Você ligou" : "Recebida")} · {call.Started.LocalDateTime:dd/MM HH:mm}\n{call.Description}", click: call.IsRoom ? null : () => _ = Host.CallAsync(call.Peer));
        if (history.Count > 0) column.AddView(K.Button("Limpar histórico", async () => { if (await K.Confirm("Limpar?", "O histórico de chamadas deste celular.", "Limpar")) Core.Calls.ClearHistory(); }, ButtonKind.Ghost), K.Gap(12));
    }
}

public sealed class NoticesPage : ScrollPage
{
    public override string Title => "Notificações";
    protected override Topic Watches => Topic.Notices;

    protected override void Build(LinearLayout column)
    {
        var list = Core.Notices.Center.Snapshot().OrderByDescending(n => n.Time).ToList();
        if (list.Count == 0) { K.Empty(column, "Nada por aqui", "Menções, mensagens, pedidos e chamadas perdidas aparecem aqui.", Resource.Drawable.ic_bell); return; }
        column.AddView(K.Button("Marcar tudo como lido", () => { foreach (var n in list.Where(n => !n.Read)) { Core.Notices.Center.MarkRead(n.Id); Notifier.Hide(Host, n.Id); } Refresh(); Host.UpdateChrome(); }, ButtonKind.Secondary), K.Gap(6));
        foreach (var notice in list.Take(100))
            K.Item(column, null, notice.Title, $"{notice.Body}\n{notice.Time.ToLocalTime():dd/MM HH:mm}", notice.Read ? null : K.Badge("NOVA", K.P.Accent),
                () => { Core.Notices.Center.MarkRead(notice.Id); Notifier.Hide(Host, notice.Id); Host.OpenNotice(notice); });
    }
}

public sealed class FilesPage : ScrollPage
{
    public override string Title => "Arquivos";
    protected override Topic Watches => Topic.Files;

    protected override void Build(LinearLayout column)
    {
        var folder = Core.Folder("arquivos");
        var files = Directory.Exists(folder) ? new DirectoryInfo(folder).EnumerateFiles("*", SearchOption.AllDirectories)
            .Where(f => !f.Name.EndsWith(".part") && !f.Name.EndsWith(".json") && !f.Name.EndsWith(".key")).OrderByDescending(f => f.LastWriteTimeUtc).Take(200).ToList() : [];
        if (files.Count == 0) K.Empty(column, "Nenhum arquivo", "O que você baixar ou compartilhar nas conversas aparece aqui.", Resource.Drawable.ic_file);
        if (Core.Files.Problem is { } problem) K.Empty(column, "Envio de arquivos", problem);
        foreach (var file in files)
        {
            var sent = file.Directory?.Name == "enviados";
            var name = sent && file.Name.Length > 9 && file.Name[8] == '-' ? file.Name[9..] : file.Name;
            K.Item(column, K.IconTile(Resource.Drawable.ic_file, K.P.CameraGradient), name,
                $"{ScreenFlow.Core.Files.FileNames.SizeText(file.Length)} · {(sent ? "enviado" : "recebido")} · {file.LastWriteTime:dd/MM HH:mm}",
                click: () => K.Menu(name,
                    ("Salvar uma cópia", () => _ = Host.SaveCopy(file.FullName, name)),
                    (sent ? "Apagar (para de compartilhar)" : "Apagar", async () => { if (await K.Confirm("Apagar arquivo?", name, "Apagar")) { file.Delete(); Refresh(); } })));
        }
    }
}

public sealed class ProfilePage : ScrollPage
{
    public override string Title => "Seu perfil";
    protected override Topic Watches => Topic.Settings;

    protected override void Build(LinearLayout column)
    {
        var avatar = Core.Settings.AvatarId is { } id ? Core.Blobs.Get(id) : null;
        var head = K.Column();
        head.SetGravity(GravityFlags.CenterHorizontal);
        head.AddView(K.Avatar(Core.Settings.DeviceName, avatar, 112, K.P.AccentGradient));
        var shown = K.Text(Core.Settings.DeviceName, 24, K.P.Text, "InterDisplay-Bold");
        shown.Gravity = GravityFlags.Center;
        head.AddView(shown, K.Gap(14));
        column.AddView(head, K.Gap(10));
        var change = K.Button("Trocar foto", () => _ = PickPhoto(), ButtonKind.Secondary, Resource.Drawable.ic_image);
        if (avatar is null) column.AddView(change, K.Gap(12));
        else
        {
            column.AddView(K.Even(change, K.Button("Ajustar foto", () => AdjustPhoto(avatar), ButtonKind.Secondary)), K.Gap(12));
            column.AddView(K.Button("Remover foto", () => { Core.SetAvatar(null); ForgetOriginal(); Refresh(); }, ButtonKind.Ghost), K.Gap(4));
        }
        K.Item(column, null, "Nome", Core.Settings.DeviceName, click: async () =>
        {
            if (await K.Prompt("Seu nome", "Nome", Core.Settings.DeviceName) is { Length: > 0 } name) { Core.SetProfile(name, Core.Settings.CustomStatus, Core.Settings.Status); Refresh(); }
        });
        K.Item(column, null, "Recado", Core.Settings.CustomStatus.Length > 0 ? Core.Settings.CustomStatus : "Nenhum", click: async () =>
        {
            if (await K.Prompt("Recado", "O que aparece ao lado do seu nome", Core.Settings.CustomStatus) is { } text) { Core.SetProfile(Core.Settings.DeviceName, text, Core.Settings.Status); Refresh(); }
        });
        K.Section(column, "Status");
        column.AddView(K.Chips(Enum.GetValues<UserStatus>().Select(status => K.Chip(UserStatusText(status), Core.Settings.Status == status, () => { Core.SetProfile(Core.Settings.DeviceName, Core.Settings.CustomStatus, status); Refresh(); })).ToArray()), K.Gap(8));
    }

    /// <summary>A foto escolhida, inteira, guardada no app para poder ajustar o recorte depois.</summary>
    private string OriginalPath => System.IO.Path.Combine(Host.FilesDir!.AbsolutePath, "foto-perfil-original.jpg");

    private async Task PickPhoto()
    {
        if (await Host.PickFile("image/*") is not { } uri) return;
        try
        {
            if (await Task.Run(() => Content.LoadUpright(Host, uri, 1024)) is { } picked) Edit(picked, null);
            else Host.Toast("Não deu para abrir essa imagem.");
        }
        catch (Exception exception) { Host.Toast(exception.Message); }
    }

    private void AdjustPhoto(byte[] current)
    {
        // Foto escolhida antes desta versão não tem a original: ajusta a própria foto atual.
        var original = File.Exists(OriginalPath) ? Android.Graphics.BitmapFactory.DecodeFile(OriginalPath) : null;
        var image = original ?? Content.Decode(current, 1024);
        if (image is null) Host.Toast("Não deu para abrir a foto atual.");
        else Edit(image, original is null ? null : Core.Settings.AvatarFraming);
    }

    private void Edit(Android.Graphics.Bitmap image, double[]? framing) => Host.Push(new PhotoEditorPage(image, framing, (photo, chosen) =>
    {
        try
        {
            using (var file = File.Create(OriginalPath)) image.Compress(Android.Graphics.Bitmap.CompressFormat.Jpeg!, 92, file);
            Core.Settings.AvatarFraming = chosen;
            Core.SetAvatar(photo);
        }
        catch (Exception exception) { Host.Toast(exception.Message); }
        Host.Pop();
    }));

    private void ForgetOriginal()
    {
        Core.Settings.AvatarFraming = null;
        Core.Save();
        try { File.Delete(OriginalPath); }
        catch (IOException) { }
    }

    private static string UserStatusText(UserStatus status) => status.ToString() switch
    {
        "Available" => "Disponível", "Away" or "Idle" => "Ausente", "Busy" or "DoNotDisturb" => "Não perturbe", "Invisible" => "Invisível", var other => other,
    };
}

public sealed class SettingsPage : ScrollPage
{
    private readonly string? _section;
    private AndroidUpdateInfo? _update;
    private string _updateText = "";

    /// <summary>Sem parte, mostra a lista; cada parte abre na sua tela.</summary>
    public SettingsPage(string? section = null) => _section = section;

    private static readonly (string Id, string Name, string Detail, int Icon)[] Sections =
    [
        ("video", "Vídeo", "Qualidade ao assistir e transmitir", Resource.Drawable.ic_screen), ("audio", "Áudio", "Voz, microfone e música", Resource.Drawable.ic_volume),
        ("conexao", "Conexão", "Ficar conectado e portas", Resource.Drawable.ic_network), ("controle", "Controle remoto", "Toque, ponteiro e rolagem", Resource.Drawable.ic_mouse),
        ("avisos", "Notificações", "O que avisa e como", Resource.Drawable.ic_bell), ("privacidade", "Privacidade", "Quem assiste, bloqueados e chaves", Resource.Drawable.ic_lock),
        ("app", "Aplicativo", "Versão, atualização e registros", Resource.Drawable.ic_info),
    ];

    public override string Title => _section is null ? "Configurações" : Sections.First(s => s.Id == _section).Name;
    protected override Topic Watches => Topic.Settings;
    private MobileSettings S => Core.Settings;

    private void Toggle(LinearLayout column, string title, string? detail, bool value, Action<bool> set)
        => K.Toggle(column, title, detail, value, v => { set(v); Core.Save(); });

    protected override void Build(LinearLayout column)
    {
        switch (_section)
        {
            case null:
                K.Section(column, "Aparência");
                K.Item(column, K.IconTile(Resource.Drawable.ic_palette, K.P.AccentGradient), "Temas", "Cor do app, claro e escuro", click: () => Host.Push(new ThemesPage()));
                K.Section(column, "Ajustes");
                uint[][] colors = [K.P.CameraGradient, K.P.PartyGradient, K.P.AccentGradient, K.P.CameraGradient, K.P.LiveGradient, K.P.PartyGradient, K.P.AccentGradient];
                foreach (var (section, index) in Sections.Select((s, i) => (s, i)))
                    K.Item(column, K.IconTile(section.Icon, colors[index]), section.Name, section.Detail, click: () => Host.Push(new SettingsPage(section.Id)));
                break;
            case "video":
                K.Section(column, "Assistindo");
                column.AddView(K.Segments(new[] { 720, 1080, 1440 }.Select(h => ($"até {h}p", S.MaxVideoHeight == h, (Action)(() => { S.MaxVideoHeight = h; Core.Save(); Refresh(); }), (int?)null)).ToArray()), K.Gap(8));
                Toggle(column, "Preencher a tela", "Corta as bordas em vez de mostrar faixas.", S.FillScreen, v => S.FillScreen = v);
                Toggle(column, "Mostrar métricas", null, S.ShowMetrics, v => S.ShowMetrics = v);
                Toggle(column, "Manter a tela ligada", "Enquanto assiste.", S.KeepScreenOn, v => S.KeepScreenOn = v);
                Toggle(column, "Mostrar a câmera de quem transmite", null, S.ShowCamera, v => S.ShowCamera = v);
                K.Section(column, "Transmitindo");
                Toggle(column, "Preferir HEVC", "Menos dados, se o aparelho e quem assiste aceitarem.", S.PreferHevc, v => S.PreferHevc = v);
                K.Slider(column, "Taxa de vídeo", 0, 20000, S.SendBitrateKbps, v => v < 500 ? "Automática" : $"{v / 1000:0.0} Mb/s", v => { S.SendBitrateKbps = v < 500 ? 0 : (int)v; Core.Save(); });
                break;
            case "audio":
                K.Section(column, "Voz");
                K.Slider(column, "Volume da voz", 0, 2, S.VoiceVolume, v => $"{v:P0}", v => { S.VoiceVolume = v; Core.Save(); Core.ApplyVoiceSettings(); });
                K.Slider(column, "Ganho do microfone", -12, 24, S.MicGainDb, v => $"{v:+0;-0;0} dB", v => { S.MicGainDb = v; Core.Save(); Core.ApplyVoiceSettings(); });
                K.Slider(column, "Sensibilidade", 0, 1, S.VoiceSensitivity, v => $"{v:P0}", v => { S.VoiceSensitivity = v; Core.Save(); Core.ApplyVoiceSettings(); });
                Toggle(column, "Ganho automático", null, S.VoiceAutoGain, v => { S.VoiceAutoGain = v; Core.ApplyVoiceSettings(); });
                Toggle(column, "Nivelar volumes", null, S.VoiceLeveler, v => { S.VoiceLeveler = v; Core.ApplyVoiceSettings(); });
                Toggle(column, "Sons da sala", "Ao entrar e sair da voz.", S.VoiceSounds, v => S.VoiceSounds = v);
                K.Section(column, "Transmissão");
                K.Slider(column, "Qualidade da música", 96, 320, S.MusicBitrateKbps, v => $"{v:0} kb/s", v => { S.MusicBitrateKbps = (int)v; Core.Save(); });
                break;
            case "conexao":
                Toggle(column, "Continuar conectado", "Mensagens e chamadas chegam com o app fechado, com um aviso fixo. Gasta mais bateria; não há push (o ScreenFlow não usa servidor de avisos).",
                    S.StayConnected, v => { S.StayConnected = v; ConnectedService.Refresh(Host); if (v) _ = Host.EnsureNotifications(); });
                Toggle(column, "Sala da rede local", null, S.JoinLocalRoom, v => _ = Core.SetLocalRoomAsync(v));
                Port(column, "Porta de controle", S.ControlPort, v => S.ControlPort = v);
                Port(column, "Porta de mídia", S.MediaPort, v => S.MediaPort = v);
                Port(column, "Porta da sala", S.DiscoveryPort, v => S.DiscoveryPort = v);
                Port(column, "Porta de arquivos", S.FilePort, v => S.FilePort = v);
                column.AddView(K.Muted("Mudanças de porta valem na próxima vez que o app abrir."), K.Gap(8));
                break;
            case "controle":
                K.Section(column, "Como tocar");
                column.AddView(K.Segments(("Touchpad", S.ControlMode == TouchControl.Touchpad, () => { S.ControlMode = TouchControl.Touchpad; Core.Save(); Refresh(); }, Resource.Drawable.ic_mouse),
                    ("Toque direto", S.ControlMode == TouchControl.Direct, () => { S.ControlMode = TouchControl.Direct; Core.Save(); Refresh(); }, null)), K.Gap(8));
                K.Slider(column, "Velocidade do ponteiro", 0.5, 3, S.PointerSpeed, v => $"{v:0.0}×", v => { S.PointerSpeed = v; Core.Save(); Core.Player?.ApplyControlSettings(); });
                K.Slider(column, "Velocidade da rolagem", 0.3, 3, S.ScrollSpeed, v => $"{v:0.0}×", v => { S.ScrollSpeed = v; Core.Save(); Core.Player?.ApplyControlSettings(); });
                Toggle(column, "Rolagem natural", "O conteúdo acompanha os dedos.", S.NaturalScroll, v => { S.NaturalScroll = v; Core.Player?.ApplyControlSettings(); });
                Toggle(column, "Vibrar ao clicar", null, S.ControlHaptics, v => S.ControlHaptics = v);
                column.AddView(K.Muted("O controle só funciona depois que o computador aceita, e pode ser retirado lá a qualquer momento."), K.Gap(8));
                break;
            case "avisos":
                Toggle(column, "Mensagens diretas", null, S.NotifyDirect, v => S.NotifyDirect = v);
                Toggle(column, "Canais", "Cada canal também pode ser silenciado.", S.NotifyChannels, v => S.NotifyChannels = v);
                Toggle(column, "Quem ficou ao vivo", null, S.NotifyLive, v => S.NotifyLive = v);
                Toggle(column, "Amizade", null, S.NotifyFriends, v => S.NotifyFriends = v);
                Toggle(column, "Mostrar o conteúdo", "Desligado, o aviso não mostra o texto.", S.NotifyPreview, v => S.NotifyPreview = v);
                Toggle(column, "Som nas mensagens", null, S.MessageSounds, v => S.MessageSounds = v);
                column.AddView(K.Button("Sons, vibração e Não perturbe (Android)", () => Host.StartActivity(new Intent(Android.Provider.Settings.ActionAppNotificationSettings).PutExtra(Android.Provider.Settings.ExtraAppPackage, Host.PackageName)), ButtonKind.Secondary), K.Gap(12));
                column.AddView(K.Button("Permitir notificações", () => _ = Host.EnsureNotifications(), ButtonKind.Ghost), K.Gap(4));
                break;
            case "privacidade":
                Toggle(column, "Receber chamadas", null, S.CallsAcceptIncoming, v => S.CallsAcceptIncoming = v);
                Toggle(column, "Perguntar antes de alguém assistir", null, S.ApproveEachViewer, v => S.ApproveEachViewer = v);
                K.Section(column, "Bloqueados");
                if (S.Blocked.Count == 0) K.Empty(column, "Ninguém bloqueado", "Bloqueie pela sala ou pela conversa.");
                foreach (var (key, name) in S.Blocked.ToList())
                    if (Guid.TryParse(key, out var person)) K.Item(column, null, name, "Toque para desbloquear", click: () => { Core.Block(person, name, false); Refresh(); });
                K.Section(column, "Identidades e dados");
                K.Item(column, null, "Esquecer computadores confiados", "A próxima conexão pergunta o código de novo.", click: async () => { if (await K.Confirm("Esquecer?", "Os códigos de todos os computadores.", "Esquecer")) { Core.ForgetHostKeys(); Host.Toast("Esquecido."); } });
                column.AddView(K.Muted("Chaves, PIN e senhas ficam cifrados pelo Android Keystore. O app não grava som, tela nem mensagens nos registros."), K.Gap(8));
                break;
            default:
                var info = Host.PackageManager!.GetPackageInfo(Host.PackageName!, 0)!;
                K.Item(column, null, "ScreenFlow " + info.VersionName, "Android " + Android.OS.Build.VERSION.Release + " · " + Android.OS.Build.Model);
                column.AddView(K.Button(_update is null ? "Procurar atualização" : $"Baixar e instalar {_update.VersionName}", () => _ = Update(), ButtonKind.Primary, Resource.Drawable.ic_download), K.Gap(12));
                if (_updateText.Length > 0) column.AddView(K.Muted(_updateText, 13), K.Gap(8));
                K.Item(column, null, "Exportar registros", "Um arquivo de texto para ajudar a achar problemas.", click: () => _ = DiagnosticsPage.ExportLogs(Host));
                K.Item(column, null, "Licenças", "Bibliotecas e fontes usadas", click: () => K.Say("Licenças", Licenses()));
                break;
        }
    }

    private void Port(LinearLayout column, string title, int value, Action<int> set) => K.Item(column, null, title, value.ToString(), click: async () =>
    {
        if (await K.Prompt(title, "1024 a 65535", value.ToString(), InputTypes.ClassNumber) is not { } text) return;
        if (!int.TryParse(text, out var port) || port is < 1024 or > 65535) { K.Say(title, "Use um número de 1024 a 65535."); return; }
        set(port);
        Core.Save();
        Refresh();
    });

    private string Licenses()
    {
        var fonts = "";
        try { using var reader = new StreamReader(Host.Assets!.Open("fonts/OFL.txt")); fonts = reader.ReadToEnd(); }
        catch (Java.IO.IOException) { }
        return "Concentus (Opus em C#) — BSD 3-Clause, © Xiph.Org Foundation, Skype Limited, Logan Stromberg e outros.\n\n.NET e .NET for Android — MIT, © .NET Foundation.\n\nFonte Inter — SIL Open Font License 1.1.\n\n" + fonts;
    }

    private async Task Update()
    {
        var updater = new AndroidUpdater();
        try
        {
            var info = Host.PackageManager!.GetPackageInfo(Host.PackageName!, 0)!;
#pragma warning disable CA1422
            var current = OperatingSystem.IsAndroidVersionAtLeast(28) ? info.LongVersionCode : info.VersionCode;
#pragma warning restore CA1422
            if (_update is null)
            {
                _updateText = "Consultando o GitHub…";
                Refresh();
                var latest = await updater.CheckLatestAsync();
                if (latest.VersionCode <= current) _updateText = "Você já está na versão mais recente publicada.";
                else { _update = latest; _updateText = latest.ReleaseNotes; }
                Refresh();
                return;
            }
            if (!Host.PackageManager.CanRequestPackageInstalls())
            {
                if (await K.Confirm("Permissão para instalar", "O Android precisa que você permita instalar apps vindos do ScreenFlow. Depois volte e toque em instalar de novo.", "Abrir ajustes"))
                    Host.StartActivity(new Intent(Android.Provider.Settings.ActionManageUnknownAppSources, Android.Net.Uri.Parse("package:" + Host.PackageName)));
                return;
            }
            var path = System.IO.Path.Combine(Host.CacheDir!.AbsolutePath, "atualizacao.apk");
            var shown = -10;
            await updater.DownloadApkAsync(_update, path, new Progress<UpdateDownloadProgress>(p =>
            {
                var percent = (int)(p.ReceivedBytes * 100 / Math.Max(1, p.TotalBytes));
                if (percent < shown + 10) return;
                shown = percent;
                _updateText = $"Baixando… {percent}%";
                Refresh();
            }));
            await Task.Run(() => Install(path));
            _updateText = "Confirme a instalação na tela do Android.";
        }
        catch (Exception exception) { Log.Warn($"Atualização: {exception.Message}"); _updateText = exception.Message; }
        Refresh();
    }

    private void Install(string path)
    {
        var installer = Host.PackageManager!.PackageInstaller!;
        var parameters = new PackageInstaller.SessionParams(PackageInstallMode.FullInstall);
        parameters.SetAppPackageName(Host.PackageName);
        parameters.SetSize(new FileInfo(path).Length);
        var id = installer.CreateSession(parameters);
        using var session = installer.OpenSession(id);
        using (var input = File.OpenRead(path))
        using (var output = session.OpenWrite("base.apk", 0, input.Length))
        {
            input.CopyTo(output);
            session.Fsync(output);
        }
        var flags = Android.App.PendingIntentFlags.UpdateCurrent;
        if (OperatingSystem.IsAndroidVersionAtLeast(31)) flags |= Android.App.PendingIntentFlags.Mutable;
        using var status = Android.App.PendingIntent.GetBroadcast(Host, id, new Intent(Host, typeof(AndroidInstallStatusReceiver)), flags)!;
        session.Commit(status.IntentSender);
    }
}

public sealed class DiagnosticsPage : ScrollPage
{
    public override string Title => "Diagnóstico";
    protected override Topic Watches => Topic.Rooms | Topic.Computers | Topic.Live;

    protected override void Build(LinearLayout column)
    {
        void Line(string name, string value) => K.Item(column, null, name, value);
        string Granted(string permission) => Host.CheckSelfPermission(permission) == Permission.Granted ? "liberada" : "não liberada";
        var addresses = NetworkPage.Addresses().ToList();
        Line("Rede", addresses.Count == 0 ? "Sem endereço" : string.Join("\n", addresses.Select(a => $"{a.Name}: {a.Address}")));
        Line("Sala da rede", Core.Local.Running ? $"ligada, {Core.Local.Online - 1} outra(s) pessoa(s)" : Core.NetworkProblem ?? "desligada");
        Line("Última busca de PCs", Core.Computers.LastScan is { } scan ? $"{scan.LocalDateTime:HH:mm:ss}" : "indisponível");
        Line("Portas", $"controle {Core.Settings.ControlPort} · mídia {Core.Settings.MediaPort} · sala {Core.Settings.DiscoveryPort} · arquivos {Core.Settings.FilePort}");
        Line("Servidor", Core.ServerControl?.ToString() ?? "não usado");
        Line("Permissões", $"microfone {Granted(Android.Manifest.Permission.RecordAudio)} · câmera {Granted(Android.Manifest.Permission.Camera)}" +
            (OperatingSystem.IsAndroidVersionAtLeast(33) ? $" · notificações {Granted(Android.Manifest.Permission.PostNotifications)}" : ""));
        Line("Decoders", string.Join(", ", AndroidVideoDecoder.Supported()));
        Line("Encoders", string.Join("\n", SurfaceEncoder.List().Select(e => $"{e.Codec} {e.Name}{(e.Hardware ? " (chip)" : " (software)")} até {e.MaxWidth}×{e.MaxHeight}")));
        var usb = ((Android.Hardware.Usb.UsbManager?)Host.GetSystemService(Context.UsbService))?.DeviceList?.Values;
        Line("Aparelhos USB", usb is null || usb.Count == 0 ? "nenhum (capturadora HDMI ainda não é usada pelo app)" : string.Join("\n", usb.Select(d => d.ProductName ?? d.DeviceName)));
        var session = Core.Player?.Session;
        Line("Assistindo", session is null ? "nada" : Core.Player!.Statistics is { } s ? $"{s.Fps:0} FPS · {s.BitrateMbps:0.0} Mb/s · perda {s.LossRate:P1}" : "indisponível");
        column.AddView(K.Button("Exportar registros", () => _ = ExportLogs(Host), ButtonKind.Secondary, Resource.Drawable.ic_download), K.Gap(14));
        column.AddView(K.Button("Atualizar", Refresh, ButtonKind.Ghost), K.Gap(4));
    }

    public static async Task ExportLogs(MainActivity host)
    {
        try
        {
            var path = System.IO.Path.Combine(host.CacheDir!.AbsolutePath, "screenflow-registros.txt");
            await using (var output = new StreamWriter(path))
                foreach (var file in Directory.Exists(Log.Directory) ? Directory.GetFiles(Log.Directory, "*.log").Order().TakeLast(3) : [])
                {
                    await using var stream = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
                    using var reader = new StreamReader(stream);
                    await output.WriteLineAsync(await reader.ReadToEndAsync());
                }
            await host.SaveCopy(path, "screenflow-registros.txt");
        }
        catch (IOException exception) { host.Toast("Não deu para exportar: " + exception.Message); }
    }
}
