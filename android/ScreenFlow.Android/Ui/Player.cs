using Android.Content.PM;
using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Session;
using ConnectionState = ScreenFlow.Infrastructure.Session.ConnectionState;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Security;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Assistir: vídeo em tela cheia com zoom, controles que somem, métricas reais e, se o PC permitir, o controle.</summary>
public sealed class PlayerPage : Page, IPlayerPrompts
{
    private readonly VideoViewport _view = new();
    private PlayerController _player = null!;
    private Kit _k = null!;
    private FrameLayout _root = null!, _stage = null!;
    private SurfaceView _surface = null!, _camera = null!;
    private LinearLayout _bar = null!, _footer = null!, _center = null!;
    private TextView _status = null!, _metrics = null!, _title = null!, _pointer = null!;
    private EditText _keys = null!;
    private bool _controls = true, _landscapeLocked, _resetting, _serverNoticeShown;
    private readonly List<ushort> _modifiers = [];
    private TouchSurface _touch = null!;

    public override bool Immersive => true;
    protected override Topic Watches => Topic.Player | Topic.Settings;
    private Kit K2 => _k;

    public override View Create()
    {
        // O player é sempre escuro: o vídeo manda.
        _k = new Kit(Host, MobileThemes.Resolve(MobileThemes.TakesColor(Core.Settings.Theme) ? MobileThemes.Dark : Core.Settings.Theme, true, Core.Settings.Accent));
        _player = Core.Player!;
        _root = new FrameLayout(Host);
        _root.SetBackgroundColor(Android.Graphics.Color.Black);
        _stage = new FrameLayout(Host);
        _surface = new SurfaceView(Host) { ContentDescription = "Vídeo do computador" };
        _camera = new SurfaceView(Host) { ContentDescription = "Câmera", Visibility = ViewStates.Gone };
        _camera.SetZOrderMediaOverlay(true);
        _surface.Holder!.AddCallback(new SurfaceEvents(this, VideoTrack.Main, _surface));
        _camera.Holder!.AddCallback(new SurfaceEvents(this, VideoTrack.Camera, _camera));
        _stage.AddView(_surface, new FrameLayout.LayoutParams(-1, -1, GravityFlags.Center));
        _stage.AddView(_camera, new FrameLayout.LayoutParams(K2.Dp(150), K2.Dp(84), GravityFlags.Top | GravityFlags.End) { TopMargin = K2.Dp(70), RightMargin = K2.Dp(12) });
        _root.AddView(_stage, new FrameLayout.LayoutParams(-1, -1));
        _touch = new TouchSurface(this);
        _root.AddView(_touch, new FrameLayout.LayoutParams(-1, -1));

        _pointer = K2.Text("✛", 22, K2.P.Accent);
        _pointer.SetShadowLayer(4, 0, 0, Android.Graphics.Color.Black);
        _pointer.Visibility = ViewStates.Gone;
        _root.AddView(_pointer, new FrameLayout.LayoutParams(-2, -2));

        _center = K2.Column(20);
        _center.SetGravity(GravityFlags.CenterHorizontal);
        _status = K2.Bold("Conectando…", 15, 0xFFFFFFFF);
        _status.Gravity = GravityFlags.Center;
        _center.AddView(_status);
        _root.AddView(_center, new FrameLayout.LayoutParams(-1, -2, GravityFlags.Center));

        _metrics = K2.Text("", 11, 0xFFFFFFFF);
        _metrics.Background = K2.Box(0xB0000000, 8);
        _metrics.SetPadding(K2.Dp(8), K2.Dp(4), K2.Dp(8), K2.Dp(4));
        _root.AddView(_metrics, new FrameLayout.LayoutParams(-2, -2, GravityFlags.Top | GravityFlags.Start) { TopMargin = K2.Dp(68), LeftMargin = K2.Dp(12) });

        _bar = K2.Row();
        _bar.Background = K2.Gradient([0xE6000000, 0x99000000, 0], 0, Android.Graphics.Drawables.GradientDrawable.Orientation.TopBottom);
        _bar.SetPadding(K2.Dp(8), K2.Dp(12), K2.Dp(8), K2.Dp(26));
        _root.AddView(_bar, new FrameLayout.LayoutParams(-1, -2, GravityFlags.Top));

        _footer = K2.Column(8);
        _footer.Background = K2.Gradient([0, 0xB3000000, 0xF0000000], 0, Android.Graphics.Drawables.GradientDrawable.Orientation.TopBottom);
        _root.AddView(_footer, new FrameLayout.LayoutParams(-1, -2, GravityFlags.Bottom));

        // Campo invisível que abre o teclado do Android para digitar no PC.
        _keys = new EditText(Host) { InputType = InputTypes.ClassText | InputTypes.TextFlagNoSuggestions | InputTypes.TextVariationVisiblePassword, ContentDescription = "Teclado do computador" };
        _keys.Alpha = 0;
        _keys.TextChanged += OnTyped;
        _keys.KeyPress += OnKey;
        _root.AddView(_keys, new FrameLayout.LayoutParams(1, 1, GravityFlags.Bottom));
        ResetKeys();

        _root.LayoutChange += (_, _) => Layout();
        _player.ControlChanged += OnControlChanged;
        if (_player.State == ConnectionState.Idle)
        {
            var quality = Core.Settings.MaxVideoHeight;
            #pragma warning disable CA1422
            var refresh = Host.WindowManager?.DefaultDisplay?.RefreshRate ?? 60f;
#pragma warning restore CA1422
            _player.Start(AndroidVideoDecoder.Open, AndroidVideoDecoder.Supported(), quality * 16 / 9, quality, Math.Clamp((int)Math.Round(refresh), 30, 120), this);
        }
        Refresh();
        return _root;
    }

    public override void Shown()
    {
        if (Core.Settings.KeepScreenOn) Host.Window!.AddFlags(WindowManagerFlags.KeepScreenOn);
        if (_player.Session is { } session) session.PlaybackPaused = false;
        Refresh();
    }

    public override void Hidden()
    {
        _player.Touch.ReleaseAll();
        Host.Window!.ClearFlags(WindowManagerFlags.KeepScreenOn);
        if (_landscapeLocked) { Host.RequestedOrientation = ScreenOrientation.Unspecified; _landscapeLocked = false; }
    }

    public override bool OnBack()
    {
        if (_player.Controlling) { _ = _player.ReleaseControlAsync(); return true; }
        _player.ControlChanged -= OnControlChanged;
        _ = Core.ClosePlayerAsync();
        Host.Pop();
        return true;
    }

    public void Relayout() => Layout();

    private void OnControlChanged() { _controls = true; Refresh(); }

    protected override void Refresh()
    {
        if (_root is null) return;
        if (Core.Player != _player) { Host.Pop(); return; }
        var session = _player.Session;
        var connected = _player.State == ConnectionState.Connected;
        if (connected && !_serverNoticeShown && _player.Target.ViaServer)
        {
            _serverNoticeShown = true;
            Host.Toast("Conectado pelo servidor: só dá para assistir. Para controlar o PC, use a conexão direta (Tailscale, Radmin ou rede local).");
        }
        var stalled = connected && _player.Stall is not null && !_player.AudioOnly;
        var showCenter = !connected || (!_player.HasPicture && !_player.AudioOnly) || stalled;
        _status.Text = _player.State switch
        {
            ConnectionState.WaitingApproval => "Aguardando o computador aceitar…",
            ConnectionState.Reconnecting => "Reconectando…\n" + _player.Message,
            ConnectionState.Error or ConnectionState.Closed => _player.Message.Length > 0 ? _player.Message : "Transmissão encerrada.",
            ConnectionState.Connected when _player.AudioOnly => session?.Media is { Available: true } m ? $"Festa de música 🎧\n{(m.Title.Length > 0 ? m.Title : m.AppName)}{(m.Artist.Length > 0 ? " · " + m.Artist : "")}" : "Festa de música 🎧",
            ConnectionState.Connected when stalled => VideoStallWatch.Title(_player.Stall!.Value) + "\n" + VideoStallWatch.Explanation(_player.Stall!.Value),
            ConnectionState.Connected => "Esperando a imagem…\nConectado. O primeiro quadro está a caminho.",
            _ => _player.Message.Length > 0 ? _player.Message : "Conectando…",
        };
        _center.Visibility = showCenter || _player.AudioOnly ? ViewStates.Visible : ViewStates.Gone;
        while (_center.ChildCount > 1) _center.RemoveViewAt(1);
        if (_player.State is ConnectionState.Error or ConnectionState.Closed || stalled)
            _center.AddView(K2.Button("Tentar de novo", () => _ = Retry(), ButtonKind.Primary, Resource.Drawable.ic_refresh), new LinearLayout.LayoutParams(-2, -2) { TopMargin = K2.Dp(14), Gravity = GravityFlags.CenterHorizontal });

        _camera.Visibility = _player.HasCamera && Core.Settings.ShowCamera ? ViewStates.Visible : ViewStates.Gone;

        _metrics.Visibility = Core.Settings.ShowMetrics && connected ? ViewStates.Visible : ViewStates.Gone;
        _metrics.Text = Metrics(_player.Statistics);

        _bar.RemoveAllViews();
        _bar.Visibility = _controls ? ViewStates.Visible : ViewStates.Gone;
        _bar.AddView(K2.IconButton(Resource.Drawable.ic_back, "Voltar", () => OnBack(), 0xFFFFFFFF));
        var texts = K2.Column();
        _title = K2.Bold(_player.Title, 15, 0xFFFFFFFF);
        _title.SetMaxLines(1);
        texts.AddView(_title);
        texts.AddView(K2.Text(_player.Controlling ? "Você está controlando este PC" : _player.WaitingControl ? "Pedido de controle enviado…" : _player.ControlNote ?? (_player.ControlBlock is not null && connected ? "Somente assistindo · sem controle nesta conexão" : "Somente assistindo"),
            11, _player.Controlling ? K2.P.Accent : 0xFFB0B4C4));
        _bar.AddView(texts, Kit.Weight());
        _bar.AddView(K2.IconButton(Resource.Drawable.ic_chart, "Mostrar métricas", () => { Core.Settings.ShowMetrics = !Core.Settings.ShowMetrics; Core.Save(); Refresh(); }, Core.Settings.ShowMetrics ? K2.P.Accent : 0xFFFFFFFF));
        _bar.AddView(K2.IconButton(Resource.Drawable.ic_dots, "Mais opções", Options, 0xFFFFFFFF));

        BuildFooter(connected);
        Layout();
        UpdatePointer();
    }

    private void BuildFooter(bool connected)
    {
        _footer.RemoveAllViews();
        var keyboard = _player.Controlling;
        _footer.Visibility = connected && (_controls || keyboard) ? ViewStates.Visible : ViewStates.Gone;
        if (!connected) return;
        var session = _player.Session!;

        if (session.Media is { Available: true } media)
        {
            var row = K2.Row();
            var texts = K2.Column();
            var title = K2.Bold(media.Title.Length > 0 ? media.Title : media.AppName, 12, 0xFFFFFFFF);
            title.SetMaxLines(1);
            texts.AddView(title);
            if (media.Artist.Length > 0) texts.AddView(K2.Text(media.Artist, 11, 0xFFB0B4C4));
            row.AddView(texts, Kit.Weight());
            if (media.CanPrevious) row.AddView(K2.IconButton(Resource.Drawable.ic_prev, "Anterior no PC", () => _ = _player.MediaAsync(MediaCommandMessage.Previous), 0xFFFFFFFF, size: 40));
            if (media.CanPlayPause) row.AddView(K2.IconButton(media.Playing ? Resource.Drawable.ic_pause : Resource.Drawable.ic_play, media.Playing ? "Pausar no PC" : "Tocar no PC", () => _ = _player.MediaAsync(MediaCommandMessage.PlayPause), 0xFFFFFFFF, size: 40));
            if (media.CanNext) row.AddView(K2.IconButton(Resource.Drawable.ic_next, "Próxima no PC", () => _ = _player.MediaAsync(MediaCommandMessage.Next), 0xFFFFFFFF, size: 40));
            _footer.AddView(row, Kit.Fill());

            var start = Math.Max(0, media.SeekStartSeconds);
            var end = media.SeekEndSeconds > start ? media.SeekEndSeconds : media.DurationSeconds;
            if (session.RemoteState.CanControlMedia && media.CanSeek && end > start)
            {
                var line = K2.Row();
                TextView Skip(string text, double seconds) => K2.Chip(text, false, () => _ = session.HostConfirmsSeek
                    ? session.SendMediaCommandAsync(MediaCommandMessage.SkipBy, deltaSeconds: seconds)
                    : session.SendMediaCommandAsync(MediaCommandMessage.Seek, Math.Clamp(session.MediaPosition + seconds, start, end)));
                line.AddView(Skip("-10 s", -10));
                var bar = new SeekBar(Host) { Max = 1000, Progress = (int)Math.Round((Math.Clamp(session.MediaPosition, start, end) - start) / (end - start) * 1000), ContentDescription = "Posição da mídia no PC" };
                bar.StopTrackingTouch += (_, _) => _ = session.SendMediaCommandAsync(MediaCommandMessage.Seek, start + (end - start) * bar.Progress / 1000.0);
                line.AddView(bar, Kit.Weight());
                line.AddView(Skip("+10 s", 10));
                _footer.AddView(line, K2.Gap(4));
                var position = Math.Clamp(session.MediaPosition, start, end);
                _footer.AddView(K2.Text($"{VoiceNote.Clock((int)(position * 1000))} / {VoiceNote.Clock((int)(end * 1000))}", 11, 0xFFB0B4C4), K2.Gap(2));
            }
            else if (session.RemoteState.CanControlMedia && MediaSeek.Explain(media) is { } why)
                _footer.AddView(K2.Text(why, 11, 0xFFB0B4C4), K2.Gap(4));
            if (_player.MediaNote is { } note) _footer.AddView(K2.Text(note, 11, K2.P.Accent), K2.Gap(2));
        }

        if (keyboard)
        {
            View Key(string text, ushort vk) => K2.Chip(text, _modifiers.Contains(vk), () => Press(vk));
            View Modifier(string text, ushort vk) => K2.Chip(text, _modifiers.Contains(vk), () => { if (!_modifiers.Remove(vk)) _modifiers.Add(vk); Refresh(); });
            View Shortcut(string text, params ushort[] keys) => K2.Chip(text, false, () => _player.Touch.Press(keys));
            var row = K2.Row();
            foreach (var chip in new[]
            {
                Key("Esc", PcKeys.Esc), Key("Tab", PcKeys.Tab), Key("Enter", PcKeys.Enter), Key("⌫", PcKeys.Back), Key("Del", PcKeys.Delete),
                Modifier("Ctrl", PcKeys.Ctrl), Modifier("Alt", PcKeys.Alt), Modifier("Shift", PcKeys.Shift), Modifier("Win", PcKeys.Win),
                Key("←", PcKeys.Left), Key("↑", PcKeys.Up), Key("↓", PcKeys.Down), Key("→", PcKeys.Right), Key("Home", PcKeys.Home), Key("End", PcKeys.End),
                Key("PgUp", PcKeys.PageUp), Key("PgDn", PcKeys.PageDown),
                Shortcut("Copiar", PcKeys.Ctrl, (ushort)'C'), Shortcut("Colar", PcKeys.Ctrl, (ushort)'V'), Shortcut("Desfazer", PcKeys.Ctrl, (ushort)'Z'),
                Shortcut("Alt+Tab", PcKeys.Alt, PcKeys.Tab), Shortcut("Área de trabalho", PcKeys.Win, (ushort)'D'), Shortcut("Alt+F4", PcKeys.Alt, PcKeys.F4),
                Key("F5", PcKeys.F5), Key("F11", PcKeys.F11),
            })
                row.AddView(chip, new LinearLayout.LayoutParams(-2, -2) { RightMargin = K2.Dp(6) });
            var scroll = new HorizontalScrollView(Host) { HorizontalScrollBarEnabled = false };
            scroll.AddView(row);
            _footer.AddView(scroll, K2.Gap(6));
        }

        var actions = K2.Row();
        void Add(int icon, string text, Action action, bool on = false)
        {
            var item = K2.Column();
            item.SetGravity(GravityFlags.CenterHorizontal);
            item.SetPadding(0, K2.Dp(6), 0, K2.Dp(6));
            item.ContentDescription = text;
            item.AddView(K2.Icon(icon, on ? K2.P.Accent : 0xFFFFFFFF, 22));
            item.AddView(K2.Text(text, 10, on ? K2.P.Accent : 0xFFFFFFFF));
            K2.Clickable(item, action, 10);
            actions.AddView(item, Kit.Weight());
        }
        Add(session.PlaybackPaused ? Resource.Drawable.ic_play : Resource.Drawable.ic_pause, session.PlaybackPaused ? "Retomar" : "Pausar aqui", () =>
        {
            session.PlaybackPaused = !session.PlaybackPaused;
            Refresh();
        }, session.PlaybackPaused);
        Add(session.Volume <= 0 ? Resource.Drawable.ic_volume_off : Resource.Drawable.ic_volume, "Volume", Volume);
        if (_player.Controlling)
        {
            Add(Resource.Drawable.ic_keyboard, "Teclado", ShowKeyboard);
            Add(Resource.Drawable.ic_mouse, Core.Settings.ControlMode == TouchControl.Touchpad ? "Touchpad" : "Toque direto", () =>
            {
                Core.Settings.ControlMode = Core.Settings.ControlMode == TouchControl.Touchpad ? TouchControl.Direct : TouchControl.Touchpad;
                Core.Save();
                Host.Toast(Core.Settings.ControlMode == TouchControl.Touchpad ? "Touchpad: arraste para mover o ponteiro; toque clica." : "Toque direto: toque onde quer clicar.");
                Refresh();
            });
            Add(Resource.Drawable.ic_close, "Soltar", () => _ = _player.ReleaseControlAsync(), true);
        }
        else Add(Resource.Drawable.ic_mouse, _player.WaitingControl ? "Pedindo…" : "Controlar", () => _ = RequestControl());
        Add(Resource.Drawable.ic_fullscreen, _view.Fill ? "Ajustar" : "Preencher", () => { Core.Settings.FillScreen = !_view.Fill; Core.Save(); _view.SetFill(Core.Settings.FillScreen); Refresh(); });
        _footer.AddView(actions, K2.Gap(4));
    }

    private static string Metrics(ViewerStatistics? s) => s is null ? "Métricas indisponíveis" :
        $"{s.Width}×{s.Height} · {s.Codec} · {s.Decoder}\n{s.Fps:0} FPS · {s.BitrateMbps:0.0} Mb/s\nAtraso {(s.LatencyMs > 0 ? $"{s.LatencyMs:0} ms" : "indisponível")} · ida e volta {(s.RoundTripMs > 0 ? $"{s.RoundTripMs:0} ms" : "indisponível")}\nPerda {s.LossRate:P1} · descartados {s.FramesDropped}";

    private async Task RequestControl()
    {
        if (_player.WaitingControl) return;
        if (await _player.RequestControlAsync() is { } problem) _k.Say("Controle remoto", problem);
        Refresh();
    }

    private async Task Retry()
    {
        var target = _player.Target;
        _player.ControlChanged -= OnControlChanged;
        await Core.ClosePlayerAsync();
        Host.Pop();
        Host.Watch(target);
    }

    private void Volume()
    {
        var session = _player.Session;
        if (session is null) return;
        K2.Sheet("Som", null, (column, sheet) =>
        {
        K2.Slider(column, "Volume da transmissão", 0, 1, session.Volume, v => $"{v:P0}", v => { _player.SetVolume(v); Refresh(); });
        // Mixer: só os apps que o PC informou que estão com som, e só se ele deixar escolher.
        if (session.RemoteState.CanChooseApps && session.AudioApps.Apps.Length > 0)
        {
            column.AddView(K2.Bold("Som de cada app no PC", 14), K2.Gap(12));
            var excluded = session.AudioApps.Apps.Where(a => a.Excluded).Select(a => a.Exe).ToHashSet(StringComparer.OrdinalIgnoreCase);
            foreach (var app in session.AudioApps.Apps.Take(12))
                K2.Toggle(column, app.Name, app.Playing ? "tocando agora" : null, !app.Excluded, on =>
                {
                    if (on) excluded.Remove(app.Exe); else excluded.Add(app.Exe);
                    _ = session.RequestAudioAppsAsync(excluded);
                });
        }
        // O volume do app que toca no PC (o mesmo controle do player do PC), só se o host deixa.
        if (session.RemoteState.CanControlMedia && session.Media is { Available: true, Volume: { } hostVolume })
        {
            column.AddView(K2.Gap(12));
            K2.Slider(column, "Volume do app no PC (vale para todos)", 0, 1, hostVolume, v => $"{v:P0}", v => _ = session.SendMediaCommandAsync(MediaCommandMessage.SetVolume, v));
        }
        column.AddView(K2.Even(K2.Button(session.Volume > 0 ? "Silenciar" : "Ligar som", () => { _player.SetVolume(session.Volume > 0 ? 0 : 1); Refresh(); sheet.Dismiss(); }, ButtonKind.Secondary),
            K2.Button("Pronto", sheet.Dismiss)), K2.Gap(18));
        }).Show();
    }

    private void Options()
    {
        var session = _player.Session;
        var items = new List<(string, Action)>
        {
            ($"Qualidade · {(session is null ? "" : QualityMenu.Describe(session.RemoteState))}".TrimEnd(' ', '·'), Quality),
            ("Trocar de transmissão", () =>
            {
                var live = Core.Computers.Now();
                if (live.Count == 0) { Host.Toast("Nenhuma outra transmissão encontrada."); return; }
                _k.Menu("Assistir", live.Select(l => (l.Target.Name, (Action)(async () => { _player.ControlChanged -= OnControlChanged; await Core.ClosePlayerAsync(); Host.Pop(); Host.Watch(l.Target); }))).ToArray());
            }),
            (_view.Zoom > 1 ? "Zoom normal" : "Zoom 2×", () => { if (_view.Zoom > 1) _view.Reset(); else _view.ZoomBy(2, _view.ViewWidth / 2, _view.ViewHeight / 2); Layout(); }),
            (_landscapeLocked ? "Liberar rotação" : "Travar deitado", () => { _landscapeLocked = !_landscapeLocked; Host.RequestedOrientation = _landscapeLocked ? ScreenOrientation.SensorLandscape : ScreenOrientation.Unspecified; }),
        };
        if (_player.HasCamera) items.Add((Core.Settings.ShowCamera ? "Esconder a câmera" : "Mostrar a câmera", () => { Core.Settings.ShowCamera = !Core.Settings.ShowCamera; Core.Save(); Refresh(); }));
        if (_player.Fingerprint is { } print) items.Add(("Identidade do computador", () => _k.Say("Código deste computador", print + "\n\nCompare com o que aparece no ScreenFlow do PC.")));
        items.Add(("Encerrar", () => OnBack()));
        _k.Menu(_player.Title, items.ToArray());
    }

    private void Quality()
    {
        if (_player.Session is not { } session) return;
        var choices = QualityMenu.Choices(session.RemoteState);
        if (choices.Count == 0) { Host.Toast("Este computador não deixa quem assiste mudar a qualidade."); return; }
        _k.Menu($"Qualidade · {QualityMenu.Describe(session.RemoteState)} (vale para todos que assistem)",
            choices.Select(c => ((c.Current ? "● " : "") + c.Label, (Action)(() => _ = session.RequestQualityAsync(c.Resolution, c.Fps, c.Adaptive)))).ToArray());
    }

    // ───────────────────────── Vídeo ─────────────────────────

    private void Layout()
    {
        if (_root is null || _root.Width == 0) return;
        _view.Resize(_root.Width, _root.Height);
        var config = _player.Session?.Config;
        var stats = _player.Statistics;
        var (w, h) = stats is { Width: > 0 } ? (stats.Width, stats.Height) : config is { Width: > 0 } ? (config.Width, config.Height) : (16, 9);
        if (w != (int)_view.VideoWidth || h != (int)_view.VideoHeight) _view.SetVideo(w, h);
        if (_view.Fill != Core.Settings.FillScreen) _view.SetFill(Core.Settings.FillScreen);
        var p = (FrameLayout.LayoutParams)_surface.LayoutParameters!;
        var (width, height, left, top) = ((int)_view.Width, (int)_view.Height, (int)_view.Left, (int)_view.Top);
        if (p.Width == width && p.Height == height && p.LeftMargin == left && p.TopMargin == top) return;
        (p.Width, p.Height, p.LeftMargin, p.TopMargin) = (width, height, left, top);
        p.Gravity = GravityFlags.Top | GravityFlags.Left;
        _surface.LayoutParameters = p;
        UpdatePointer();
    }

    private void UpdatePointer()
    {
        var show = _player.Controlling && Core.Settings.ControlMode == TouchControl.Touchpad;
        _pointer.Visibility = show ? ViewStates.Visible : ViewStates.Gone;
        if (!show) return;
        var (x, y) = _view.ToView(_player.Touch.X, _player.Touch.Y);
        _pointer.TranslationX = x - _pointer.Width / 2f;
        _pointer.TranslationY = y - _pointer.Height / 2f;
    }

    // ───────────────────────── Teclado ─────────────────────────

    private void ShowKeyboard()
    {
        _keys.RequestFocus();
        var input = (Android.Views.InputMethods.InputMethodManager)Host.GetSystemService(Android.Content.Context.InputMethodService)!;
        input.ShowSoftInput(_keys, Android.Views.InputMethods.ShowFlags.Implicit);
    }

    private void ResetKeys() { _resetting = true; _keys.Text = " "; _keys.SetSelection(1); _resetting = false; }

    private void OnTyped(object? sender, Android.Text.TextChangedEventArgs e)
    {
        if (_resetting) return;
        var text = _keys.Text ?? "";
        if (text.Length == 0) Press(PcKeys.Back);
        else if (text.Length > 1)
        {
            var typed = text.StartsWith(' ') ? text[1..] : text;
            if (_modifiers.Count > 0 && typed.Length == 1 && char.IsAsciiLetterOrDigit(typed[0])) Press(char.ToUpperInvariant(typed[0]));
            else if (_player.Type(typed) is { Length: > 0 } missing) Host.Toast($"Sem tecla para: {missing}");
        }
        ResetKeys();
    }

    private void OnKey(object? sender, View.KeyEventArgs e)
    {
        e.Handled = false;
        if (e.Event?.Action != KeyEventActions.Down) return;
        ushort vk = e.KeyCode switch { Keycode.Enter => PcKeys.Enter, Keycode.Tab => PcKeys.Tab, Keycode.Escape => PcKeys.Esc, _ => 0 };
        if (vk == 0) return;
        Press(vk);
        e.Handled = true;
    }

    private void Press(ushort key)
    {
        _player.Touch.Press([.. _modifiers, key]);
        if (_modifiers.Count > 0) { _modifiers.Clear(); Refresh(); }
    }

    // ───────────────────────── Perguntas da conexão ─────────────────────────

    public Task<string?> AskPinAsync(string computer, bool wrong, bool serverPassword) => OnUi(async () =>
        await _k.Prompt(serverPassword ? "Senha do servidor" : "PIN de " + computer, serverPassword ? "Senha" : "PIN", "",
            serverPassword ? InputTypes.ClassText | InputTypes.TextVariationPassword : InputTypes.ClassNumber | InputTypes.NumberVariationPassword,
            wrong ? "Não conferiu. Tente de novo." : "Aparece na tela de transmitir do computador.", "Conectar"));

    public Task<bool> ConfirmIdentityAsync(HostIdentityCheck check) => OnUi(async () =>
    {
        var changed = check.PreviousFingerprint is not null;
        var text = (changed
            ? $"A identidade deste computador MUDOU. Só continue se o ScreenFlow foi reinstalado nele.\n\nAntes: {check.PreviousFingerprint}\nAgora: {check.Fingerprint}"
            : $"Primeira conexão com {check.HostName} ({check.Address}).\n\nCódigo: {check.Fingerprint}\n\nCompare com o código mostrado no PC.")
            + (check.PinRequired ? "\n\nEm seguida será pedido o PIN." : "");
        return await _k.Confirm(changed ? "Atenção: identidade diferente" : "Confiar neste computador?", text, changed ? "Confiar mesmo assim" : "Confiar", "Cancelar");
    });

    private Task<T> OnUi<T>(Func<Task<T>> ask)
    {
        var answer = new TaskCompletionSource<T>();
        Host.RunOnUiThread(async () => { try { answer.TrySetResult(await ask()); } catch (Exception exception) { answer.TrySetException(exception); } });
        return answer.Task;
    }

    private sealed class SurfaceEvents(PlayerPage page, int track, SurfaceView view) : Java.Lang.Object, ISurfaceHolderCallback
    {
        public void SurfaceCreated(ISurfaceHolder holder) { VideoSurfaces.Set(track, holder.Surface); page._player.Session?.SurfaceChanged(track); }
        public void SurfaceChanged(ISurfaceHolder holder, Android.Graphics.Format format, int width, int height) { }
        public void SurfaceDestroyed(ISurfaceHolder holder)
        {
            VideoSurfaces.Set(track, null);
            page._player.Session?.SurfaceChanged(track);
        }
    }

    /// <summary>
    /// Os gestos. Sem controle: pinça dá zoom, arrastar move, toque mostra os botões. Com controle, um dedo mexe o mouse
    /// (toque = clique, dois toques = duplo, toque longo = direito, toque duplo e arraste = arrastar) e dois dedos rolam.
    /// </summary>
    private sealed class TouchSurface : View
    {
        private readonly PlayerPage _page;
        private readonly ScaleGestureDetector _scale;
        private readonly int _slop;
        private float _x, _y, _startX, _startY;
        private long _down, _lastTap;
        private int _fingers;
        private bool _moved, _dragging;
        private readonly Android.OS.Handler _handler = new(Android.OS.Looper.MainLooper!);
        private readonly Java.Lang.Runnable _hold;

        public TouchSurface(PlayerPage page) : base(page.Host)
        {
            _page = page;
            _scale = new ScaleGestureDetector(page.Host, new Pinch(page));
            _slop = ViewConfiguration.Get(page.Host)!.ScaledTouchSlop;
            _hold = new Java.Lang.Runnable(() =>
            {
                if (_moved || _fingers != 1 || !_page._player.Controlling) return;
                _moved = true;
                Vibrate();
                _page._player.Touch.Click(RemoteInputEvent.MouseButtonRight);
            });
        }

        private void Vibrate()
        {
            if (_page.Core.Settings.ControlHaptics) PerformHapticFeedback(FeedbackConstants.LongPress);
        }

        public override bool OnTouchEvent(MotionEvent? e)
        {
            if (e is null) return false;
            var player = _page._player;
            var controlling = player.Controlling;
            var direct = _page.Core.Settings.ControlMode == TouchControl.Direct;
            if (!controlling) _scale.OnTouchEvent(e);
            float x = 0, y = 0;
            for (var i = 0; i < e.PointerCount; i++) { x += e.GetX(i); y += e.GetY(i); }
            x /= e.PointerCount;
            y /= e.PointerCount;
            switch (e.ActionMasked)
            {
                case MotionEventActions.Down:
                    (_x, _y, _startX, _startY, _down, _fingers, _moved) = (x, y, x, y, e.EventTime, 1, false);
                    if (controlling)
                    {
                        _handler.PostDelayed(_hold, ViewConfiguration.LongPressTimeout);
                        if (direct && _page._view.ToVideo(x, y) is { } at) player.Touch.MoveTo(at.X, at.Y);
                    }
                    break;
                case MotionEventActions.PointerDown:
                    _fingers = Math.Max(_fingers, e.PointerCount);
                    _handler.RemoveCallbacks(_hold);
                    (_x, _y) = (x, y);
                    break;
                case MotionEventActions.PointerUp:
                    var left = e.ActionIndex;
                    float sx = 0, sy = 0;
                    for (var i = 0; i < e.PointerCount; i++) if (i != left) { sx += e.GetX(i); sy += e.GetY(i); }
                    (_x, _y) = (sx / (e.PointerCount - 1), sy / (e.PointerCount - 1));
                    break;
                case MotionEventActions.Move:
                    var dx = x - _x;
                    var dy = y - _y;
                    if (!_moved && Math.Abs(x - _startX) < _slop && Math.Abs(y - _startY) < _slop && _fingers == 1) break;
                    if (!_moved)
                    {
                        _moved = true;
                        _handler.RemoveCallbacks(_hold);
                        // Toque duplo e arraste: segura o botão esquerdo (arrastar).
                        if (controlling && _fingers == 1 && (direct || _down - _lastTap < ViewConfiguration.DoubleTapTimeout))
                        {
                            _dragging = true;
                            player.Touch.Button(RemoteInputEvent.MouseButtonLeft, true);
                        }
                    }
                    (_x, _y) = (x, y);
                    if (!controlling) { if (!_scale.IsInProgress) { _page._view.Pan(dx, dy); _page.Layout(); } }
                    else if (e.PointerCount >= 2) player.Touch.Scroll(dx, dy, Resources!.DisplayMetrics!.Density);
                    else if (_fingers == 1)
                    {
                        if (direct) { if (_page._view.ToVideo(x, y) is { } to) player.Touch.MoveTo(to.X, to.Y); }
                        else player.Touch.MoveBy(dx, dy, _page._view.Width, _page._view.Height);
                        _page.UpdatePointer();
                    }
                    break;
                case MotionEventActions.Up:
                    _handler.RemoveCallbacks(_hold);
                    if (_dragging) { player.Touch.Button(RemoteInputEvent.MouseButtonLeft, false); _dragging = false; }
                    else if (!_moved && e.EventTime - _down < ViewConfiguration.LongPressTimeout)
                    {
                        if (controlling)
                        {
                            player.Touch.Click(_fingers >= 2 ? RemoteInputEvent.MouseButtonRight : RemoteInputEvent.MouseButtonLeft);
                            Vibrate();
                            _lastTap = e.EventTime;
                        }
                        else if (_fingers == 1) { _page._controls = !_page._controls; _page.Refresh(); }
                    }
                    break;
                case MotionEventActions.Cancel:
                    _handler.RemoveCallbacks(_hold);
                    _dragging = false;
                    player.Touch.ReleaseAll();
                    break;
            }
            return true;
        }

        private sealed class Pinch(PlayerPage page) : ScaleGestureDetector.SimpleOnScaleGestureListener
        {
            public override bool OnScale(ScaleGestureDetector detector)
            {
                page._view.ZoomBy(detector.ScaleFactor, detector.FocusX, detector.FocusY);
                page.Layout();
                return true;
            }
        }
    }
}
