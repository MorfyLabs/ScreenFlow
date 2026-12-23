using Android.App;
using Android.Content;
using Android.Content.PM;
using Android.Media.Projection;
using Android.Net.Wifi;
using Android.OS;
using Android.Runtime;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone;

/// <summary>O que a tela de transmitir pediu. A permissão de captura vem do Android e vale uma vez.</summary>
public sealed record LiveRequest(StreamMode Mode, bool Front, ChatRoom? Room, Result ResultCode, Intent? Permission);

/// <summary>A transmissão roda aqui: com o app em segundo plano, o Android exige o aviso fixo (com os botões).</summary>
[Service(Name = "com.morfy3d.screenflow.LiveService", Exported = false,
    ForegroundServiceType = ForegroundService.TypeMediaProjection | ForegroundService.TypeCamera | ForegroundService.TypeMicrophone)]
public sealed class LiveService : Service
{
    private const int Id = 10, EndedId = 12, AskId = 13;
    private const string Pause = "pausar", Stop = "parar", Microphone = "microfone", AppSound = "som", Allow = "permitir", Deny = "recusar", Cut = "cortar", Viewer = "quem";
    private static LiveRequest? _request;
    private string _shown = "";
    private Action<Topic>? _watch;
    private PowerManager.WakeLock? _wake;
    private WifiManager.WifiLock? _wifi;
    private bool _starting;

    public static void Start(Context context, LiveRequest request)
    {
        _request = request;
        context.StartForegroundService(new Intent(context, typeof(LiveService)));
    }

    public override IBinder? OnBind(Intent? intent) => null;

    public override StartCommandResult OnStartCommand(Intent? intent, [GeneratedEnum] StartCommandFlags flags, int startId)
    {
        var core = ScreenFlowApp.Instance.Core;
        switch (intent?.Action)
        {
            case Pause: core.Live.SetPaused(!core.Live.Paused); Notify(); return StartCommandResult.NotSticky;
            case Microphone: core.Live.ToggleMicrophone(); Notify(); return StartCommandResult.NotSticky;
            case AppSound: core.Live.ToggleAppSound(); Notify(); return StartCommandResult.NotSticky;
            case Stop: _ = core.Live.StopAsync(); if (!_starting) Finish(); return StartCommandResult.NotSticky;
            case Allow or Deny:
                if (Guid.TryParse(intent.GetStringExtra(Viewer), out var viewer)) core.Live.AnswerControl(viewer, intent.Action == Allow);
                Manager.Cancel(AskId);
                return StartCommandResult.NotSticky;
            case Cut: core.Live.CutControl(); Notify(); return StartCommandResult.NotSticky;
        }
        if (_request is not { } request) { if (!core.Live.IsLive) Finish(); return StartCommandResult.NotSticky; }
        _request = null;
        _ = BeginAsync(request);
        return StartCommandResult.NotSticky;
    }

    private async Task BeginAsync(LiveRequest request)
    {
        var app = ScreenFlowApp.Instance;
        var core = app.Core;
        _starting = true;
        try
        {
            var mic = CheckSelfPermission(Android.Manifest.Permission.RecordAudio) == Permission.Granted;
            var type = request.Mode switch
            {
                StreamMode.Camera => ForegroundService.TypeCamera,
                _ => request.Permission is not null ? ForegroundService.TypeMediaProjection : ForegroundService.TypeMicrophone,
            };
            if (mic && core.Settings.SendMicrophone) type |= ForegroundService.TypeMicrophone;
            // O Android exige o aviso no ar antes de abrir a captura.
            if (OperatingSystem.IsAndroidVersionAtLeast(29)) StartForeground(Id, Build(), type); else StartForeground(Id, Build());
            app.Connect();

            MediaProjection? projection = null;
            if (request.Permission is not null)
            {
                var manager = (MediaProjectionManager)GetSystemService(MediaProjectionService)!;
                projection = manager.GetMediaProjection((int)request.ResultCode, request.Permission) ?? throw new InvalidOperationException("O Android não liberou a captura da tela.");
            }
            IVideoHandle video = request.Mode switch
            {
                StreamMode.Screen => new(new ScreenSource(this, projection!)),
                StreamMode.Camera => new(new CameraSource(this, request.Front)),
                _ => new(null),
            };
            var microphone = mic && (request.Mode == StreamMode.Screen ? core.Settings.SendMicrophone : core.Settings.SendMicrophone || projection is null);
            var deviceAudio = projection is not null && OperatingSystem.IsAndroidVersionAtLeast(29) && mic && (request.Mode == StreamMode.AudioOnly || core.Settings.SendDeviceAudio);
            Func<AudioProfile, ScreenFlow.Infrastructure.Media.IAudioSource>? audio = microphone || deviceAudio
                ? profile => new PhoneAudioSource(profile, deviceAudio ? projection : null, microphone) : null;
            if (request.Mode == StreamMode.AudioOnly && audio is null) throw new InvalidOperationException("Para a festa de música, permita o áudio.");
            var setup = new LiveSetup(request.Mode, video.Source, audio, SurfaceEncoder.List(), Room: request.Room);
            if (await core.Live.StartAsync(setup) is { } problem)
            {
                projection?.Stop();
                throw new InvalidOperationException(problem);
            }
            // Festa de música com o som dos apps: a captura fica com o áudio e é fechada no fim.
            if (request.Mode != StreamMode.Screen && projection is not null) core.Live.Stopped += StopProjection;
            void StopProjection(string? _) { core.Live.Stopped -= StopProjection; projection!.Stop(); }
            core.Live.Stopped += OnStopped;
            _wake = ((PowerManager)GetSystemService(PowerService)!).NewWakeLock(WakeLockFlags.Partial, "screenflow:live");
            _wake!.Acquire();
#pragma warning disable CA1422
            _wifi = ((WifiManager)ApplicationContext!.GetSystemService(WifiService)!).CreateWifiLock(Android.Net.WifiMode.FullHighPerf, "screenflow:live");
#pragma warning restore CA1422
            _wifi!.Acquire();
            Manager.Cancel(EndedId);
            // O aviso acompanha quem assiste, a pausa e os botões (também quando mudam pela tela do app).
            _watch = topic => { if ((topic & Topic.Live) != 0 && core.Live.IsLive) Refresh(); };
            core.Changed += _watch;
            core.Live.ControlRequested -= AskControl;
            core.Live.ControlRequested += AskControl;
            Notify();
        }
        catch (Exception exception)
        {
            Log.Error("Transmitir", exception);
            Android.Widget.Toast.MakeText(this, exception.Message, Android.Widget.ToastLength.Long)!.Show();
            Finish();
        }
        finally { _starting = false; }
    }

    private readonly record struct IVideoHandle(ScreenFlow.Infrastructure.Media.IVideoSource? Source);

    private void OnStopped(string? reason)
    {
        ScreenFlowApp.Instance.Core.Live.Stopped -= OnStopped;
        Finish();
        NotifyEnded(reason);
    }

    private void Finish()
    {
        if (_watch is not null) ScreenFlowApp.Instance.Core.Changed -= _watch;
        _watch = null;
        ScreenFlowApp.Instance.Core.Live.ControlRequested -= AskControl;
        Manager.Cancel(AskId);
        if (_wake is { IsHeld: true }) _wake.Release();
        if (_wifi is { IsHeld: true }) _wifi.Release();
        _wake = null;
        _wifi = null;
        StopForeground(StopForegroundFlags.Remove);
        StopSelf();
    }

    public override void OnDestroy()
    {
        ScreenFlowApp.Instance.Core.Live.Stopped -= OnStopped;
        _ = ScreenFlowApp.Instance.Core.Live.StopAsync();
        base.OnDestroy();
    }

    private NotificationManager Manager => (NotificationManager)GetSystemService(NotificationService)!;

    private static LiveNotice Describe()
    {
        var live = ScreenFlowApp.Instance.Core.Live;
        return LiveNotice.Describe(live.Paused, live.Session?.WatchingCount ?? 0, live.Session?.Summary ?? "preparando…", live.MicrophoneMuted, live.AppSoundMuted, live.ControllerName);
    }

    private PendingIntent Open(string action, int code)
        => PendingIntent.GetActivity(this, code, new Intent().SetClassName(this, "com.morfy3d.screenflow.MainActivity")!.AddFlags(ActivityFlags.SingleTop | ActivityFlags.NewTask)!
            .PutExtra(Notifier.ExtraAction, action), PendingIntentFlags.Immutable | PendingIntentFlags.UpdateCurrent)!;

    private Android.App.Notification Build()
    {
        var notice = Describe();
        _shown = notice.Signature;
        var builder = new Android.App.Notification.Builder(this, Notifier.Service)
            .SetSmallIcon(Resource.Drawable.ic_stat)!.SetContentTitle(notice.Title)!.SetContentText(notice.Text)!
            .SetOngoing(true)!.SetOnlyAlertOnce(true)!.SetVisibility(NotificationVisibility.Public)!.SetContentIntent(Open("transmitir", 1))!;
        builder.SetStyle(new Android.App.Notification.DecoratedCustomViewStyle());
        builder.SetCustomContentView(Panel(Resource.Layout.notification_live_small, notice));
        builder.SetCustomBigContentView(Panel(Resource.Layout.notification_live, notice));
        if (notice.Controlled) builder.AddAction(Choice("Cortar controle", PendingIntent.GetService(this, 8, new Intent(this, typeof(LiveService)).SetAction(Cut), PendingIntentFlags.Immutable)!));
        return builder.Build()!;
    }

    /// <summary>Os botões redondos: o que não existe nesta transmissão some; o cortado fica vermelho.</summary>
    private RemoteViews Panel(int layout, LiveNotice notice)
    {
        var views = new RemoteViews(PackageName, layout);
        views.SetTextViewText(Resource.Id.live_title, notice.Title);
        views.SetTextViewText(Resource.Id.live_text, notice.Text);
        var big = layout == Resource.Layout.notification_live;
        foreach (var action in Enum.GetValues<LiveAction>())
        {
            var (box, icon, label, command, code) = action switch
            {
                LiveAction.Pause => (Resource.Id.live_pause, Resource.Id.live_pause_icon, Resource.Id.live_pause_label, Pause, 2),
                LiveAction.Microphone => (Resource.Id.live_mic, Resource.Id.live_mic_icon, Resource.Id.live_mic_label, Microphone, 4),
                LiveAction.AppSound => (Resource.Id.live_sound, Resource.Id.live_sound_icon, Resource.Id.live_sound_label, AppSound, 5),
                _ => (Resource.Id.live_stop, Resource.Id.live_stop_icon, Resource.Id.live_stop_label, Stop, 3),
            };
            var button = notice.Buttons.FirstOrDefault(b => b.Action == action);
            // No aviso fechado cabem três: o som dos apps fica para o aberto.
            if (button is null || (!big && action == LiveAction.AppSound)) { views.SetViewVisibility(box, ViewStates.Gone); continue; }
            views.SetViewVisibility(box, ViewStates.Visible);
            var drawable = action switch
            {
                LiveAction.Pause => button.Off ? Resource.Drawable.ic_play : Resource.Drawable.ic_pause,
                LiveAction.Microphone => button.Off ? Resource.Drawable.ic_mic_off : Resource.Drawable.ic_mic,
                LiveAction.AppSound => button.Off ? Resource.Drawable.ic_volume_off : Resource.Drawable.ic_volume,
                _ => Resource.Drawable.ic_stop,
            };
            views.SetImageViewResource(icon, drawable);
            views.SetInt(icon, "setBackgroundResource", action == LiveAction.Stop || button.Off ? Resource.Drawable.live_button_red : Resource.Drawable.live_button);
            views.SetContentDescription(box, button.Label);
            if (big) views.SetTextViewText(label, button.Label);
            views.SetOnClickPendingIntent(box, PendingIntent.GetService(this, code, new Intent(this, typeof(LiveService)).SetAction(command), PendingIntentFlags.Immutable));
        }
        return views;
    }

    private void Notify() => Manager.Notify(Id, Build());

    private void Refresh()
    {
        if (Describe().Signature != _shown) Notify();
        if (ScreenFlowApp.Instance.Core.Live.ControlRequests.Count == 0) Manager.Cancel(AskId);
    }

    private Android.App.Notification.Action Choice(string title, PendingIntent intent)
        => new Android.App.Notification.Action.Builder(Android.Graphics.Drawables.Icon.CreateWithResource(this, Resource.Drawable.ic_stat), title, intent).Build()!;

    /// <summary>A pessoa costuma estar em outro app quando o pedido chega: o aviso aparece por cima, com os botões.</summary>
    private void AskControl(ScreenFlow.Core.Control.RemoteControlRequest request)
    {
        PendingIntent Answer(string action, int code) => PendingIntent.GetService(this, code,
            new Intent(this, typeof(LiveService)).SetAction(action).PutExtra(Viewer, request.ViewerId.ToString()), PendingIntentFlags.Immutable | PendingIntentFlags.UpdateCurrent)!;
        // Sem a Acessibilidade ligada, "Permitir" abre o app, que explica como ligar.
        var allow = RemoteTouchService.Instance is null ? Open("controle", 7) : Answer(Allow, 9);
        Manager.Notify(AskId, new Android.App.Notification.Builder(this, Notifier.Control)
            .SetSmallIcon(Resource.Drawable.ic_stat)!.SetContentTitle($"{request.Name} quer controlar o celular")!
            .SetContentText("Tocar, arrastar e escrever nesta tela. Só permita se você conhece.")!
            .SetAutoCancel(true)!.SetTimeoutAfter(120_000)!.SetContentIntent(Open("controle", 7))!
            .AddAction(Choice("Permitir", allow))!.AddAction(Choice("Recusar", Answer(Deny, 10)))!.Build());
    }

    /// <summary>Depois de parar, um aviso comum deixa começar de novo (o Android pede a permissão de captura outra vez).</summary>
    private void NotifyEnded(string? reason)
    {
        var again = new Android.App.Notification.Action.Builder(Android.Graphics.Drawables.Icon.CreateWithResource(this, Resource.Drawable.ic_play), "Transmitir de novo", Open("transmitir-agora", 6)).Build()!;
        Manager.Notify(EndedId, new Android.App.Notification.Builder(this, Notifier.Service)
            .SetSmallIcon(Resource.Drawable.ic_stat)!.SetContentTitle("Transmissão encerrada")!.SetContentText(reason ?? "Toque para abrir a tela de transmitir.")!
            .SetAutoCancel(true)!.SetContentIntent(Open("transmitir", 1))!.AddAction(again)!.Build());
    }
}

/// <summary>
/// Mantém o app na sala em segundo plano (voz, chamadas e mensagens). Só existe quando há voz, chamada ou a pessoa ligou
/// "Continuar conectado"; o aviso fixo diz o motivo.
/// </summary>
[Service(Name = "com.morfy3d.screenflow.ConnectedService", Exported = false,
    ForegroundServiceType = ForegroundService.TypeConnectedDevice | ForegroundService.TypeMicrophone)]
public sealed class ConnectedService : Service
{
    private const int Id = 11;
    private const string Leave = "sair";
    private static bool _running;
    private static string _shown = "";
    private PowerManager.WakeLock? _wake;

    private static (string Text, bool Voice)? State()
    {
        var core = ScreenFlowApp.Instance.Core;
        if (core.Calls.Current is { } call) return ($"Em chamada com {call.PeerName}" + (core.Muted ? " · microfone desligado" : " · microfone ligado"), true);
        if (core.VoiceRoom is { } room) return ($"Na voz: {room.VoiceTitle} · {room.Title}" + (core.Muted ? " · mudo" : ""), true);
        return core.Settings.StayConnected ? ("Conectado: mensagens e chamadas chegam", false) : null;
    }

    public static void Refresh(Context context)
    {
        var state = State();
        var text = state?.Text ?? "";
        if (text == _shown && _running == (state is not null)) return;
        _shown = text;
        try
        {
            if (state is not null) context.StartForegroundService(new Intent(context, typeof(ConnectedService)));
            else if (_running) context.StopService(new Intent(context, typeof(ConnectedService)));
        }
        catch (Java.Lang.Exception exception) { Log.Warn($"Serviço: {exception.Message}"); _shown = ""; }
    }

    public override IBinder? OnBind(Intent? intent) => null;

    public override StartCommandResult OnStartCommand(Intent? intent, [GeneratedEnum] StartCommandFlags flags, int startId)
    {
        var app = ScreenFlowApp.Instance;
        if (intent?.Action == Leave)
        {
            if (!app.Core.Calls.Hangup()) _ = app.Core.LeaveVoiceAsync();
            return StartCommandResult.NotSticky;
        }
        var state = State() ?? ("Encerrando…", false);
        var open = PendingIntent.GetActivity(this, 4, new Intent().SetClassName(this, "com.morfy3d.screenflow.MainActivity")!.AddFlags(ActivityFlags.SingleTop), PendingIntentFlags.Immutable);
        var builder = new Android.App.Notification.Builder(this, Notifier.Service).SetSmallIcon(Resource.Drawable.ic_stat)!.SetContentTitle("ScreenFlow")!
            .SetContentText(state.Item1)!.SetOngoing(true)!.SetContentIntent(open)!;
        if (state.Item2)
            builder.AddAction(new Android.App.Notification.Action.Builder(Android.Graphics.Drawables.Icon.CreateWithResource(this, Resource.Drawable.ic_call_end), "Sair",
                PendingIntent.GetService(this, 5, new Intent(this, typeof(ConnectedService)).SetAction(Leave), PendingIntentFlags.Immutable)).Build());
        var type = ForegroundService.TypeConnectedDevice;
        if (state.Item2 && CheckSelfPermission(Android.Manifest.Permission.RecordAudio) == Permission.Granted && OperatingSystem.IsAndroidVersionAtLeast(30)) type |= ForegroundService.TypeMicrophone;
        try
        {
            if (OperatingSystem.IsAndroidVersionAtLeast(29)) StartForeground(Id, builder.Build(), type); else StartForeground(Id, builder.Build());
            _running = true;
        }
        catch (Java.Lang.Exception exception) { Log.Warn($"Serviço: {exception.Message}"); StopSelf(); return StartCommandResult.NotSticky; }
        app.Connect();
        if (_wake is null && state.Item2)
        {
            _wake = ((PowerManager)GetSystemService(PowerService)!).NewWakeLock(WakeLockFlags.Partial, "screenflow:voz");
            _wake!.Acquire();
        }
        if (State() is null) StopSelf();
        return StartCommandResult.NotSticky;
    }

    public override void OnDestroy()
    {
        _running = false;
        _shown = "";
        if (_wake is { IsHeld: true }) _wake.Release();
        base.OnDestroy();
    }
}
