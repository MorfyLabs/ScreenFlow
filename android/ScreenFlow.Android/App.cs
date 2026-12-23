using Android.App;
using Android.Content;
using Android.Content.PM;
using Android.Media;
using Android.Net;
using Android.Net.Wifi;
using Android.OS;
using Android.Runtime;
using Android.Security.Keystore;
using Java.Security;
using Javax.Crypto;
using Javax.Crypto.Spec;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Security;
using ScreenFlow.Core.Settings;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Mobile;
using Handler = Android.OS.Handler;

namespace ScreenFlow.Phone;

/// <summary>
/// O processo do app: um <see cref="AppCore"/> só, usado pelas telas e pelos serviços. Aqui as peças do aparelho são
/// registradas e a rede é acompanhada (Wi-Fi, dados, VPN).
/// </summary>
[Application(Name = "com.morfy3d.screenflow.App")]
public sealed class ScreenFlowApp(IntPtr handle, JniHandleOwnership ownership) : Application(handle, ownership)
{
    private Handler _main = null!;
    private WifiManager.MulticastLock? _multicast;
    private NetworkWatcher? _watcher;
    private bool _networkPending;

    public static ScreenFlowApp Instance { get; private set; } = null!;
    public AppCore Core { get; private set; } = null!;

    public override void OnCreate()
    {
        base.OnCreate();
        Instance = this;
        Crash.Install(FilesDir!.AbsolutePath);
        _main = new Handler(Looper.MainLooper!);
        SecretProtection.Register(new KeystoreProtector());
        AudioDevices.OpenMicrophone = () => new MicrophoneInput();
        AudioDevices.OpenVoiceOutput = read => new TrackOutput(read, voice: true);
        AudioDevices.OpenStreamOutput = read => new TrackOutput(read, voice: false);
        var folder = Path.Combine(FilesDir!.AbsolutePath, "screenflow");
        var fresh = !File.Exists(Path.Combine(folder, "settings.json"));
        Core = new AppCore(folder, action => _main.Post(action));
        if (fresh) Migrate();
        Core.Live.Touch = new PhoneTouch();
        ApplyPresetLogin();
        Notifier.CreateChannels(this);
        Core.Notices.Show += notice => Notifier.Show(this, notice);
        Core.Notices.Hide += id => Notifier.Hide(this, id);
        Core.Changed += topic =>
        {
            if ((topic & (Topic.Voice | Topic.Call | Topic.Settings | Topic.Rooms)) != 0) ConnectedService.Refresh(this);
        };
    }

    /// <summary>O login da VPS que vem no APK publicado (os builds de desenvolvimento não trazem).</summary>
    private async void ApplyPresetLogin()
    {
        try
        {
            using var stream = Assets!.Open("login.bin");
            using var data = new MemoryStream();
            stream.CopyTo(data);
            await Core.ApplyPresetLoginAsync(data.ToArray());
        }
        catch (Java.IO.FileNotFoundException) { }
        catch (Exception exception) { Log.Warn($"Login de fábrica: {exception.Message}"); }
    }

    /// <summary>Liga a rede do app (salas, descoberta). Chamado quando uma tela ou o serviço abre.</summary>
    public void Connect()
    {
        // Depois de uma queda, só liga a rede quando a pessoa fechar o aviso.
        if (Crash.Pending is not null) return;
        if (_watcher is null)
        {
            var wifi = (WifiManager)GetSystemService(WifiService)!;
            _multicast = wifi.CreateMulticastLock("ScreenFlow");
            _multicast!.SetReferenceCounted(false);
            _multicast.Acquire();
            var connectivity = (ConnectivityManager)GetSystemService(ConnectivityService)!;
            _watcher = new NetworkWatcher(NetworkChanged);
            connectivity.RegisterDefaultNetworkCallback(_watcher);
        }
        Core.Start();
    }

    /// <summary>Saiu da tela sem "Continuar conectado": solta o multicast, que gasta bateria.</summary>
    public void Idle()
    {
        if (!Core.Settings.StayConnected && !Core.Live.IsLive && Core.VoiceRoom is null) _multicast?.Release();
    }

    public void Resume() { if (_multicast is { IsHeld: false }) _multicast.Acquire(); }

    private void NetworkChanged()
    {
        if (_networkPending) return;
        _networkPending = true;
        _main.PostDelayed(() => { _networkPending = false; Core.NetworkChanged(); }, 1500);
    }

    /// <summary>As preferências do app 0.5 passam para o novo formato (nada é apagado).</summary>
    private void Migrate()
    {
        var old = GetSharedPreferences("screenflow", FileCreationMode.Private)!;
        var settings = Core.Settings;
        settings.DeviceName = old.GetString("name", Build.Model) ?? "Celular";
        var legacy = old.GetString("theme", null);
        var mode = old.GetString("themeMode", legacy == "light" ? "light" : "dark");
        var color = old.GetString("colorTheme", legacy switch { "ocean" => "ciano", "violet" => "violeta", _ => null });
        settings.Theme = mode == "light" ? MobileThemes.Light : color switch { "ciano" => MobileThemes.Ocean, "violeta" => MobileThemes.Violet, _ => MobileThemes.Dark };
        if (ColorThemes.Find(color) is { } accent && color is not ("menta" or "ciano" or "violeta")) settings.Accent = accent.Id;
        if (old.GetString("host", null) is { Length: > 0 } host)
            Core.Computers.Remember(host, int.TryParse(old.GetString("port", null), out var port) ? port : settings.ControlPort, "", used: false);
        foreach (var (key, value) in GetSharedPreferences("hostkeys", FileCreationMode.Private)!.All!)
            if (value?.ToString() is { Length: > 0 } text)
                try { Core.HostKeys.Pin(key, Convert.FromBase64String(text)); } catch (FormatException) { }
        Core.Save();
    }

    private sealed class NetworkWatcher(Action changed) : ConnectivityManager.NetworkCallback
    {
        public override void OnAvailable(Network network) => changed();
        public override void OnLost(Network network) => changed();
        public override void OnLinkPropertiesChanged(Network network, LinkProperties linkProperties) => changed();
    }
}

/// <summary>Cifra as chaves e senhas com uma chave AES que nunca sai do Android Keystore.</summary>
public sealed class KeystoreProtector : ISecretProtector
{
    private const string Alias = "screenflow.secrets";
    public string Scheme => "keystore";

    private static IKey Key()
    {
        var store = KeyStore.GetInstance("AndroidKeyStore")!;
        store.Load(null);
        if (store.GetKey(Alias, null) is { } existing) return existing;
        var generator = KeyGenerator.GetInstance(KeyProperties.KeyAlgorithmAes, "AndroidKeyStore")!;
        generator.Init(new KeyGenParameterSpec.Builder(Alias, KeyStorePurpose.Encrypt | KeyStorePurpose.Decrypt)
            .SetBlockModes(KeyProperties.BlockModeGcm)!.SetEncryptionPaddings(KeyProperties.EncryptionPaddingNone)!.SetKeySize(256)!.Build());
        return generator.GenerateKey()!;
    }

    public byte[] Protect(byte[] data)
    {
        var cipher = Cipher.GetInstance("AES/GCM/NoPadding")!;
        cipher.Init(Javax.Crypto.CipherMode.EncryptMode, Key());
        return [.. cipher.GetIV()!, .. cipher.DoFinal(data)!];
    }

    public byte[] Unprotect(byte[] data)
    {
        var cipher = Cipher.GetInstance("AES/GCM/NoPadding")!;
        cipher.Init(Javax.Crypto.CipherMode.DecryptMode, Key(), new GCMParameterSpec(128, data, 0, 12));
        return cipher.DoFinal(data, 12, data.Length - 12)!;
    }
}

/// <summary>Troca o ícone da gaveta: liga o atalho do tema novo antes de desligar os outros (nunca fica sem ou com dois).</summary>
public static class LauncherIcon
{
    public static void Apply(Context context)
    {
        var app = ScreenFlowApp.Instance;
        var night = (context.Resources!.Configuration!.UiMode & Android.Content.Res.UiMode.NightMask) == Android.Content.Res.UiMode.NightYes;
        var wanted = MobileThemes.IconAlias(MobileThemes.Effective(app.Core.Settings.Theme, night), app.Core.Settings.Accent);
        var manager = context.PackageManager!;
        foreach (var alias in MobileThemes.IconAliases.OrderByDescending(a => a == wanted))
        {
            var component = new ComponentName(context.PackageName!, "com.morfy3d.screenflow." + alias);
            var state = alias == wanted ? ComponentEnabledState.Enabled : ComponentEnabledState.Disabled;
            var current = manager.GetComponentEnabledSetting(component);
            if (current == state || (current == ComponentEnabledState.Default && state == ComponentEnabledState.Enabled == (alias == "IconDark"))) continue;
            try { manager.SetComponentEnabledSetting(component, state, ComponentEnableOption.DontKillApp); }
            catch (Java.Lang.Exception exception) { Log.Warn($"Ícone do app: {exception.Message}"); }
        }
    }
}
