using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Core.Protocol;

/// <summary>
/// Monta, criptografa e envia datagramas de mídia. Um buffer por thread que envia e o endereço do viewer já
/// serializado (<see cref="SocketAddress"/>), então cada envio não aloca nada. Usado pelo host e pelo servidor (1.4.1).
/// </summary>
public sealed class MediaSender
{
    private readonly Socket _socket;
    private readonly ThreadLocal<byte[]> _buffer = new(() => new byte[MediaHeader.Size + 8192 + PacketCipher.TagSize]);

    private readonly bool _ipv6;

    public MediaSender(Socket socket)
    {
        _socket = socket;
        _ipv6 = socket.AddressFamily == AddressFamily.InterNetworkV6;
    }

    public long BytesSent;

    public void Send(PacketCipher cipher, ref ulong packetCounter, MediaChunk chunk, SocketAddress target, bool retransmit = false)
        => Send(cipher, ref packetCounter, chunk.Header, chunk.Payload.Span, target, retransmit);

    /// <summary>Manda um pacote a partir do cabeçalho e do conteúdo (o servidor repassa assim, sem montar um <see cref="MediaChunk"/>).</summary>
    public void Send(PacketCipher cipher, ref ulong packetCounter, MediaHeader header, ReadOnlySpan<byte> payload, SocketAddress target, bool retransmit = false)
    {
        header.PacketNumber = Interlocked.Increment(ref packetCounter);
        if (retransmit) header.Flags |= MediaPacketFlags.Retransmit;
        header.PayloadLength = (ushort)payload.Length;
        var buffer = _buffer.Value!;
        header.Write(buffer);
        var length = MediaHeader.Size + payload.Length + PacketCipher.TagSize;
        // O endereço normal já vem serializado na família do socket (MediaEndpoints.Serialize); um IPv4 puro que alguém
        // serializou à mão ainda funciona, convertido aqui (aloca, mas só nesse caminho raro).
        if (_ipv6 && target.Family == AddressFamily.InterNetwork) target = MediaEndpoints.Serialize(MediaEndpoints.Normalize(target), ipv6: true);
        try
        {
            cipher.Encrypt(header.PacketNumber, buffer.AsSpan(0, MediaHeader.Size), payload, buffer.AsSpan(MediaHeader.Size, payload.Length + PacketCipher.TagSize));
            _socket.SendTo(buffer.AsSpan(0, length), SocketFlags.None, target);
            Interlocked.Add(ref BytesSent, length);
        }
        catch (SocketException) { /* buffer cheio ou viewer saiu: o FEC/NACK cuida */ }
        catch (ObjectDisposedException) { /* viewer desconectou durante o envio */ }
    }

    /// <summary>
    /// Socket UDP de mídia. Com IPv6 disponível é um socket IPv6 em modo dual (IPv4 e IPv6 no mesmo socket; o IPv4 aparece
    /// como endereço mapeado, ver <see cref="MediaEndpoints"/>); sem IPv6, IPv4 como sempre.
    /// </summary>
    public static Socket CreateUdp(IPAddress bind, int port)
    {
        var ipv6 = MediaEndpoints.UseIPv6;
        var socket = new Socket(ipv6 ? AddressFamily.InterNetworkV6 : AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp)
        {
            SendBufferSize = 8 * 1024 * 1024,
            ReceiveBufferSize = 16 * 1024 * 1024,
        };
        try
        {
            if (ipv6) socket.DualMode = true; // antes do Bind
            // Evita que um ICMP "porta inacessível" derrube o socket inteiro no Windows (SIO_UDP_CONNRESET).
            if (OperatingSystem.IsWindows())
                try { socket.IOControl(-1744830452, [0, 0, 0, 0], null); } catch { }
            socket.Bind(new IPEndPoint(MediaEndpoints.ForBind(bind), port));
        }
        catch
        {
            socket.Dispose();
            throw;
        }
        return socket;
    }
}
