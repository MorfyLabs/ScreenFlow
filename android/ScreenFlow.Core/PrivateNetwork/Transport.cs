using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Por onde os datagramas do túnel entram e saem (UDP de verdade, ou uma rede simulada nos testes).</summary>
public interface IDatagramTransport : IDisposable
{
    IPEndPoint LocalEndPoint { get; }

    /// <summary>Manda um datagrama sem esperar (UDP não bloqueia de verdade). Falha de rede é perda de pacote, não exceção.</summary>
    void Send(ReadOnlySpan<byte> data, IPEndPoint to);

    /// <summary>Espera o próximo datagrama. Lança <see cref="OperationCanceledException"/> ao cancelar ou fechar.</summary>
    ValueTask<(int Length, IPEndPoint From)> ReceiveAsync(Memory<byte> buffer, CancellationToken cancellation);
}

/// <summary>A interface virtual (no Windows, o adaptador Wintun): um pacote IP por leitura e por escrita.</summary>
public interface IPacketDevice : IDisposable
{
    int Mtu { get; }

    /// <summary>Espera o próximo pacote IP que o sistema mandou para a rede virtual. Devolve o tamanho.</summary>
    ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellation);

    /// <summary>Entrega um pacote IP ao sistema. false se foi descartado.</summary>
    bool Write(ReadOnlySpan<byte> packet);
}

/// <summary>UDP de verdade. Um só socket dual-mode (IPv6 e IPv4) quando o sistema tem IPv6; senão só IPv4.</summary>
public sealed class UdpDatagramTransport : IDatagramTransport
{
    private readonly Socket _socket;
    private readonly bool _dual;

    public UdpDatagramTransport(int port = 0, bool allowIpv6 = true)
    {
        _dual = allowIpv6 && Socket.OSSupportsIPv6;
        _socket = new Socket(_dual ? AddressFamily.InterNetworkV6 : AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
        if (_dual) _socket.DualMode = true;
        // No Windows, um "ICMP porta inalcançável" derrubaria a leitura inteira (WSAECONNRESET): desligado.
        if (RuntimeInformation.IsOSPlatform(OSPlatform.Windows))
        {
            try { _socket.IOControl(-1744830452, [0, 0, 0, 0], null); }
            catch (SocketException) { }
        }
        _socket.Bind(new IPEndPoint(_dual ? IPAddress.IPv6Any : IPAddress.Any, port));
        LocalEndPoint = (IPEndPoint)_socket.LocalEndPoint!;
    }

    public IPEndPoint LocalEndPoint { get; }

    public void Send(ReadOnlySpan<byte> data, IPEndPoint to)
    {
        try { _socket.SendTo(data, SocketFlags.None, Normalize(to)); }
        catch (SocketException) { }
        catch (ObjectDisposedException) { }
    }

    public async ValueTask<(int Length, IPEndPoint From)> ReceiveAsync(Memory<byte> buffer, CancellationToken cancellation)
    {
        var any = new IPEndPoint(_dual ? IPAddress.IPv6Any : IPAddress.Any, 0);
        while (true)
        {
            cancellation.ThrowIfCancellationRequested();
            try
            {
                var result = await _socket.ReceiveFromAsync(buffer, SocketFlags.None, any, cancellation).ConfigureAwait(false);
                var from = (IPEndPoint)result.RemoteEndPoint;
                return (result.ReceivedBytes, from.Address.IsIPv4MappedToIPv6 ? new IPEndPoint(from.Address.MapToIPv4(), from.Port) : from);
            }
            catch (SocketException) when (!cancellation.IsCancellationRequested) { }
            catch (ObjectDisposedException) { throw new OperationCanceledException(); }
        }
    }

    private IPEndPoint Normalize(IPEndPoint to)
        => _dual && to.AddressFamily == AddressFamily.InterNetwork ? new IPEndPoint(to.Address.MapToIPv6(), to.Port) : to;

    public void Dispose() => _socket.Dispose();
}
