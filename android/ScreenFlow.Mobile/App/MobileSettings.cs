using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using ScreenFlow.Core;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Presence;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Mobile;

/// <summary>Um computador que a pessoa abriu ou guardou.</summary>
public sealed class SavedComputer
{
    public string Host { get; set; } = "";
    public int Port { get; set; } = AppInfo.DefaultControlPort;
    public string Name { get; set; } = "";
    /// <summary>O nome que a pessoa deu (vale mais que o do PC).</summary>
    public string? Alias { get; set; }
    public bool Favorite { get; set; }
    public DateTimeOffset? LastUsed { get; set; }
    [JsonIgnore] public string Title => Alias is { Length: > 0 } alias ? alias : Name.Length > 0 ? Name : Host;
    [JsonIgnore] public string Key => HostKeyPins.Key(Host, Port);
}

public enum TouchControl { Touchpad, Direct }

/// <summary>As chaves deste aparelho. Só existem no arquivo cifradas por uma chave do Android Keystore.</summary>
public sealed class DeviceSecrets
{
    public byte[]? Identity { get; set; }
    public byte[]? Signing { get; set; }
    public byte[]? History { get; set; }
    public byte[]? Files { get; set; }
    public byte[]? Notifications { get; set; }
    public string? Pin { get; set; }
    public string? ServerPassword { get; set; }
    public string? PrivateRoomCode { get; set; }
}

public sealed class MobileSettings
{
    public string InstanceId { get; set; } = Guid.NewGuid().ToString("N");
    public string DeviceName { get; set; } = "Celular";
    public string? AvatarId { get; set; }
    /// <summary>Como a foto de perfil foi enquadrada (ver <see cref="PhotoFrame.Save"/>), para ajustar de novo.</summary>
    public double[]? AvatarFraming { get; set; }
    public UserStatus Status { get; set; } = UserStatus.Available;
    public string CustomStatus { get; set; } = "";

    // Aparência
    public string Theme { get; set; } = MobileThemes.Dark;
    public string? Accent { get; set; }

    // Vídeo (assistindo)
    public bool FillScreen { get; set; }
    public bool ShowMetrics { get; set; }
    public bool KeepScreenOn { get; set; } = true;
    public bool ShowCamera { get; set; } = true;
    public int MaxVideoHeight { get; set; } = 1080;

    // Vídeo (transmitindo)
    public string SendResolution { get; set; } = "720p";
    public int SendFps { get; set; } = 30;
    public int SendBitrateKbps { get; set; }
    public bool Adaptive { get; set; } = true;
    public bool PreferHevc { get; set; }

    // Áudio
    public double StreamVolume { get; set; } = 1;
    public double VoiceVolume { get; set; } = 1;
    public bool VoiceMuted { get; set; }
    public double MicGainDb { get; set; }
    public bool VoiceAutoGain { get; set; } = true;
    public bool VoiceLeveler { get; set; } = true;
    public double VoiceSensitivity { get; set; } = 0.6;
    public bool VoiceSounds { get; set; } = true;
    public bool SendDeviceAudio { get; set; } = true;
    public bool SendMicrophone { get; set; }
    public int MusicBitrateKbps { get; set; } = 256;
    public Dictionary<string, double> PeerVolumes { get; set; } = [];

    // Conexão
    public int MediaPort { get; set; } = AppInfo.DefaultMediaPort;
    public int ControlPort { get; set; } = AppInfo.DefaultControlPort;
    public int DiscoveryPort { get; set; } = AppInfo.DefaultDiscoveryPort;
    public int FilePort { get; set; } = AppInfo.DefaultFilePort;
    public List<SavedComputer> Computers { get; set; } = [];
    public string? ServerAddress { get; set; }
    /// <summary>Qual login de fábrica (<see cref="PresetLogin"/>) já foi aplicado.</summary>
    public string? PresetLoginMark { get; set; }
    public bool TransmitViaServer { get; set; } = true;
    public Dictionary<string, TrustedHostKey> TrustedHosts { get; set; } = [];

    // Quem assiste este aparelho
    public bool ApproveEachViewer { get; set; } = true;
    public int MaxViewers { get; set; } = 8;

    // Controle remoto
    public TouchControl ControlMode { get; set; } = TouchControl.Touchpad;
    public double PointerSpeed { get; set; } = 1.4;
    public double ScrollSpeed { get; set; } = 1;
    public bool NaturalScroll { get; set; } = true;
    public bool ControlHaptics { get; set; } = true;

    // Notificações
    public bool NotifyDirect { get; set; } = true;
    public bool NotifyChannels { get; set; } = true;
    public bool NotifyLive { get; set; } = true;
    public bool NotifyFriends { get; set; } = true;
    public bool NotifyPreview { get; set; } = true;
    public bool MessageSounds { get; set; } = true;
    public Dictionary<string, byte> ChannelNotifications { get; set; } = [];
    /// <summary>Continuar na sala com o app fechado, para receber mensagens e chamadas (serviço com aviso fixo).</summary>
    public bool StayConnected { get; set; }

    // Privacidade
    public bool CallsAcceptIncoming { get; set; } = true;
    public bool JoinLocalRoom { get; set; } = true;
    public Dictionary<string, string> Blocked { get; set; } = [];
    public bool PrivateRoomApprovedOnly { get; set; }
    public List<string> PrivateRoomApproved { get; set; } = [];
    public List<RoomChannel> MyChannels { get; set; } = [];
    public Guid? LastServer { get; set; }
    public Dictionary<string, string> LastChannels { get; set; } = [];

    // Aplicativo
    public bool CheckUpdates { get; set; } = true;
    public string? SkippedVersion { get; set; }
    public bool Welcomed { get; set; }

    [JsonIgnore] public DeviceSecrets Secrets { get; set; } = new();
    [JsonIgnore] public Guid Id => Guid.ParseExact(InstanceId, "N");
    [JsonIgnore] public NotificationPreferences Notices => new(NotifyDirect, NotifyChannels, NotifyLive, NotifyFriends, MessageSounds, true, true);

    public void Normalize()
    {
        if (!Guid.TryParseExact(InstanceId, "N", out var id) || id == Guid.Empty) InstanceId = Guid.NewGuid().ToString("N");
        DeviceName = RoomPacket.CleanName(DeviceName) is { Length: > 0 } name ? name : "Celular";
        if (!MobileThemes.Choices.Any(c => c.Id == Theme)) Theme = MobileThemes.Dark;
        StreamVolume = Unit(StreamVolume);
        VoiceVolume = Unit(VoiceVolume);
        VoiceSensitivity = Unit(VoiceSensitivity);
        PointerSpeed = Range(PointerSpeed, 0.4, 4, 1.4);
        ScrollSpeed = Range(ScrollSpeed, 0.25, 4, 1);
        MicGainDb = Range(MicGainDb, -12, 24, 0);
        if (SendFps is not (15 or 24 or 30 or 60)) SendFps = 30;
        if (MaxVideoHeight is not (720 or 1080 or 1440 or 2160)) MaxVideoHeight = 1080;
        if (SendResolution is not ("480p" or "720p" or "1080p")) SendResolution = "720p";
        SendBitrateKbps = SendBitrateKbps <= 0 ? 0 : Math.Clamp(SendBitrateKbps, 500, 30_000);
        MusicBitrateKbps = Math.Clamp(MusicBitrateKbps, 96, 320);
        MaxViewers = Math.Clamp(MaxViewers, 1, 20);
        MediaPort = Port(MediaPort, AppInfo.DefaultMediaPort);
        ControlPort = Port(ControlPort, AppInfo.DefaultControlPort);
        DiscoveryPort = Port(DiscoveryPort, AppInfo.DefaultDiscoveryPort);
        FilePort = Port(FilePort, AppInfo.DefaultFilePort);
        Computers = Computers.Where(c => !string.IsNullOrWhiteSpace(c.Host)).DistinctBy(c => c.Key).Take(200).ToList();
        ChannelNotifications = Core.Presence.ChannelNotifications.Normalize(ChannelNotifications);
        MyChannels = RoomChannels.Normalize(MyChannels);
    }

    private static double Unit(double value) => Range(value, 0, 1, 1);
    private static double Range(double value, double min, double max, double fallback) => double.IsFinite(value) ? Math.Clamp(value, min, max) : fallback;
    private static int Port(int value, int fallback) => value is >= 1024 and <= 65535 ? value : fallback;
}

/// <summary>Guarda as configurações num JSON (gravação atômica). As chaves e senhas vão num bloco só, cifrado.</summary>
public sealed class MobileSettingsStore
{
    private sealed class Document
    {
        public MobileSettings Settings { get; set; } = new();
        public string? Secrets { get; set; }
    }

    private static readonly JsonSerializerOptions Options = new() { WriteIndented = true, Converters = { new JsonStringEnumConverter() } };
    private readonly string _path;
    private readonly object _gate = new();
    private string? _protected;

    public MobileSettingsStore(string folder)
    {
        Directory.CreateDirectory(folder);
        _path = Path.Combine(folder, "settings.json");
        Current = Load();
    }

    public MobileSettings Current { get; }
    public bool IsNew { get; private set; }

    /// <summary>As chaves guardadas não abriram (restauradas de outro aparelho, por exemplo): este aparelho tem identidade nova.</summary>
    public bool SecretsLost { get; private set; }
    public event Action? Saved;

    private MobileSettings Load()
    {
        MobileSettings settings;
        try
        {
            if (!File.Exists(_path)) { IsNew = true; settings = new(); }
            else
            {
                var document = JsonSerializer.Deserialize<Document>(File.ReadAllText(_path), Options) ?? new();
                settings = document.Settings;
                if (document.Secrets is { } stored)
                {
                    if (SecretProtection.Unprotect(stored) is { } plain) { settings.Secrets = JsonSerializer.Deserialize<DeviceSecrets>(plain) ?? new(); _protected = stored; }
                    else { SecretsLost = true; File.Copy(_path, _path + ".sem-chave", true); }
                }
            }
        }
        catch (Exception exception) when (exception is IOException or JsonException or UnauthorizedAccessException)
        {
            Log.Warn($"As configurações não abriram ({exception.Message}): começando com o padrão; o arquivo antigo ficou ao lado.");
            try { File.Copy(_path, _path + ".ruim", true); } catch (IOException) { }
            settings = new();
        }
        settings.Normalize();
        var secrets = settings.Secrets;
        secrets.History ??= RandomNumberGenerator.GetBytes(32);
        secrets.Files ??= RandomNumberGenerator.GetBytes(32);
        secrets.Notifications ??= RandomNumberGenerator.GetBytes(32);
        return settings;
    }

    public void Save()
    {
        lock (_gate)
        {
            Current.Normalize();
            // O Keystore pode falhar por um instante: aí fica o bloco que já estava gravado, nunca um arquivo sem as chaves.
            _protected = SecretProtection.Protect(JsonSerializer.Serialize(Current.Secrets)) ?? _protected;
            var document = new Document { Settings = Current, Secrets = _protected };
            var temporary = _path + ".novo";
            File.WriteAllText(temporary, JsonSerializer.Serialize(document, Options));
            File.Move(temporary, _path, overwrite: true);
        }
        Saved?.Invoke();
    }
}
