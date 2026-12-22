using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>
/// STUN (RFC 5389), só o pedido "Binding" e a leitura do endereço que o servidor viu. Serve para saber o endereço público
/// observado e se o mapeamento do NAT depende do destino. Uma resposta do STUN <b>não</b> prova conexão direta com ninguém.
/// </summary>
public static class Stun
{
    public const uint MagicCookie = 0x2112A442;
    public const ushort BindingRequest = 0x0001;
    public const ushort BindingSuccess = 0x0101;
    private const ushort XorMappedAddress = 0x0020;
    private const ushort MappedAddress = 0x0001;

    /// <summary>Alguns servidores públicos de STUN usados por padrão (a dependência externa é só esta, e é configurável).</summary>
    public static readonly IReadOnlyList<string> DefaultServers = ["stun.l.google.com:19302", "stun1.l.google.com:19302", "stun.cloudflare.com:3478"];

    public static byte[] CreateBindingRequest(out byte[] transactionId)
    {
        transactionId = RandomNumberGenerator.GetBytes(12);
        var data = new byte[20];
        BinaryPrimitives.WriteUInt16BigEndian(data, BindingRequest);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(4), MagicCookie);
        transactionId.CopyTo(data, 8);
        return data;
    }

    /// <summary>Parece uma mensagem STUN (os dois primeiros bits zero e o cookie no lugar)? Para separar do tráfego do túnel no mesmo socket.</summary>
    public static bool LooksLikeStun(ReadOnlySpan<byte> data)
        => data.Length >= 20 && (data[0] & 0xC0) == 0 && BinaryPrimitives.ReadUInt32BigEndian(data[4..]) == MagicCookie
           && BinaryPrimitives.ReadUInt16BigEndian(data[2..]) == data.Length - 20;

    /// <summary>O endereço que o servidor viu, ou null se a resposta não é a esperada (outra transação, tipo, tamanho ou atributo inválidos).</summary>
    public static IPEndPoint? ParseBindingResponse(ReadOnlySpan<byte> data, ReadOnlySpan<byte> transactionId)
    {
        if (!LooksLikeStun(data) || BinaryPrimitives.ReadUInt16BigEndian(data) != BindingSuccess || !data.Slice(8, 12).SequenceEqual(transactionId)) return null;
        var at = 20;
        IPEndPoint? plain = null;
        while (at + 4 <= data.Length)
        {
            var type = BinaryPrimitives.ReadUInt16BigEndian(data[at..]);
            var length = BinaryPrimitives.ReadUInt16BigEndian(data[(at + 2)..]);
            var body = at + 4;
            if (body + length > data.Length) return null;
            var value = data.Slice(body, length);
            if (type == XorMappedAddress && TryReadAddress(value, xor: true, data.Slice(8, 12)) is { } xored) return xored;
            if (type == MappedAddress) plain ??= TryReadAddress(value, xor: false, data.Slice(8, 12));
            at = body + ((length + 3) & ~3);
        }
        return plain;
    }

    private static IPEndPoint? TryReadAddress(ReadOnlySpan<byte> value, bool xor, ReadOnlySpan<byte> transaction)
    {
        if (value.Length < 8) return null;
        var family = value[1];
        var port = BinaryPrimitives.ReadUInt16BigEndian(value[2..]);
        if (xor) port ^= (ushort)(MagicCookie >> 16);
        if (family == 1 && value.Length == 8)
        {
            var bytes = value.Slice(4, 4).ToArray();
            if (xor)
            {
                Span<byte> cookie = stackalloc byte[4];
                BinaryPrimitives.WriteUInt32BigEndian(cookie, MagicCookie);
                for (var i = 0; i < 4; i++) bytes[i] ^= cookie[i];
            }
            return port == 0 ? null : new IPEndPoint(new IPAddress(bytes), port);
        }
        if (family == 2 && value.Length == 20)
        {
            var bytes = value.Slice(4, 16).ToArray();
            if (xor)
            {
                Span<byte> mask = stackalloc byte[16];
                BinaryPrimitives.WriteUInt32BigEndian(mask, MagicCookie);
                transaction.CopyTo(mask[4..]);
                for (var i = 0; i < 16; i++) bytes[i] ^= mask[i];
            }
            return port == 0 ? null : new IPEndPoint(new IPAddress(bytes), port);
        }
        return null;
    }

    /// <summary>Pergunta a um servidor STUN, com reenvio (UDP perde pacote). null se não respondeu a tempo.</summary>
    public static async Task<IPEndPoint?> QueryAsync(IDatagramTransport transport, IPEndPoint server, TimeSpan timeout, CancellationToken cancellation)
    {
        var request = CreateBindingRequest(out var transaction);
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        linked.CancelAfter(timeout);
        var buffer = new byte[1500];
        var resend = Task.Run(async () =>
        {
            try
            {
                for (var i = 0; i < 4; i++)
                {
                    transport.Send(request, server);
                    await Task.Delay(TimeSpan.FromMilliseconds(250 * (i + 1)), linked.Token).ConfigureAwait(false);
                }
            }
            catch (OperationCanceledException) { }
        }, CancellationToken.None);
        try
        {
            while (true)
            {
                var (length, from) = await transport.ReceiveAsync(buffer, linked.Token).ConfigureAwait(false);
                if (!from.Address.Equals(server.Address) || from.Port != server.Port) continue;
                if (ParseBindingResponse(buffer.AsSpan(0, length), transaction) is { } mapped) return mapped;
            }
        }
        catch (OperationCanceledException) { return null; }
        finally
        {
            linked.Cancel();
            await resend.ConfigureAwait(false);
        }
    }
}

/// <summary>Como o NAT escolhe a porta de fora: igual para qualquer destino (permite furar) ou diferente por destino (simétrico: furar não funciona).</summary>
public enum NatMapping { Unknown, None, EndpointIndependent, EndpointDependent }

public sealed record StunResult(IPEndPoint? Mapped, NatMapping Mapping, IPEndPoint? Second);

public static class StunProbe
{
    /// <summary>
    /// Consulta dois servidores a partir do <b>mesmo</b> socket. Mesma porta de fora nos dois: mapeamento independente do destino.
    /// Portas diferentes: NAT simétrico. O endereço de fora igual ao local: sem NAT (IP público direto).
    /// </summary>
    public static async Task<StunResult> RunAsync(IDatagramTransport transport, IPEndPoint first, IPEndPoint second, TimeSpan timeout, CancellationToken cancellation)
    {
        var a = await Stun.QueryAsync(transport, first, timeout, cancellation).ConfigureAwait(false);
        var b = await Stun.QueryAsync(transport, second, timeout, cancellation).ConfigureAwait(false);
        if (a is null) return new StunResult(null, NatMapping.Unknown, b);
        if (b is null) return new StunResult(a, NatMapping.Unknown, null);
        var mapping = a.Port == b.Port && a.Address.Equals(b.Address) ? NatMapping.EndpointIndependent : NatMapping.EndpointDependent;
        if (a.Port == transport.LocalEndPoint.Port && mapping == NatMapping.EndpointIndependent && LocalHas(a.Address)) mapping = NatMapping.None;
        return new StunResult(a, mapping, b);
    }

    private static bool LocalHas(IPAddress address)
    {
        try
        {
            return System.Net.NetworkInformation.NetworkInterface.GetAllNetworkInterfaces()
                .SelectMany(n => n.GetIPProperties().UnicastAddresses).Any(u => u.Address.Equals(address));
        }
        catch (Exception e) when (e is System.Net.NetworkInformation.NetworkInformationException or PlatformNotSupportedException) { return false; }
    }
}
