using ScreenFlow.Core.Security;
using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork;

public enum MessageType : byte { Hello = 1, Reply = 2, Join = 3, Result = 4, Data = TunnelSession.DataType, Incompatible = 6 }

public enum JoinStatus : byte { Accepted = 0, Pending = 1, Rejected = 2 }

/// <summary>Por que o host recusou ou deixou esperando. Convite inexistente, usado, expirado ou revogado dão o mesmo código (nada de adivinhar convites).</summary>
public enum JoinReason : byte
{
    None = 0,
    InviteRejected = 1,
    Revoked = 2,
    NetworkFull = 3,
    NetworkPaused = 4,
    Incompatible = 5,
    DeclinedByHost = 6,
    AwaitingApproval = 7,
    RateLimited = 8,
}

/// <summary>O convite (identificação + segredo) que o convidado mostra ao host dentro do handshake, já cifrado.</summary>
public sealed record InviteCredential(byte[] Id, byte[] Secret)
{
    public const int IdBytes = 16;
    public const int SecretBytes = 16;
}

/// <summary>O que o convidado pede ao host (depois de o host provar quem é).</summary>
public sealed record JoinRequest(byte[] GuestPublicKey, string DeviceName, InviteCredential? Invite, int PeerVersion);

/// <summary>A resposta do host: aceito (com endereço), esperando aprovação ou recusado.</summary>
public sealed record JoinDecision(JoinStatus Status, JoinReason Reason, int Version, uint LeaseAddress, uint HostAddress, Ipv4Prefix? Prefix, int Mtu, bool PeersAllowed)
{
    public static JoinDecision Reject(JoinReason reason) => new(JoinStatus.Rejected, reason, NetProtocol.Version, 0, 0, null, 0, false);

    public static JoinDecision Wait(JoinReason reason = JoinReason.AwaitingApproval) => new(JoinStatus.Pending, reason, NetProtocol.Version, 0, 0, null, 0, false);
}

/// <summary>
/// O handshake <c>SF-NET-v1</c> (3 mensagens + resposta), no estilo SIGMA-I/TLS 1.3 sobre primitivas padrão da .NET:
/// ECDH P-256 efêmero nos dois lados, ECDSA P-256 nas chaves de longo prazo, HKDF-SHA256 e AES-256-GCM. Não é uma
/// primitiva nova, mas é uma composição própria (não é Noise nem WireGuard) e precisa de revisão criptográfica externa
/// antes de uso amplo; veja TECHNICAL_DECISIONS.md.
/// <list type="number">
/// <item><b>Hello</b> (convidado → host): chaves efêmera, nonce e um MAC que só quem conhece a chave pública do host (do convite) calcula: lixo da internet é descartado sem criptografia cara.</item>
/// <item><b>Reply</b> (host → convidado): efêmera do host, nonce e assinatura do host sobre a transcrição inteira (inclui as versões: sem rebaixamento). O convidado só continua se a assinatura bater com a chave do convite.</item>
/// <item><b>Join</b> (convidado → host), cifrado: chave pública do convidado, assinatura dele sobre a transcrição e, se for a primeira vez, o segredo do convite. O convidado só se identifica depois de conferir o host.</item>
/// <item><b>Result</b> (host → convidado), cifrado: aceito (endereço, rede, MTU), esperando aprovação ou recusado. Só se aceito saem as chaves de dados.</item>
/// </list>
/// </summary>
internal static class HandshakeCodec
{
    public const int HelloSize = 104;
    public const int HelloSigned = 88;
    public const int ReplyHeader = 91;
    public const int EphemeralKeyBytes = 65;
    public const int NonceBytes = 16;
    public const int MaxNameBytes = 32;
    private const int DecisionBytes = 19;

    public static byte[] MacKey(ReadOnlySpan<byte> hostPublicKey)
        => SHA256.HashData([.. Encoding.ASCII.GetBytes("SF-NET-v1 mac1|"), .. hostPublicKey]);

    public static byte[] Mac(ReadOnlySpan<byte> macKey, ReadOnlySpan<byte> signedPart)
        => HMACSHA256.HashData(macKey, signedPart)[..16];

    public static byte[] Hash(ReadOnlySpan<byte> first, ReadOnlySpan<byte> second)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        hash.AppendData(first);
        hash.AppendData(second);
        return hash.GetHashAndReset();
    }

    public static byte[] Statement(string who, ReadOnlySpan<byte> transcript, ReadOnlySpan<byte> extra = default)
        => [.. Encoding.ASCII.GetBytes($"{NetProtocol.Label} {who}|"), .. transcript, .. extra];

    public static byte[] Expand(byte[] prk, string info, ReadOnlySpan<byte> extra = default)
        => HKDF.Expand(HashAlgorithmName.SHA256, prk, 32, [.. Encoding.ASCII.GetBytes($"{NetProtocol.Label} {info}"), .. extra]);

    public static byte[] Seal(byte[] key, ulong counter, ReadOnlySpan<byte> plain, ReadOnlySpan<byte> aad)
    {
        var output = new byte[plain.Length + TunnelSession.TagSize];
        Span<byte> nonce = stackalloc byte[12];
        BinaryPrimitives.WriteUInt64BigEndian(nonce[4..], counter);
        using var aes = new AesGcm(key, TunnelSession.TagSize);
        aes.Seal(nonce, plain, output.AsSpan(0, plain.Length), output.AsSpan(plain.Length), aad);
        return output;
    }

    public static byte[]? Open(byte[] key, ulong counter, ReadOnlySpan<byte> sealedData, ReadOnlySpan<byte> aad)
    {
        if (sealedData.Length < TunnelSession.TagSize) return null;
        var plain = new byte[sealedData.Length - TunnelSession.TagSize];
        Span<byte> nonce = stackalloc byte[12];
        BinaryPrimitives.WriteUInt64BigEndian(nonce[4..], counter);
        try
        {
            using var aes = new AesGcm(key, TunnelSession.TagSize);
            aes.Open(nonce, sealedData[..^TunnelSession.TagSize], sealedData[^TunnelSession.TagSize..], plain, aad);
            return plain;
        }
        catch (CryptographicException)
        {
            return null;
        }
    }

    public static byte[] EncodeRequest(byte[] guestPublicKey, byte[] signature, InviteCredential? invite, string deviceName)
    {
        var name = Encoding.UTF8.GetBytes(Truncate(deviceName, MaxNameBytes));
        var data = new byte[65 + 64 + 1 + 16 + 16 + 1 + name.Length];
        guestPublicKey.CopyTo(data, 0);
        signature.CopyTo(data, 65);
        data[129] = (byte)(invite is null ? 0 : 1);
        invite?.Id.CopyTo(data, 130);
        invite?.Secret.CopyTo(data, 146);
        data[162] = (byte)name.Length;
        name.CopyTo(data, 163);
        return data;
    }

    public static bool TryDecodeRequest(ReadOnlySpan<byte> data, out byte[] guestKey, out byte[] signature, out InviteCredential? invite, out string name)
    {
        guestKey = []; signature = []; invite = null; name = string.Empty;
        if (data.Length < 163 || data[162] > MaxNameBytes || data.Length != 163 + data[162] || data[129] > 1) return false;
        if (!SpaceSigner.IsValidPublicKey(data[..65])) return false;
        guestKey = data[..65].ToArray();
        signature = data.Slice(65, 64).ToArray();
        if (data[129] == 1) invite = new InviteCredential(data.Slice(130, 16).ToArray(), data.Slice(146, 16).ToArray());
        name = CleanName(Encoding.UTF8.GetString(data.Slice(163, data[162])));
        return true;
    }

    public static byte[] EncodeDecision(JoinDecision decision)
    {
        var data = new byte[DecisionBytes];
        data[0] = (byte)decision.Status;
        data[1] = (byte)decision.Reason;
        data[2] = (byte)decision.Version;
        data[3] = (byte)(decision.PeersAllowed ? 1 : 0);
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(4), (ushort)decision.Mtu);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(6), decision.LeaseAddress);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(10), decision.HostAddress);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(14), decision.Prefix?.Network ?? 0);
        data[18] = (byte)(decision.Prefix?.Length ?? 0);
        return data;
    }

    public static JoinDecision? DecodeDecision(ReadOnlySpan<byte> data)
    {
        if (data.Length != DecisionBytes || data[0] > (byte)JoinStatus.Rejected || data[1] > (byte)JoinReason.RateLimited) return null;
        var status = (JoinStatus)data[0];
        var reason = (JoinReason)data[1];
        if (status != JoinStatus.Accepted) return new JoinDecision(status, reason, data[2], 0, 0, null, 0, false);
        var length = data[18];
        if (length is < 8 or > 30) return null;
        var prefix = new Ipv4Prefix(BinaryPrimitives.ReadUInt32BigEndian(data[14..]), length);
        var lease = BinaryPrimitives.ReadUInt32BigEndian(data[6..]);
        var host = BinaryPrimitives.ReadUInt32BigEndian(data[10..]);
        var mtu = BinaryPrimitives.ReadUInt16BigEndian(data[4..]);
        // O convidado não confia cegamente: o endereço dele e o do host precisam estar no prefixo e ser diferentes, e o MTU, razoável.
        if (!prefix.Contains(lease) || !prefix.Contains(host) || lease == host || lease == prefix.Network || lease == prefix.Last) return null;
        if (mtu is < 1280 or > 1450) return null;
        return new JoinDecision(status, reason, data[2], lease, host, prefix, mtu, data[3] == 1);
    }

    private static string Truncate(string text, int bytes)
    {
        var clean = CleanName(text);
        while (Encoding.UTF8.GetByteCount(clean) > bytes) clean = clean[..^1];
        return clean;
    }

    public static string CleanName(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return "Dispositivo";
        var builder = new StringBuilder(text.Length);
        foreach (var c in text)
            if (!char.IsControl(c)) builder.Append(c);
        var clean = builder.ToString().Trim();
        return clean.Length == 0 ? "Dispositivo" : clean;
    }

    /// <summary>Importa uma chave pública P-256 de 65 bytes e calcula o segredo ECDH. null se o ponto não for válido.</summary>
    public static byte[]? Agree(ECDiffieHellman local, ReadOnlySpan<byte> peerPublicKey)
    {
        if (peerPublicKey.Length != EphemeralKeyBytes || peerPublicKey[0] != 0x04) return null;
        try
        {
            var parameters = new ECParameters
            {
                Curve = ECCurve.NamedCurves.nistP256,
                Q = new ECPoint { X = peerPublicKey.Slice(1, 32).ToArray(), Y = peerPublicKey.Slice(33, 32).ToArray() },
            };
            using var peer = ECDiffieHellman.Create(parameters);
            return local.DeriveRawSecretAgreement(peer.PublicKey);
        }
        // OpenSSL (Linux) recusa um ponto fora da curva com CryptographicException; o CNG do Windows responde com
        // PlatformNotSupportedException. Os dois significam "chave inválida", e a chave vem da rede.
        catch (Exception exception) when (exception is CryptographicException or PlatformNotSupportedException)
        {
            return null;
        }
    }

    public static byte[] PublicKeyOf(ECDiffieHellman key)
    {
        var q = key.ExportParameters(false).Q;
        return [0x04, .. q.X!, .. q.Y!];
    }
}

/// <summary>O convidado: monta o Hello, confere o host e manda o Join.</summary>
public sealed class HandshakeInitiator : IDisposable
{
    private readonly SpaceSigner _local;
    private readonly byte[] _hostKey;
    private readonly InviteCredential? _invite;
    private readonly string _deviceName;
    private readonly ECDiffieHellman _ephemeral = ECDiffieHellman.Create(ECCurve.NamedCurves.nistP256);
    private byte[] _hello = [];
    private byte[] _prk = [];
    private byte[] _transcript2 = [];
    private byte[] _transcript3 = [];
    private byte[] _hostSignature = [];
    private byte[] _hostToGuest = [];
    private byte[] _guestToHost = [];
    private uint _remoteIndex;
    private int _version;

    public HandshakeInitiator(SpaceSigner local, byte[] hostPublicKey, uint localIndex, string deviceName, InviteCredential? invite)
    {
        _local = local;
        _hostKey = hostPublicKey;
        LocalIndex = localIndex;
        _deviceName = deviceName;
        _invite = invite;
    }

    public uint LocalIndex { get; }

    public byte[] CreateHello()
    {
        var hello = new byte[HandshakeCodec.HelloSize];
        hello[0] = (byte)MessageType.Hello;
        hello[1] = NetProtocol.Version;
        hello[2] = NetProtocol.MinVersion;
        BinaryPrimitives.WriteUInt32BigEndian(hello.AsSpan(3), LocalIndex);
        HandshakeCodec.PublicKeyOf(_ephemeral).CopyTo(hello, 7);
        RandomNumberGenerator.Fill(hello.AsSpan(72, HandshakeCodec.NonceBytes));
        HandshakeCodec.Mac(HandshakeCodec.MacKey(_hostKey), hello.AsSpan(0, HandshakeCodec.HelloSigned)).CopyTo(hello, HandshakeCodec.HelloSigned);
        _hello = hello;
        return hello;
    }

    /// <summary>Confere a resposta do host. false se a assinatura não bate com a chave do convite, ou a mensagem é inválida.</summary>
    public bool ProcessReply(ReadOnlySpan<byte> reply)
    {
        if (_hello.Length == 0 || reply.Length != HandshakeCodec.ReplyHeader + 64 + TunnelSession.TagSize || reply[0] != (byte)MessageType.Reply) return false;
        if (BinaryPrimitives.ReadUInt32BigEndian(reply[2..]) != LocalIndex) return false;
        _version = reply[1];
        // O host só pode escolher uma versão que as duas pontas aceitam (sem rebaixamento fora da faixa combinada).
        if (_version < Math.Max(NetProtocol.MinVersion, 1) || _version > NetProtocol.Version) return false;
        _remoteIndex = BinaryPrimitives.ReadUInt32BigEndian(reply[6..]);
        var shared = HandshakeCodec.Agree(_ephemeral, reply.Slice(10, HandshakeCodec.EphemeralKeyBytes));
        if (shared is null) return false;
        var transcript1 = HandshakeCodec.Hash(Encoding.ASCII.GetBytes("t1"), _hello.AsSpan(0, HandshakeCodec.HelloSigned));
        _transcript2 = HandshakeCodec.Hash(transcript1, reply[..HandshakeCodec.ReplyHeader]);
        _prk = HKDF.Extract(HashAlgorithmName.SHA256, shared, _transcript2);
        _hostToGuest = HandshakeCodec.Expand(_prk, "hs h2g");
        _guestToHost = HandshakeCodec.Expand(_prk, "hs g2h");
        var plain = HandshakeCodec.Open(_hostToGuest, 0, reply[HandshakeCodec.ReplyHeader..], [.. reply[..HandshakeCodec.ReplyHeader], .. _transcript2]);
        if (plain is not { Length: 64 }) return false;
        if (!SpaceSigner.Verify(_hostKey, HandshakeCodec.Statement("host", _transcript2), plain)) return false;
        _hostSignature = plain;
        _transcript3 = HandshakeCodec.Hash(_transcript2, _hostSignature);
        return true;
    }

    public byte[] CreateJoin()
    {
        var signature = _local.Sign(HandshakeCodec.Statement("guest", _transcript3, _local.PublicKey));
        var plain = HandshakeCodec.EncodeRequest(_local.PublicKey, signature, _invite, _deviceName);
        var header = new byte[5];
        header[0] = (byte)MessageType.Join;
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(1), _remoteIndex);
        var sealedData = HandshakeCodec.Seal(_guestToHost, 0, plain, [.. header, .. _transcript3]);
        return [.. header, .. sealedData];
    }

    /// <summary>Lê a resposta do host. Se aceito, <paramref name="session"/> traz as chaves de dados.</summary>
    public JoinDecision? ProcessResult(ReadOnlySpan<byte> result, TimeProvider time, out TunnelSession? session)
    {
        session = null;
        if (result.Length < 5 + TunnelSession.TagSize || result[0] != (byte)MessageType.Result) return null;
        if (BinaryPrimitives.ReadUInt32BigEndian(result[1..]) != LocalIndex) return null;
        var plain = HandshakeCodec.Open(_hostToGuest, 1, result[5..], [.. result[..5], .. _transcript3]);
        if (plain is null) return null;
        var decision = HandshakeCodec.DecodeDecision(plain);
        if (decision is null || decision.Status != JoinStatus.Accepted) return decision;
        if (decision.Version != _version) return null;
        var sendKey = HandshakeCodec.Expand(_prk, "tr g2h", _transcript3);
        var receiveKey = HandshakeCodec.Expand(_prk, "tr h2g", _transcript3);
        session = new TunnelSession(LocalIndex, _remoteIndex, sendKey, receiveKey, initiator: true, time);
        return decision;
    }

    public void Dispose() => _ephemeral.Dispose();
}

/// <summary>O host: confere o Hello, prova quem é, abre o Join e responde.</summary>
public sealed class HandshakeResponder : IDisposable
{
    private readonly SpaceSigner _host;
    private readonly ECDiffieHellman _ephemeral = ECDiffieHellman.Create(ECCurve.NamedCurves.nistP256);
    private byte[] _prk = [];
    private byte[] _transcript3 = [];
    private byte[] _hostToGuest = [];
    private byte[] _guestToHost = [];
    private uint _remoteIndex;

    private HandshakeResponder(SpaceSigner host, uint localIndex)
    {
        _host = host;
        LocalIndex = localIndex;
    }

    public uint LocalIndex { get; }
    public int Version { get; private set; }
    public DateTimeOffset Started { get; } = DateTimeOffset.UtcNow;

    /// <summary>O MAC do Hello bate? Barato: roda antes de qualquer criptografia de chave pública.</summary>
    public static bool CheckHello(ReadOnlySpan<byte> hello, ReadOnlySpan<byte> hostPublicKey)
    {
        if (hello.Length != HandshakeCodec.HelloSize || hello[0] != (byte)MessageType.Hello) return false;
        var expected = HandshakeCodec.Mac(HandshakeCodec.MacKey(hostPublicKey), hello[..HandshakeCodec.HelloSigned]);
        return CryptographicOperations.FixedTimeEquals(expected, hello[HandshakeCodec.HelloSigned..]);
    }

    /// <summary>Responde ao Hello (já com o MAC conferido). null se as versões não se cruzam ou a chave efêmera é inválida.</summary>
    public static HandshakeResponder? Begin(SpaceSigner host, ReadOnlySpan<byte> hello, uint localIndex, out byte[] reply)
    {
        reply = [];
        if (!CheckHello(hello, host.PublicKey)) return null;
        var agreed = NetProtocol.Negotiate(hello[1], hello[2]);
        if (agreed is null) return null;
        var responder = new HandshakeResponder(host, localIndex) { Version = agreed.Value };
        responder._remoteIndex = BinaryPrimitives.ReadUInt32BigEndian(hello[3..]);
        var shared = HandshakeCodec.Agree(responder._ephemeral, hello.Slice(7, HandshakeCodec.EphemeralKeyBytes));
        if (shared is null)
        {
            responder.Dispose();
            return null;
        }
        var header = new byte[HandshakeCodec.ReplyHeader];
        header[0] = (byte)MessageType.Reply;
        header[1] = (byte)agreed.Value;
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(2), responder._remoteIndex);
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(6), localIndex);
        HandshakeCodec.PublicKeyOf(responder._ephemeral).CopyTo(header, 10);
        RandomNumberGenerator.Fill(header.AsSpan(75, HandshakeCodec.NonceBytes));
        var transcript1 = HandshakeCodec.Hash(Encoding.ASCII.GetBytes("t1"), hello[..HandshakeCodec.HelloSigned]);
        var transcript2 = HandshakeCodec.Hash(transcript1, header);
        responder._prk = HKDF.Extract(HashAlgorithmName.SHA256, shared, transcript2);
        responder._hostToGuest = HandshakeCodec.Expand(responder._prk, "hs h2g");
        responder._guestToHost = HandshakeCodec.Expand(responder._prk, "hs g2h");
        var signature = host.Sign(HandshakeCodec.Statement("host", transcript2));
        var sealedData = HandshakeCodec.Seal(responder._hostToGuest, 0, signature, [.. header, .. transcript2]);
        responder._transcript3 = HandshakeCodec.Hash(transcript2, signature);
        reply = [.. header, .. sealedData];
        return responder;
    }

    /// <summary>Abre o Join: confere a assinatura do convidado sobre a transcrição. null para qualquer defeito.</summary>
    public JoinRequest? OpenJoin(ReadOnlySpan<byte> join)
    {
        if (join.Length < 5 + 163 + TunnelSession.TagSize || join.Length > NetProtocol.MaxDatagram || join[0] != (byte)MessageType.Join) return null;
        if (BinaryPrimitives.ReadUInt32BigEndian(join[1..]) != LocalIndex) return null;
        var plain = HandshakeCodec.Open(_guestToHost, 0, join[5..], [.. join[..5], .. _transcript3]);
        if (plain is null || !HandshakeCodec.TryDecodeRequest(plain, out var key, out var signature, out var invite, out var name)) return null;
        if (!SpaceSigner.Verify(key, HandshakeCodec.Statement("guest", _transcript3, key), signature)) return null;
        return new JoinRequest(key, name, invite, Version);
    }

    /// <summary>Monta o Result. Se aceito, devolve também a sessão de dados do host.</summary>
    public byte[] Complete(JoinDecision decision, TimeProvider time, out TunnelSession? session)
    {
        session = null;
        var header = new byte[5];
        header[0] = (byte)MessageType.Result;
        BinaryPrimitives.WriteUInt32BigEndian(header.AsSpan(1), _remoteIndex);
        var sealedData = HandshakeCodec.Seal(_hostToGuest, 1, HandshakeCodec.EncodeDecision(decision with { Version = Version }), [.. header, .. _transcript3]);
        if (decision.Status == JoinStatus.Accepted)
        {
            var sendKey = HandshakeCodec.Expand(_prk, "tr h2g", _transcript3);
            var receiveKey = HandshakeCodec.Expand(_prk, "tr g2h", _transcript3);
            session = new TunnelSession(LocalIndex, _remoteIndex, sendKey, receiveKey, initiator: false, time);
        }
        return [.. header, .. sealedData];
    }

    public void Dispose() => _ephemeral.Dispose();
}
