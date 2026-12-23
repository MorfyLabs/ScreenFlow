using System.Net;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Presence;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Network;
using ScreenFlow.Infrastructure.Room;

namespace ScreenFlow.Mobile;

/// <summary>Uma imagem pronta para o chat (já reduzida, sem os dados da câmera).</summary>
public sealed record PreparedImage(byte[] Data, int Width, int Height);

public sealed record ChannelView(string Key, string Name, string Title, bool CanDelete, int Unread, ChannelNotifyMode Notify);

public sealed record PersonView(Guid Id, string Name, bool Me, UserStatus Status, string Detail, string? VoiceChannel, bool Speaking, bool Muted, bool Deafened,
    bool Live, string? AvatarId, bool IsServer, double? PingMs, int? Color);

/// <summary>
/// Uma sala aberta no celular: a sala da rede (ou do servidor ScreenFlow) e cada servidor por convite. Fala o mesmo protocolo
/// do PC pela <see cref="NetworkRoom"/>; aqui ficam os canais, as mensagens não lidas e o histórico.
/// </summary>
public sealed class ChatRoom
{
    private const int ChannelCapacity = 600;
    private readonly AppCore _app;
    private readonly Dictionary<string, List<RoomChatMessage>> _messages = [];
    private readonly Dictionary<string, string> _names = [];
    private readonly Dictionary<string, int> _unread = [];
    private readonly HashSet<(Guid, ulong)> _shown = [];
    private readonly HashSet<string> _failedBlobs = [];
    private readonly Dictionary<string, DateTimeOffset> _iconAsked = [];
    private NetworkRoom? _room;
    private SpaceChannelTable? _table;
    private SpaceGovernance? _governance;
    private SpaceMemberDirectory? _members;
    private EncryptedHistory<RoomChatMessage>? _history;
    private DateTimeOffset _joinedAt;

    internal ChatRoom(AppCore app, RoomSpace? space)
    {
        _app = app;
        Space = space;
        Channel = app.Settings.LastChannels.GetValueOrDefault(Key) ?? (space is null ? RoomChannels.DefaultTextName : "");
    }

    /// <summary>O servidor por convite; null na sala da rede.</summary>
    public RoomSpace? Space { get; }
    public bool IsSpace => Space is not null;
    public string Key => Space?.Id.ToString("N") ?? "rede";
    public NetworkRoom? Room => _room;
    public bool Running => _room is { IsRunning: true };
    public string? Problem => _room?.Error;
    public SpaceGovernanceState Rules => _governance?.State ?? SpaceGovernanceState.Unowned;
    public string Title => Space is { } space ? Rules.Profile?.Name is { Length: > 0 } name ? name : space.Name
        : _room?.ServerStatus?.Name is { Length: > 0 } server ? server : "Sala da rede";
    public string? IconId => Rules.Profile?.Icon?.Id;
    public bool ViaServer => _room is { ViaServer: true };
    public RoomServerStatus? ServerStatus => _room?.ServerStatus;

    /// <summary>O canal de texto aberto (vazio: um servidor sem canal de texto).</summary>
    public string Channel { get; private set; }
    public int Unread => _unread.Values.Sum();
    public int Online => (_room?.Peers.Count(p => !p.Presence.IsServer) ?? 0) + (Running ? 1 : 0);
    public bool InVoice => _room is { InVoice: true };
    public string? VoiceChannel => _room?.VoiceChannel;
    public string? VoiceTitle => VoiceChannel is { } channel ? VoiceName(channel) : null;

    // ───────────────────────── Ciclo de vida ─────────────────────────

    internal void Start(RoomHub hub)
    {
        if (_room is not null || Space is { Connected: false } or { Secret: null }) return;
        var settings = _app.Settings;
        if (Space is { Secret: { } secret } own)
        {
            _table = new SpaceChannelTable(own.Channels);
            _members = new SpaceMemberDirectory(own.Members);
            _governance = new SpaceGovernance(RoomKeys.Tag(secret), own.Governance) { PollProofValidator = KickPolls.CreateValidator(RoomKeys.Tag(secret)) };
            _governance.Changed += () => _app.Post(OnGovernanceChanged);
        }
        var room = new NetworkRoom(_app.Self, settings.DiscoveryPort, _app.LocalState(this), hub)
        {
            Sensitivity = settings.VoiceSensitivity,
            MicGainDb = settings.MicGainDb,
            AutoGain = settings.VoiceAutoGain,
            Leveler = settings.VoiceLeveler,
            SoundsEnabled = settings.VoiceSounds,
            Volume = (float)settings.VoiceVolume,
            BlobSource = _app.Blobs.Get,
            HasBlob = _app.Blobs.Has,
            CreatedChannels = IsSpace ? [] : settings.MyChannels,
            SpaceChannels = _table,
            BroadcastTargets = Broadcasts,
            IdentityKey = _app.Direct.PublicKey,
            Governance = _governance,
            SigningKey = _app.Signer.PublicKeyText,
            ControlSigner = _app.Signer,
            KnownMemberKey = IsSpace ? SigningKeyOf : null,
            PollSigner = IsSpace ? _app.Signer : null,
            SpaceTag = Space?.Tag,
        };
        room.VoiceSpeakerAllowed = sender => !StageRules.IsStage(VoiceName(room.VoiceChannel)) || StageRules.CanSpeak(room.Governance?.State, sender)
            || (room.VoiceChannel is { } stage && room.Stage.IsGranted(sender, stage, DateTimeOffset.UtcNow));
        foreach (var (id, volume) in settings.PeerVolumes) if (Guid.TryParseExact(id, "N", out var peer)) room.SetPeerVolume(peer, (float)volume);
        foreach (var id in settings.Blocked.Keys) if (Guid.TryParseExact(id, "N", out var peer)) room.SetBlocked(peer, true);
        room.SetMuted(settings.VoiceMuted);
        if (Space is { Secret: { } key })
        {
            room.UseSpaceKey(key);
            room.SpaceChannelsChanged += () => _app.Post(OnSpaceChannels);
        }
        else
        {
            if (RoomInvite.TryParse(settings.Secrets.PrivateRoomCode, out var invite))
                room.UsePrivateRoom(invite, settings.PrivateRoomApprovedOnly, settings.PrivateRoomApproved.Select(a => Guid.TryParseExact(a, "N", out var id) ? id : Guid.Empty).Where(id => id != Guid.Empty).ToList());
            room.KeyChanged += next => _app.Post(() => { settings.Secrets.PrivateRoomCode = next.ToCode(); _app.Save(); _app.Raise(Topic.Rooms); });
            room.PendingChanged += () => _app.Raise(Topic.Rooms);
        }
        room.PeersChanged += () => _app.Post(OnPeers);
        room.VoiceChanged += () => _app.Raise(Topic.Voice);
        room.MessageReceived += message => _app.Post(() => OnMessage(message));
        room.MessageDeleted += (author, id) => _app.Post(() => OnDeleted(author, id));
        room.ReactionsChanged += (_, _) => _app.Raise(Topic.Messages);
        room.TypingChanged += () => _app.Raise(Topic.Typing);
        room.BlobReceived += (id, data) => { if (_app.Blobs.Save(id, data)) _app.Post(() => { _failedBlobs.Remove(id); _app.OnBlob(id); }); };
        room.BlobFailed += id => _app.Post(() => { _failedBlobs.Add(id); _app.Raise(Topic.Messages); });
        room.DirectReceived += packet => _app.Post(() => _app.Direct.Receive(this, packet));
        room.PeerWentLive += peer => _app.Post(() => _app.OnPersonLive(this, peer));
        room.HostsChanged += () => _app.Raise(Topic.Computers);
        room.ServerChanged += () => { _app.Raise(Topic.Rooms); _app.Raise(Topic.Computers); };
        _room = room;
        _joinedAt = DateTimeOffset.UtcNow;
        LoadHistory(room);
        room.Start();
        foreach (var peer in ManualPeers()) room.AddManualPeer(peer.Address, peer.Port);
        if (!IsSpace) ApplyServer(_app.ServerRoom, settings.Secrets.ServerPassword);
        EnsureChannel();
        _app.Raise(Topic.Rooms);
    }

    internal async Task StopAsync()
    {
        var room = _room;
        _room = null;
        SaveSpace();
        if (room is not null) await room.DisposeAsync().ConfigureAwait(false);
        _app.Raise(Topic.Rooms);
    }

    internal void Reconnect() => _room?.Reconnect();
    internal void ApplyServer(IPEndPoint? server, string? password) => _room?.UseServer(server, password);
    internal void UpdateLocal() => _room?.UpdateLocal(_app.LocalState(this));

    /// <summary>Todas as redes do celular (Wi‑Fi, Tailscale, Radmin), nunca a da operadora: só elas recebem a presença.</summary>
    private IReadOnlyList<IPAddress> Broadcasts()
    {
        try
        {
            return RadminNetwork.GetIPv4Adapters().Where(a => a.IsUp && a.Kind != NetworkKind.Other && !ComputerFinder.IsMobileData(a.Name)).Select(a => a.Broadcast).Distinct().ToArray();
        }
        catch (Exception exception) { Log.Debug($"Redes da sala: {exception.Message}"); return []; }
    }

    /// <summary>O Tailscale não repassa broadcast: os computadores guardados e os endereços do servidor são chamados direto.</summary>
    internal IEnumerable<IPEndPoint> ManualPeers()
    {
        foreach (var computer in _app.Settings.Computers)
            if (IPAddress.TryParse(computer.Host, out var address) && LocalNetworks.Classify(null, null, address) != NetworkKind.Other) yield return new IPEndPoint(address, _app.Settings.DiscoveryPort);
        foreach (var text in Space?.ManualPeers ?? [])
            if (RoomSpace.CleanPeer(text) is { } clean && IPEndPoint.TryParse(clean, out var peer)) yield return new IPEndPoint(peer.Address, peer.Port > 0 ? peer.Port : _app.Settings.DiscoveryPort);
    }

    internal void AddPeer(IPAddress address) => _room?.AddManualPeer(address, _app.Settings.DiscoveryPort);

    private void LoadHistory(NetworkRoom room)
    {
        try
        {
            var key = _app.Settings.Secrets.History!;
            if (Space is { } space)
            {
                if (space.HistoryKey is null) { space.HistoryKey = System.Security.Cryptography.RandomNumberGenerator.GetBytes(32); _app.SaveSpaces(); }
                key = space.HistoryKey;
            }
            Directory.CreateDirectory(_app.Folder("salas"));
            _history = new EncryptedHistory<RoomChatMessage>(Path.Combine(_app.Folder("salas"), Key + ".history"), key);
            var stored = _history.Load(ChatHistory.Capacity);
            if (IsSpace) room.Preload(stored);
            foreach (var message in stored) Add(message);
        }
        catch (Exception exception) { Log.Warn($"O histórico da sala não abriu: {exception.Message}"); }
    }

    public void ClearHistory()
    {
        try { _history?.Delete(); } catch (IOException exception) { Log.Warn($"Histórico: {exception.Message}"); }
        _messages.Clear();
        _unread.Clear();
        _app.Raise(Topic.Messages);
        _app.Raise(Topic.Rooms);
    }

    // ───────────────────────── Canais ─────────────────────────

    public IReadOnlyList<ChannelView> TextChannels => Channels(RoomChannelKind.Text);
    public IReadOnlyList<ChannelView> VoiceChannels => Channels(RoomChannelKind.Voice);

    private IReadOnlyList<ChannelView> Channels(RoomChannelKind kind)
    {
        if (_table is { } table)
            return table.Visible(kind).Where(c => kind == RoomChannelKind.Voice || !c.IsDefault).Select(c => View(c.IsDefault ? RoomChannels.DefaultVoiceName : c.Id, c.Name, !c.IsDefault)).ToList();
        IReadOnlyList<RoomChannel> mine = ViaServer ? _room!.ServerChannels : _app.Settings.MyChannels;
        var created = mine.Concat(ViaServer ? [] : _room?.Peers.SelectMany(p => p.Presence.CreatedChannels) ?? []).ToList();
        if (kind == RoomChannelKind.Text) created.AddRange(_names.Where(n => _messages.ContainsKey(n.Key)).Select(n => new RoomChannel(kind, n.Value)));
        return RoomChannels.Merge(kind, created).Select(c => View(c.Name, c.Name, mine.Any(m => m.Same(c)))).ToList();

        ChannelView View(string name, string title, bool canDelete)
        {
            var key = RoomChannels.Key(name);
            return new(key, name, title, canDelete, kind == RoomChannelKind.Text ? _unread.GetValueOrDefault(key) : 0, NotifyMode(name));
        }
    }

    public string VoiceName(string? channel) => channel is not null && Core.Room.CallChannels.IsCall(channel) ? "Chamada"
        : _table is { } table ? table.NameOf(RoomChannelKind.Voice, channel) ?? RoomChannels.DefaultVoiceName : channel ?? RoomChannels.DefaultVoiceName;
    public string TextName(string? channel) => _table?.NameOf(RoomChannelKind.Text, channel) ?? channel ?? RoomChannels.DefaultTextName;

    public ChannelNotifyMode NotifyMode(string channel) => ChannelNotifications.Get(_app.Settings.ChannelNotifications, ChannelNotifications.Key(Space?.Id, channel));

    public void SetNotifyMode(string channel, ChannelNotifyMode mode)
    {
        _app.Settings.ChannelNotifications[ChannelNotifications.Key(Space?.Id, channel)] = (byte)mode;
        _app.Save();
        _app.Raise(Topic.Rooms);
    }

    public void OpenChannel(string channel)
    {
        Channel = channel;
        _app.Settings.LastChannels[Key] = channel;
        _app.Save();
        MarkRead();
        _app.Raise(Topic.Messages);
    }

    private void EnsureChannel()
    {
        var channels = TextChannels;
        if (channels.Any(c => RoomChannels.SameName(c.Name, Channel))) return;
        Channel = channels.FirstOrDefault()?.Name ?? "";
    }

    public string? CreateChannel(RoomChannelKind kind, string name)
    {
        if (_room is not { } room) return "A sala está desligada.";
        if (_table is { } table)
        {
            if (table.Create(kind, name, _app.Self, DateTimeOffset.UtcNow, out var problem) is not { } created) return problem;
            Edited(created);
            if (kind == RoomChannelKind.Text) OpenChannel(created.Id);
            return null;
        }
        if (RoomChannels.Create(kind, name) is not { } channel) return "Escolha um nome com letras ou números.";
        if (ViaServer) { if (!room.ChangeServerChannel(RoomChannelOperation.Create, kind, channel.Name)) return "O servidor ainda não respondeu."; }
        else
        {
            if (_app.Settings.MyChannels.Count >= RoomChannels.MaxPerPerson) return $"Cada aparelho cria até {RoomChannels.MaxPerPerson} canais.";
            if (Channels(kind).Any(c => RoomChannels.SameName(c.Name, channel.Name))) return "Já existe um canal com esse nome.";
            _app.Settings.MyChannels.Add(channel);
            _app.Save();
            room.CreatedChannels = _app.Settings.MyChannels;
        }
        if (kind == RoomChannelKind.Text) { _names[channel.Key] = channel.Name; OpenChannel(channel.Name); }
        _app.Raise(Topic.Rooms);
        return null;
    }

    public string? RenameChannel(RoomChannelKind kind, string name, string newName)
    {
        if (_table is { } table)
        {
            if (table.Rename(kind, name, newName, _app.Self, DateTimeOffset.UtcNow, out var problem) is not { } renamed) return problem;
            Edited(renamed);
            return null;
        }
        if (RoomChannels.Create(kind, newName) is not { } next) return "Escolha um nome com letras ou números.";
        if (ViaServer) return _room!.ChangeServerChannel(RoomChannelOperation.Rename, kind, name, next.Name) ? null : "O servidor ainda não respondeu.";
        var index = _app.Settings.MyChannels.FindIndex(c => c.Kind == kind && RoomChannels.SameName(c.Name, name));
        if (index < 0) return "Só quem criou o canal pode mudar o nome dele.";
        _app.Settings.MyChannels[index] = next;
        _app.Save();
        if (_room is { } room) room.CreatedChannels = _app.Settings.MyChannels;
        _app.Raise(Topic.Rooms);
        return null;
    }

    public string? DeleteChannel(RoomChannelKind kind, string name)
    {
        if (_table is { } table)
        {
            if (table.Delete(kind, name, _app.Self, DateTimeOffset.UtcNow, out var problem) is not { } deleted) return problem;
            Edited(deleted);
        }
        else if (ViaServer) { if (!_room!.ChangeServerChannel(RoomChannelOperation.Delete, kind, name)) return "O servidor ainda não respondeu."; }
        else
        {
            if (_app.Settings.MyChannels.RemoveAll(c => c.Kind == kind && RoomChannels.SameName(c.Name, name)) == 0) return "Só quem criou o canal pode apagar.";
            _app.Save();
            if (_room is { } room) room.CreatedChannels = _app.Settings.MyChannels;
            _messages.Remove(RoomChannels.Key(name));
        }
        EnsureChannel();
        _app.Raise(Topic.Rooms);
        return null;
    }

    private void Edited(SpaceChannel channel)
    {
        _room?.PublishChannels([channel]);
        OnSpaceChannels();
    }

    private void OnSpaceChannels()
    {
        if (_room is { InVoice: true, VoiceChannel: { } voice } room && !RoomChannels.IsDefaultVoice(voice) && !Core.Room.CallChannels.IsCall(voice)
            && _table?.NameOf(RoomChannelKind.Voice, voice) is null) room.MoveVoice(null);
        EnsureChannel();
        SaveSpace();
        _app.Raise(Topic.Rooms);
    }

    private void SaveSpace()
    {
        if (Space is not { } space || _table is null) return;
        space.Channels = _table.Snapshot().ToList();
        if (_governance is { } governance) space.Governance = governance.Export();
        if (_members is { } members) space.Members = members.Export();
        _app.SaveSpaces();
    }

    // ───────────────────────── Pessoas e regras ─────────────────────────

    public IReadOnlyList<PersonView> People()
    {
        if (_room is not { } room) return [];
        var now = DateTimeOffset.UtcNow;
        var list = new List<PersonView>
        {
            new(_app.Self, _app.Settings.DeviceName, true, _app.Settings.Status, _app.Settings.CustomStatus, room.VoiceChannel, room.Voice?.IsSpeaking == true,
                room.Muted, room.Deafened, _app.Live.IsLive, _app.Settings.AvatarId, false, null, Rules.ColorOf(_app.Self)),
        };
        foreach (var peer in room.Peers.OrderBy(p => p.Presence.IsServer).ThenBy(p => p.Presence.Name, StringComparer.CurrentCultureIgnoreCase))
        {
            var p = peer.Presence;
            var detail = p.Live ? "Ao vivo: " + p.LiveSummary : p.CustomStatus is { Length: > 0 } custom ? custom : p.Activity is { Length: > 0 } activity ? activity : p.Watching ? "Assistindo" : "";
            list.Add(new(peer.Id, p.Name, false, p.Status, detail, p.CurrentVoiceChannel, peer.IsSpeaking(now), p.Muted, p.Deafened, p.Live, p.Avatar?.Id, p.IsServer,
                room.PingTo(peer.Id), Rules.ColorOf(peer.Id)));
        }
        return list;
    }

    public RoomPeer? Peer(Guid id) => _room?.Peers.FirstOrDefault(p => p.Id == id);
    public string? NameOf(Guid id) => id == _app.Self ? _app.Settings.DeviceName : Peer(id)?.Presence.Name ?? _members?.Find(id)?.Name;
    public byte[]? SigningKeyOf(Guid id) => _members?.KeyOf(id) ?? SpaceSigner.DecodePublicKey(_room?.SigningKeyOf(id));

    /// <summary>A chave já fixada de quem transmite (só num servidor): é com ela que o player confere o host.</summary>
    public byte[]? PinnedKeyOf(Guid id) => _members?.KeyOf(id);
    public bool IsOwner => Rules.IsOwner(_app.Self);
    public bool Can(SpacePermission permission) => !IsSpace || Rules.Can(_app.Self, permission);
    public string? InviteCode => Space?.InviteCode(Rules.Charter is { } charter ? new SpaceOwnerHint(charter.Owner, SpaceSigner.ShortHash(charter.OwnerKey)) : null);

    public string? ClaimOwnership()
    {
        if (_governance is not { } governance) return "Este servidor não está aberto.";
        if (governance.Claim(_app.Signer, _app.Self, DateTimeOffset.UtcNow, out var problem) is null) return problem;
        _room?.PublishCharters();
        return null;
    }

    private void OnGovernanceChanged()
    {
        if (_room is not { } room) return;
        room.ApplyExclusions();
        room.ApplyClears();
        SaveSpace();
        if (Rules.ActiveSanction(_app.Self, DateTimeOffset.UtcNow) is { } sanction) _app.Tell(sanction.IsPermanent ? $"Você foi banido de {Title}." : $"Você foi tirado de {Title} por um tempo.");
        if (Rules.Profile?.Icon is { } icon) Fetch(icon);
        _app.Raise(Topic.Rooms);
    }

    private void OnPeers()
    {
        if (_room is not { } room) return;
        var now = DateTimeOffset.UtcNow;
        var changed = false;
        foreach (var peer in room.Peers)
        {
            var p = peer.Presence;
            if (p.IsServer) continue;
            changed |= _members?.Observe(peer.Id, p.Name, p.SigningKey, now) == true;
            _app.Direct.Seen(peer.Id, p.Name, p.IdentityKey, p.Avatar?.Id);
            if (p.Avatar is { } avatar && !_app.Blobs.Has(avatar.Id)) Fetch(avatar, peer.Id);
        }
        if (changed) SaveSpace();
        _app.Raise(Topic.Rooms);
        _app.Raise(Topic.Voice);
    }

    // ───────────────────────── Mensagens ─────────────────────────

    public IReadOnlyList<RoomChatMessage> Messages(string? channel = null) => _messages.GetValueOrDefault(RoomChannels.Key(channel ?? Channel)) ?? (IReadOnlyList<RoomChatMessage>)[];

    private bool Add(RoomChatMessage message)
    {
        if (IsSpace && message.InDefaultChannel) return false;
        if (!_shown.Add((message.AuthorId, message.MessageId))) return false;
        var key = RoomChannels.Key(message.ChannelName);
        _names[key] = message.ChannelName;
        if (!_messages.TryGetValue(key, out var list)) _messages[key] = list = [];
        var index = list.Count;
        while (index > 0 && list[index - 1].Time > message.Time) index--;
        list.Insert(index, message);
        if (list.Count > ChannelCapacity) list.RemoveAt(0);
        return true;
    }

    /// <summary>Tem chat de texto para mostrar: servidores e sala privada, não a sala da rede aberta (sem chat "geral").</summary>
    public bool ShowsChat => IsSpace || _app.PrivateRoom is not null;

    private void OnMessage(RoomChatMessage message)
    {
        if (!ShowsChat) return; // o chat geral saiu do app; nada é guardado nem avisado (o servidor mantém o dele)
        if (!Add(message)) return;
        _history?.Append(message with { History = false });
        _app.Raise(Topic.Messages);
        var mine = message.AuthorId == _app.Self;
        if (mine || message.History) { _app.Raise(Topic.Rooms); return; }
        var mentions = ChatMentions.Mentions(message.Caption, _app.Settings.DeviceName);
        if (!ChannelNotifications.Counts(NotifyMode(message.ChannelName), mentions)) return;
        if (_app.IsReading(this, message.ChannelName)) return;
        var key = RoomChannels.Key(message.ChannelName);
        _unread[key] = _unread.GetValueOrDefault(key) + 1;
        _app.Raise(Topic.Rooms);
        _app.Notices.Message(this, message, mentions);
    }

    private void OnDeleted(Guid author, ulong id)
    {
        foreach (var list in _messages.Values) list.RemoveAll(m => m.AuthorId == author && m.MessageId == id);
        if (_history is { } history)
        {
            // O registro cifrado é reescrito sem a mensagem apagada.
            var keep = history.Load(ChatHistory.Capacity).Where(m => m.AuthorId != author || m.MessageId != id).ToList();
            history.Delete();
            foreach (var message in keep) history.Append(message);
        }
        _app.Raise(Topic.Messages);
    }

    public void MarkRead()
    {
        _app.Notices.Read(Core.Notifications.NotificationTarget.ChannelOf(Space?.Id, Channel));
        if (_unread.Remove(RoomChannels.Key(Channel))) _app.Raise(Topic.Rooms);
    }

    public string? Send(string text, PreparedImage? image = null, ChatFile? file = null, ChatReply? reply = null, RecordedVoiceNote? voice = null, byte[]? sticker = null, string? stickerName = null)
    {
        if (_room is not { IsRunning: true } room) return Problem ?? "A sala está desligada.";
        if (Channel.Length == 0) return "Crie um canal de texto no servidor para conversar.";
        ChatImage? attached = image is null ? null : new ChatImage(_app.Blobs.Put(image.Data), image.Data.Length, image.Width, image.Height);
        ChatVoice? note = voice is null ? null : new ChatVoice(_app.Blobs.Put(voice.Data), voice.Data.Length, voice.DurationMs, voice.Waveform);
        ChatSticker? figure = null;
        if (sticker is not null)
        {
            if (sticker.Length > Sticker.MaxBytes || Sticker.TryRead(sticker) is not { } parsed) return "A figurinha não abriu.";
            figure = ChatStickers.Describe(_app.Blobs.Put(sticker), sticker.Length, parsed, stickerName);
        }
        var channel = RoomChannels.IsDefaultText(Channel) ? null : Channel;
        return room.SendChat(text, attached, channel, file, note, figure, reply) is null
            ? RoomPacket.CleanText(text).Length == 0 && attached is null && file is null && note is null && figure is null ? "Escreva alguma coisa." : "As regras do servidor não deixam mandar agora." : null;
    }

    public string? Delete(RoomChatMessage message) => _room?.DeleteMessage(message.AuthorId, message.MessageId);
    public bool CanDelete(RoomChatMessage message) => _room?.CanDelete(_app.Self, message.AuthorId) == true;
    public string? React(RoomChatMessage message, int emoji) => _room?.ToggleReaction(message.AuthorId, message.MessageId, emoji);
    public IReadOnlyList<(int Emoji, int Count, bool Mine)> Reactions(RoomChatMessage message) => _room?.Reactions.For(message.AuthorId, message.MessageId, _app.Self) ?? [];
    public bool Delivering(RoomChatMessage message) => _room?.IsDelivering(message.AuthorId, message.MessageId) == true;
    public void Typing() => _room?.SetActivity(ChatActivity.Typing, RoomChannels.IsDefaultText(Channel) ? null : Channel);

    // ───────────────────────── Imagens, vozes e figurinhas ─────────────────────────

    /// <summary>Pede um arquivo a quem mandou e a todo mundo da sala (quem já baixou também tem).</summary>
    public void Fetch(RoomBlobRef blob, Guid? author = null)
    {
        if (_room is not { IsRunning: true } room || _app.Blobs.Has(blob.Id)) return;
        var now = DateTimeOffset.UtcNow;
        if (_iconAsked.TryGetValue(blob.Id, out var at) && now - at < TimeSpan.FromSeconds(30)) return;
        _iconAsked[blob.Id] = now;
        var sources = room.Peers.Select(p => p.Id).ToList();
        if (author is { } first && first != _app.Self) { sources.Remove(first); sources.Insert(0, first); }
        if (sources.Count > 0) room.FetchBlob(blob, [.. sources]);
    }

    public bool BlobFailed(string id) => _failedBlobs.Contains(id);
    public void RetryBlob(RoomBlobRef blob, Guid author) { _failedBlobs.Remove(blob.Id); _iconAsked.Remove(blob.Id); Fetch(blob, author); _app.Raise(Topic.Messages); }
    internal void FetchFrom(RoomBlobRef blob, Guid source) => _room?.FetchBlob(blob, source);

    // ───────────────────────── Voz ─────────────────────────

    internal void JoinVoice(string? channel) => (_room ?? throw new InvalidOperationException("A sala está desligada.")).JoinVoice(channel: channel);
    internal Task LeaveVoiceAsync() => _room?.LeaveVoiceAsync() ?? Task.CompletedTask;
    public IReadOnlyList<PersonView> VoiceMembers(string? channel) => People().Where(p => p.VoiceChannel is { } c && RoomChannels.SameName(c, channel ?? RoomChannels.DefaultVoiceName)).ToList();
}
