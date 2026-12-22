using Android.App;
using Android.Content;
using Android.Content.PM;
using Android.Media.Projection;
using Android.Net.Wifi;
using Android.OS;
using Android.Runtime;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone;

/// <summary>O que a tela de transmitir pediu. A permissão de captura vem do Android e vale uma vez.</summary>
public sealed record LiveRequest(StreamMode Mode, bool Front, ChatRoom? Room, Result ResultCode, Intent? Permission);

/// <summary>A transmissão roda aqui: com o app em segundo plano, o Android exige o aviso fixo (com Pausar e Parar).</summary>
[Service(Name = "com.morfy3d.screenflow.LiveService", Exported = false,
    ForegroundServiceType = ForegroundService.TypeMediaProjection | ForegroundService.TypeCamera | ForegroundService.TypeMicrophone)]
public sealed class LiveService : Service
{
    private const int Id = 10;
    private const string Pause = "pausar", Stop = "parar";
    private static LiveRequest? _request;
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
            case Stop: _ = core.Live.StopAsync(); if (!_starting) Finish(); return StartCommandResult.NotSticky;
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
    }

    private void Finish()
    {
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

    private Android.App.Notification Build()
    {
        var core = ScreenFlowApp.Instance.Core;
        var open = PendingIntent.GetActivity(this, 1, new Intent().SetClassName(this, "com.morfy3d.screenflow.MainActivity")!.AddFlags(ActivityFlags.SingleTop)!.PutExtra(Notifier.ExtraAction, "transmitir"), PendingIntentFlags.Immutable | PendingIntentFlags.UpdateCurrent);
        Android.App.Notification.Action Button(string action, string title, int code) => new Android.App.Notification.Action.Builder(
            Android.Graphics.Drawables.Icon.CreateWithResource(this, Resource.Drawable.ic_stop), title,
            PendingIntent.GetService(this, code, new Intent(this, typeof(LiveService)).SetAction(action), PendingIntentFlags.Immutable)).Build()!;
        return new Android.App.Notification.Builder(this, Notifier.Service)
            .SetSmallIcon(Resource.Drawable.ic_stat)!.SetContentTitle(core.Live.Paused ? "Transmissão pausada" : "Você está transmitindo")!
            .SetContentText($"{core.Live.Session?.Summary ?? "Preparando…"} · {core.Live.Session?.WatchingCount ?? 0} assistindo")!.SetOngoing(true)!.SetContentIntent(open)!
            .AddAction(Button(Pause, core.Live.Paused ? "Continuar" : "Pausar", 2))!.AddAction(Button(Stop, "Parar", 3))!.Build()!;
    }

    private void Notify() => ((NotificationManager)GetSystemService(NotificationService)!).Notify(Id, Build());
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
