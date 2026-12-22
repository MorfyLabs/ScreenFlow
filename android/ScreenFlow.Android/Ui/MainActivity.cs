using Android.App;
using Android.Content;
using Android.Content.PM;
using Android.Content.Res;
using Android.OS;
using Android.Runtime;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;
using ScreenFlow.Mobile;
using Orientation = Android.Widget.Orientation;

namespace ScreenFlow.Phone.Ui;

[Activity(Name = "com.morfy3d.screenflow.MainActivity", Label = "ScreenFlow", Exported = true, Theme = "@style/ScreenFlow", LaunchMode = LaunchMode.SingleTop,
    WindowSoftInputMode = SoftInput.AdjustResize,
    ConfigurationChanges = ConfigChanges.Orientation | ConfigChanges.ScreenSize | ConfigChanges.SmallestScreenSize | ConfigChanges.ScreenLayout | ConfigChanges.Keyboard | ConfigChanges.KeyboardHidden | ConfigChanges.UiMode)]
[IntentFilter([Intent.ActionView], Categories = [Intent.CategoryDefault, Intent.CategoryBrowsable], DataScheme = "screenflow")]
public sealed class MainActivity : Activity
{
    private readonly List<Page> _stack = [];
    private readonly Dictionary<int, TaskCompletionSource<(Result, Intent?)>> _results = [];
    private readonly Dictionary<int, TaskCompletionSource<bool>> _permissions = [];
    private int _request = 100;
    private FrameLayout _root = null!, _content = null!;
    private LinearLayout _shell = null!, _banner = null!, _nav = null!, _top = null!;
    private CallScreen? _call;
    private bool _callMinimized, _resumed, _night;

    public Kit Kit { get; private set; } = null!;
    private AppCore Core => ScreenFlowApp.Instance.Core;
    private Page Current => _stack[^1];

    protected override void OnCreate(Bundle? savedInstanceState)
    {
        base.OnCreate(savedInstanceState);
        _night = IsNight(Resources!.Configuration!);
        _root = new FrameLayout(this);
        SetContentView(_root);
        _root.SetOnApplyWindowInsetsListener(new Insets(this));
        Core.Changed += OnChanged;
        Core.Said += Toast_;
        Core.Calls.IncomingCall += OnIncomingCall;
        Core.Live.ApprovalRequested += OnApproval;
        Push(new HomePage(), rebuild: false);
        Rebuild();
        if (Core.Player is not null) Push(new PlayerPage());
        if (!Core.Settings.Welcomed) Welcome();
        if (Crash.Pending is not null) ShowCrash();
        Handle(Intent);
    }

    private async void ShowCrash()
    {
        var report = Crash.Pending!;
        var copy = await Kit.Confirm("O ScreenFlow fechou da última vez", "Copie o relatório e mande para quem cuida do app.\n\n" + report[..Math.Min(report.Length, 1200)], "Copiar relatório", "Continuar");
        if (copy) Copy("Relatório", report);
        Crash.Clear();
        ScreenFlowApp.Instance.Connect();
    }

    private async void Welcome()
    {
        Core.Settings.Welcomed = true;
        Core.Save();
        var name = await Kit.Prompt("Como você quer aparecer?", "Nome", Core.Settings.DeviceName, message: "É o nome que as pessoas veem na sala, nas mensagens e ao assistir.", ok: "Começar");
        if (!string.IsNullOrEmpty(name)) Core.SetProfile(name, Core.Settings.CustomStatus, Core.Settings.Status);
    }

    private static bool IsNight(Configuration c) => (c.UiMode & UiMode.NightMask) == UiMode.NightYes;

    public override void OnConfigurationChanged(Configuration newConfig)
    {
        base.OnConfigurationChanged(newConfig);
        _night = IsNight(newConfig);
        if (Current.Immersive) (Current as PlayerPage)?.Relayout();
        else Rebuild();
    }

    protected override void OnResume()
    {
        base.OnResume();
        _resumed = true;
        ScreenFlowApp.Instance.Resume();
        ScreenFlowApp.Instance.Connect();
        Core.Computers.Rescan();
        ConnectedService.Refresh(this);
        Current.Shown();
        UpdateChrome();
    }

    protected override void OnPause()
    {
        _resumed = false;
        Current.Hidden();
        Core.Reading();
        base.OnPause();
    }

    protected override void OnStop()
    {
        base.OnStop();
        // O ícone do tema troca com o app fora da frente: alguns lançadores fecham o app na hora da troca.
        LauncherIcon.Apply(this);
        ScreenFlowApp.Instance.Idle();
    }

    protected override void OnDestroy()
    {
        Core.Changed -= OnChanged;
        Core.Said -= Toast_;
        Core.Calls.IncomingCall -= OnIncomingCall;
        Core.Live.ApprovalRequested -= OnApproval;
        base.OnDestroy();
    }

    protected override void OnNewIntent(Intent? intent)
    {
        base.OnNewIntent(intent);
        Handle(intent);
    }

    private void Handle(Intent? intent)
    {
        if (intent is null) return;
        if (intent.Action == Intent.ActionView && intent.DataString is { } link) { intent.SetData(null); OpenLink(link); return; }
        var action = intent.GetStringExtra(Notifier.ExtraAction);
        var id = intent.GetStringExtra(Notifier.ExtraId);
        intent.RemoveExtra(Notifier.ExtraAction);
        intent.RemoveExtra(Notifier.ExtraId);
        if (action == "transmitir") { Push(new TransmitPage()); return; }
        if (action == "atender") { _ = AnswerCallAsync(); return; }
        if (id is null || Core.Notices.Center.Snapshot().FirstOrDefault(n => n.Id == id) is not { } record) return;
        Core.Notices.Center.MarkRead(id);
        OpenNotice(record);
    }

    public void OpenNotice(ScreenFlow.Core.Notifications.NotificationRecord record)
    {
        var target = record.Target;
        if (TargetOf.Peer(target) is { } peer) Push(ChatPage.Direct(peer));
        else if (TargetOf.Channel(Core, target) is { } channel) { channel.Room.OpenChannel(channel.Channel); Push(ChatPage.Channel(channel.Room)); }
        else if (target.Type == Core_Friends) Push(new FriendsPage());
        else if (record.Kind == ScreenFlow.Core.Notifications.NotificationKind.PersonLive) Push(new ComputersPage());
        else if (record.Kind == ScreenFlow.Core.Notifications.NotificationKind.FileReceived) Push(new FilesPage());
        else Push(new NoticesPage());
    }

    private const ScreenFlow.Core.Notifications.NotificationTargetType Core_Friends = ScreenFlow.Core.Notifications.NotificationTargetType.Friends;

    /// <summary>Um convite ou link de fora: sempre mostra o que é e pede confirmação.</summary>
    public async void OpenLink(string text)
    {
        var link = InviteLinks.Parse(text);
        switch (link.Kind)
        {
            case LinkKind.None: return;
            case LinkKind.Space:
                if (!await Kit.Confirm("Entrar no servidor?", $"“{link.Name}”. Quem estiver nele vai ver seu nome e se você está online.", "Entrar")) return;
                var (room, problem) = Core.JoinSpace(link.Code!);
                if (problem is not null) Kit.Say("Servidor", problem);
                if (room is not null) Push(new RoomPage(room));
                return;
            case LinkKind.PrivateRoom:
                if (!await Kit.Confirm("Entrar na sala privada?", "A sua sala da rede passa a ser essa sala privada, até você sair dela.", "Entrar")) return;
                Core.UsePrivateRoom(RoomInvite.TryParse(link.Code, out var invite) ? invite : null);
                Push(new RoomPage(Core.Local));
                return;
            case LinkKind.Computer:
                if (await Kit.Confirm("Assistir este computador?", $"{link.Computer!.Host}, porta {link.Computer.Port}. Só confirme se você reconhece o endereço.", "Assistir")) Watch(link.Computer);
                return;
            default:
                Kit.Say("Link não aberto", link.Problem ?? "O link não é válido.");
                return;
        }
    }

    // ───────────────────────── Navegação ─────────────────────────

    public void Push(Page page, bool rebuild = true)
    {
        page.Host = this;
        if (_stack.Count > 0) { Current.Hidden(); Core.Reading(); }
        _stack.Add(page);
        if (rebuild) Rebuild();
    }

    public void Go(int tab)
    {
        if (_stack.Count == 1 && Current.Tab == tab) return;
        Current.Hidden();
        Core.Reading();
        _stack.Clear();
        Push(tab switch { 1 => new ComputersPage(), 2 => new NetworkPage(), 3 => new RoomsPage(), 4 => new MorePage(), _ => new HomePage() });
    }

    public void Pop()
    {
        if (_stack.Count <= 1) return;
        Current.Hidden();
        Core.Reading();
        _stack.RemoveAt(_stack.Count - 1);
        Rebuild();
    }

#pragma warning disable CA1422, CS0672
    public override void OnBackPressed()
    {
        if (_call is not null && !_callMinimized) { _callMinimized = true; UpdateCall(); return; }
        if (Current.OnBack()) return;
        if (_stack.Count > 1) Pop();
        else if (Current.Tab > 0) Go(0);
        else MoveTaskToBack(true);
    }
#pragma warning restore CA1422, CS0672

    // ───────────────────────── Moldura ─────────────────────────

    /// <summary>Refaz as barras e a tela com o tema atual.</summary>
    public void Rebuild()
    {
        var palette = MobileThemes.Resolve(Core.Settings.Theme, _night, Core.Settings.Accent);
        Kit = new Kit(this, palette);
        SetTheme(palette.Dark ? Resource.Style.ScreenFlow : Resource.Style.ScreenFlow_Light);
        _root.RemoveAllViews();
        _call = null;
        _root.Background = Kit.Gradient(palette.WindowGradient, 0, Android.Graphics.Drawables.GradientDrawable.Orientation.TlBr);
        SystemBars(palette.Dark, Current.Immersive);

        _shell = Kit.Column();
        _top = Kit.Row();
        _top.SetPadding(Kit.Dp(14), Kit.Dp(6), Kit.Dp(10), Kit.Dp(6));
        _content = new FrameLayout(this);
        _banner = Kit.Column();
        _nav = new LinearLayout(this) { Orientation = Orientation.Horizontal };
        _nav.SetPadding(Kit.Dp(4), Kit.Dp(4), Kit.Dp(4), Kit.Dp(4));
        _nav.SetBackgroundColor(Kit.C(palette.Sidebar));
        _shell.AddView(_top, Kit.Fill());
        _shell.AddView(_content, Kit.Weight(1, ViewGroup.LayoutParams.MatchParent) is var w ? new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MatchParent, 0, 1) : w);
        _shell.AddView(_banner, Kit.Fill());
        _shell.AddView(_nav, Kit.Fill());
        _root.AddView(_shell, new FrameLayout.LayoutParams(-1, -1));
        _content.AddView(Current.Create(), new FrameLayout.LayoutParams(-1, -1));
        UpdateChrome();
        Current.Shown();
        _root.RequestApplyInsets();
    }

    private void SystemBars(bool dark, bool immersive)
    {
#pragma warning disable CA1422
        Window!.SetStatusBarColor(Android.Graphics.Color.Transparent);
        Window.SetNavigationBarColor(Kit.C(immersive ? 0xFF000000 : Kit.P.Sidebar));
        var flags = dark ? (SystemUiFlags)0 : SystemUiFlags.LightStatusBar | SystemUiFlags.LightNavigationBar;
        if (immersive) flags = SystemUiFlags.Fullscreen | SystemUiFlags.HideNavigation | SystemUiFlags.ImmersiveSticky | SystemUiFlags.LayoutFullscreen | SystemUiFlags.LayoutHideNavigation | SystemUiFlags.LayoutStable;
        Window.DecorView.SystemUiVisibility = (StatusBarVisibility)flags;
#pragma warning restore CA1422
    }

    public void UpdateChrome()
    {
        var page = Current;
        var immersive = page.Immersive;
        _top.Visibility = _nav.Visibility = _banner.Visibility = immersive ? ViewStates.Gone : ViewStates.Visible;

        _top.RemoveAllViews();
        if (_stack.Count > 1)
        {
            _top.AddView(Kit.IconButton(Resource.Drawable.ic_back, "Voltar", Pop));
            _top.AddView(Kit.Bold(page.Title ?? "", 17), Kit.Weight());
        }
        else
        {
            var tile = new FrameLayout(this) { Background = Kit.Box(0xFF0B0B12, 9) };
            tile.AddView(Kit.Icon(Resource.Drawable.logo_body, Kit.P.Accent, 24), new FrameLayout.LayoutParams(Kit.Dp(23), Kit.Dp(19), GravityFlags.Center));
            tile.AddView(Kit.Icon(Resource.Drawable.logo_play, 0xFFFFFFFF, 24), new FrameLayout.LayoutParams(Kit.Dp(23), Kit.Dp(19), GravityFlags.Center));
            _top.AddView(tile, new LinearLayout.LayoutParams(Kit.Dp(36), Kit.Dp(36)));
            var name = Kit.Text("", 19, Kit.P.Text, "InterDisplay-Bold");
            var word = new Android.Text.SpannableString("ScreenFlow");
            word.SetSpan(new Android.Text.Style.ForegroundColorSpan(Kit.C(Kit.P.AccentText)), 6, 10, Android.Text.SpanTypes.ExclusiveExclusive);
            name.TextFormatted = word;
            var p = Kit.Weight();
            p.LeftMargin = Kit.Dp(10);
            _top.AddView(name, p);
        }
        var unread = Core.Notices.Center.Snapshot().Count(n => !n.Read);
        _top.AddView(Kit.IconButton(Resource.Drawable.ic_bell, unread > 0 ? $"Notificações, {unread} novas" : "Notificações", () => Push(new NoticesPage()), unread > 0 ? Kit.P.AccentText : null));
        _top.AddView(Kit.IconButton(Resource.Drawable.ic_palette, "Tema", PickTheme));
        _top.AddView(Kit.IconButton(Resource.Drawable.ic_user, "Seu perfil", () => Push(new ProfilePage())));

        _nav.RemoveAllViews();
        var tab = _stack[0].Tab;
        var rooms = Core.Rooms.Sum(r => r.Unread);
        foreach (var (index, icon, label, badge) in new[]
        {
            (0, Resource.Drawable.ic_home, "Início", 0), (1, Resource.Drawable.ic_computer, "Computadores", 0), (2, Resource.Drawable.ic_network, "Rede", 0),
            (3, Resource.Drawable.ic_chat, "Sala", rooms), (4, Resource.Drawable.ic_more, "Mais", Core.Direct.Unread),
        })
        {
            var item = Kit.Column();
            item.SetGravity(GravityFlags.CenterHorizontal);
            item.SetPadding(0, Kit.Dp(6), 0, Kit.Dp(4));
            item.ContentDescription = badge > 0 ? $"{label}, {badge} não lidas" : label;
            var color = index == tab ? Kit.P.AccentText : Kit.P.TextSubtle;
            item.AddView(Kit.Icon(icon, color, 22));
            var text = Kit.Bold(badge > 0 ? $"{label} • {badge}" : label, 10, color);
            text.SetMaxLines(1);
            item.AddView(text);
            item.Selected = index == tab;
            Kit.Clickable(item, () => Go(index), 12);
            _nav.AddView(item, Kit.Weight());
        }
        UpdateBanner();
    }

    private void UpdateBanner()
    {
        _banner.RemoveAllViews();
        void Add(string text, uint color, Action open, string action, Action act)
        {
            var row = Kit.Row();
            row.SetPadding(Kit.Dp(14), Kit.Dp(4), Kit.Dp(8), Kit.Dp(4));
            row.Background = Kit.Box(Kit.P.SurfaceRaised, 14, color);
            row.AddView(Kit.Bold(text, 12), Kit.Weight());
            row.AddView(Kit.Button(action, act, ButtonKind.Ghost));
            Kit.Clickable(row, open, 14);
            var p = Kit.Gap(4);
            p.LeftMargin = p.RightMargin = Kit.Dp(10);
            p.BottomMargin = Kit.Dp(4);
            _banner.AddView(row, p);
        }
        if (Core.Live.IsLive && Current is not TransmitPage) Add(Core.Live.Paused ? "Transmissão pausada" : "Você está transmitindo", Kit.P.Live, () => Push(new TransmitPage()), "Parar", () => _ = Core.Live.StopAsync());
        if (Core.Calls.Current is { } call) Add($"{call.PeerName} · {Core.Calls.StateText(call)}", Kit.P.Success, () => { _callMinimized = false; UpdateCall(); }, "Desligar", () => Core.Calls.Hangup());
        else if (Core.VoiceRoom is { } voice)
            Add($"Na voz: {voice.VoiceTitle}" + (Core.Muted ? " · mudo" : ""), Kit.P.Success, () => Push(new RoomPage(voice)), Core.Muted ? "Ativar som" : "Mudo", () => Core.SetMuted(!Core.Muted));
        if (Core.Player is not null && Current is not PlayerPage) Add($"Assistindo {Core.Player.Title}", Kit.P.Cyan, () => Push(new PlayerPage()), "Fechar", () => _ = Core.ClosePlayerAsync());
        UpdateCall();
    }

    private void UpdateCall()
    {
        var call = Core.Calls.Current;
        if (call is null || _callMinimized)
        {
            if (_call is not null) { _root.RemoveView(_call.View); _call = null; }
            if (call is null) _callMinimized = false;
            return;
        }
        if (_call is null)
        {
            _call = new CallScreen(this, () => { _callMinimized = true; UpdateCall(); });
            _root.AddView(_call.View, new FrameLayout.LayoutParams(-1, -1));
        }
        _call.Update();
    }

    private void OnChanged(Topic topic)
    {
        if (IsDestroyed) return;
        try
        {
            if ((topic & (Topic.Call | Topic.Voice | Topic.Live | Topic.Notices | Topic.Direct | Topic.Rooms | Topic.Player)) != 0) UpdateChrome();
            Current.Changed(topic);
        }
        catch (Exception exception) { Log.Error("Tela", exception); }
    }

    private void OnIncomingCall(CallSession session) { _callMinimized = false; if (_resumed) UpdateCall(); }

    public async Task AnswerCallAsync()
    {
        if (!await Ensure(Android.Manifest.Permission.RecordAudio, "Para falar na chamada, o ScreenFlow precisa usar o microfone.")) return;
        Core.Calls.Accept();
        _callMinimized = false;
        UpdateCall();
    }

    public async Task CallAsync(Guid peer)
    {
        if (!await Ensure(Android.Manifest.Permission.RecordAudio, "Para ligar, o ScreenFlow precisa usar o microfone.")) return;
        if (Core.Calls.Dial(peer) is { } problem) Kit.Say("Chamada", problem);
        else { _callMinimized = false; UpdateChrome(); }
    }

    private async void OnApproval(PendingApproval pending)
    {
        if (!_resumed) return;
        var allow = await Kit.Confirm("Deixar assistir?", $"{pending.Name} ({pending.Address}) quer ver a sua transmissão.", "Deixar", "Recusar");
        Core.Live.Answer(pending.Id, allow);
    }

    public async void Watch(WatchTarget target)
    {
        await Core.WatchAsync(target);
        Push(new PlayerPage());
    }

    public void PickTheme() => Kit.Menu("Tema", MobileThemes.Choices.Select(c => ((c.Id == Core.Settings.Theme ? "● " : "") + c.Name, (Action)(() => SetThemeChoice(c.Id, Core.Settings.Accent)))).ToArray());

    public void SetThemeChoice(string theme, string? accent)
    {
        Core.Settings.Theme = theme;
        Core.Settings.Accent = accent;
        Core.Save();
        Rebuild();
    }

    private void Toast_(string text) => Android.Widget.Toast.MakeText(this, text, ToastLength.Long)!.Show();
    public void Toast(string text) => Toast_(text);

    // ───────────────────────── Permissões e seletores ─────────────────────────

    /// <summary>Pede a permissão na hora do uso, dizendo antes para quê.</summary>
    public async Task<bool> Ensure(string permission, string reason)
    {
        if (CheckSelfPermission(permission) == Permission.Granted) return true;
        if (!await Kit.Confirm("Permissão", reason, "Continuar", "Agora não")) return false;
        var code = ++_request;
        var answer = _permissions[code] = new TaskCompletionSource<bool>();
        RequestPermissions([permission], code);
        var granted = await answer.Task;
        if (!granted && !ShouldShowRequestPermissionRationale(permission)
            && await Kit.Confirm("Permissão negada", "Para usar isto, libere a permissão nos ajustes do Android.", "Abrir ajustes"))
            StartActivity(new Intent(Android.Provider.Settings.ActionApplicationDetailsSettings, Android.Net.Uri.FromParts("package", PackageName, null)));
        return granted;
    }

    public async Task EnsureNotifications()
    {
        if (OperatingSystem.IsAndroidVersionAtLeast(33))
            await Ensure(Android.Manifest.Permission.PostNotifications, "Para avisar de chamadas, mensagens e de quem quer assistir, permita as notificações.");
    }

    public override void OnRequestPermissionsResult(int requestCode, string[] permissions, [GeneratedEnum] Permission[] grantResults)
    {
        base.OnRequestPermissionsResult(requestCode, permissions, grantResults);
        if (_permissions.Remove(requestCode, out var answer)) answer.TrySetResult(grantResults.Length > 0 && grantResults[0] == Permission.Granted);
    }

    public Task<(Result, Intent?)> ForResult(Intent intent)
    {
        var code = ++_request;
        var answer = _results[code] = new TaskCompletionSource<(Result, Intent?)>();
        try { StartActivityForResult(intent, code); }
        catch (ActivityNotFoundException) { _results.Remove(code); Toast("O Android não tem um app para isso."); answer.TrySetResult((Result.Canceled, null)); }
        return answer.Task;
    }

    protected override void OnActivityResult(int requestCode, [GeneratedEnum] Result resultCode, Intent? data)
    {
        base.OnActivityResult(requestCode, resultCode, data);
        if (_results.Remove(requestCode, out var answer)) answer.TrySetResult((resultCode, data));
    }

    public async Task<Android.Net.Uri?> PickFile(string mime = "*/*")
    {
        var (result, data) = await ForResult(new Intent(Intent.ActionOpenDocument).AddCategory(Intent.CategoryOpenable)!.SetType(mime)!);
        return result == Result.Ok ? data?.Data : null;
    }

    public async Task SaveCopy(string path, string name)
    {
        var (result, data) = await ForResult(new Intent(Intent.ActionCreateDocument).AddCategory(Intent.CategoryOpenable)!.SetType("application/octet-stream")!.PutExtra(Intent.ExtraTitle, name)!);
        if (result != Result.Ok || data?.Data is not { } target) return;
        try { await Content.ExportAsync(this, path, target); Toast("Arquivo salvo."); }
        catch (Exception exception) { Toast("Não deu para salvar: " + exception.Message); }
    }

    public void Copy(string label, string text)
    {
        var clipboard = (ClipboardManager)GetSystemService(ClipboardService)!;
        clipboard.PrimaryClip = ClipData.NewPlainText(label, text);
        Toast("Copiado.");
    }

    public void Share(string text) => StartActivity(Intent.CreateChooser(new Intent(Intent.ActionSend).SetType("text/plain")!.PutExtra(Intent.ExtraText, text), "Compartilhar"));

    /// <summary>Recortes, barras e teclado: o conteúdo nunca fica embaixo deles.</summary>
    private sealed class Insets(MainActivity activity) : Java.Lang.Object, View.IOnApplyWindowInsetsListener
    {
        public WindowInsets OnApplyWindowInsets(View v, WindowInsets insets)
        {
            var immersive = activity._stack.Count > 0 && activity.Current.Immersive;
            if (OperatingSystem.IsAndroidVersionAtLeast(30))
            {
                var types = immersive ? WindowInsets.Type.DisplayCutout() | WindowInsets.Type.Ime() : WindowInsets.Type.SystemBars() | WindowInsets.Type.DisplayCutout() | WindowInsets.Type.Ime();
                var area = insets.GetInsets(types);
                v.SetPadding(area.Left, area.Top, area.Right, area.Bottom);
            }
            else
            {
#pragma warning disable CA1422
                if (immersive) v.SetPadding(0, 0, 0, 0);
                else v.SetPadding(insets.SystemWindowInsetLeft, insets.SystemWindowInsetTop, insets.SystemWindowInsetRight, insets.SystemWindowInsetBottom);
#pragma warning restore CA1422
            }
            return insets;
        }
    }
}

