using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Core.Control;

/// <summary>
/// O canal do controle remoto quando há um servidor no meio (o mesmo do PC 2.0.3, <c>remote_link.rs</c>). O servidor só
/// repassa: as duas pontas trocam chaves ECDH, cada uma assina a conversa com a chave do aparelho e tudo depois vai
/// cifrado, num sentido com uma chave e no outro com outra.
/// </summary>
public sealed record RemoteFrame(
    [property: JsonPropertyName("f")] string Kind,
    string? StreamId = null,
    string? Identity = null,
    string? Ephemeral = null,
    string? Nonce = null,
    string? Signature = null,
    string? Name = null,
    ulong? Sequence = null,
    string? Data = null)
{
    public const string Open = "open", Accept = "accept", Confirm = "confirm", Sealed = "sealed", Close = "close";

    /// <summary>O maior conteúdo cifrado de uma vez.</summary>
    public const int MaxPlainBytes = 4096;

    private static readonly JsonSerializerOptions Options = new() { PropertyNamingPolicy = JsonNamingPolicy.CamelCase, DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull };

    public string Encode() => JsonSerializer.Serialize(this, Options);

    /// <summary>null para o que não for um quadro completo de um tipo conhecido.</summary>
    public static RemoteFrame? Decode(string? text)
    {
        if (text is null || text.Length > MaxPlainBytes * 2) return null;
        RemoteFrame? frame;
        try { frame = JsonSerializer.Deserialize<RemoteFrame>(text, Options); }
        catch (JsonException) { return null; }
        var complete = frame?.Kind switch
        {
            Open => frame is { StreamId: not null, Identity: not null, Ephemeral: not null, Nonce: not null },
            Accept => frame is { Identity: not null, Ephemeral: not null, Nonce: not null, Signature: not null },
            Confirm => frame.Signature is not null,
            Sealed => frame is { Sequence: not null, Data: not null },
            Close => true,
            _ => false,
        };
        return complete ? frame : null;
    }
}

/// <summary>
/// Um canal aberto. Os números têm de chegar em ordem e sem falta: um pacote engolido no caminho poderia deixar um toque
/// preso, então a falta derruba o canal. Quem usa envia na ordem em que selou.
/// </summary>
public sealed class RemoteChannel : IDisposable
{
    internal const byte HostRole = 1, ViewerRole = 2;
    private static readonly byte[] Header = "sf-remote1"u8.ToArray();
    private static readonly byte[] Label = "SF controle-remoto v1|"u8.ToArray();
    private readonly PacketCipher _send, _receive;
    private ulong _sent, _received;

    private RemoteChannel(byte[] shared, byte[] transcript, byte role)
    {
        var salt = SHA256.HashData(transcript);
        PacketCipher Cipher(string label)
        {
            var material = HKDF.DeriveKey(HashAlgorithmName.SHA256, shared, 36, salt, Encoding.UTF8.GetBytes(label));
            return new PacketCipher(material[..32], material[32..]);
        }
        var toHost = Cipher("screenflow-remote-v2h");
        var toViewer = Cipher("screenflow-remote-h2v");
        (_send, _receive) = role == ViewerRole ? (toHost, toViewer) : (toViewer, toHost);
    }

    internal static RemoteChannel Create(byte[] shared, byte[] transcript, byte role) => new(shared, transcript, role);

    /// <summary>Cifra um conteúdo. null se for grande demais.</summary>
    public RemoteFrame? Seal(ReadOnlySpan<byte> plain)
    {
        if (plain.Length is 0 or > RemoteFrame.MaxPlainBytes) return null;
        _sent++;
        var data = new byte[plain.Length + PacketCipher.TagSize];
        _send.Encrypt(_sent, Header, plain, data);
        return new RemoteFrame(RemoteFrame.Sealed, Sequence: _sent, Data: Convert.ToBase64String(data));
    }

    /// <summary>Abre o próximo conteúdo. null (mexido, repetido, fora de ordem ou de outro canal): feche o canal.</summary>
    public byte[]? Open(RemoteFrame frame)
    {
        if (frame is not { Kind: RemoteFrame.Sealed, Sequence: { } sequence, Data: { } text } || sequence != _received + 1) return null;
        byte[] sealedData;
        try { sealedData = Convert.FromBase64String(text); }
        catch (FormatException) { return null; }
        if (sealedData.Length <= PacketCipher.TagSize || sealedData.Length > RemoteFrame.MaxPlainBytes + PacketCipher.TagSize) return null;
        var plain = new byte[sealedData.Length - PacketCipher.TagSize];
        if (!_receive.TryDecrypt(sequence, Header, sealedData, plain)) return null;
        _received = sequence;
        return plain;
    }

    /// <summary>Cada parte com o tamanho na frente, para uma não poder se passar por pedaço de outra.</summary>
    internal static byte[] Transcript(RemoteFrame open, string hostIdentity, string hostEphemeral, string hostNonce)
    {
        using var data = new MemoryStream();
        data.Write(Label);
        foreach (var part in new[] { open.StreamId!, open.Identity!, open.Ephemeral!, open.Nonce!, hostIdentity, hostEphemeral, hostNonce })
        {
            var bytes = Encoding.UTF8.GetBytes(part);
            Span<byte> length = stackalloc byte[4];
            System.Buffers.Binary.BinaryPrimitives.WriteUInt32BigEndian(length, (uint)bytes.Length);
            data.Write(length);
            data.Write(bytes);
        }
        return data.ToArray();
    }

    /// <summary>O papel entra para a assinatura de um não servir como a do outro.</summary>
    internal static byte[] Statement(byte role, byte[] transcript) => [role, .. transcript];

    internal static bool Signed(byte[] identity, byte role, byte[] transcript, string signature)
    {
        if (signature.Length > 200) return false;
        try { return SpaceSigner.Verify(identity, Statement(role, transcript), Convert.FromBase64String(signature)); }
        catch (FormatException) { return false; }
    }

    internal static byte[]? Shared(KeyExchange exchange, string peer)
    {
        try { return exchange.DeriveSharedSecret(peer); }
        catch (Exception exception) when (exception is FormatException or CryptographicException or ArgumentException) { return null; }
    }

    public void Dispose()
    {
        _send.Dispose();
        _receive.Dispose();
    }
}

/// <summary>O lado de quem assiste, entre o pedido e a resposta.</summary>
public sealed class RemoteOffer
{
    private readonly KeyExchange _exchange = new();

    public RemoteFrame Open { get; }

    public RemoteOffer(string streamId, SpaceSigner me)
        => Open = new RemoteFrame(RemoteFrame.Open, StreamId: streamId, Identity: me.PublicKeyText, Ephemeral: _exchange.PublicKey, Nonce: SessionCrypto.CreateNonce());

    /// <summary>Confere a resposta. <paramref name="host"/> é a chave que este aparelho já conhece de quem transmite.</summary>
    public (RemoteChannel Channel, RemoteFrame Confirm)? Finish(RemoteFrame accept, byte[] host, SpaceSigner me, string name)
    {
        if (accept is not { Kind: RemoteFrame.Accept, Identity: { } text, Ephemeral: { } ephemeral, Nonce: { } nonce, Signature: { } signature }) return null;
        if (SpaceSigner.DecodePublicKey(text) is not { } identity || !identity.AsSpan().SequenceEqual(host)) return null;
        var transcript = RemoteChannel.Transcript(Open, text, ephemeral, nonce);
        if (!RemoteChannel.Signed(identity, RemoteChannel.HostRole, transcript, signature) || RemoteChannel.Shared(_exchange, ephemeral) is not { } shared) return null;
        var confirm = new RemoteFrame(RemoteFrame.Confirm, Signature: Convert.ToBase64String(me.Sign(RemoteChannel.Statement(RemoteChannel.ViewerRole, transcript))), Name: name);
        return (RemoteChannel.Create(shared, transcript, RemoteChannel.ViewerRole), confirm);
    }
}

/// <summary>O lado de quem transmite, esperando a assinatura de quem pediu. Nada é aceito antes dela.</summary>
public sealed class RemotePending
{
    private readonly RemoteChannel _channel;
    private readonly byte[] _viewer;
    private readonly byte[] _transcript;

    private RemotePending(RemoteChannel channel, byte[] viewer, byte[] transcript) => (_channel, _viewer, _transcript) = (channel, viewer, transcript);

    /// <summary>Responde a um pedido para esta transmissão.</summary>
    public static (RemotePending Pending, RemoteFrame Accept)? Answer(RemoteFrame open, string streamId, SpaceSigner me)
    {
        if (open is not { Kind: RemoteFrame.Open, StreamId: { } id, Identity: { } identityText, Ephemeral: { } peer, Nonce: { } peerNonce }) return null;
        if (id != streamId || peerNonce.Length > 100 || peer.Length > 200 || SpaceSigner.DecodePublicKey(identityText) is not { } viewer) return null;
        using var exchange = new KeyExchange();
        if (RemoteChannel.Shared(exchange, peer) is not { } shared) return null;
        var ephemeral = exchange.PublicKey;
        var nonce = SessionCrypto.CreateNonce();
        var transcript = RemoteChannel.Transcript(open, me.PublicKeyText, ephemeral, nonce);
        var signature = Convert.ToBase64String(me.Sign(RemoteChannel.Statement(RemoteChannel.HostRole, transcript)));
        var accept = new RemoteFrame(RemoteFrame.Accept, Identity: me.PublicKeyText, Ephemeral: ephemeral, Nonce: nonce, Signature: signature);
        return (new RemotePending(RemoteChannel.Create(shared, transcript, RemoteChannel.HostRole), viewer, transcript), accept);
    }

    /// <summary>Fecha a abertura: devolve o canal e a chave provada de quem assiste.</summary>
    public (RemoteChannel Channel, byte[] Viewer)? Confirm(RemoteFrame confirm)
        => confirm is { Kind: RemoteFrame.Confirm, Signature: { } signature } && RemoteChannel.Signed(_viewer, RemoteChannel.ViewerRole, _transcript, signature)
            ? (_channel, _viewer) : null;
}
