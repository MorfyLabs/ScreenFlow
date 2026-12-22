using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

/// <summary>Classe da mensagem STUN (RFC 8489 §5).</summary>
public enum StunClass : byte { Request = 0, Indication = 1, Success = 2, Error = 3 }

/// <summary>Métodos STUN usados aqui: Binding (RFC 8489) e os do TURN (RFC 8656).</summary>
public static class StunMethod
{
    public const ushort Binding = 0x001;
    public const ushort Allocate = 0x003;
    public const ushort Refresh = 0x004;
    public const ushort Send = 0x006;
    public const ushort Data = 0x007;
    public const ushort CreatePermission = 0x008;
    public const ushort ChannelBind = 0x009;
}

/// <summary>Tipos de atributo (RFC 8489, RFC 8445, RFC 8656).</summary>
public static class StunAttribute
{
    public const ushort MappedAddress = 0x0001;
    public const ushort Username = 0x0006;
    public const ushort MessageIntegrity = 0x0008;
    public const ushort ErrorCode = 0x0009;
    public const ushort UnknownAttributes = 0x000A;
    public const ushort ChannelNumber = 0x000C;
    public const ushort Lifetime = 0x000D;
    public const ushort XorPeerAddress = 0x0012;
    public const ushort Data = 0x0013;
    public const ushort Realm = 0x0014;
    public const ushort Nonce = 0x0015;
    public const ushort XorRelayedAddress = 0x0016;
    public const ushort RequestedAddressFamily = 0x0017;
    public const ushort RequestedTransport = 0x0019;
    public const ushort DontFragment = 0x001A;
    public const ushort XorMappedAddress = 0x0020;
    public const ushort Priority = 0x0024;
    public const ushort UseCandidate = 0x0025;
    public const ushort AdditionalAddressFamily = 0x8000;
    public const ushort AddressErrorCode = 0x8001;
    public const ushort Software = 0x8022;
    public const ushort Fingerprint = 0x8028;
    public const ushort IceControlled = 0x8029;
    public const ushort IceControlling = 0x802A;

    /// <summary>Atributos que o ScreenFlow entende. Um pedido com outro atributo "obrigatório de entender" (abaixo de 0x8000) é recusado com 420.</summary>
    public static bool IsKnown(ushort type) => type is MappedAddress or Username or MessageIntegrity or ErrorCode or UnknownAttributes
        or ChannelNumber or Lifetime or XorPeerAddress or Data or Realm or Nonce or XorRelayedAddress or RequestedAddressFamily
        or RequestedTransport or DontFragment or XorMappedAddress or Priority or UseCandidate || type >= 0x8000;
}

/// <summary>
/// Uma mensagem STUN (RFC 8489) já conferida na estrutura: cabeçalho de 20 bytes, cookie, atributos alinhados em 4 bytes, no
/// máximo <see cref="MaxAttributes"/>. MESSAGE-INTEGRITY (HMAC-SHA1) e FINGERPRINT (CRC-32) são conferidos sobre os bytes
/// originais (<see cref="VerifyIntegrity"/>, <see cref="HasValidFingerprint"/>), nunca sobre uma cópia reconstruída.
/// </summary>
public sealed class StunMessage
{
    public const uint MagicCookie = 0x2112A442;
    public const int HeaderBytes = 20;
    public const int MaxAttributes = 48;
    public const int MaxBytes = 1500;
    private const uint FingerprintXor = 0x5354554E;

    private readonly List<(ushort Type, int Offset, int Length)> _attributes = [];
    private readonly byte[] _raw;
    private int _integrityOffset = -1;
    private int _fingerprintOffset = -1;

    private StunMessage(byte[] raw, ushort method, StunClass cls)
    {
        _raw = raw;
        Method = method;
        Class = cls;
    }

    public ushort Method { get; }
    public StunClass Class { get; }
    public ReadOnlySpan<byte> TransactionId => _raw.AsSpan(8, 12);
    public byte[] TransactionIdArray => _raw[8..20];
    public ReadOnlySpan<byte> Raw => _raw;
    public bool HasIntegrity => _integrityOffset >= 0;
    public bool HasFingerprint => _fingerprintOffset >= 0;
    public IEnumerable<ushort> AttributeTypes => _attributes.Select(a => a.Type);

    /// <summary>Os dois primeiros bits zero, o cookie no lugar e o tamanho batendo: dá para separar STUN do resto no mesmo socket.</summary>
    public static bool IsStun(ReadOnlySpan<byte> data)
        => data.Length >= HeaderBytes && (data[0] & 0xC0) == 0 && BinaryPrimitives.ReadUInt32BigEndian(data[4..]) == MagicCookie
           && BinaryPrimitives.ReadUInt16BigEndian(data[2..]) == data.Length - HeaderBytes && (data.Length & 3) == 0;

    public static ushort TypeOf(ushort method, StunClass cls)
        => (ushort)((method & 0x000F) | ((method & 0x0070) << 1) | ((method & 0x0F80) << 2) | (((int)cls & 1) << 4) | (((int)cls & 2) << 7));

    public static (ushort Method, StunClass Class) SplitType(ushort type)
        => ((ushort)((type & 0x000F) | ((type & 0x00E0) >> 1) | ((type & 0x3E00) >> 2)), (StunClass)(((type >> 4) & 1) | ((type >> 7) & 2)));

    /// <summary>Lê uma mensagem. null se a estrutura não for STUN válida (atributo cortado, fora do lugar, demais, FINGERPRINT não é o último...).</summary>
    public static StunMessage? TryParse(ReadOnlySpan<byte> data)
    {
        if (!IsStun(data) || data.Length > MaxBytes) return null;
        var (method, cls) = SplitType(BinaryPrimitives.ReadUInt16BigEndian(data));
        var message = new StunMessage(data.ToArray(), method, cls);
        var at = HeaderBytes;
        while (at < data.Length)
        {
            if (at + 4 > data.Length || message._attributes.Count >= MaxAttributes) return null;
            var type = BinaryPrimitives.ReadUInt16BigEndian(data[at..]);
            var length = BinaryPrimitives.ReadUInt16BigEndian(data[(at + 2)..]);
            var body = at + 4;
            var padded = (length + 3) & ~3;
            if (body + padded > data.Length) return null;
            // Depois do FINGERPRINT nada vem; depois do MESSAGE-INTEGRITY só pode vir o FINGERPRINT (RFC 8489 §14.5).
            if (message._fingerprintOffset >= 0) return null;
            if (message._integrityOffset >= 0 && type != StunAttribute.Fingerprint) return null;
            if (type == StunAttribute.MessageIntegrity)
            {
                if (length != 20) return null;
                message._integrityOffset = at;
            }
            else if (type == StunAttribute.Fingerprint)
            {
                if (length != 4) return null;
                message._fingerprintOffset = at;
            }
            message._attributes.Add((type, body, length));
            at = body + padded;
        }
        return message;
    }

    public bool Has(ushort type) => _attributes.Any(a => a.Type == type);

    /// <summary>O primeiro atributo desse tipo (os repetidos são ignorados, como manda o RFC).</summary>
    public ReadOnlySpan<byte> Get(ushort type)
    {
        foreach (var a in _attributes)
            if (a.Type == type) return _raw.AsSpan(a.Offset, a.Length);
        return default;
    }

    public IEnumerable<byte[]> GetAll(ushort type) => _attributes.Where(a => a.Type == type).Select(a => _raw.AsSpan(a.Offset, a.Length).ToArray()).ToList();

    public string? GetString(ushort type) => Has(type) ? Encoding.UTF8.GetString(Get(type)) : null;

    public uint? GetUInt32(ushort type) => Get(type) is { Length: 4 } v ? BinaryPrimitives.ReadUInt32BigEndian(v) : null;

    public ulong? GetUInt64(ushort type) => Get(type) is { Length: 8 } v ? BinaryPrimitives.ReadUInt64BigEndian(v) : null;

    public IPEndPoint? GetXorAddress(ushort type) => Has(type) ? StunAddress.Read(Get(type), true, TransactionId) : null;

    public IEnumerable<IPEndPoint> GetXorAddresses(ushort type)
        => _attributes.Where(a => a.Type == type).Select(a => StunAddress.Read(_raw.AsSpan(a.Offset, a.Length), true, TransactionId)).OfType<IPEndPoint>().ToList();

    public IPEndPoint? GetMappedAddress() => GetXorAddress(StunAttribute.XorMappedAddress)
        ?? (Has(StunAttribute.MappedAddress) ? StunAddress.Read(Get(StunAttribute.MappedAddress), false, TransactionId) : null);

    /// <summary>O código de erro (300-699) e o texto, ou null.</summary>
    public (int Code, string Reason)? GetError()
    {
        var value = Get(StunAttribute.ErrorCode);
        if (value.Length < 4) return null;
        var code = (value[2] & 0x07) * 100 + value[3];
        if (code is < 300 or > 699) return null;
        return (code, Encoding.UTF8.GetString(value[4..]));
    }

    /// <summary>Confere o FINGERPRINT (CRC-32 do que vem antes, XOR 0x5354554E). Sem o atributo, false.</summary>
    public bool HasValidFingerprint()
    {
        if (_fingerprintOffset < 0) return false;
        var expected = BinaryPrimitives.ReadUInt32BigEndian(_raw.AsSpan(_fingerprintOffset + 4));
        return (Crc32.Compute(_raw.AsSpan(0, _fingerprintOffset)) ^ FingerprintXor) == expected;
    }

    /// <summary>
    /// Confere o MESSAGE-INTEGRITY (HMAC-SHA1) com a chave: a conta vai até antes do atributo, com o campo de tamanho do
    /// cabeçalho valendo como se a mensagem terminasse no fim dele (RFC 8489 §14.5). Comparação em tempo constante.
    /// </summary>
    public bool VerifyIntegrity(ReadOnlySpan<byte> key)
    {
        if (_integrityOffset < 0 || key.Length == 0) return false;
        var covered = _raw.AsSpan(0, _integrityOffset).ToArray();
        BinaryPrimitives.WriteUInt16BigEndian(covered.AsSpan(2), (ushort)(_integrityOffset + 24 - HeaderBytes));
        var mac = HMACSHA1.HashData(key, covered);
        return CryptographicOperations.FixedTimeEquals(mac, _raw.AsSpan(_integrityOffset + 4, 20));
    }

    /// <summary>A chave de credencial de longo prazo do TURN: MD5(usuário ":" realm ":" senha) (RFC 8489 §9.2.2).</summary>
    public static byte[] LongTermKey(string username, string realm, string password)
        => MD5.HashData(Encoding.UTF8.GetBytes($"{username}:{realm}:{password}"));

    /// <summary>A chave de credencial de curto prazo (ICE): a própria senha em UTF-8.</summary>
    public static byte[] ShortTermKey(string password) => Encoding.UTF8.GetBytes(password);
}

/// <summary>Monta uma mensagem STUN. <see cref="Build"/> acrescenta MESSAGE-INTEGRITY e FINGERPRINT quando pedido.</summary>
public sealed class StunBuilder
{
    private readonly List<byte> _body = new(128);
    private readonly ushort _type;
    private readonly byte[] _transaction;

    public StunBuilder(ushort method, StunClass cls, ReadOnlySpan<byte> transactionId = default)
    {
        _type = StunMessage.TypeOf(method, cls);
        _transaction = transactionId.Length == 12 ? transactionId.ToArray() : RandomNumberGenerator.GetBytes(12);
    }

    public byte[] TransactionId => _transaction;

    public StunBuilder Add(ushort type, ReadOnlySpan<byte> value)
    {
        if (value.Length > ushort.MaxValue) throw new ArgumentOutOfRangeException(nameof(value));
        _body.Add((byte)(type >> 8));
        _body.Add((byte)type);
        _body.Add((byte)(value.Length >> 8));
        _body.Add((byte)value.Length);
        foreach (var b in value) _body.Add(b);
        while ((_body.Count & 3) != 0) _body.Add(0);
        return this;
    }

    public StunBuilder AddString(ushort type, string value) => Add(type, Encoding.UTF8.GetBytes(value));

    public StunBuilder AddUInt32(ushort type, uint value)
    {
        Span<byte> v = stackalloc byte[4];
        BinaryPrimitives.WriteUInt32BigEndian(v, value);
        return Add(type, v);
    }

    public StunBuilder AddUInt64(ushort type, ulong value)
    {
        Span<byte> v = stackalloc byte[8];
        BinaryPrimitives.WriteUInt64BigEndian(v, value);
        return Add(type, v);
    }

    public StunBuilder AddFlag(ushort type) => Add(type, ReadOnlySpan<byte>.Empty);

    public StunBuilder AddXorAddress(ushort type, IPEndPoint endpoint) => Add(type, StunAddress.Write(endpoint, true, _transaction));

    public StunBuilder AddError(int code, string reason)
    {
        var text = Encoding.UTF8.GetBytes(reason);
        var value = new byte[4 + text.Length];
        value[2] = (byte)(code / 100);
        value[3] = (byte)(code % 100);
        text.CopyTo(value, 4);
        return Add(StunAttribute.ErrorCode, value);
    }

    /// <summary>Os bytes da mensagem. Com <paramref name="integrityKey"/>, põe o MESSAGE-INTEGRITY; com <paramref name="fingerprint"/>, o FINGERPRINT por último.</summary>
    public byte[] Build(ReadOnlySpan<byte> integrityKey = default, bool fingerprint = true)
    {
        var size = StunMessage.HeaderBytes + _body.Count + (integrityKey.Length > 0 ? 24 : 0) + (fingerprint ? 8 : 0);
        var data = new byte[size];
        BinaryPrimitives.WriteUInt16BigEndian(data, _type);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(4), StunMessage.MagicCookie);
        _transaction.CopyTo(data, 8);
        _body.CopyTo(data, StunMessage.HeaderBytes);
        var at = StunMessage.HeaderBytes + _body.Count;
        if (integrityKey.Length > 0)
        {
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(2), (ushort)(at + 24 - StunMessage.HeaderBytes));
            var mac = HMACSHA1.HashData(integrityKey, data.AsSpan(0, at));
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(at), StunAttribute.MessageIntegrity);
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(at + 2), 20);
            mac.CopyTo(data, at + 4);
            at += 24;
        }
        if (fingerprint)
        {
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(2), (ushort)(at + 8 - StunMessage.HeaderBytes));
            var crc = Crc32.Compute(data.AsSpan(0, at)) ^ 0x5354554E;
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(at), StunAttribute.Fingerprint);
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(at + 2), 4);
            BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(at + 4), crc);
            at += 8;
        }
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(2), (ushort)(at - StunMessage.HeaderBytes));
        return data;
    }
}

/// <summary>Endereços nos atributos (MAPPED-ADDRESS e as versões com XOR do cookie e da transação).</summary>
public static class StunAddress
{
    public static IPEndPoint? Read(ReadOnlySpan<byte> value, bool xor, ReadOnlySpan<byte> transaction)
    {
        if (value.Length < 8) return null;
        var family = value[1];
        var port = BinaryPrimitives.ReadUInt16BigEndian(value[2..]);
        if (xor) port ^= (ushort)(StunMessage.MagicCookie >> 16);
        var size = family == 0x01 && value.Length == 8 ? 4 : family == 0x02 && value.Length == 20 ? 16 : 0;
        if (size == 0) return null;
        Span<byte> address = stackalloc byte[size];
        value.Slice(4, address.Length).CopyTo(address);
        if (xor)
        {
            Span<byte> mask = stackalloc byte[16];
            BinaryPrimitives.WriteUInt32BigEndian(mask, StunMessage.MagicCookie);
            transaction.CopyTo(mask[4..]);
            for (var i = 0; i < address.Length; i++) address[i] ^= mask[i];
        }
        return new IPEndPoint(new IPAddress(address), port);
    }

    public static byte[] Write(IPEndPoint endpoint, bool xor, ReadOnlySpan<byte> transaction)
    {
        var address = endpoint.Address.IsIPv4MappedToIPv6 ? endpoint.Address.MapToIPv4() : endpoint.Address;
        var bytes = address.GetAddressBytes();
        var value = new byte[4 + bytes.Length];
        value[1] = (byte)(address.AddressFamily == AddressFamily.InterNetwork ? 0x01 : 0x02);
        var port = (ushort)endpoint.Port;
        if (xor) port ^= (ushort)(StunMessage.MagicCookie >> 16);
        BinaryPrimitives.WriteUInt16BigEndian(value.AsSpan(2), port);
        if (xor)
        {
            Span<byte> mask = stackalloc byte[16];
            BinaryPrimitives.WriteUInt32BigEndian(mask, StunMessage.MagicCookie);
            transaction.CopyTo(mask[4..]);
            for (var i = 0; i < bytes.Length; i++) bytes[i] ^= mask[i];
        }
        bytes.CopyTo(value, 4);
        return value;
    }
}

/// <summary>CRC-32 (IEEE 802.3, o mesmo do zlib), usado no FINGERPRINT.</summary>
internal static class Crc32
{
    private static readonly uint[] Table = Create();

    private static uint[] Create()
    {
        var table = new uint[256];
        for (uint i = 0; i < 256; i++)
        {
            var c = i;
            for (var k = 0; k < 8; k++) c = (c & 1) != 0 ? 0xEDB88320 ^ (c >> 1) : c >> 1;
            table[i] = c;
        }
        return table;
    }

    public static uint Compute(ReadOnlySpan<byte> data)
    {
        var crc = 0xFFFFFFFFu;
        foreach (var b in data) crc = Table[(crc ^ b) & 0xFF] ^ (crc >> 8);
        return crc ^ 0xFFFFFFFFu;
    }
}
