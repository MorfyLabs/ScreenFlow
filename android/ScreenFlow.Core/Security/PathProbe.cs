using System.Security.Cryptography;
using System.Text;
using ScreenFlow.Core.Protocol;

namespace ScreenFlow.Core.Security;

/// <summary>
/// O sinal de caminho de quem assiste (servidor 2.0.1): um datagrama assinado que mostra ao servidor de qual endereço UDP
/// este aparelho sai de verdade (atrás de um NAT a porta informada no Hello não é a que chega). Igual ao
/// <c>path_probe.rs</c>: HMAC-SHA256 do cabeçalho, com uma chave própria derivada da chave de mídia. Não cifra nada.
/// </summary>
public sealed class PathProbe
{
    public const int TagBytes = 32;
    private readonly byte[] _key;
    private ulong _sequence;

    public PathProbe(byte[] mediaKey)
        => _key = HKDF.DeriveKey(HashAlgorithmName.SHA256, mediaKey, 32, salt: null, info: Encoding.ASCII.GetBytes("screenflow-path-probe-v1"));

    public byte[] Sign(ReadOnlySpan<byte> header) => HMACSHA256.HashData(_key, header);

    /// <summary>O próximo datagrama: cabeçalho (com um número que só cresce) seguido da assinatura.</summary>
    public byte[] Next()
    {
        var datagram = new byte[MediaHeader.Size + TagBytes];
        new MediaHeader { Type = MediaPacketType.Probe, PacketNumber = Interlocked.Increment(ref _sequence), PayloadLength = TagBytes }.Write(datagram);
        Sign(datagram.AsSpan(0, MediaHeader.Size)).CopyTo(datagram, MediaHeader.Size);
        return datagram;
    }
}
