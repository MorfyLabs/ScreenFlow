using System.Security.Cryptography;

namespace ScreenFlow.Core.Room;

/// <summary>Por onde o chat privado chega até as pessoas: as salas e os servidores abertos neste PC.</summary>
public interface IDirectTransport
{
    /// <summary>A pessoa está agora numa sala ou servidor aberto aqui, anunciando esta chave do chat privado.</summary>
    bool CanReach(Guid peer, string identityKey);

    /// <summary>Manda o pacote para a pessoa, pela sala em que ela anuncia esta chave. false se ela não está em nenhuma.</summary>
    bool Send(Guid peer, string identityKey, byte[] packet);
}

/// <summary>O que aconteceu com um pacote do chat privado que chegou.</summary>
public enum DirectReceive
{
    /// <summary>Não era para este PC, não abriu (foi mexido ou não é da conversa) ou não tem como responder.</summary>
    Ignored,
    /// <summary>Mensagem nova: guardada e confirmada.</summary>
    Message,
    /// <summary>Mensagem que já tinha chegado (a confirmação se perdeu): só confirma de novo.</summary>
    Duplicate,
    /// <summary>A outra pessoa confirmou que recebeu uma mensagem sua.</summary>
    Delivered,
    /// <summary>A chave da pessoa não é a guardada: nada dela entra até você aceitar a chave nova.</summary>
    KeyChanged,
    /// <summary>(1.7.0) Pacote de amizade (pedido, aceitação ou fim): guardado e confirmado.</summary>
    Friend,
    /// <summary>(1.8.0) Sinal de chamada: entregue a quem escuta <see cref="DirectChat.CallSignalReceived"/>. Não é guardado, não conta como não lido e não é confirmado.</summary>
    Call,
}

/// <summary>
/// (1.5.0) As conversas privadas deste PC: manda (com fila e reenvio até a outra pessoa confirmar), recebe (confere quem
/// mandou, abre, guarda e confirma) e cuida da chave de cada pessoa. A primeira chave que a pessoa mostra fica guardada
/// (como no WhatsApp e no Signal); se aparecer outra com o mesmo id, nada entra até você aceitar, e o código de
/// segurança (<see cref="SafetyCode"/>) serve para conferir com ela. Não é thread-safe: use sempre da mesma thread.
/// </summary>
public sealed class DirectChat
{
    /// <summary>Mensagens suas esperando para ir (as mais antigas continuam guardadas e voltam para a fila ao abrir).</summary>
    public const int MaxOutbox = 400;
    /// <summary>Na volta de alguém, quantas mensagens vão por pessoa a cada <see cref="Tick"/>.</summary>
    public const int SendsPerTick = 6;
    public const int FastAttempts = 8;
    public const int PreviewLength = 90;
    public static readonly TimeSpan FastRetry = TimeSpan.FromSeconds(3);
    public static readonly TimeSpan SlowRetry = TimeSpan.FromSeconds(30);
    private static readonly TimeSpan MaxFuture = TimeSpan.FromMinutes(1);
    private static readonly TimeSpan MaxPast = TimeSpan.FromDays(30);
    /// <summary>
    /// (1.5.0, auditoria) Quantas conversas novas, puxadas por outras pessoas, podem abrir de uma vez, e depois uma por
    /// minuto. Sem isso, alguém na sala trocando de id e de chave enchia a lista com centenas de conversas falsas (e o
    /// disco). A mensagem que passa do limite não é confirmada: quem mandou de verdade reenvia sozinho e ela entra depois.
    /// </summary>
    public const int NewConversationBurst = 10;
    public const double NewConversationsPerSecond = 1.0 / 60;

    private readonly DirectIdentity _identity;
    private readonly IDirectTransport _transport;
    private readonly Dictionary<(Guid Peer, ulong Id), Outgoing> _outbox = [];
    private readonly Dictionary<Guid, HashSet<ulong>> _seen = [];
    private readonly CallReplayGuard _calls = new();
    private readonly RateLimiter<bool> _newConversations = new(NewConversationBurst, NewConversationsPerSecond);

    public DirectChat(Guid self, DirectIdentity identity, DirectStore store, IDirectTransport transport)
    {
        if (self == Guid.Empty) throw new ArgumentException("Id vazio.", nameof(self));
        Self = self;
        _identity = identity;
        Store = store;
        _transport = transport;
    }

    public Guid Self { get; }
    public DirectStore Store { get; }

    /// <summary>A chave pública deste PC no chat privado (vai na presença).</summary>
    public string PublicKey => _identity.PublicKey;

    /// <summary>Mensagens suas que ainda não chegaram.</summary>
    public int PendingCount => _outbox.Count;

    /// <summary>Uma mensagem entrou na conversa com a pessoa, ou uma sua mudou de estado (saiu, chegou).</summary>
    public event Action<Guid, DirectRecord>? MessageChanged;

    /// <summary>A pessoa mudou na lista: nome, não lidas, última mensagem ou a chave.</summary>
    public event Action<Guid>? ContactChanged;

    /// <summary>(1.7.0) Alguém pediu para ser seu amigo (a pessoa nova ou a que voltou a pedir).</summary>
    public event Action<Guid>? FriendRequestReceived;

    /// <summary>
    /// (1.8.0) Chegou um sinal de chamada de um amigo (ou de alguém com conversa): já aberto, conferido contra repetição e
    /// validade, e tratado antes de qualquer armazenamento.
    /// </summary>
    public event Action<Guid, CallSignal>? CallSignalReceived;

    /// <summary>(1.7.0) A amizade com a pessoa mudou por causa dela (aceitou, ou desfez): quem era e quem passou a ser.</summary>
    public event Action<Guid, FriendState, FriendState>? FriendChangedByPeer;

    /// <summary>
    /// O código de segurança da conversa (20 números): o mesmo nos dois PCs quando cada um tem a chave verdadeira do
    /// outro. Null sem a chave da pessoa.
    /// </summary>
    public string? SafetyCode(Guid peer) => Store.Find(peer)?.IdentityKey is { } key ? DirectIdentity.SafetyCode(PublicKey, key) : null;

    /// <summary>Ao abrir: as mensagens suas que não tinham chegado voltam para a fila (vão quando a pessoa aparecer).</summary>
    public void RestoreOutbox()
    {
        var changed = false;
        foreach (var contact in Store.Contacts.Where(c => c.HasPending))
        {
            var waiting = Store.Load(contact.Id).Where(r => r.Author == Self && r.State is DirectState.Pending or DirectState.Sent).ToList();
            foreach (var record in waiting.TakeLast(50)) Queue(contact.Id, record, DateTimeOffset.MinValue);
            if (waiting.Count > 0) continue;
            contact.HasPending = false;
            changed = true;
        }
        if (changed) Store.SaveContacts();
    }

    /// <summary>
    /// Abre (ou continua) a conversa com alguém que você vê numa sala. Na primeira vez, a chave que a pessoa anuncia
    /// fica guardada.
    /// </summary>
    public DirectContact Open(Guid peer, string name, string? announcedKey)
    {
        if (peer == Guid.Empty || peer == Self) throw new ArgumentException("Conversa com você mesmo.", nameof(peer));
        var contact = Store.Upsert(peer, RoomPacket.CleanName(name))!;
        contact.FromRequest = false;
        if (announcedKey is not null) Notice(contact, announcedKey);
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
        return contact;
    }

    /// <summary>
    /// A chave que alguém com quem você conversa anuncia agora (numa sala ou servidor). Sem chave guardada, guarda; com
    /// outra guardada, marca a troca (a conversa mostra o aviso). Também atualiza o nome.
    /// </summary>
    public void NoticeKey(Guid peer, string name, string announcedKey)
    {
        if (Store.Find(peer) is not { } contact) return;
        var changed = Rename(contact, name);
        changed |= Notice(contact, announcedKey);
        if (!changed) return;
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    /// <summary>A pessoa apareceu (numa sala ou servidor): as mensagens esperando por ela vão já.</summary>
    public void PeerAppeared(Guid peer, DateTimeOffset now)
    {
        foreach (var ((owner, _), item) in _outbox)
        {
            if (owner != peer) continue;
            item.Attempts = 0;
            item.Next = now;
        }
    }

    /// <summary>Aceita a chave nova da pessoa (ela reinstalou o ScreenFlow ou trocou de PC, e você conferiu).</summary>
    public void AcceptKey(Guid peer, DateTimeOffset now)
    {
        if (Store.Find(peer) is not { ChangedKey: { } next } contact) return;
        contact.IdentityKey = next;
        contact.ChangedKey = null;
        Store.SaveContacts();
        PeerAppeared(peer, now);
        ContactChanged?.Invoke(peer);
    }

    /// <summary>Continua com a chave guardada (a nova some do aviso; se ela aparecer de novo, o aviso volta).</summary>
    public void KeepKey(Guid peer)
    {
        if (Store.Find(peer) is not { ChangedKey: not null } contact) return;
        contact.ChangedKey = null;
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    public void MarkRead(Guid peer)
    {
        if (Store.Find(peer) is not { Unread: > 0 } contact) return;
        contact.Unread = 0;
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    /// <summary>Apaga uma mensagem só deste aparelho (se ainda não tinha saído, não vai mais).</summary>
    public void RemoveMessage(Guid peer, DirectRecord record)
    {
        if (Store.Find(peer) is not { } contact) return;
        _outbox.Remove((peer, record.Id));
        Store.RemoveMessage(peer, record.Author, record.Id);
        contact.LastPreview = Store.Load(peer).LastOrDefault(r => r.Friend == FriendAction.None) is { } last ? Preview(last) : null;
        contact.HasPending = _outbox.Keys.Any(k => k.Peer == peer);
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    /// <summary>Apaga a conversa deste PC (as mensagens suas que não tinham chegado não vão mais).</summary>
    public void Remove(Guid peer)
    {
        foreach (var key in _outbox.Keys.Where(k => k.Peer == peer && _outbox[k].Record.Friend == FriendAction.None).ToList()) _outbox.Remove(key);
        _seen.Remove(peer);
        if (Store.Find(peer) is { Friend: not FriendState.None } contact)
        {
            // Amigo (ou pedido): some só a conversa; a pessoa continua na lista de amigos.
            Store.ClearHistory(peer);
            contact.LastPreview = null;
            contact.Unread = 0;
            contact.HasPending = _outbox.Keys.Any(k => k.Peer == peer);
            Store.SaveContacts();
        }
        else Store.Remove(peer);
        ContactChanged?.Invoke(peer);
    }

    /// <summary>(1.7.0) Quantos pedidos de amizade de outras pessoas podem esperar resposta.</summary>
    public const int MaxIncoming = 50;
    /// <summary>(1.7.0) Quantos pedidos seus podem esperar resposta.</summary>
    public const int MaxOutgoing = 100;

    /// <summary>
    /// (1.7.0) Pede amizade a alguém que você vê numa sala. Se a pessoa já tinha pedido, vira amizade na hora. Devolve um
    /// motivo quando não deu (null: feito).
    /// </summary>
    public string? RequestFriend(Guid peer, string name, string? announcedKey, DateTimeOffset now)
    {
        if (peer == Guid.Empty || peer == Self) return "Esse é você mesmo.";
        if (announcedKey is null && Store.Find(peer)?.IdentityKey is null) return "A pessoa está numa versão antiga do ScreenFlow, sem pedidos de amizade.";
        var contact = Store.Find(peer);
        if (contact is null) contact = Open(peer, name, announcedKey);
        else if (announcedKey is not null) NoticeKey(peer, name, announcedKey);
        contact.FromRequest = false;
        switch (contact.Friend)
        {
            case FriendState.Friends: return "Vocês já são amigos.";
            case FriendState.Outgoing: return "O pedido já foi enviado. Falta a pessoa aceitar.";
            case FriendState.Incoming:
                AcceptFriend(peer, now);
                return null;
        }
        if (Store.Contacts.Count(c => c.Friend == FriendState.Outgoing) >= MaxOutgoing) return "Você já tem muitos pedidos esperando resposta. Espere ou cancele alguns.";
        contact.Friend = FriendState.Outgoing;
        SendFriend(peer, FriendAction.Request, now);
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
        return null;
    }

    /// <summary>(1.7.0) Aceita o pedido de amizade de alguém.</summary>
    public void AcceptFriend(Guid peer, DateTimeOffset now)
    {
        if (Store.Find(peer) is not { Friend: FriendState.Incoming } contact) return;
        contact.Friend = FriendState.Friends;
        SendFriend(peer, FriendAction.Accept, now);
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    /// <summary>(1.7.0) Recusa um pedido, cancela o seu ou desfaz a amizade (a pessoa fica sabendo e some da lista dela também).</summary>
    public void EndFriend(Guid peer, DateTimeOffset now)
    {
        if (Store.Find(peer) is not { Friend: FriendState.Friends or FriendState.Incoming or FriendState.Outgoing } contact) return;
        contact.Friend = FriendState.None;
        SendFriend(peer, FriendAction.Remove, now);
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    /// <summary>(1.7.0) Bloqueia os pedidos de alguém (e, se eram amigos, desfaz a amizade).</summary>
    public void BlockFriend(Guid peer, DateTimeOffset now)
    {
        if (Store.Find(peer) is not { } contact || contact.Friend == FriendState.Blocked) return;
        var was = contact.Friend;
        contact.Friend = FriendState.Blocked;
        if (was != FriendState.None) SendFriend(peer, FriendAction.Remove, now);
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    public void UnblockFriend(Guid peer)
    {
        if (Store.Find(peer) is not { Friend: FriendState.Blocked } contact) return;
        contact.Friend = FriendState.None;
        Store.SaveContacts();
        ContactChanged?.Invoke(peer);
    }

    /// <summary>
    /// Manda o pacote de amizade pela mesma fila das mensagens (some da conversa; chega com confirmação e tenta de novo).
    /// Um pedido que ainda estava esperando para sair perde o sentido quando vem outro pacote por cima.
    /// </summary>
    private void SendFriend(Guid peer, FriendAction action, DateTimeOffset now)
    {
        foreach (var key in _outbox.Where(e => e.Key.Peer == peer && e.Value.Record.Friend != FriendAction.None).Select(e => e.Key).ToList())
        {
            if (_outbox.Remove(key, out var old)) Store.Append(peer, old.Record with { State = DirectState.Delivered, DeliveredAt = now });
        }
        var record = new DirectRecord(NewId(), Self, now, string.Empty, Friend: action);
        Store.Append(peer, record);
        if (Store.Find(peer) is { } contact) contact.HasPending = true;
        TrySend(peer, Queue(peer, record, now), now);
    }

    /// <summary>Manda uma mensagem (vai já se a pessoa estiver numa sala; senão, quando ela aparecer). Null: nada para mandar.</summary>
    public DirectRecord? Send(Guid peer, DirectPayload payload, DateTimeOffset now)
    {
        if (Store.Find(peer) is not { } contact) return null;
        var file = payload.File is { IsValid: true } valid ? valid : null;
        var voice = payload.Voice is { IsValid: true, Key.Length: 32 } note ? note : null;
        var sticker = payload.Sticker is { IsValid: true, Key.Length: 32 } attached ? attached : null;
        var text = RoomPacket.TrimToBytes(RoomPacket.CleanText(payload.Text), DirectCrypto.TextBudget(payload with { File = file, Voice = voice, Sticker = sticker }));
        if (text.Length == 0 && payload.Image is null && file is null && voice is null && sticker is null) return null;
        var record = new DirectRecord(NewId(), Self, now, text, payload.Image, File: file, Voice: voice, Sticker: sticker);
        Store.Append(peer, record);
        contact.LastActivity = now;
        contact.LastPreview = Preview(record);
        contact.HasPending = true;
        Store.SaveContacts();
        MessageChanged?.Invoke(peer, record);
        ContactChanged?.Invoke(peer);
        var item = Queue(peer, record, now);
        TrySend(peer, item, now);
        return record;
    }

    /// <summary>A cada segundo: manda de novo o que ainda não foi confirmado (rápido no começo, depois a cada 30 s).</summary>
    public void Tick(DateTimeOffset now)
    {
        if (_outbox.Count == 0) return;
        var sends = new Dictionary<Guid, int>();
        foreach (var ((peer, _), item) in _outbox.OrderBy(entry => entry.Value.Record.Time).ToList())
        {
            if (item.Next > now) continue;
            var count = sends.GetValueOrDefault(peer);
            if (count >= SendsPerTick) continue;
            if (TrySend(peer, item, now)) sends[peer] = count + 1;
        }
    }

    /// <summary>
    /// Um pacote do chat privado que chegou de <paramref name="sender"/>, com a chave que ele anuncia na sala por onde
    /// veio. <paramref name="reply"/> manda a confirmação de volta pela mesma sala.
    /// </summary>
    public DirectReceive Receive(RoomPacketType type, Guid sender, string senderName, string? announcedKey, ReadOnlySpan<byte> body,
        DateTimeOffset now, Func<byte[], bool> reply)
    {
        if (sender == Guid.Empty || sender == Self || !DirectIdentity.IsValidPublicKey(announcedKey)) return DirectReceive.Ignored;
        if (!DirectCrypto.TryReadRecipient(body, out var recipient) || recipient != Self) return DirectReceive.Ignored;
        var contact = Store.Find(sender);
        if (contact?.IdentityKey is { } pinned && pinned != announcedKey)
        {
            // Outra chave com o mesmo id: pode ser a pessoa num PC novo, ou alguém se passando por ela. Não entra nada.
            if (contact.ChangedKey != announcedKey)
            {
                contact.ChangedKey = announcedKey;
                Store.SaveContacts();
                ContactChanged?.Invoke(sender);
            }
            return DirectReceive.KeyChanged;
        }
        var key = contact?.IdentityKey ?? announcedKey!;
        if (_identity.PairKey(key, Self, sender) is not { } pair) return DirectReceive.Ignored;
        return type switch
        {
            RoomPacketType.Direct => OnMessage(sender, senderName, key, pair, contact, body, now, reply),
            RoomPacketType.DirectAck => OnAck(sender, contact, pair, body, now),
            _ => DirectReceive.Ignored,
        };
    }

    private DirectReceive OnMessage(Guid sender, string senderName, string key, byte[] pair, DirectContact? contact, ReadOnlySpan<byte> body,
        DateTimeOffset now, Func<byte[], bool> reply)
    {
        if (!DirectCrypto.TryOpenMessage(pair, sender, Self, body, out var id, out var time, out var payload)) return DirectReceive.Ignored;
        // (1.8.0) Sinal de chamada: efêmero. Não é confirmado, guardado, contado como não lido nem reenviado.
        if (payload.Call is { } call) return OnCall(sender, contact, call, now);
        // (1.7.0) Quem você nunca viu só pode começar pedindo amizade; aceitar ou desfazer sem pedido não faz sentido.
        if (contact is null && payload.Friend is not (FriendAction.None or FriendAction.Request)) return DirectReceive.Ignored;
        // Pedidos demais esperando resposta: o resto fica sem confirmação (a pessoa tenta de novo mais tarde) e nada é guardado.
        if (payload.Friend == FriendAction.Request && (contact?.Friend ?? FriendState.None) == FriendState.None
            && Store.Contacts.Count(c => c.Friend == FriendState.Incoming) >= MaxIncoming) return DirectReceive.Ignored;
        if (contact is null)
        {
            // Alguém novo abrindo conversas demais em pouco tempo: espera (sem confirmar, então quem mandou tenta de novo).
            if (!_newConversations.TryTake(true, now)) return DirectReceive.Ignored;
            // Primeira mensagem desta pessoa: a chave com que ela abriu fica guardada.
            contact = Store.Upsert(sender, RoomPacket.CleanName(senderName), evict: false);
            if (contact is null) return DirectReceive.Ignored; // conversas demais: não apaga nenhuma sua por causa de alguém novo
            contact.IdentityKey = key;
            contact.FromRequest = payload.Friend == FriendAction.Request;
        }
        reply(RoomPacket.DirectAck(Self, DirectCrypto.SealAck(pair, Self, sender, id)));
        if (!Seen(sender).Add(id)) return DirectReceive.Duplicate;
        if (time > now + MaxFuture || time < now - MaxPast) time = now;
        if (payload.Friend != FriendAction.None) return OnFriendPacket(sender, senderName, contact, id, time, payload.Friend, now);
        var record = new DirectRecord(id, sender, time, payload.Text, payload.Image, DirectState.Received, File: payload.File, Voice: payload.Voice,
            Sticker: payload.Sticker);
        Store.Append(sender, record);
        Rename(contact, senderName);
        if (record.Time >= contact.LastActivity || contact.LastPreview is null)
        {
            contact.LastActivity = record.Time;
            contact.LastPreview = Preview(record);
        }
        contact.Unread = Math.Min(contact.Unread + 1, 9999);
        Store.SaveContacts();
        MessageChanged?.Invoke(sender, record);
        ContactChanged?.Invoke(sender);
        return DirectReceive.Message;
    }

    private DirectReceive OnCall(Guid sender, DirectContact? contact, CallSignal call, DateTimeOffset now)
    {
        if (contact is null || !AllowsCalls(contact)) return DirectReceive.Ignored;
        if (_calls.Check(sender, call, now) != CallSignalVerdict.Accepted) return DirectReceive.Ignored;
        CallSignalReceived?.Invoke(sender, call);
        return DirectReceive.Call;
    }

    /// <summary>(1.8.0) Quem pode ligar e receber ligação: amigos, ou quem já tem conversa (nunca bloqueados, nem com a chave trocada).</summary>
    private static bool AllowsCalls(DirectContact contact)
        => contact is { IdentityKey: not null, ChangedKey: null, Friend: not FriendState.Blocked }
           && (contact.Friend == FriendState.Friends || (!contact.FromRequest && contact.LastPreview is not null));

    /// <summary>(1.8.0) A pessoa é um contato que pode receber chamadas (amigo, ou com conversa; nunca bloqueado nem com a chave trocada).</summary>
    public bool AllowsCalls(Guid peer) => Store.Find(peer) is { } contact && AllowsCalls(contact);

    /// <summary>(1.8.0) Dá para ligar para a pessoa: é um contato que pode, e está agora numa sala ou servidor em comum.</summary>
    public bool CanCall(Guid peer) => Store.Find(peer) is { IdentityKey: { } key } contact && AllowsCalls(contact) && _transport.CanReach(peer, key);

    /// <summary>
    /// (1.8.0) Manda um sinal de chamada pelo mesmo caminho e cifra das mensagens, mas sem fila, sem guardar e sem reenviar:
    /// um sinal que não saiu agora não faz mais sentido depois. false se a pessoa não pode receber ou não está alcançável.
    /// </summary>
    public bool SendCall(Guid peer, CallSignal signal, DateTimeOffset now)
    {
        if (!signal.IsWellFormed || Store.Find(peer) is not { IdentityKey: { } key } contact || !AllowsCalls(contact) || !_transport.CanReach(peer, key)) return false;
        if (_identity.PairKey(key, Self, peer) is not { } pair) return false;
        var body = DirectCrypto.SealMessage(pair, Self, peer, NewId(), now, new DirectPayload(string.Empty, Call: signal));
        return _transport.Send(peer, key, RoomPacket.Direct(Self, body));
    }

    private DirectReceive OnFriendPacket(Guid sender, string senderName, DirectContact contact, ulong id, DateTimeOffset time, FriendAction action, DateTimeOffset now)
    {
        var was = contact.Friend;
        // A mensagem de amizade fica guardada (escondida) só para o ScreenFlow lembrar que já viu este número.
        Store.Append(sender, new DirectRecord(id, sender, time, string.Empty, State: DirectState.Received, Friend: action));
        Rename(contact, senderName);
        switch (action)
        {
            case FriendAction.Request when was == FriendState.Blocked:
                break;
            case FriendAction.Request when was is FriendState.Outgoing or FriendState.Friends:
                // Os dois pediram ao mesmo tempo (ou ela pediu de novo): viram amigos.
                contact.Friend = FriendState.Friends;
                SendFriend(sender, FriendAction.Accept, now);
                break;
            case FriendAction.Request when was == FriendState.None:
                contact.Friend = FriendState.Incoming;
                break;
            case FriendAction.Accept when was == FriendState.Outgoing:
                contact.Friend = FriendState.Friends;
                break;
            case FriendAction.Remove when was is FriendState.Friends or FriendState.Incoming or FriendState.Outgoing:
                contact.Friend = FriendState.None;
                break;
        }
        Store.SaveContacts();
        ContactChanged?.Invoke(sender);
        if (contact.Friend != was)
        {
            if (contact.Friend == FriendState.Incoming) FriendRequestReceived?.Invoke(sender);
            FriendChangedByPeer?.Invoke(sender, was, contact.Friend);
        }
        return DirectReceive.Friend;
    }

    private DirectReceive OnAck(Guid sender, DirectContact? contact, byte[] pair, ReadOnlySpan<byte> body, DateTimeOffset now)
    {
        if (contact is null || !DirectCrypto.TryOpenAck(pair, sender, Self, body, out var id)) return DirectReceive.Ignored;
        if (!_outbox.Remove((sender, id), out var item)) return DirectReceive.Duplicate;
        var delivered = item.Record with { State = DirectState.Delivered, DeliveredAt = now };
        Store.Append(sender, delivered);
        if (delivered.Friend == FriendAction.None) MessageChanged?.Invoke(sender, delivered);
        if (!_outbox.Keys.Any(k => k.Peer == sender))
        {
            contact.HasPending = false;
            Store.SaveContacts();
        }
        return DirectReceive.Delivered;
    }

    /// <summary>"📷 Imagem" ou o começo do texto (para a lista de conversas e os avisos).</summary>
    public static string Preview(DirectRecord record)
    {
        var text = record.Text.ReplaceLineEndings(" ");
        if (text.Length > PreviewLength) text = text[..PreviewLength].TrimEnd() + "…";
        if (record.Sticker is { } sticker) return sticker.Name.Length == 0 ? "🖼️ Figurinha" : $"🖼️ Figurinha: {sticker.Name}";
        if (record.Voice is { } voice) return text.Length == 0 ? $"🎤 Mensagem de voz ({voice.DurationText})" : $"🎤 {text}";
        if (record.File is { } file) return text.Length == 0 ? $"📎 {file.Name}" : $"📎 {text}";
        return record.Image is null ? text : text.Length == 0 ? "📷 Imagem" : $"📷 {text}";
    }

    private bool TrySend(Guid peer, Outgoing item, DateTimeOffset now)
    {
        if (Store.Find(peer) is not { IdentityKey: { } key } || !_transport.CanReach(peer, key))
        {
            // A pessoa não está em nenhuma sala agora (ou só aparece com outra chave): espera ela voltar.
            item.Next = now + FastRetry;
            return false;
        }
        if (_identity.PairKey(key, Self, peer) is not { } pair)
        {
            item.Next = now + SlowRetry;
            return false;
        }
        var record = item.Record;
        var body = DirectCrypto.SealMessage(pair, Self, peer, record.Id, record.Time, new DirectPayload(record.Text, record.Image, record.File, record.Voice, record.Sticker, record.Friend));
        var sent = _transport.Send(peer, key, RoomPacket.Direct(Self, body));
        item.Attempts++;
        item.Next = now + (item.Attempts < FastAttempts ? FastRetry : SlowRetry);
        // A confirmação pode ter chegado durante o envio: aí a mensagem já está entregue e não volta para "enviada".
        if (sent && record.State == DirectState.Pending && _outbox.TryGetValue((peer, record.Id), out var current) && current == item)
        {
            item.Record = record with { State = DirectState.Sent };
            Store.Append(peer, item.Record);
            if (record.Friend == FriendAction.None) MessageChanged?.Invoke(peer, item.Record);
        }
        return sent;
    }

    private Outgoing Queue(Guid peer, DirectRecord record, DateTimeOffset next)
    {
        if (_outbox.TryGetValue((peer, record.Id), out var existing)) return existing;
        if (_outbox.Count >= MaxOutbox)
        {
            // A mais antiga sai da fila (continua guardada como não enviada e volta da próxima vez que o ScreenFlow abrir).
            var oldest = _outbox.MinBy(entry => entry.Value.Record.Time).Key;
            _outbox.Remove(oldest);
        }
        var item = new Outgoing(record) { Next = next };
        _outbox[(peer, record.Id)] = item;
        return item;
    }

    private HashSet<ulong> Seen(Guid peer)
    {
        if (_seen.TryGetValue(peer, out var seen)) return seen;
        seen = Store.Load(peer).Where(r => r.Author == peer).Select(r => r.Id).ToHashSet();
        _seen[peer] = seen;
        return seen;
    }

    private static bool Rename(DirectContact contact, string name)
    {
        var clean = RoomPacket.CleanName(name);
        if (clean.Length == 0 || clean == contact.Name) return false;
        contact.Name = clean;
        return true;
    }

    private static bool Notice(DirectContact contact, string announcedKey)
    {
        if (!DirectIdentity.IsValidPublicKey(announcedKey)) return false;
        if (contact.IdentityKey is null)
        {
            contact.IdentityKey = announcedKey;
            contact.ChangedKey = null;
            return true;
        }
        if (contact.IdentityKey == announcedKey || contact.ChangedKey == announcedKey) return false;
        contact.ChangedKey = announcedKey;
        return true;
    }

    private static ulong NewId()
    {
        Span<byte> bytes = stackalloc byte[8];
        RandomNumberGenerator.Fill(bytes);
        return BitConverter.ToUInt64(bytes) | 1; // nunca 0
    }

    private sealed class Outgoing(DirectRecord record)
    {
        public DirectRecord Record { get; set; } = record;
        public int Attempts { get; set; }
        public DateTimeOffset Next { get; set; }
    }
}
