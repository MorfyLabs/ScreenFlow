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
        K.Heading(column, "Mais", "Tudo o mais");
        void Add(int icon, uint[] gradient, string title, string detail, Func<Page> page, int badge = 0)
            => K.Item(column, K.IconTile(icon, gradient), title, detail, badge > 0 ? K.Badge($"{badge}", K.P.Accent) : null, () => Host.Push(page()));
        Add(Resource.Drawable.ic_chat, K.P.PartyGradient, "Mensagens e amigos", "Conversas diretas", () => new FriendsPage(), Core.Direct.Unread);
        Add(Resource.Drawable.ic_call, K.P.AccentGradient, "Chamadas", "Histórico de voz", () => new CallsPage());
        Add(Resource.Drawable.ic_file, K.P.CameraGradient, "Arquivos", "Recebidos e enviados", () => new FilesPage());
        Add(Resource.Drawable.ic_screen, K.P.LiveGradient, "Transmitir este celular", "Tela, câmera ou música", () => new TransmitPage());
        Add(Resource.Drawable.ic_bell, K.P.PartyGradient, "Notificações", "Central de avisos", () => new NoticesPage(), Core.Notices.Center.Snapshot().Count(n => !n.Read));
        Add(Resource.Drawable.ic_settings, K.P.CameraGradient, "Configurações", "Aparência, vídeo, áudio, privacidade", () => new SettingsPage());
        Add(Resource.Drawable.ic_chart, K.P.AccentGradient, "Diagnóstico", "Estado real do app e registros", () => new DiagnosticsPage());
    }
}

public sealed class FriendsPage : ScrollPage
{
    public override string Title => "Mensagens e amigos";
    protected override Topic Watches => Topic.Direct | Topic.Rooms;

    protected override void Build(LinearLayout column)
    {
        var contacts = Core.Direct.Contacts.OrderByDescending(c => c.LastActivity).ToList();
        var requests = contacts.Where(c => c.Friend == FriendState.Incoming).ToList();
        if (requests.Count > 0)
        {
            K.Section(column, "Pedidos de amizade");
            foreach (var contact in requests)
            {
                var card = K.Card(column);
                card.AddView(K.Bold(contact.Name));
                card.AddView(K.Even(
                    K.Button("Aceitar", () => { Core.Direct.Chat.AcceptFriend(contact.Id, DateTimeOffset.UtcNow); Refresh(); }),
                    K.Button("Recusar", () => { Core.Direct.Chat.EndFriend(contact.Id, DateTimeOffset.UtcNow); Refresh(); }, ButtonKind.Secondary)), K.Gap(8));
            }
        }
        K.Section(column, "Conversas");
        if (contacts.Count == 0) K.Empty(column, "Nenhuma conversa", "Na sala, toque numa pessoa para mandar mensagem ou adicionar aos amigos.");
        foreach (var contact in contacts)
        {
            var online = Core.Direct.IsOnline(contact.Id);
            var avatar = contact.Avatar is { } id ? Core.Blobs.Get(id) : null;
            var detail = (online ? "Online" : "Offline") + (contact.Friend == FriendState.Friends ? " · amigo" : contact.Friend == FriendState.Outgoing ? " · pedido enviado" : "")
                + (contact.ChangedKey is not null ? " · identidade mudou!" : "") + (contact.LastPreview is { } preview ? "\n" + preview : "");
            K.Item(column, K.Avatar(contact.Name, avatar), contact.Name, detail, contact.Unread > 0 ? K.Badge($"{contact.Unread}", K.P.Accent) : null,
                () => { Core.Direct.Open(contact.Id, contact.Name); Host.Push(ChatPage.Direct(contact.Id)); },
                () => K.Menu(contact.Name,
                    ("Ligar", () => _ = Host.CallAsync(contact.Id)),
                    (contact.Friend == FriendState.Friends ? "Desfazer amizade" : "Adicionar amigo", () =>
                    {
                        if (contact.Friend == FriendState.Friends) Core.Direct.Chat.EndFriend(contact.Id, DateTimeOffset.UtcNow);
                        else if (Core.Direct.RequestFriend(contact.Id) is { } problem) K.Say("Amizade", problem);
                        Refresh();
                    }),
                    ("Bloquear", async () => { if (await K.Confirm("Bloquear?", contact.Name, "Bloquear")) { Core.Block(contact.Id, contact.Name, true); Refresh(); } }),
                    ("Apagar conversa", async () => { if (await K.Confirm("Apagar conversa?", "Só neste celular.", "Apagar")) Core.Direct.Delete(contact.Id); })));
        }
    }
}

public sealed class CallsPage : ScrollPage
{
    public override string Title => "Chamadas";
    protected override Topic Watches => Topic.Call;

    protected override void Build(LinearLayout column)
    {
        var history = Core.Calls.History.OrderByDescending(c => c.Started).ToList();
        if (history.Count == 0) K.Empty(column, "Nenhuma chamada", "Ligue para alguém pela conversa ou pela sala. Só há chamada de voz (vídeo ainda não existe no ScreenFlow).");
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
        if (list.Count == 0) { K.Empty(column, "Nada por aqui", "Menções, mensagens, pedidos e chamadas perdidas aparecem aqui."); return; }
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
        if (files.Count == 0) K.Empty(column, "Nenhum arquivo", "O que você baixar ou compartilhar nas conversas aparece aqui.");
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
        head.AddView(K.Avatar(Core.Settings.DeviceName, avatar, 96, K.P.PartyGradient));
        column.AddView(head, K.Gap(10));
        column.AddView(K.Even(K.Button("Trocar foto", async () =>
        {
            if (await Host.PickFile("image/*") is not { } uri) return;
            try { if (await Task.Run(() => Content.PrepareImage(Host, uri, 256)) is { } image) Core.SetAvatar(image); Refresh(); }
            catch (Exception exception) { Host.Toast(exception.Message); }
        }, ButtonKind.Secondary), K.Button("Tirar foto do perfil", () => { Core.SetAvatar(null); Refresh(); }, ButtonKind.Ghost)), K.Gap(12));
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

    private static string UserStatusText(UserStatus status) => status.ToString() switch
    {
        "Available" => "Disponível", "Away" => "Ausente", "Busy" or "DoNotDisturb" => "Não perturbe", "Invisible" => "Invisível", var other => other,
    };
}

public sealed class SettingsPage : ScrollPage
{
    private string _section = "aparencia";
    private AndroidUpdateInfo? _update;
    private string _updateText = "";

    public override string Title => "Configurações";
    protected override Topic Watches => Topic.Settings;
    private MobileSettings S => Core.Settings;

    private void Toggle(LinearLayout column, string title, string? detail, bool value, Action<bool> set)
        => K.Toggle(column, title, detail, value, v => { set(v); Core.Save(); });

    protected override void Build(LinearLayout column)
    {
        TextView Tab(string id, string text) => K.Chip(text, _section == id, () => { _section = id; Refresh(); });
        column.AddView(K.Chips(Tab("aparencia", "Aparência"), Tab("video", "Vídeo"), Tab("audio", "Áudio"), Tab("conexao", "Conexão"), Tab("controle", "Controle remoto"),
            Tab("avisos", "Notificações"), Tab("privacidade", "Privacidade"), Tab("app", "Aplicativo")), K.Gap(4));
        switch (_section)
        {
            case "aparencia":
                K.Section(column, "Tema");
                foreach (var choice in MobileThemes.Choices)
                {
                    var night = (Host.Resources!.Configuration!.UiMode & Android.Content.Res.UiMode.NightMask) == Android.Content.Res.UiMode.NightYes;
                    var palette = MobileThemes.Resolve(choice.Id, night, S.Accent);
                    var swatch = new View(Host) { Background = K.Gradient([palette.Background, palette.SurfaceRaised, palette.Accent], 12) };
                    swatch.LayoutParameters = new LinearLayout.LayoutParams(K.Dp(44), K.Dp(44));
                    K.Item(column, swatch, choice.Name, choice.Description, S.Theme == choice.Id ? K.Badge("ATIVO", K.P.Accent) : null, () => Host.SetThemeChoice(choice.Id, S.Accent));
                }
                K.Section(column, "Cor de destaque");
                column.AddView(K.Chips(ScreenFlow.Core.Settings.ColorThemes.All.Select(c => K.Chip(c.Name, S.Accent == c.Id, () => Host.SetThemeChoice(S.Theme, c.Id)))
                    .Prepend(K.Chip("Do tema", S.Accent is null, () => Host.SetThemeChoice(S.Theme, null))).ToArray()), K.Gap(8));
                column.AddView(K.Muted("O ícone do app acompanha o tema quando você sai dele. Alguns lançadores demoram um pouco ou removem o atalho da tela inicial."), K.Gap(10));
                break;
            case "video":
                K.Section(column, "Assistindo");
                column.AddView(K.Chips(new[] { 720, 1080, 1440 }.Select(h => K.Chip($"até {h}p", S.MaxVideoHeight == h, () => { S.MaxVideoHeight = h; Core.Save(); Refresh(); })).ToArray()), K.Gap(8));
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
                column.AddView(K.Chips(K.Chip("Touchpad", S.ControlMode == TouchControl.Touchpad, () => { S.ControlMode = TouchControl.Touchpad; Core.Save(); Refresh(); }),
                    K.Chip("Toque direto", S.ControlMode == TouchControl.Direct, () => { S.ControlMode = TouchControl.Direct; Core.Save(); Refresh(); })), K.Gap(8));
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
