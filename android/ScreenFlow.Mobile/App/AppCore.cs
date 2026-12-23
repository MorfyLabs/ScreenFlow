using System.Collections.Concurrent;
using System.Net;
using ScreenFlow.Core;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Network;
using ScreenFlow.Infrastructure.Room;

namespace ScreenFlow.Mobile;

/// <summary>O que mudou: cada tela só se redesenha com o que é dela.</summary>
[Flags]
public enum Topic
{
    None = 0, Settings = 1, Rooms = 2, Messages = 4, Typing = 8, Voice = 16, Direct = 32, Call = 64, Files = 128, Notices = 256, Computers = 512, Live = 1024, Player = 2048,
    All = 4095,
}

/// <summary>
/// O ScreenFlow do celular sem as telas: configurações, salas e servidores, mensagens, chamadas, arquivos, transmissão e player.
/// Tudo que muda estado roda numa fila só (a da interface, no Android), então nada aqui precisa de trava.
/// </summary>
public sealed class AppCore : IAsyncDisposable
{
    private readonly string _folder;
    private readonly Action<Action> _ui;
    private readonly RoomHub _hub;
    private readonly List<ChatRoom> _spaces = [];
    private readonly CancellationTokenSource _stop = new();
    private int _raised;
    private IPEndPoint? _serverControl;
    private (ChatRoom? Room, string? Channel, Guid? Peer) _reading;

    public AppCore(string folder, Action<Action> ui)
    {
        _folder = folder;
        _ui = ui;
        Directory.CreateDirectory(folder);
        Store = new MobileSettingsStore(folder);
        Signer = SpaceSigner.Import(Settings.Secrets.Signing) ?? SpaceSigner.Create();
        Settings.Secrets.Signing = Signer.Export();
        Blobs = new RoomBlobStore(Path.Combine(folder, "midia"));
        SpaceStore = new SpaceStore(Path.Combine(folder, "servers.json"));
        HostKeys = new KeyPins(this);
        Notices = new NoticeCenter(this);
        Direct = new DirectCenter(this);
        Calls = new CallCenter(this);
        Files = new FileCenter(this);
        Live = new LiveCenter(this);
        Computers = new ComputerFinder(this);
        Store.Save();
        _hub = new RoomHub(Settings.DiscoveryPort);
        Local = new ChatRoom(this, null);
        foreach (var space in SpaceStore.Spaces) _spaces.Add(new ChatRoom(this, space));
    }

    public MobileSettingsStore Store { get; }
    public MobileSettings Settings => Store.Current;
    public Guid Self => Settings.Id;
    public SpaceSigner Signer { get; }
    public RoomBlobStore Blobs { get; }
    public SpaceStore SpaceStore { get; }
    public IHostKeyStore HostKeys { get; }
    public NoticeCenter Notices { get; }
    public DirectCenter Direct { get; }
    public CallCenter Calls { get; }
    public FileCenter Files { get; }
    public LiveCenter Live { get; }
    public ComputerFinder Computers { get; }

    /// <summary>A sala da rede (ou a do servidor ScreenFlow).</summary>
    public ChatRoom Local { get; }
    public IReadOnlyList<ChatRoom> Spaces => _spaces;
    public IEnumerable<ChatRoom> Rooms => _spaces.Prepend(Local);

    /// <summary>
    /// O que aparece na lista de servidores e conta mensagens não lidas: os servidores (só quem recebeu o convite os tem) e
    /// a sala da rede apenas quando é uma sala privada com código. A sala da rede aberta, com o chat "geral" de todo mundo,
    /// não é mais mostrada: a conversa é direta com os amigos. Ela continua ligada por baixo (presença, computadores,
    /// mensagens diretas e chamadas), e nada é apagado no servidor.
    /// </summary>
    public IEnumerable<ChatRoom> VisibleRooms => PrivateRoom is null ? _spaces : _spaces.Prepend(Local);
    public PlayerController? Player { get; private set; }
    public bool Started { get; private set; }

    /// <summary>A porta da sala está ocupada ou a rede recusou (o motivo).</summary>
    public string? NetworkProblem => _hub.Error;

    /// <summary>Junta as mudanças de um instante num aviso só, na fila da interface.</summary>
    public event Action<Topic>? Changed;

    /// <summary>Uma frase curta para a pessoa (toast).</summary>
    public event Action<string>? Said;

    public string Folder(string name) => Path.Combine(_folder, name);
    internal void Post(Action action) => _ui(() => { if (!_stop.IsCancellationRequested) action(); });
    internal void Tell(string text) => Said?.Invoke(text);

    internal void Raise(Topic topic)
    {
        if (Interlocked.Or(ref _raised, (int)topic) != 0) return;
        _ui(() => Changed?.Invoke((Topic)Interlocked.Exchange(ref _raised, 0)));
    }

    public void Save()
    {
        try { Store.Save(); } catch (Exception exception) when (exception is IOException or UnauthorizedAccessException) { Tell("Não deu para guardar a mudança: " + exception.Message); }
    }

    internal void SaveSpaces()
    {
        try { SpaceStore.Save(); } catch (IOException exception) { Log.Warn($"Servidores: {exception.Message}"); }
    }

    // ───────────────────────── Ligar e desligar ─────────────────────────

    /// <summary>Entra nas salas. Chamado com o app aberto (ou com "Continuar conectado").</summary>
    public void Start()
    {
        if (Started) return;
        Started = true;
        _hub.Start();
        Files.Start();
        if (_hub.Error is { } error) Tell(error);
        if (Settings.JoinLocalRoom || Settings.ServerAddress is not null) Local.Start(_hub);
        foreach (var space in _spaces) space.Start(_hub);
        if (Settings.ServerAddress is not null) _ = ResolveServerAsync();
        _ = TickAsync();
    }

    private async Task TickAsync()
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        try
        {
            while (await timer.WaitForNextTickAsync(_stop.Token).ConfigureAwait(false))
                Post(() =>
                {
                    var now = DateTimeOffset.UtcNow;
                    try { Direct.Tick(now); Calls.Tick(now); Computers.Tick(); }
                    catch (Exception exception) { Log.Error("Tarefa periódica", exception); }
                });
        }
        catch (OperationCanceledException) { }
    }

    /// <summary>A rede do celular mudou (Wi‑Fi, dados, VPN): refaz os endereços e chama todo mundo de novo.</summary>
    public void NetworkChanged()
    {
        if (!Started) return;
        foreach (var room in Rooms) room.Reconnect();
        Computers.Rescan();
        Raise(Topic.Rooms | Topic.Computers);
    }

    public async ValueTask DisposeAsync()
    {
        await ClosePlayerAsync();
        await Live.StopAsync();
        _stop.Cancel();
        foreach (var room in Rooms.ToList()) await room.StopAsync();
        _hub.Dispose();
        Files.Dispose();
        Computers.Dispose();
        Direct.Save();
        Notices.Dispose();
        Save();
    }

    // ───────────────────────── O que os outros veem ─────────────────────────

    internal RoomLocalState LocalState(ChatRoom room)
    {
        var avatar = Settings.AvatarId is { } id && Blobs.SizeOf(id) is { } size ? new RoomBlobRef(id, size) : null;
        var state = new RoomLocalState(Settings.DeviceName, Avatar: avatar, Status: Settings.Status, Watching: Player is not null,
            CustomStatus: Settings.CustomStatus.Length > 0 ? Settings.CustomStatus : null);
        return Live.Describe(state, room);
    }

    public void Announce()
    {
        foreach (var room in Rooms) room.UpdateLocal();
        Raise(Topic.Rooms | Topic.Live);
    }

    public void SetProfile(string name, string customStatus, UserStatus status)
    {
        Settings.DeviceName = name;
        Settings.CustomStatus = customStatus.Trim();
        Settings.Status = status;
        Save();
        Announce();
    }

    public void SetAvatar(PreparedImage? image)
    {
        Settings.AvatarId = image is null ? null : Blobs.Put(image.Data);
        Save();
        Announce();
    }

    public string? NameOf(Guid id) => Rooms.Select(r => r.NameOf(id)).FirstOrDefault(n => n is not null);

    internal IReadOnlyList<IPAddress> AddressesOf(Guid person)
        => Rooms.Select(r => r.Room?.AddressOf(person)).OfType<IPAddress>().Distinct().ToList();

    public void Block(Guid person, string name, bool blocked)
    {
        if (blocked) Settings.Blocked[person.ToString("N")] = name; else Settings.Blocked.Remove(person.ToString("N"));
        foreach (var room in Rooms) room.Room?.SetBlocked(person, blocked);
        Save();
        Raise(Topic.Rooms);
    }

    public void SetPeerVolume(Guid person, double volume)
    {
        Settings.PeerVolumes[person.ToString("N")] = Math.Clamp(volume, 0, 2);
        foreach (var room in Rooms) room.Room?.SetPeerVolume(person, (float)volume);
        Save();
        Raise(Topic.Voice);
    }

    /// <summary>Volume, microfone e ajustes da voz valem na hora.</summary>
    public void ApplyVoiceSettings()
    {
        foreach (var room in Rooms)
            if (room.Room is { } r)
            {
                r.Volume = (float)Settings.VoiceVolume;
                r.MicGainDb = Settings.MicGainDb;
                r.Sensitivity = Settings.VoiceSensitivity;
                r.AutoGain = Settings.VoiceAutoGain;
                r.Leveler = Settings.VoiceLeveler;
                r.SoundsEnabled = Settings.VoiceSounds;
            }
        Save();
    }

    // ───────────────────────── O que está na tela ─────────────────────────

    /// <summary>A tela avisa qual conversa está aberta: ela não conta como não lida nem avisa.</summary>
    public void Reading(ChatRoom? room = null, Guid? peer = null)
    {
        _reading = (room, room?.Channel, peer);
        room?.MarkRead();
        if (peer is { } id) Direct.MarkRead(id);
    }

    internal bool IsReading(ChatRoom room, string channel) => _reading.Room == room && RoomChannels.SameName(room.Channel, channel);
    internal bool IsReading(Guid peer) => _reading.Peer == peer;
    public int Unread => VisibleRooms.Sum(r => r.Unread) + Direct.Unread;
    internal void OnBlob(string id) => Raise(Topic.Messages | Topic.Direct | Topic.Rooms);

    private readonly Dictionary<Guid, DateTimeOffset> _wentLive = [];

    internal void OnPersonLive(ChatRoom room, RoomPeer peer)
    {
        Raise(Topic.Computers);
        var now = DateTimeOffset.UtcNow;
        // A mesma pessoa pode estar em várias salas: avisa uma vez.
        if (_wentLive.TryGetValue(peer.Id, out var at) && now - at < TimeSpan.FromMinutes(2)) return;
        _wentLive[peer.Id] = now;
        Notices.Live(room, peer.Id, peer.Presence.Name, peer.Presence.LiveSummary);
    }

    // ───────────────────────── Voz: uma sala de cada vez ─────────────────────────

    public ChatRoom? VoiceRoom => Rooms.FirstOrDefault(r => r.InVoice);

    public async Task<string?> JoinVoiceAsync(ChatRoom room, string? channel)
    {
        try
        {
            if (VoiceRoom is { } current && current != room) await current.LeaveVoiceAsync();
            if (room.InVoice) room.Room!.MoveVoice(channel); else room.JoinVoice(channel);
            Raise(Topic.Voice | Topic.Rooms);
            return null;
        }
        catch (Exception exception)
        {
            Log.Warn($"Voz: {exception.Message}");
            return exception.Message;
        }
    }

    public async Task LeaveVoiceAsync()
    {
        if (VoiceRoom is { } room) await room.LeaveVoiceAsync();
        Raise(Topic.Voice | Topic.Rooms);
    }

    public bool Muted => Settings.VoiceMuted;

    public void SetMuted(bool muted)
    {
        Settings.VoiceMuted = muted;
        foreach (var room in Rooms) room.Room?.SetMuted(muted);
        Save();
        Raise(Topic.Voice | Topic.Call);
    }

    public void SetDeafened(bool deafened)
    {
        VoiceRoom?.Room?.SetDeafened(deafened);
        Raise(Topic.Voice | Topic.Call);
    }

    // ───────────────────────── Servidores por convite ─────────────────────────

    public (ChatRoom? Room, string? Problem) CreateSpace(string name)
    {
        var invite = SpaceInvite.Create(name);
        var (room, problem) = Add(new RoomSpace { Name = invite.Name, Secret = invite.Secret, KeySource = SpaceKeySource.Invite });
        room?.ClaimOwnership();
        return (room, problem);
    }

    public (ChatRoom? Room, string? Problem) JoinSpace(string code)
    {
        if (!SpaceInvite.TryParse(code, out var invite)) return (null, "O convite não abriu: confira se ele foi copiado inteiro.");
        var space = new RoomSpace { Name = invite.Name, Secret = invite.Secret, KeySource = SpaceKeySource.Invite };
        if (invite.Owner is { } owner) space.Governance = new SpaceGovernanceData { ExpectedOwner = owner.ToString() };
        return Add(space);
    }

    /// <summary>O servidor de quem digita o mesmo nome e a mesma senha da rede (como no PC). A conta da chave demora: roda fora da tela.</summary>
    public async Task<(ChatRoom? Room, string? Problem)> JoinNetworkAsync(string network, string password)
    {
        byte[] secret;
        try { secret = await Task.Run(() => SpaceKeys.FromNetwork(network, password)); }
        catch (ArgumentException exception) { return (null, exception.Message.Split(" (Parameter")[0]); }
        return Add(new RoomSpace { Name = SpaceKeys.CleanNetworkName(network), NetworkName = SpaceKeys.CleanNetworkName(network), Secret = secret, KeySource = SpaceKeySource.Network });
    }

    private (ChatRoom?, string?) Add(RoomSpace space)
    {
        space.HistoryKey = System.Security.Cryptography.RandomNumberGenerator.GetBytes(32);
        space.Color = SpaceStore.Spaces.Count % 6;
        if (SpaceStore.Add(space) is { } problem) return (_spaces.FirstOrDefault(s => s.Space!.Tag == space.Tag), problem);
        var room = new ChatRoom(this, space);
        _spaces.Add(room);
        if (Started) room.Start(_hub);
        Raise(Topic.Rooms);
        return (room, null);
    }

    public async Task RemoveSpaceAsync(ChatRoom room)
    {
        if (room.Space is not { } space) return;
        _spaces.Remove(room);
        await room.StopAsync();
        room.ClearHistory();
        SpaceStore.Remove(space.Id);
        Raise(Topic.Rooms);
    }

    public async Task SetConnectedAsync(ChatRoom room, bool connected)
    {
        if (room.Space is not { } space) return;
        space.Connected = connected;
        SaveSpaces();
        if (connected) room.Start(_hub); else await room.StopAsync();
    }

    public void AddPeer(ChatRoom room, string address)
    {
        if (room.Space is { } space && RoomSpace.CleanPeer(address) is { } clean && !space.ManualPeers.Contains(clean)) { space.ManualPeers.Add(clean); SaveSpaces(); }
        if (IPAddress.TryParse(address, out var ip)) room.AddPeer(ip);
    }

    public async Task SetLocalRoomAsync(bool on)
    {
        Settings.JoinLocalRoom = on;
        Save();
        if (!Started) return;
        if (on || Settings.ServerAddress is not null) Local.Start(_hub); else await Local.StopAsync();
    }

    // ───────────────────────── Sala privada (código SF1-) ─────────────────────────

    public RoomInvite? PrivateRoom => RoomInvite.TryParse(Settings.Secrets.PrivateRoomCode, out var invite) ? invite : null;

    public void UsePrivateRoom(RoomInvite? invite)
    {
        Settings.Secrets.PrivateRoomCode = invite?.ToCode();
        Settings.PrivateRoomApproved = [];
        Save();
        Local.Room?.UsePrivateRoom(invite, Settings.PrivateRoomApprovedOnly && invite?.Owner == Self, []);
        Raise(Topic.Rooms);
    }

    public RoomInvite CreatePrivateRoom() { var invite = RoomInvite.Create(Self); UsePrivateRoom(invite); return invite; }

    // ───────────────────────── Servidor ScreenFlow ─────────────────────────

    /// <summary>O endereço da sala (UDP) do servidor, depois de achado.</summary>
    internal IPEndPoint? ServerRoom => _serverControl is { } control ? new IPEndPoint(control.Address, control.Port + 2) : null;
    public IPEndPoint? ServerControl => _serverControl;
    public string? ServerProblem { get; private set; }

    public async Task<string?> SetServerAsync(string? address, string? password)
    {
        if (string.IsNullOrWhiteSpace(address))
        {
            Settings.ServerAddress = null;
            Settings.Secrets.ServerPassword = null;
            _serverControl = null;
            ServerProblem = null;
            Save();
            Local.ApplyServer(null, null);
            if (!Settings.JoinLocalRoom) await Local.StopAsync();
            Raise(Topic.Rooms);
            return null;
        }
        if (!LocalNetworks.TrySplitHostPort(address, AppInfo.DefaultServerControlPort, out var host, out var port)) return "Escreva o endereço como 100.64.0.10 ou servidor.exemplo:47810.";
        Settings.ServerAddress = port == AppInfo.DefaultServerControlPort ? host : $"{host}:{port}";
        Settings.Secrets.ServerPassword = string.IsNullOrEmpty(password) ? null : password;
        Save();
        if (Started) Local.Start(_hub);
        return await ResolveServerAsync();
    }

    /// <summary>
    /// O login da VPS que vem no APK: entra sozinho quando não há servidor configurado ou quando o login de fábrica mudou.
    /// Quem trocar de servidor nas configurações fica com o que escolheu até um APK trazer outro login.
    /// </summary>
    public async Task ApplyPresetLoginAsync(byte[] data)
    {
        if (PresetLogin.Open(data) is not { } login) return;
        var mark = PresetLogin.Mark(login.Server, login.Password);
        if (Settings.ServerAddress is not null && Settings.PresetLoginMark == mark) return;
        Settings.PresetLoginMark = mark;
        await SetServerAsync(login.Server, login.Password);
    }

    private async Task<string?> ResolveServerAsync()
    {
        if (!LocalNetworks.TrySplitHostPort(Settings.ServerAddress, AppInfo.DefaultServerControlPort, out var host, out var port)) return ServerProblem = "O endereço do servidor não é válido.";
        IPAddress? found = null;
        try { found = await LocalNetworks.ResolveAsync(host, _stop.Token); } catch (Exception exception) { Log.Debug($"Servidor: {exception.Message}"); }
        ServerProblem = found is null ? $"O endereço {host} não foi achado. Confira a rede ou a VPN." : null;
        Post(() =>
        {
            _serverControl = found is null ? null : new IPEndPoint(found, port);
            Local.ApplyServer(ServerRoom, Settings.Secrets.ServerPassword);
            Raise(Topic.Rooms);
        });
        return ServerProblem;
    }

    // ───────────────────────── Player ─────────────────────────

    public async Task<PlayerController> WatchAsync(WatchTarget target)
    {
        await ClosePlayerAsync();
        var player = new PlayerController(this, target);
        Player = player;
        if (!target.ViaServer) Computers.Remember(target.Host, target.Port, target.Name);
        Announce();
        Raise(Topic.Player);
        return player;
    }

    public async Task ClosePlayerAsync()
    {
        if (Player is not { } player) return;
        Player = null;
        await player.DisposeAsync();
        Announce();
        Raise(Topic.Player);
    }

    /// <summary>As chaves dos computadores que este aparelho já conhece: uma chave trocada para a conexão antes do PIN.</summary>
    private sealed class KeyPins(AppCore app) : IHostKeyStore
    {
        private readonly object _gate = new();
        public byte[]? Find(string key)
        {
            lock (_gate) return app.Settings.TrustedHosts.TryGetValue(key, out var known) ? SpaceSigner.DecodePublicKey(known.Key) : null;
        }

        public void Pin(string key, byte[] publicKey)
        {
            lock (_gate)
            {
                // Troca o dicionário inteiro: outra thread pode estar gravando o JSON.
                app.Settings.TrustedHosts = new Dictionary<string, TrustedHostKey>(app.Settings.TrustedHosts) { [key] = new(Convert.ToBase64String(publicKey), DateTimeOffset.UtcNow) };
            }
            app.Post(app.Save);
        }
    }

    public void ForgetHostKeys()
    {
        Settings.TrustedHosts = [];
        Save();
    }
}
