using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Room;
using ScreenFlow.Infrastructure.Room;

namespace ScreenFlow.Mobile;

/// <summary>
/// As mensagens diretas e os amigos deste aparelho. A mensagem vai cifrada só para a pessoa, pela sala em que os dois estão;
/// sem ninguém online, espera guardada e vai quando a pessoa aparecer.
/// </summary>
public sealed class DirectCenter : IDirectTransport
{
    private readonly AppCore _app;
    private readonly DirectIdentity _identity;
    private readonly Dictionary<Guid, List<DirectRecord>> _open = [];

    internal DirectCenter(AppCore app)
    {
        _app = app;
        var secrets = app.Settings.Secrets;
        _identity = DirectIdentity.Import(secrets.Identity) ?? DirectIdentity.Create();
        secrets.Identity = _identity.Export();
        var folder = app.Folder("diretas");
        Directory.CreateDirectory(folder);
        Chat = new DirectChat(app.Self, _identity, new DirectStore(folder, secrets.History!), this);
        Chat.MessageChanged += OnMessage;
        Chat.ContactChanged += _ => app.Raise(Topic.Direct);
        Chat.FriendRequestReceived += peer => { app.Notices.FriendRequest(peer, NameOf(peer)); app.Raise(Topic.Direct); };
        Chat.FriendChangedByPeer += (peer, before, now) =>
        {
            if (before == FriendState.Outgoing && now == FriendState.Friends) app.Notices.FriendAccepted(peer, NameOf(peer));
            app.Raise(Topic.Direct);
        };
        Chat.RestoreOutbox();
    }

    public DirectChat Chat { get; }
    public string PublicKey => _identity.PublicKey;
    public IReadOnlyList<DirectContact> Contacts => Chat.Store.Contacts;
    public int Unread => Chat.Store.Unread;
    public string NameOf(Guid peer) => Chat.Store.Find(peer)?.Name is { Length: > 0 } name ? name : _app.NameOf(peer) ?? "Alguém";
    public bool IsOnline(Guid peer) => Chat.Store.Find(peer)?.IdentityKey is { } key ? Route(peer, key) is not null : _app.Rooms.Any(r => r.Peer(peer) is not null);

    internal ChatRoom? Route(Guid peer, string key) => _app.Rooms.FirstOrDefault(r => r.Room is { IsRunning: true } room && room.IdentityKeyOf(peer) == key);
    bool IDirectTransport.CanReach(Guid peer, string identityKey) => Route(peer, identityKey) is not null;
    bool IDirectTransport.Send(Guid peer, string identityKey, byte[] packet) => Route(peer, identityKey)?.Room?.SendDirect(peer, packet) == true;

    internal void Receive(ChatRoom room, RoomDirectPacket packet)
    {
        var result = Chat.Receive(packet.Type, packet.Sender, packet.SenderName, packet.IdentityKey, packet.Body, DateTimeOffset.UtcNow, reply => room.Room?.SendDirect(packet.Sender, reply) == true);
        if (result == DirectReceive.KeyChanged) _app.Raise(Topic.Direct);
    }

    private readonly Dictionary<Guid, string?> _seen = [];

    internal void Seen(Guid peer, string name, string? key, string? avatar)
    {
        if (Chat.Store.Find(peer) is not { } contact) return;
        if (avatar is not null && contact.Avatar != avatar) { contact.Avatar = avatar; Chat.Store.SaveContacts(); }
        if (key is null) return;
        Chat.NoticeKey(peer, name, key);
        if (_seen.TryGetValue(peer, out var known) && known == key) return;
        _seen[peer] = key;
        Chat.PeerAppeared(peer, DateTimeOffset.UtcNow);
    }

    internal void Tick(DateTimeOffset now)
    {
        Chat.Tick(now);
        foreach (var gone in _seen.Where(s => s.Value is { } key && Route(s.Key, key) is null).Select(s => s.Key).ToList()) { _seen.Remove(gone); _app.Raise(Topic.Direct); }
    }

    /// <summary>Abre a conversa com alguém que está numa sala ou já conversou com você. Devolve o motivo quando não dá.</summary>
    public string? Open(Guid peer, string? name = null)
    {
        if (peer == _app.Self) return "Essa pessoa é você.";
        var announced = _app.Rooms.Select(r => r.Room?.IdentityKeyOf(peer)).FirstOrDefault(k => k is not null);
        if (Chat.Store.Find(peer) is null && announced is null) return "Essa pessoa está numa versão do ScreenFlow sem mensagens diretas.";
        Chat.Open(peer, name ?? NameOf(peer), announced);
        _app.Raise(Topic.Direct);
        return null;
    }

    /// <summary>Pede amizade (ou aceita, se a pessoa já pediu). Devolve o motivo quando não dá.</summary>
    public string? RequestFriend(Guid peer)
    {
        if (peer == _app.Self) return "Essa pessoa é você.";
        var key = _app.Rooms.Select(r => r.Room?.IdentityKeyOf(peer)).FirstOrDefault(k => k is not null);
        var problem = Chat.RequestFriend(peer, NameOf(peer), key, DateTimeOffset.UtcNow);
        _app.Raise(Topic.Direct);
        return problem;
    }

    public IReadOnlyList<DirectRecord> Messages(Guid peer)
    {
        if (!_open.TryGetValue(peer, out var list)) _open[peer] = list = Chat.Store.Load(peer);
        return list;
    }

    /// <summary>A última mensagem de verdade (pedido de amizade não conta).</summary>
    public DirectRecord? Last(Guid peer) => Messages(peer).LastOrDefault(m => m.Friend == FriendAction.None);

    /// <summary>Tira a mensagem só deste celular.</summary>
    public void DeleteMessage(Guid peer, DirectRecord record)
    {
        Messages(peer);
        _open[peer].RemoveAll(m => m.Id == record.Id && m.Author == record.Author);
        Chat.RemoveMessage(peer, record);
    }

    /// <summary>
    /// A lista de conversas: quem já conversou com você, os amigos e quem está na rede ou nas suas salas agora.
    /// As mais recentes primeiro; quem ainda não tem conversa vai no fim, por nome.
    /// </summary>
    public IReadOnlyList<Conversation> Conversations()
    {
        var list = new List<Conversation>();
        foreach (var contact in Contacts)
        {
            if (_app.Settings.Blocked.ContainsKey(contact.Id.ToString("N"))) continue;
            var last = contact.LastPreview is null ? null : Last(contact.Id);
            var online = IsOnline(contact.Id);
            if (last is null && contact.Friend is not (FriendState.Friends or FriendState.Outgoing) && !online) continue;
            list.Add(new Conversation(contact.Id, NameOf(contact.Id), contact.Avatar, online, contact.Friend, contact.Unread, last, last?.Author == _app.Self, contact.ChangedKey is not null));
        }
        foreach (var person in _app.Rooms.Where(r => r.Running).SelectMany(r => r.People()))
            if (!person.Me && list.All(c => c.Peer != person.Id) && _app.Rooms.Any(r => r.Room?.IdentityKeyOf(person.Id) is not null))
                list.Add(new Conversation(person.Id, person.Name, person.AvatarId, true, FriendState.None, 0, null, false, false));
        return list.OrderByDescending(c => c.Last?.Time ?? DateTimeOffset.MinValue).ThenBy(c => c.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
    }

    private void OnMessage(Guid peer, DirectRecord record)
    {
        var isNew = true;
        if (_open.TryGetValue(peer, out var list))
        {
            var index = list.FindIndex(m => m.Id == record.Id && m.Author == record.Author);
            isNew = index < 0;
            if (index >= 0) list[index] = record;
            else list.Add(record);
        }
        else isNew = record.State == DirectState.Received;
        _app.Raise(Topic.Direct);
        if (!isNew || record.Author == _app.Self || record.State != DirectState.Received || record.Friend != FriendAction.None) return;
        if (record.Image is { } image) Fetch(peer, new RoomBlobRef(image.BlobId, image.Size));
        if (_app.IsReading(peer)) { Chat.MarkRead(peer); return; }
        _app.Notices.Direct(peer, NameOf(peer), record);
    }

    public void MarkRead(Guid peer)
    {
        _app.Notices.Read(Core.Notifications.NotificationTarget.Direct(peer));
        if (Chat.Store.Find(peer) is { Unread: > 0 }) Chat.MarkRead(peer);
    }

    public string? Send(Guid peer, string text, PreparedImage? image = null, ChatFile? file = null, RecordedVoiceNote? voice = null, byte[]? sticker = null, string? stickerName = null)
    {
        const int overhead = DirectCrypto.NonceBytes + DirectCrypto.TagBytes;
        DirectImage? attached = null;
        ChatVoice? note = null;
        ChatSticker? figure = null;
        if (image is not null)
        {
            if (image.Data.Length > RoomBlob.MaxImageBytes - overhead) return "A imagem é grande demais.";
            var (data, key) = DirectCrypto.SealBlob(image.Data);
            attached = new DirectImage(_app.Blobs.Put(data), data.Length, image.Width, image.Height, key);
        }
        if (voice is not null)
        {
            if (voice.Data.Length > RoomBlob.MaxImageBytes - overhead) return "A mensagem de voz é grande demais.";
            var (data, key) = DirectCrypto.SealBlob(voice.Data);
            note = new ChatVoice(_app.Blobs.Put(data), data.Length, voice.DurationMs, voice.Waveform, key);
        }
        if (sticker is not null)
        {
            if (sticker.Length > RoomBlob.MaxImageBytes - overhead || Sticker.TryRead(sticker) is not { } parsed) return "A figurinha não abriu.";
            var (data, key) = DirectCrypto.SealBlob(sticker);
            figure = ChatStickers.Describe(_app.Blobs.Put(data), data.Length, parsed, stickerName, key);
        }
        Messages(peer);
        return Chat.Send(peer, new DirectPayload(text, attached, file, note, figure), DateTimeOffset.UtcNow) is null ? "A mensagem não foi: confira se há texto e se a conversa está liberada." : null;
    }

    public bool Fetch(Guid peer, RoomBlobRef blob)
    {
        if (_app.Blobs.Has(blob.Id)) return true;
        if (Chat.Store.Find(peer)?.IdentityKey is not { } key || Route(peer, key) is not { } room) return false;
        room.FetchFrom(blob, peer);
        return true;
    }

    /// <summary>O conteúdo aberto de uma imagem, voz ou figurinha da conversa (o arquivo fica guardado cifrado).</summary>
    public byte[]? OpenBlob(string id, byte[]? key) => _app.Blobs.Get(id) is { } data ? key is null ? data : DirectCrypto.OpenBlob(data, key) : null;

    public void Delete(Guid peer) { Chat.Remove(peer); _open.Remove(peer); _app.Raise(Topic.Direct); }
    internal void Save() { try { Chat.Store.SaveContacts(); } catch (IOException exception) { Log.Warn($"Conversas: {exception.Message}"); } }
}
