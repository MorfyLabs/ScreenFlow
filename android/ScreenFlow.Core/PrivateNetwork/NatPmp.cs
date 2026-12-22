using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using ScreenFlow.Core.Diagnostics;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Por qual protocolo o roteador mapeou (ou recusou) a porta.</summary>
public enum MappingProtocol { None, Pcp, NatPmp, Upnp }

/// <summary>
/// O tipo do endereço WAN que o roteador informou. Shared = 100.64.0.0/10 (CGNAT da operadora), Private = 10/8, 172.16/12,
/// 192.168/16 (outro roteador antes deste). Só Public pode, em princípio, receber conexões de fora.
/// </summary>
public enum WanKind { Unknown, Public, Shared, Private }

/// <summary>
/// O estado do mapeamento de porta, sem exagero: Requested = o pedido foi enviado; Confirmed = o roteador respondeu com sucesso
/// (PCP/NAT-PMP) ou confirmou ao ser perguntado de volta (UPnP). Mesmo confirmado, o alcance de fora NÃO está comprovado: isso
/// só acontece quando chega um pacote autenticado vindo da internet (ICE), e nunca é deduzido daqui. Com WAN Shared ou Private o
/// mapeamento existe só no roteador de casa e não leva a lugar nenhum.
/// </summary>
public sealed record PortMappingStatus(
    MappingProtocol Protocol,
    bool Requested,
    bool Confirmed,
    IPAddress? ExternalAddress,
    int ExternalPort,
    WanKind Wan,
    int LifetimeSeconds,
    string? Detail)
{
    public static PortMappingStatus NotTried { get; } = new(MappingProtocol.None, false, false, null, 0, WanKind.Unknown, 0, null);

    /// <summary>Faz sentido anunciar o endereço externo: confirmado e com WAN público.</summary>
    public bool Announceable => Confirmed && Wan == WanKind.Public && ExternalAddress is not null && ExternalPort != 0;

    public static WanKind Classify(IPAddress? address)
    {
        if (address is null) return WanKind.Unknown;
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (Connectivity.IsSharedAddressSpace(address)) return WanKind.Shared;
        if (address.AddressFamily == AddressFamily.InterNetwork)
            return Connectivity.IsPublicIpv4(address) ? WanKind.Public : WanKind.Private;
        return Connectivity.IsGlobalIpv6(address) ? WanKind.Public : WanKind.Private;
    }
}

/// <summary>Os pacotes do NAT-PMP (RFC 6886). Só UDP e só o que o ScreenFlow usa.</summary>
public static class NatPmpCodec
{
    public const int Port = 5351;
    public const byte OpExternalAddress = 0;
    public const byte OpMapUdp = 1;

    public static byte[] ExternalAddressRequest() => [0, OpExternalAddress];

    public static byte[] MapRequest(int internalPort, int suggestedExternalPort, uint lifetimeSeconds)
    {
        var b = new byte[12];
        b[1] = OpMapUdp;
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(4), (ushort)internalPort);
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(6), (ushort)suggestedExternalPort);
        BinaryPrimitives.WriteUInt32BigEndian(b.AsSpan(8), lifetimeSeconds);
        return b;
    }

    public readonly record struct ExternalAddressResponse(ushort Result, uint Epoch, IPAddress Address);

    public readonly record struct MapResponse(ushort Result, uint Epoch, int InternalPort, int ExternalPort, uint Lifetime);

    public static bool TryParseExternalAddress(ReadOnlySpan<byte> data, out ExternalAddressResponse response)
    {
        response = default;
        if (data.Length < 12 || data[0] != 0 || data[1] != 128 + OpExternalAddress) return false;
        response = new ExternalAddressResponse(BinaryPrimitives.ReadUInt16BigEndian(data[2..]), BinaryPrimitives.ReadUInt32BigEndian(data[4..]), new IPAddress(data.Slice(8, 4)));
        return true;
    }

    public static bool TryParseMap(ReadOnlySpan<byte> data, out MapResponse response)
    {
        response = default;
        if (data.Length < 16 || data[0] != 0 || data[1] != 128 + OpMapUdp) return false;
        response = new MapResponse(BinaryPrimitives.ReadUInt16BigEndian(data[2..]), BinaryPrimitives.ReadUInt32BigEndian(data[4..]),
            BinaryPrimitives.ReadUInt16BigEndian(data[8..]), BinaryPrimitives.ReadUInt16BigEndian(data[10..]), BinaryPrimitives.ReadUInt32BigEndian(data[12..]));
        return true;
    }

    public static string Describe(ushort result) => result switch
    {
        0 => "sucesso",
        1 => "versão não suportada",
        2 => "recusado (NAT-PMP desativado ou não autorizado no roteador)",
        3 => "falha de rede no roteador (sem endereço WAN)",
        4 => "o roteador está sem recursos para mais mapeamentos",
        5 => "operação não suportada",
        _ => $"código {result}",
    };
}

/// <summary>Os pacotes do PCP (RFC 6887), opcode MAP para UDP.</summary>
public static class PcpCodec
{
    public const byte Version = 2;
    public const byte OpMap = 1;
    public const int RequestLength = 60;

    public const byte Success = 0, UnsuppVersion = 1, NotAuthorized = 2, MalformedRequest = 3, UnsuppOpcode = 4, NetworkFailure = 7,
        NoResources = 8, UnsuppProtocol = 9, UserExQuota = 10, CannotProvideExternal = 11, AddressMismatch = 12, ExcessiveRemotePeers = 13;

    /// <summary>Endereço em 16 bytes: IPv4 vira ::ffff:a.b.c.d (o "todos zeros" IPv4 é ::ffff:0.0.0.0).</summary>
    public static void WriteAddress(Span<byte> destination, IPAddress? address)
    {
        address ??= IPAddress.Any;
        if (address.AddressFamily == AddressFamily.InterNetwork) address = address.MapToIPv6();
        address.TryWriteBytes(destination[..16], out _);
    }

    public static IPAddress ReadAddress(ReadOnlySpan<byte> source)
    {
        var address = new IPAddress(source[..16]);
        return address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;
    }

    public static byte[] MapRequest(IPAddress client, ReadOnlySpan<byte> nonce, int internalPort, int suggestedExternalPort, IPAddress? suggestedExternal, uint lifetimeSeconds)
    {
        if (nonce.Length != 12) throw new ArgumentException("O nonce do PCP tem 12 bytes.", nameof(nonce));
        var b = new byte[RequestLength];
        b[0] = Version;
        b[1] = OpMap;
        BinaryPrimitives.WriteUInt32BigEndian(b.AsSpan(4), lifetimeSeconds);
        WriteAddress(b.AsSpan(8), client);
        nonce.CopyTo(b.AsSpan(24));
        b[36] = (byte)ProtocolType.Udp;
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(40), (ushort)internalPort);
        BinaryPrimitives.WriteUInt16BigEndian(b.AsSpan(42), (ushort)suggestedExternalPort);
        WriteAddress(b.AsSpan(44), suggestedExternal ?? (client.AddressFamily == AddressFamily.InterNetwork ? IPAddress.Any : IPAddress.IPv6Any));
        return b;
    }

    public readonly record struct MapResponse(byte Version, byte Result, uint Lifetime, uint Epoch, byte[] Nonce, int InternalPort, int ExternalPort, IPAddress ExternalAddress);

    /// <summary>
    /// Lê a resposta. Version != 2 com resultado UNSUPP_VERSION também é devolvido (é o sinal para cair no NAT-PMP); um roteador só
    /// NAT-PMP responde com versão 0 e 4 bytes, o que também aparece como UnsuppVersion.
    /// </summary>
    public static bool TryParse(ReadOnlySpan<byte> data, out MapResponse response)
    {
        response = default;
        if (data.Length >= 4 && data[0] == 0 && data[1] >= 128)
        {
            // NAT-PMP respondendo a um pacote que ele não entende: [0, 128+op, result(2)].
            response = new MapResponse(0, UnsuppVersion, 0, 0, [], 0, 0, IPAddress.Any);
            return true;
        }
        if (data.Length < 24 || (data[1] & 0x80) == 0) return false;
        var version = data[0];
        var result = data[3];
        if (version != Version)
        {
            response = new MapResponse(version, result == Success ? UnsuppVersion : result, 0, 0, [], 0, 0, IPAddress.Any);
            return true;
        }
        if ((data[1] & 0x7F) != OpMap || data.Length < RequestLength) return false;
        response = new MapResponse(version, result, BinaryPrimitives.ReadUInt32BigEndian(data[4..]), BinaryPrimitives.ReadUInt32BigEndian(data[8..]),
            data.Slice(24, 12).ToArray(), BinaryPrimitives.ReadUInt16BigEndian(data[40..]), BinaryPrimitives.ReadUInt16BigEndian(data[42..]), ReadAddress(data[44..]));
        return true;
    }

    public static string Describe(byte result) => result switch
    {
        Success => "sucesso",
        UnsuppVersion => "versão não suportada",
        NotAuthorized => "recusado (PCP desativado ou não autorizado no roteador)",
        MalformedRequest => "pedido malformado",
        UnsuppOpcode => "operação não suportada",
        NetworkFailure => "falha de rede no roteador",
        NoResources => "o roteador está sem recursos",
        UnsuppProtocol => "protocolo não suportado",
        UserExQuota => "limite de mapeamentos atingido",
        CannotProvideExternal => "o roteador não pode dar essa porta externa",
        AddressMismatch => "o endereço deste PC não bate com o que o roteador vê",
        ExcessiveRemotePeers => "pares remotos demais",
        _ => $"código {result}",
    };
}

/// <summary>Uma troca pedido/resposta com o gateway (UDP 5351). Devolve null se não houve resposta válida no prazo.</summary>
public delegate Task<byte[]?> GatewayExchange(byte[] request, Func<byte[], bool> accept, CancellationToken cancellation);

/// <summary>
/// Mapeia a porta UDP do túnel no roteador por PCP (RFC 6887) e, se ele não falar PCP, por NAT-PMP (RFC 6886). Renova na metade
/// do prazo, remove ao encerrar (prazo 0) e só considera "confirmado" o que o roteador respondeu com sucesso. Não mexe em mais
/// nada do roteador. O endereço externo informado é classificado: em CGNAT o mapeamento não serve para receber de fora.
/// </summary>
public sealed class GatewayPortMapper : IAsyncDisposable
{
    public const uint LeaseSeconds = 7200;

    private readonly GatewayExchange _exchange;
    private readonly IPAddress _local;
    private readonly int _port;
    private readonly TimeProvider _time;
    private readonly CancellationTokenSource _cts = new();
    private readonly byte[] _nonce = RandomNumberGenerator.GetBytes(12);
    private Task? _renew;
    private int _disposed;
    private MappingProtocol _mappedWith;

    public GatewayPortMapper(GatewayExchange exchange, IPAddress local, int port, TimeProvider? time = null)
    {
        _exchange = exchange;
        _local = local;
        _port = port;
        _time = time ?? TimeProvider.System;
    }

    /// <summary>A troca de verdade: socket UDP próprio para o gateway, resposta só aceita se vier dele, reenvio 250 ms dobrando.</summary>
    public static GatewayExchange UdpExchange(IPAddress gateway, int attempts = 4) => async (request, accept, cancellation) =>
    {
        using var socket = new Socket(gateway.AddressFamily, SocketType.Dgram, ProtocolType.Udp);
        var target = new IPEndPoint(gateway, NatPmpCodec.Port);
        socket.Connect(target);
        var buffer = new byte[1100];
        var wait = TimeSpan.FromMilliseconds(250);
        for (var i = 0; i < attempts; i++)
        {
            await socket.SendAsync(request, SocketFlags.None, cancellation).ConfigureAwait(false);
            using var limit = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
            limit.CancelAfter(wait);
            try
            {
                while (true)
                {
                    var n = await socket.ReceiveAsync(buffer, SocketFlags.None, limit.Token).ConfigureAwait(false);
                    var data = buffer[..n];
                    if (accept(data)) return data;
                }
            }
            catch (OperationCanceledException) when (!cancellation.IsCancellationRequested) { }
            catch (SocketException) { return null; } // ICMP porta fechada: o roteador não escuta 5351.
            wait *= 2;
        }
        return null;
    };

    public PortMappingStatus Status { get; private set; } = PortMappingStatus.NotTried;

    /// <summary>Intervalo mínimo entre renovações (o roteador pode dar prazo curto demais; os testes encurtam).</summary>
    internal TimeSpan MinRenew { get; init; } = TimeSpan.FromSeconds(30);

    public event Action<PortMappingStatus>? Changed;

    public async Task<PortMappingStatus> MapAsync(CancellationToken cancellation)
    {
        var result = await RequestAsync(LeaseSeconds, Status.Protocol, cancellation).ConfigureAwait(false);
        Set(result);
        if (result.Confirmed)
        {
            _renew ??= Task.Run(() => RenewLoop(_cts.Token));
            Log.Info($"{Name(result.Protocol)}: porta UDP {_port} mapeada para a externa {result.ExternalPort} por {result.LifetimeSeconds} s (WAN {result.Wan}).");
        }
        else Log.Info($"PCP/NAT-PMP: {result.Detail}");
        return result;
    }

    private static string Name(MappingProtocol protocol) => protocol == MappingProtocol.Pcp ? "PCP" : "NAT-PMP";

    private async Task<PortMappingStatus> RequestAsync(uint lifetime, MappingProtocol known, CancellationToken cancellation)
    {
        if (known != MappingProtocol.NatPmp)
        {
            var pcp = await TryPcpAsync(lifetime, cancellation).ConfigureAwait(false);
            if (pcp is not null) return pcp;
        }
        return await TryNatPmpAsync(lifetime, cancellation).ConfigureAwait(false);
    }

    /// <summary>null = o roteador não fala PCP (sem resposta ou versão não suportada): tentar NAT-PMP.</summary>
    private async Task<PortMappingStatus?> TryPcpAsync(uint lifetime, CancellationToken cancellation)
    {
        var suggested = Status.Protocol == MappingProtocol.Pcp && Status.ExternalPort != 0 ? Status.ExternalPort : _port;
        var request = PcpCodec.MapRequest(_local, _nonce, _port, lifetime == 0 ? 0 : suggested, lifetime == 0 ? null : Status.ExternalAddress, lifetime);
        var nonce = _nonce;
        var reply = await _exchange(request, data =>
            PcpCodec.TryParse(data, out var r) && (r.Version != PcpCodec.Version || r.Nonce.AsSpan().SequenceEqual(nonce) && r.InternalPort == _port), cancellation).ConfigureAwait(false);
        if (reply is null || !PcpCodec.TryParse(reply, out var response)) return null;
        if (response.Version != PcpCodec.Version || response.Result == PcpCodec.UnsuppVersion) return null;
        if (response.Result != PcpCodec.Success)
            return new PortMappingStatus(MappingProtocol.Pcp, true, false, null, 0, WanKind.Unknown, 0, $"O roteador recusou o PCP: {PcpCodec.Describe(response.Result)}.");
        var external = response.ExternalAddress;
        return new PortMappingStatus(MappingProtocol.Pcp, true, lifetime != 0, external, lifetime == 0 ? 0 : response.ExternalPort, PortMappingStatus.Classify(external), (int)response.Lifetime, null);
    }

    private async Task<PortMappingStatus> TryNatPmpAsync(uint lifetime, CancellationToken cancellation)
    {
        IPAddress? external = Status.Protocol == MappingProtocol.NatPmp ? Status.ExternalAddress : null;
        if (lifetime != 0)
        {
            var addressReply = await _exchange(NatPmpCodec.ExternalAddressRequest(), data => NatPmpCodec.TryParseExternalAddress(data, out _), cancellation).ConfigureAwait(false);
            if (addressReply is null)
                return new PortMappingStatus(MappingProtocol.None, true, false, null, 0, WanKind.Unknown, 0, "O roteador não respondeu a PCP nem a NAT-PMP (porta 5351).");
            NatPmpCodec.TryParseExternalAddress(addressReply, out var address);
            if (address.Result != 0)
                return new PortMappingStatus(MappingProtocol.NatPmp, true, false, null, 0, WanKind.Unknown, 0, $"O roteador recusou o NAT-PMP: {NatPmpCodec.Describe(address.Result)}.");
            external = address.Address;
        }
        var suggested = lifetime == 0 ? 0 : Status.Protocol == MappingProtocol.NatPmp && Status.ExternalPort != 0 ? Status.ExternalPort : _port;
        var reply = await _exchange(NatPmpCodec.MapRequest(_port, suggested, lifetime), data => NatPmpCodec.TryParseMap(data, out var r) && r.InternalPort == _port, cancellation).ConfigureAwait(false);
        if (reply is null)
            return new PortMappingStatus(MappingProtocol.NatPmp, true, false, external, 0, PortMappingStatus.Classify(external), 0, "O roteador informou o WAN por NAT-PMP mas não respondeu ao pedido de porta.");
        NatPmpCodec.TryParseMap(reply, out var map);
        if (map.Result != 0)
            return new PortMappingStatus(MappingProtocol.NatPmp, true, false, external, 0, PortMappingStatus.Classify(external), 0, $"O roteador recusou o NAT-PMP: {NatPmpCodec.Describe(map.Result)}.");
        return new PortMappingStatus(MappingProtocol.NatPmp, true, lifetime != 0, external, lifetime == 0 ? 0 : map.ExternalPort, PortMappingStatus.Classify(external), (int)map.Lifetime, null);
    }

    private async Task RenewLoop(CancellationToken cancellation)
    {
        try
        {
            while (true)
            {
                var half = TimeSpan.FromSeconds(Math.Min(Status.LifetimeSeconds / 2.0, LeaseSeconds));
                await Task.Delay(half < MinRenew ? MinRenew : half, _time, cancellation).ConfigureAwait(false);
                var renewed = await RequestAsync(LeaseSeconds, Status.Protocol, cancellation).ConfigureAwait(false);
                if (!renewed.Confirmed) renewed = renewed with { Detail = "A renovação do mapeamento falhou: " + renewed.Detail, LifetimeSeconds = 60 };
                else if (renewed.ExternalPort != Status.ExternalPort) Log.Info($"{Name(renewed.Protocol)}: o roteador trocou a porta externa para {renewed.ExternalPort} (reiniciou?).");
                Set(renewed);
            }
        }
        catch (OperationCanceledException) { }
    }

    private void Set(PortMappingStatus status)
    {
        if (status.Confirmed) _mappedWith = status.Protocol;
        Status = status;
        Changed?.Invoke(status);
    }

    /// <summary>Para a renovação e apaga o mapeamento no roteador (prazo 0). Seguro de chamar várias vezes.</summary>
    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        _cts.Cancel();
        if (_renew is not null) { try { await _renew.ConfigureAwait(false); } catch (OperationCanceledException) { } }
        // Apaga mesmo se a última renovação falhou: o mapeamento antigo pode continuar no roteador até vencer.
        if (_mappedWith != MappingProtocol.None)
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(3));
            try
            {
                var removed = await RequestAsync(0, _mappedWith, timeout.Token).ConfigureAwait(false);
                Set(Status with { Confirmed = false, ExternalPort = 0, Detail = removed.Detail is null ? "Mapeamento removido." : "Remoção sem confirmação: " + removed.Detail });
            }
            catch (Exception e) when (e is OperationCanceledException or SocketException) { }
        }
        _cts.Dispose();
    }
}
