using System.Net;
using System.Net.Sockets;

namespace ScreenFlow.Core.Protocol;

/// <summary>
/// Endereços do caminho de mídia UDP com IPv6 de forma mínima e segura. Quando o sistema suporta, os sockets de mídia são
/// IPv6 em modo dual (<c>DualMode</c>): atendem IPv4 e IPv6 no mesmo socket, e um viewer IPv4 aparece como endereço
/// IPv4-mapeado (<c>::ffff:a.b.c.d</c>). Só este módulo conhece essa diferença: o resto do app continua falando IPv4
/// (<see cref="Normalize(IPEndPoint)"/> devolve o endereço IPv4 de qualquer coisa que chegue do socket) e o que vai para
/// <see cref="Socket.SendTo(ReadOnlySpan{byte}, SocketFlags, SocketAddress)"/> é serializado na família do socket
/// (<see cref="Serialize"/>), porque esse método não converte IPv4 para o socket dual sozinho.
/// A sala (UDP 47802), a descoberta (broadcast) e os listeners TCP seguem só em IPv4; ver docs/OPTIMIZATION-REPORT.md.
/// </summary>
public static class MediaEndpoints
{
    private static readonly Lazy<bool> Ipv6 = new(Probe);

    /// <summary>Os sockets de mídia são IPv6 em modo dual (o sistema suporta). Falso: IPv4, como antes.</summary>
    public static bool UseIPv6 => Ipv6.Value;

    /// <summary>A família dos sockets de mídia deste processo.</summary>
    public static AddressFamily Family => UseIPv6 ? AddressFamily.InterNetworkV6 : AddressFamily.InterNetwork;

    private static bool Probe()
    {
        // Variável de ambiente como chave de segurança: força IPv4 se algum driver de rede se comportar mal com dual-mode.
        if (Environment.GetEnvironmentVariable("SCREENFLOW_UDP_IPV4") is "1" or "true") return false;
        if (!Socket.OSSupportsIPv6) return false;
        try
        {
            using var socket = new Socket(AddressFamily.InterNetworkV6, SocketType.Dgram, ProtocolType.Udp) { DualMode = true };
            socket.Bind(new IPEndPoint(IPAddress.IPv6Any, 0));
            // O host faz bind num endereço IPv4 específico (a interface da Radmin, por exemplo): confere que o mapeado funciona.
            using var specific = new Socket(AddressFamily.InterNetworkV6, SocketType.Dgram, ProtocolType.Udp) { DualMode = true };
            specific.Bind(new IPEndPoint(IPAddress.Loopback.MapToIPv6(), 0));
            return true;
        }
        catch (Exception exception) when (exception is SocketException or NotSupportedException or PlatformNotSupportedException)
        {
            return false; // IPv6 instalado mas desligado, ou sem dual-mode: IPv4
        }
    }

    /// <summary>O endereço certo para o bind: <c>Any</c> vira <c>::</c> (todas as interfaces, IPv4 e IPv6) e IPv4 vira IPv4-mapeado.</summary>
    public static IPAddress ForBind(IPAddress address) => ForBind(address, UseIPv6);

    internal static IPAddress ForBind(IPAddress address, bool ipv6)
    {
        if (!ipv6) return address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;
        if (address.AddressFamily == AddressFamily.InterNetworkV6) return address;
        return address.Equals(IPAddress.Any) ? IPAddress.IPv6Any : address.MapToIPv6();
    }

    /// <summary>O endpoint serializado na família dos sockets de mídia (para o <c>SendTo</c> sem alocar a cada pacote).</summary>
    public static SocketAddress Serialize(IPEndPoint endpoint) => Serialize(endpoint, UseIPv6);

    internal static SocketAddress Serialize(IPEndPoint endpoint, bool ipv6)
    {
        if (ipv6 && endpoint.AddressFamily == AddressFamily.InterNetwork) return new IPEndPoint(endpoint.Address.MapToIPv6(), endpoint.Port).Serialize();
        if (!ipv6 && endpoint.Address.IsIPv4MappedToIPv6) return new IPEndPoint(endpoint.Address.MapToIPv4(), endpoint.Port).Serialize();
        return endpoint.Serialize();
    }

    /// <summary>O mesmo endpoint, com o IPv4-mapeado de volta a IPv4 (para comparar com os endereços que o app já guarda).</summary>
    public static IPEndPoint Normalize(IPEndPoint endpoint)
        => endpoint.Address.IsIPv4MappedToIPv6 ? new IPEndPoint(endpoint.Address.MapToIPv4(), endpoint.Port) : endpoint;

    public static IPAddress Normalize(IPAddress address) => address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;

    /// <summary>
    /// O endereço lido de um <c>ReceiveFrom</c>, já normalizado. Aloca um endpoint: para o caminho quente (um por pacote)
    /// compare o <see cref="SocketAddress"/> com o serializado por <see cref="Serialize"/>; use este só em eventos raros.
    /// </summary>
    public static IPEndPoint Normalize(SocketAddress address)
    {
        var template = address.Family == AddressFamily.InterNetworkV6 ? new IPEndPoint(IPAddress.IPv6Any, 0) : new IPEndPoint(IPAddress.Any, 0);
        return Normalize((IPEndPoint)template.Create(address));
    }

    /// <summary>O endpoint "qualquer origem" para <c>ReceiveFromAsync</c>, na família do <paramref name="socket"/>.</summary>
    public static EndPoint AnyEndPoint(Socket socket)
        => new IPEndPoint(socket.AddressFamily == AddressFamily.InterNetworkV6 ? IPAddress.IPv6Any : IPAddress.Any, 0);

    /// <summary>Um <see cref="SocketAddress"/> para receber, do tamanho certo para a família do <paramref name="socket"/>.</summary>
    public static SocketAddress ReceiveBuffer(Socket socket) => new(socket.AddressFamily);
}
