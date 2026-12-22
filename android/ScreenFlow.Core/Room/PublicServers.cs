using ScreenFlow.Core.Security;
using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.7.0) Um servidor público anunciado na rede (Radmin, Tailscale ou rede local). O anúncio diz o nome, quantas pessoas
/// estão nele e quem é o dono (a chave de assinatura dele) e vai assinado pelo dono. A chave do servidor NUNCA vai no
/// anúncio: quem quer entrar pede ao dono, que responde com o convite cifrado só para quem pediu.
/// </summary>
public sealed record PublicServerAd(Guid Owner, byte[] OwnerKey, byte[] Tag, string Name, int Members, long Time)
{
    /// <summary>Identifica o anúncio: o servidor (etiqueta) e o dono.</summary>
    public string Key => $"{Convert.ToHexString(Tag)}/{Owner:N}";

    /// <summary>A etiqueta do servidor em hexa (a mesma que <see cref="RoomSpace.Tag"/>).</summary>
    public string TagText => Convert.ToHexString(Tag).ToLowerInvariant();
}

/// <summary>(1.7.0) Os pacotes da descoberta de servidores públicos: anúncio, pedido e resposta. Tudo conferido, com tamanhos fixos.</summary>
public static class PublicServerPackets
{
    public const byte Format = 1;
    public const int MaxNameBytes = RoomSpace.MaxNameLength * 4;
    public const int MaxMembers = RoomPeerTable.MaxPeers;
    /// <summary>Quanto o relógio de quem anuncia ou pede pode estar diferente do nosso.</summary>
    public static readonly TimeSpan MaxSkew = TimeSpan.FromMinutes(2);
    public const int MaxInviteChars = 400;
    private const int EphemeralBytes = 65;
    private const int NonceBytes = 12;
    private const int AeadTagBytes = 16;

    // ───────────────────────── Anúncio ─────────────────────────

    private static byte[] AdSigned(Guid owner, ReadOnlySpan<byte> body)
    {
        var data = new byte[7 + 16 + body.Length];
        "SFPUB1\0"u8.CopyTo(data);
        owner.TryWriteBytes(data.AsSpan(7, 16), bigEndian: true, out _);
        body.CopyTo(data.AsSpan(23));
        return data;
    }

    /// <summary>O anúncio do servidor, assinado por <paramref name="signer"/> (a chave do dono). A etiqueta tem <see cref="RoomKeys.TagBytes"/> bytes.</summary>
    public static byte[] Ad(Guid owner, SpaceSigner signer, ReadOnlySpan<byte> tag, string name, int members, DateTimeOffset now)
    {
        if (tag.Length != RoomKeys.TagBytes) throw new ArgumentException("Etiqueta com tamanho errado.", nameof(tag));
        var nameBytes = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(RoomSpace.CleanName(name), MaxNameBytes));
        var body = new byte[1 + RoomKeys.TagBytes + 2 + 8 + SpaceSigner.PublicKeyBytes + 1 + nameBytes.Length];
        var offset = 0;
        body[offset++] = Format;
        tag.CopyTo(body.AsSpan(offset)); offset += RoomKeys.TagBytes;
        BinaryPrimitives.WriteUInt16BigEndian(body.AsSpan(offset), (ushort)Math.Clamp(members, 0, MaxMembers)); offset += 2;
        BinaryPrimitives.WriteInt64BigEndian(body.AsSpan(offset), now.ToUnixTimeMilliseconds()); offset += 8;
        signer.PublicKey.CopyTo(body, offset); offset += SpaceSigner.PublicKeyBytes;
        body[offset++] = (byte)nameBytes.Length;
        nameBytes.CopyTo(body, offset);
        var signature = signer.Sign(AdSigned(owner, body));
        var packet = new byte[RoomPacket.HeaderSize + body.Length + SpaceSigner.SignatureBytes];
        RoomPacket.WriteHeader(packet, RoomPacketType.PublicServerAd, owner);
        body.CopyTo(packet, RoomPacket.HeaderSize);
        signature.CopyTo(packet, RoomPacket.HeaderSize + body.Length);
        return packet;
    }

    /// <summary>
    /// Lê e confere um anúncio: formato, tamanhos, hora (não pode estar muito fora do relógio daqui) e a assinatura com a
    /// chave que o próprio anúncio traz. Isso prova que quem anuncia tem a chave de assinatura do dono, não que o servidor existe.
    /// </summary>
    public static bool TryReadAd(ReadOnlySpan<byte> packet, DateTimeOffset now, out PublicServerAd ad)
    {
        ad = null!;
        if (!RoomPacket.TryReadHeader(packet, out var type, out var owner) || type != RoomPacketType.PublicServerAd) return false;
        var body = packet[RoomPacket.HeaderSize..];
        var minimum = 1 + RoomKeys.TagBytes + 2 + 8 + SpaceSigner.PublicKeyBytes + 1 + SpaceSigner.SignatureBytes;
        if (body.Length < minimum || body[0] != Format) return false;
        var offset = 1;
        var tag = body.Slice(offset, RoomKeys.TagBytes).ToArray(); offset += RoomKeys.TagBytes;
        var members = BinaryPrimitives.ReadUInt16BigEndian(body[offset..]); offset += 2;
        var time = BinaryPrimitives.ReadInt64BigEndian(body[offset..]); offset += 8;
        var key = body.Slice(offset, SpaceSigner.PublicKeyBytes).ToArray(); offset += SpaceSigner.PublicKeyBytes;
        var nameLength = body[offset++];
        if (nameLength > MaxNameBytes || body.Length != offset + nameLength + SpaceSigner.SignatureBytes) return false;
        if (members > MaxMembers || !SpaceSigner.IsValidPublicKey(key)) return false;
        if (Math.Abs(now.ToUnixTimeMilliseconds() - time) > (long)MaxSkew.TotalMilliseconds) return false;
        string name;
        try { name = new UTF8Encoding(false, true).GetString(body.Slice(offset, nameLength)); }
        catch (DecoderFallbackException) { return false; }
        var clean = RoomSpace.CleanName(name);
        if (clean.Length == 0 || clean != name) return false;
        var signedLength = offset + nameLength;
        if (!SpaceSigner.Verify(key, AdSigned(owner, body[..signedLength]), body[signedLength..])) return false;
        ad = new PublicServerAd(owner, key, tag, clean, members, time);
        return true;
    }

    // ───────────────────────── Pedido de entrada ─────────────────────────

    /// <summary>O pedido: quem pede (o id no pacote), o servidor (etiqueta) e a chave de troca descartável de quem pede.</summary>
    public static byte[] Join(Guid requester, ReadOnlySpan<byte> tag, ReadOnlySpan<byte> ephemeralKey, DateTimeOffset now)
    {
        if (tag.Length != RoomKeys.TagBytes || ephemeralKey.Length != EphemeralBytes || ephemeralKey[0] != 0x04) throw new ArgumentException("Pedido inválido.");
        var packet = new byte[RoomPacket.HeaderSize + 1 + RoomKeys.TagBytes + 8 + EphemeralBytes];
        var offset = RoomPacket.WriteHeader(packet, RoomPacketType.PublicServerJoin, requester);
        packet[offset++] = Format;
        tag.CopyTo(packet.AsSpan(offset)); offset += RoomKeys.TagBytes;
        BinaryPrimitives.WriteInt64BigEndian(packet.AsSpan(offset), now.ToUnixTimeMilliseconds()); offset += 8;
        ephemeralKey.CopyTo(packet.AsSpan(offset));
        return packet;
    }

    public static bool TryReadJoin(ReadOnlySpan<byte> packet, DateTimeOffset now, out Guid requester, out byte[] tag, out byte[] ephemeralKey)
    {
        tag = [];
        ephemeralKey = [];
        if (!RoomPacket.TryReadHeader(packet, out var type, out requester) || type != RoomPacketType.PublicServerJoin) return false;
        var body = packet[RoomPacket.HeaderSize..];
        if (body.Length != 1 + RoomKeys.TagBytes + 8 + EphemeralBytes || body[0] != Format) return false;
        var time = BinaryPrimitives.ReadInt64BigEndian(body[(1 + RoomKeys.TagBytes)..]);
        if (Math.Abs(now.ToUnixTimeMilliseconds() - time) > (long)MaxSkew.TotalMilliseconds) return false;
        var key = body[(1 + RoomKeys.TagBytes + 8)..];
        if (key[0] != 0x04 || !IsOnCurve(key)) return false;
        tag = body.Slice(1, RoomKeys.TagBytes).ToArray();
        ephemeralKey = key.ToArray();
        return true;
    }

    // ───────────────────────── Resposta (o convite) ─────────────────────────

    private static byte[] InviteSigned(Guid owner, ReadOnlySpan<byte> body)
    {
        var data = new byte[8 + 16 + body.Length];
        "SFPUBI1\0"u8.CopyTo(data);
        owner.TryWriteBytes(data.AsSpan(8, 16), bigEndian: true, out _);
        body.CopyTo(data.AsSpan(24));
        return data;
    }

    private static byte[] Associated(ReadOnlySpan<byte> tag, Guid requester, ReadOnlySpan<byte> requesterKey, ReadOnlySpan<byte> ownerKey)
    {
        var data = new byte[RoomKeys.TagBytes + 16 + EphemeralBytes * 2];
        tag.CopyTo(data);
        requester.TryWriteBytes(data.AsSpan(RoomKeys.TagBytes, 16), bigEndian: true, out _);
        requesterKey.CopyTo(data.AsSpan(RoomKeys.TagBytes + 16));
        ownerKey.CopyTo(data.AsSpan(RoomKeys.TagBytes + 16 + EphemeralBytes));
        return data;
    }

    /// <summary>
    /// A resposta do dono ao pedido de <paramref name="requester"/>: o convite (<paramref name="inviteCode"/>) cifrado com uma
    /// chave que só nasce da chave descartável de quem pediu e de uma nova do dono (nada que passa pela rede abre o
    /// convite), e a resposta toda assinada pelo dono.
    /// </summary>
    public static byte[] Invite(Guid owner, SpaceSigner signer, Guid requester, ReadOnlySpan<byte> tag, ReadOnlySpan<byte> requesterKey, string inviteCode, DateTimeOffset now)
    {
        var plain = Encoding.UTF8.GetBytes(inviteCode);
        if (tag.Length != RoomKeys.TagBytes || plain.Length is 0 || inviteCode.Length > MaxInviteChars) throw new ArgumentException("Convite inválido.");
        using var mine = ECDiffieHellman.Create(ECCurve.NamedCurves.nistP256);
        var q = mine.ExportParameters(false).Q;
        byte[] ownerKey = [0x04, .. q.X!, .. q.Y!];
        var key = Agree(mine, requesterKey);
        var nonce = RandomNumberGenerator.GetBytes(NonceBytes);
        var cipher = new byte[plain.Length];
        var aeadTag = new byte[AeadTagBytes];
        using (var aes = new AesGcm(key, AeadTagBytes)) aes.Seal(nonce, plain, cipher, aeadTag, Associated(tag, requester, requesterKey, ownerKey));
        var body = new byte[1 + RoomKeys.TagBytes + 16 + EphemeralBytes * 2 + 8 + NonceBytes + 2 + cipher.Length + AeadTagBytes];
        var offset = 0;
        body[offset++] = Format;
        tag.CopyTo(body.AsSpan(offset)); offset += RoomKeys.TagBytes;
        requester.TryWriteBytes(body.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        requesterKey.CopyTo(body.AsSpan(offset)); offset += EphemeralBytes;
        ownerKey.CopyTo(body, offset); offset += EphemeralBytes;
        BinaryPrimitives.WriteInt64BigEndian(body.AsSpan(offset), now.ToUnixTimeMilliseconds()); offset += 8;
        nonce.CopyTo(body, offset); offset += NonceBytes;
        BinaryPrimitives.WriteUInt16BigEndian(body.AsSpan(offset), (ushort)cipher.Length); offset += 2;
        cipher.CopyTo(body, offset); offset += cipher.Length;
        aeadTag.CopyTo(body, offset);
        var signature = signer.Sign(InviteSigned(owner, body));
        var packet = new byte[RoomPacket.HeaderSize + body.Length + SpaceSigner.SignatureBytes];
        RoomPacket.WriteHeader(packet, RoomPacketType.PublicServerInvite, owner);
        body.CopyTo(packet, RoomPacket.HeaderSize);
        signature.CopyTo(packet, RoomPacket.HeaderSize + body.Length);
        return packet;
    }

    /// <summary>
    /// Abre a resposta: confere a assinatura com a chave do dono que veio no anúncio (<paramref name="ad"/>), que é para
    /// <paramref name="self"/> e para o pedido que <paramref name="requesterKey"/> (a chave descartável, com a privada em
    /// <paramref name="requesterPrivate"/>) fez, que não é velha, e decifra. Depois confere se o convite é mesmo do servidor e do dono do anúncio.
    /// </summary>
    public static bool TryOpenInvite(ReadOnlySpan<byte> packet, DateTimeOffset now, PublicServerAd ad, Guid self, ECDiffieHellman requesterPrivate,
        ReadOnlySpan<byte> requesterKey, out SpaceInvite invite, out string code)
    {
        invite = null!;
        code = string.Empty;
        if (!RoomPacket.TryReadHeader(packet, out var type, out var owner) || type != RoomPacketType.PublicServerInvite || owner != ad.Owner) return false;
        var body = packet[RoomPacket.HeaderSize..];
        var fixedBytes = 1 + RoomKeys.TagBytes + 16 + EphemeralBytes * 2 + 8 + NonceBytes + 2;
        if (body.Length < fixedBytes + 1 + AeadTagBytes + SpaceSigner.SignatureBytes || body[0] != Format) return false;
        var cipherLength = BinaryPrimitives.ReadUInt16BigEndian(body[(fixedBytes - 2)..]);
        if (cipherLength is 0 or > MaxInviteChars * 4 || body.Length != fixedBytes + cipherLength + AeadTagBytes + SpaceSigner.SignatureBytes) return false;
        var signedLength = body.Length - SpaceSigner.SignatureBytes;
        if (!SpaceSigner.Verify(ad.OwnerKey, InviteSigned(owner, body[..signedLength]), body[signedLength..])) return false;
        var offset = 1;
        var tag = body.Slice(offset, RoomKeys.TagBytes); offset += RoomKeys.TagBytes;
        var requester = new Guid(body.Slice(offset, 16), bigEndian: true); offset += 16;
        var mineKey = body.Slice(offset, EphemeralBytes); offset += EphemeralBytes;
        var ownerKey = body.Slice(offset, EphemeralBytes); offset += EphemeralBytes;
        var time = BinaryPrimitives.ReadInt64BigEndian(body[offset..]); offset += 8;
        var nonce = body.Slice(offset, NonceBytes); offset += NonceBytes + 2;
        var cipher = body.Slice(offset, cipherLength); offset += cipherLength;
        var aeadTag = body.Slice(offset, AeadTagBytes);
        if (requester != self || !tag.SequenceEqual(ad.Tag) || !mineKey.SequenceEqual(requesterKey) || ownerKey[0] != 0x04 || !IsOnCurve(ownerKey)) return false;
        if (Math.Abs(now.ToUnixTimeMilliseconds() - time) > (long)MaxSkew.TotalMilliseconds) return false;
        try
        {
            var key = Agree(requesterPrivate, ownerKey);
            var plain = new byte[cipherLength];
            using (var aes = new AesGcm(key, AeadTagBytes)) aes.Open(nonce, cipher, aeadTag, plain, Associated(tag, self, mineKey, ownerKey));
            code = new UTF8Encoding(false, true).GetString(plain);
        }
        catch (Exception exception) when (exception is CryptographicException or PlatformNotSupportedException or DecoderFallbackException or ArgumentException) { return false; }
        if (code.Length > MaxInviteChars || !SpaceInvite.TryParse(code, out var parsed)) return false;
        // Quem responde só vale se o convite for do servidor e do dono que o anúncio disse.
        if (!RoomKeys.Tag(parsed.Secret).AsSpan().SequenceEqual(ad.Tag)) return false;
        if (parsed.Owner is not { } hint || hint.Owner != ad.Owner || !SpaceSigner.ShortHash(ad.OwnerKey).AsSpan().SequenceEqual(hint.KeyHash)) return false;
        invite = parsed;
        return true;
    }

    /// <summary>Uma chave descartável de troca (ECDH P-256) e a pública dela em 65 bytes.</summary>
    public static ECDiffieHellman NewEphemeral(out byte[] publicKey)
    {
        var key = ECDiffieHellman.Create(ECCurve.NamedCurves.nistP256);
        var q = key.ExportParameters(false).Q;
        publicKey = [0x04, .. q.X!, .. q.Y!];
        return key;
    }

    private static byte[] Agree(ECDiffieHellman mine, ReadOnlySpan<byte> otherPublic)
    {
        using var other = ECDiffieHellman.Create(new ECParameters
        {
            Curve = ECCurve.NamedCurves.nistP256,
            Q = new ECPoint { X = otherPublic[1..33].ToArray(), Y = otherPublic[33..65].ToArray() },
        });
        var shared = mine.DeriveRawSecretAgreement(other.PublicKey);
        return HKDF.DeriveKey(HashAlgorithmName.SHA256, shared, 32, null, "ScreenFlow servidor publico v1"u8.ToArray());
    }

    private static bool IsOnCurve(ReadOnlySpan<byte> key)
    {
        try
        {
            using var other = ECDiffieHellman.Create(new ECParameters
            {
                Curve = ECCurve.NamedCurves.nistP256,
                Q = new ECPoint { X = key[1..33].ToArray(), Y = key[33..65].ToArray() },
            });
            return true;
        }
        // No Windows (CNG) um ponto fora da curva dá PlatformNotSupportedException, não CryptographicException.
        catch (Exception exception) when (exception is CryptographicException or PlatformNotSupportedException) { return false; }
    }
}

/// <summary>
/// (1.7.0) Os servidores públicos que este PC está vendo na rede. Guarda poucos (e poucos por origem), esquece o que
/// parou de anunciar e ignora anúncio mais velho que o que já tem do mesmo servidor.
/// </summary>
public sealed class PublicServerBook
{
    public const int MaxServers = 64;
    public const int MaxPerSource = 4;
    public static readonly TimeSpan Expire = TimeSpan.FromSeconds(20);

    private sealed record Entry(PublicServerAd Ad, string Source, DateTimeOffset Seen);

    private readonly object _gate = new();
    private readonly Dictionary<string, Entry> _entries = [];

    /// <summary>Guarda (ou atualiza) um anúncio já conferido. Devolve se a lista mudou (servidor novo ou dados diferentes).</summary>
    public bool Accept(PublicServerAd ad, string source, DateTimeOffset now)
    {
        lock (_gate)
        {
            Prune(now);
            if (_entries.TryGetValue(ad.Key, out var known))
            {
                // Repetição de um anúncio igual ou mais velho (por outra origem, inclusive) não muda nada: assim ninguém
                // "puxa" para si os pedidos de entrada reenviando o anúncio do dono.
                if (ad.Time <= known.Ad.Time) return false;
                _entries[ad.Key] = new Entry(ad, source, now);
                return known.Ad.Name != ad.Name || known.Ad.Members != ad.Members || known.Source != source;
            }
            if (_entries.Count >= MaxServers || _entries.Values.Count(e => e.Source == source) >= MaxPerSource) return false;
            _entries[ad.Key] = new Entry(ad, source, now);
            return true;
        }
    }

    /// <summary>Os anúncios vivos (do que tem mais gente para o que tem menos) e de onde vieram.</summary>
    public IReadOnlyList<(PublicServerAd Ad, string Source)> Current(DateTimeOffset now)
    {
        lock (_gate)
        {
            Prune(now);
            return _entries.Values.OrderByDescending(e => e.Ad.Members).ThenBy(e => e.Ad.Name, StringComparer.CurrentCultureIgnoreCase)
                .Select(e => (e.Ad, e.Source)).ToList();
        }
    }

    public (PublicServerAd Ad, string Source)? Find(string key, DateTimeOffset now)
    {
        lock (_gate)
        {
            Prune(now);
            return _entries.TryGetValue(key, out var entry) ? (entry.Ad, entry.Source) : null;
        }
    }

    private void Prune(DateTimeOffset now)
    {
        foreach (var key in _entries.Where(e => now - e.Value.Seen > Expire).Select(e => e.Key).ToList()) _entries.Remove(key);
    }
}

/// <summary>
/// (1.7.0) Limite de abuso: no máximo <c>perSource</c> eventos por origem e <c>total</c> no geral, dentro de uma janela.
/// Serve para os anúncios que chegam, os pedidos de entrada e as respostas que o dono manda.
/// </summary>
public sealed class PublicServerLimiter(int perSource, int total, TimeSpan window)
{
    private readonly object _gate = new();
    private readonly Dictionary<string, Queue<DateTimeOffset>> _bySource = [];
    private readonly Queue<DateTimeOffset> _all = new();

    /// <summary>Pode deixar passar mais um evento desta origem? Se sim, já conta.</summary>
    public bool Allow(string source, DateTimeOffset now)
    {
        lock (_gate)
        {
            Trim(_all, now);
            if (_all.Count >= total) return false;
            if (_bySource.Count > 512) foreach (var key in _bySource.Where(p => p.Value.Count == 0 || now - p.Value.Peek() > window).Select(p => p.Key).ToList()) _bySource.Remove(key);
            if (!_bySource.TryGetValue(source, out var queue))
            {
                if (_bySource.Count >= 1024) return false;
                _bySource[source] = queue = new Queue<DateTimeOffset>();
            }
            Trim(queue, now);
            if (queue.Count >= perSource) return false;
            queue.Enqueue(now);
            _all.Enqueue(now);
            return true;
        }
    }

    private void Trim(Queue<DateTimeOffset> queue, DateTimeOffset now)
    {
        while (queue.Count > 0 && now - queue.Peek() > window) queue.Dequeue();
    }
}
