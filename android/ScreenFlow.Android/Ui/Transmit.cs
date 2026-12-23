using Android.Content;
using Android.Media.Projection;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Media;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Transmitir o celular: tela, câmera ou festa de música. O Android sempre pergunta antes de capturar a tela.</summary>
public sealed class TransmitPage : ScrollPage
{
    // A última escolha, para "Transmitir de novo" (no aviso) repetir a mesma transmissão.
    private static StreamMode _lastMode = StreamMode.Screen;
    private static bool _lastFront = true;
    private static string? _lastRoom;
    private StreamMode _mode = _lastMode;
    private bool _front = _lastFront;
    private string? _room = _lastRoom;
    private bool _startNow;
    private SurfaceView? _preview;

    public TransmitPage(bool startNow = false) => _startNow = startNow;

    public override string Title => "Transmitir";
    protected override Topic Watches => Topic.Live;

    protected override void Build(LinearLayout column)
    {
        if (Core.Live.IsLive) { _startNow = false; BuildLive(column); return; }
        if (_startNow) { _startNow = false; column.Post(() => _ = StartAsync()); }
        K.Heading(column, "Transmitir", "Este celular", "Um aviso fica fixo no seu celular enquanto durar. Você pode pausar e parar quando quiser.");
        View Mode(StreamMode mode, string text, int icon, uint[] gradient)
        {
            var on = _mode == mode;
            var card = K.Column();
            card.SetGravity(GravityFlags.CenterHorizontal);
            card.SetPadding(K.Dp(8), K.Dp(16), K.Dp(8), K.Dp(14));
            card.Background = on ? new GlassDrawable([K.P.AccentSoft], K.P.AccentGradient, [K.Dp(20)], K.Dp(2)) : K.Glass(20);
            card.AddView(K.IconTile(icon, gradient, 48, on));
            var name = K.Bold(text, 13, on ? K.P.AccentText : K.P.Text);
            name.Gravity = GravityFlags.Center;
            card.AddView(name, K.Gap(10));
            card.Selected = on;
            K.Press(card);
            K.Clickable(card, () => { _mode = mode; Refresh(); }, 20);
            return card;
        }
        column.AddView(K.Even(Mode(StreamMode.Screen, "Tela", Resource.Drawable.ic_screen, K.P.AccentGradient), Mode(StreamMode.Camera, "Câmera", Resource.Drawable.ic_camera, K.P.CameraGradient),
            Mode(StreamMode.AudioOnly, "Música", Resource.Drawable.ic_music, K.P.PartyGradient)), K.Gap(18));

        if (_mode == StreamMode.Camera)
        {
            column.AddView(K.Segments(("Frontal", _front, () => { _front = true; Refresh(); }, null), ("Traseira", !_front, () => { _front = false; Refresh(); }, null)), K.Gap(10));
        }
        if (_mode == StreamMode.Screen)
            K.Toggle(column, "Som dos apps", "Android 10 ou mais novo. Apps que proíbem a captura ficam mudos.", Core.Settings.SendDeviceAudio, v => { Core.Settings.SendDeviceAudio = v; Core.Save(); });
        if (_mode != StreamMode.AudioOnly)
            K.Toggle(column, "Microfone", "Sua voz junto da transmissão.", Core.Settings.SendMicrophone, v => { Core.Settings.SendMicrophone = v; Core.Save(); });

        if (_mode != StreamMode.AudioOnly)
        {
            K.Section(column, "Qualidade");
            QualityControls(column);
        }

        K.Section(column, "Quem pode ver");
        K.Toggle(column, "Perguntar antes", "Cada pessoa nova precisa da sua permissão.", Core.Settings.ApproveEachViewer, v => { Core.Settings.ApproveEachViewer = v; Core.Save(); });
        K.Item(column, null, "PIN", string.IsNullOrEmpty(Core.Settings.Secrets.Pin) ? "Sem PIN" : "Definido", click: async () =>
        {
            var pin = await K.Prompt("PIN da transmissão", "4 a 8 números (vazio tira)", Core.Settings.Secrets.Pin ?? "", Android.Text.InputTypes.ClassNumber);
            if (pin is null) return;
            if (pin.Length is > 0 and < 4 or > 8) { K.Say("PIN", "Use de 4 a 8 números."); return; }
            Core.Settings.Secrets.Pin = pin.Length == 0 ? null : pin;
            Core.Save();
            Refresh();
        });
        var servers = Core.Spaces.Where(s => s.Running).ToList();
        if (servers.Count > 0)
        {
            var target = servers.FirstOrDefault(s => s.Key == _room);
            K.Item(column, null, "Só membros de um servidor", target?.Title ?? "Não: qualquer um na rede (com PIN e permissão)", click: () => K.Menu("Transmitir para",
                servers.Select(s => (s.Title, (Action)(() => { _room = s.Key; Refresh(); }))).Prepend(("Qualquer um na rede", () => { _room = null; Refresh(); })).ToArray()));
        }
        column.AddView(K.Button("Começar a transmitir", () => _ = StartAsync(), ButtonKind.Primary, Resource.Drawable.ic_play), K.Gap(22));
    }

    /// <summary>Resolução, FPS e adaptação. Ao vivo, <paramref name="apply"/> troca na hora.</summary>
    private void QualityControls(LinearLayout column, Action? apply = null)
    {
        void Changed() { Core.Save(); apply?.Invoke(); Refresh(); }
        column.AddView(K.Segments(new[] { "480p", "720p", "1080p" }.Select(r => (r, Core.Settings.SendResolution == r, (Action)(() => { Core.Settings.SendResolution = r; Changed(); }), (int?)null)).ToArray()), K.Gap(8));
        column.AddView(K.Segments(new[] { 15, 30, 60 }.Select(f => ($"{f} FPS", Core.Settings.SendFps == f, (Action)(() => { Core.Settings.SendFps = f; Changed(); }), (int?)null)).ToArray()), K.Gap(8));
        K.Toggle(column, "Adaptar à rede", "Baixa a qualidade quando a rede não dá conta.", Core.Settings.Adaptive, v => { Core.Settings.Adaptive = v; Changed(); });
    }

    private async Task StartAsync()
    {
        await Host.EnsureNotifications();
        var needsAudio = _mode == StreamMode.AudioOnly || Core.Settings.SendMicrophone || (_mode == StreamMode.Screen && Core.Settings.SendDeviceAudio);
        if (needsAudio && !await Host.Ensure(Android.Manifest.Permission.RecordAudio, "O Android usa a mesma permissão para o microfone e para capturar o som dos apps.")
            && _mode == StreamMode.AudioOnly) return;
        if (_mode == StreamMode.Camera && !await Host.Ensure(Android.Manifest.Permission.Camera, "Para transmitir a câmera, o ScreenFlow precisa usá-la.")) return;
        var code = Android.App.Result.Ok;
        Intent? permission = null;
        if (_mode != StreamMode.Camera && (_mode == StreamMode.Screen || (OperatingSystem.IsAndroidVersionAtLeast(29) && Core.Settings.SendDeviceAudio)))
        {
            var manager = (MediaProjectionManager)Host.GetSystemService(Context.MediaProjectionService)!;
            (code, permission) = await Host.ForResult(manager.CreateScreenCaptureIntent()!);
            if (code != Android.App.Result.Ok || permission is null)
            {
                if (_mode == StreamMode.Screen) { Host.Toast("Sem a sua permissão, nada é capturado."); return; }
                permission = null; // festa de música só com o microfone
            }
        }
        (_lastMode, _lastFront, _lastRoom) = (_mode, _front, _room);
        var room = Core.Spaces.FirstOrDefault(s => s.Key == _room);
        LiveService.Start(Host, new LiveRequest(_mode, _front, room, code, permission));
    }

    private void BuildLive(LinearLayout column)
    {
        var live = Core.Live;
        var session = live.Session!;
        K.Heading(column, live.Paused ? "Pausada" : "Ao vivo", session.Summary, live.Status);

        if (live.Setup?.Mode == StreamMode.Camera)
        {
            _preview = new SurfaceView(Host) { ContentDescription = "Prévia da câmera" };
            _preview.Holder!.AddCallback(new PreviewEvents());
            var frame = new FrameLayout(Host);
            var portrait = Host.Resources!.Configuration!.Orientation == Android.Content.Res.Orientation.Portrait;
            frame.AddView(_preview, new FrameLayout.LayoutParams(K.Dp(portrait ? 190 : 320), K.Dp(portrait ? 338 : 180), GravityFlags.CenterHorizontal));
            column.AddView(frame, K.Gap(12));
        }

        if (live.Address is { } address)
            K.Item(column, null, $"{address}:{Core.Settings.ControlPort}", "No PC: Assistir → endereço. Toque para copiar.", click: () => Host.Copy("Endereço", $"{address}:{Core.Settings.ControlPort}"));
        K.Item(column, null, "Código deste celular", ScreenFlow.Core.Room.SpaceSigner.Fingerprint(Core.Signer.PublicKey));

        column.AddView(K.Even(
            K.Button(live.Paused ? "Continuar" : "Pausar", () => live.SetPaused(!live.Paused), ButtonKind.Secondary, live.Paused ? Resource.Drawable.ic_play : Resource.Drawable.ic_pause),
            K.Button("Parar", () => _ = live.StopAsync(), ButtonKind.Danger, Resource.Drawable.ic_stop)), K.Gap(14));

        var sources = new List<View>();
        if (live.MicrophoneMuted is { } micMuted)
            sources.Add(K.Button(micMuted ? "Ligar microfone" : "Silenciar mic", live.ToggleMicrophone, ButtonKind.Secondary, micMuted ? Resource.Drawable.ic_mic_off : Resource.Drawable.ic_mic));
        if (live.AppSoundMuted is { } soundMuted)
            sources.Add(K.Button(soundMuted ? "Ligar som" : "Silenciar som", live.ToggleAppSound, ButtonKind.Secondary, soundMuted ? Resource.Drawable.ic_volume_off : Resource.Drawable.ic_volume));
        if (sources.Count > 0) column.AddView(K.Even([.. sources]), K.Gap(8));

        if (live.Setup?.Mode != StreamMode.AudioOnly)
        {
            K.Section(column, "Qualidade");
            QualityControls(column, live.ApplyQuality);
        }

        if (live.Setup?.Mode == StreamMode.Screen)
        {
            var ready = RemoteTouchService.Instance is not null;
            if (live.ControllerName is { } controller)
            {
                var controlled = K.Card(column);
                controlled.AddView(K.Bold($"{controller} está controlando o celular"));
                controlled.AddView(K.Button("Cortar controle", live.CutControl, ButtonKind.Danger), K.Gap(8));
            }
            else K.Item(column, null, "Controle pelo PC", ready ? "Pronto. Quando pedirem no PC, você decide aqui." : "Desligado. Toque para ligar na Acessibilidade.",
                click: ready ? null : () => RemoteTouchService.OpenSettings(Host));
            foreach (var request in live.ControlRequests)
            {
                var card = K.Card(column);
                card.AddView(K.Bold($"{request.Name} quer controlar o celular"));
                card.AddView(K.Even(K.Button("Permitir", () => _ = Host.AllowControl(request.ViewerId)), K.Button("Recusar", () => live.AnswerControl(request.ViewerId, false), ButtonKind.Secondary)), K.Gap(8));
            }
        }

        foreach (var pending in live.Approvals.ToList())
        {
            var card = K.Card(column);
            card.AddView(K.Bold($"{pending.Name} quer assistir"));
            card.AddView(K.Muted(pending.Address));
            card.AddView(K.Even(K.Button("Deixar", () => live.Answer(pending.Id, true)), K.Button("Recusar", () => live.Answer(pending.Id, false), ButtonKind.Secondary)), K.Gap(8));
        }

        K.Section(column, "Agora");
        var s = live.Statistics;
        var stats = K.Card(column);
        stats.AddView(K.Text(s is null ? "Métricas indisponíveis" :
            $"{s.Encoder}\n{s.Capture}\nEnvio: {s.EncodeFps:0} FPS · {s.BitrateMbps:0.0} Mb/s (rede {s.UploadMbps:0.0} Mb/s)\nÁudio: {s.AudioKbps} kb/s{(s.Reason.Length > 0 ? "\n" + s.Reason : "")}", 13));

        K.Section(column, $"Assistindo ({session.WatchingCount})");
        if (live.Viewers.Count == 0) K.Empty(column, "Ninguém ainda", "Os aparelhos que entrarem aparecem aqui.", Resource.Drawable.ic_people);
        foreach (var viewer in live.Viewers)
            K.Item(column, K.Avatar(viewer.Name), viewer.Name, $"{viewer.Address} · {viewer.State}",
                K.IconButton(Resource.Drawable.ic_close, $"Remover {viewer.Name}", async () => { if (await K.Confirm("Remover?", $"{viewer.Name} para de ver a transmissão.", "Remover")) live.Kick(viewer.Id); }, K.P.Danger));
    }

    private sealed class PreviewEvents : Java.Lang.Object, ISurfaceHolderCallback
    {
        public void SurfaceCreated(ISurfaceHolder holder) { }
        public void SurfaceChanged(ISurfaceHolder holder, Android.Graphics.Format format, int width, int height)
        {
            CameraPreview.Width = width;
            CameraPreview.Height = height;
            CameraPreview.Surface = holder.Surface;
        }
        public void SurfaceDestroyed(ISurfaceHolder holder) => CameraPreview.Surface = null;
    }
}
