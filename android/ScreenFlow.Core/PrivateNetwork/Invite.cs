using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Impressão digital de uma chave pública, a que a pessoa confere "de boca" (ex.: 9F2A-61C0-B3D4-7E18-0A55).</summary>
public static class Fingerprint
{
    /// <summary>Identificador estável e curto (32 hexadecimais) de uma chave pública.</summary>
    public static string Id(ReadOnlySpan<byte> publicKey) => Convert.ToHexString(SHA256.HashData(publicKey)[..16]);

    /// <summary>A impressão digital em grupos de 4 (80 bits), para mostrar e comparar.</summary>
    public static string Display(ReadOnlySpan<byte> publicKey)
    {
        var hex = Convert.ToHexString(SHA256.HashData(publicKey)[..10]);
        return string.Join('-', Enumerable.Range(0, 5).Select(i => hex.Substring(i * 4, 4)));
    }
}

public enum InviteError { None, Malformed, UnsupportedVersion, BadSignature, Expired }

/// <summary>
/// O convite (1 link, 1 código). Leva a chave pública do host, os endereços de contato dele <b>assinados por ele</b>, um
/// identificador e um segredo de entrada (aleatórios, 128 bits cada). Não leva chave privada, senha de administrador nem
/// credencial permanente: o segredo só vale uma vez por vaga, até expirar ou ser revogado. A confiança vem de o convite chegar
/// por um canal que a pessoa já confia e de ela conferir a impressão digital do host antes de entrar.
/// </summary>
public sealed record Invite(
    byte[] NetworkId,
    byte[] InviteId,
    byte[] Secret,
    DateTimeOffset Expires,
    byte[] HostKey,
    string NetworkName,
    IReadOnlyList<IPEndPoint> Endpoints,
    bool RequiresApproval,
    string? Rendezvous = null)
{
    public const string Scheme = "screenflow";
    public const string LinkPrefix = "screenflow://network/join/";
    public const int MaxEndpoints = 8;
    public const int MaxNameBytes = 40;
    private static readonly byte[] Magic = "SFN1"u8.ToArray();
    /// <summary>SFN2 = SFN1 + endereço do servidor de sinalização (P2P). Sem servidor o convite sai como SFN1, que versões antigas leem.</summary>
    private static readonly byte[] Magic2 = "SFN2"u8.ToArray();
    public const int MaxRendezvousBytes = 200;

    /// <summary>
    /// Endereço de sinalização aceitável: wss:// com nome de servidor (ws:// só para 127.0.0.1/localhost, testes e servidor local).
    /// Sem usuário/senha no endereço.
    /// </summary>
    public static bool IsValidRendezvous(string? url)
    {
        if (string.IsNullOrWhiteSpace(url) || Encoding.UTF8.GetByteCount(url) > MaxRendezvousBytes) return false;
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) || !string.IsNullOrEmpty(uri.UserInfo) || !string.IsNullOrEmpty(uri.Fragment)) return false;
        return uri.Scheme == "wss" || uri.Scheme == "ws" && uri.IsLoopback;
    }

    public string HostFingerprint => Fingerprint.Display(HostKey);

    public InviteCredential Credential => new(InviteId, Secret);

    public static string CleanNetworkName(string? name)
    {
        var text = HandshakeCodec.CleanName(name);
        while (Encoding.UTF8.GetByteCount(text) > MaxNameBytes) text = text[..^1];
        return string.IsNullOrWhiteSpace(text) || text == "Dispositivo" && string.IsNullOrWhiteSpace(name) ? "Rede ScreenFlow" : text;
    }

    /// <summary>O texto (base64url) assinado pelo host.</summary>
    public string Encode(SpaceSigner host)
    {
        if (!host.PublicKey.AsSpan().SequenceEqual(HostKey)) throw new ArgumentException("O convite precisa ser assinado pela chave do host.", nameof(host));
        var name = Encoding.UTF8.GetBytes(CleanNetworkName(NetworkName));
        var rendezvous = IsValidRendezvous(Rendezvous) ? Encoding.UTF8.GetBytes(Rendezvous!) : null;
        var body = new List<byte>(256);
        body.AddRange(rendezvous is null ? Magic : Magic2);
        body.AddRange(NetworkId);
        body.AddRange(InviteId);
        body.AddRange(Secret);
        Span<byte> time = stackalloc byte[8];
        BinaryPrimitives.WriteInt64BigEndian(time, Expires.ToUnixTimeSeconds());
        body.AddRange(time.ToArray());
        body.AddRange(HostKey);
        body.Add((byte)(RequiresApproval ? 1 : 0));
        body.Add((byte)name.Length);
        body.AddRange(name);
        var endpoints = Endpoints.Take(MaxEndpoints).ToList();
        body.Add((byte)endpoints.Count);
        foreach (var endpoint in endpoints)
        {
            var address = endpoint.Address.IsIPv4MappedToIPv6 ? endpoint.Address.MapToIPv4() : endpoint.Address;
            body.Add((byte)(address.AddressFamily == AddressFamily.InterNetwork ? 4 : 6));
            body.AddRange(address.GetAddressBytes());
            body.Add((byte)(endpoint.Port >> 8));
            body.Add((byte)endpoint.Port);
        }
        if (rendezvous is not null)
        {
            body.Add((byte)rendezvous.Length);
            body.AddRange(rendezvous);
        }
        var signature = host.Sign([.. Encoding.ASCII.GetBytes("SF-NET-v1 invite|"), .. body]);
        body.AddRange(signature);
        return Base64Url.Encode(body.ToArray());
    }

    public string Link(SpaceSigner host) => LinkPrefix + Encode(host);

    /// <summary>Lê e confere um convite (token base64url). <paramref name="allowLoopback"/> só para testes.</summary>
    public static InviteError TryDecode(string? token, DateTimeOffset now, out Invite? invite, bool allowLoopback = false)
    {
        invite = null;
        if (string.IsNullOrEmpty(token) || token.Length > 1500) return InviteError.Malformed;
        var data = Base64Url.Decode(token);
        if (data is null || data.Length < 4 + 48 + 8 + 65 + 3 + 64) return InviteError.Malformed;
        var span = data.AsSpan();
        var v2 = span[..4].SequenceEqual(Magic2);
        if (!v2 && !span[..4].SequenceEqual(Magic)) return span[..3].SequenceEqual("SFN"u8) ? InviteError.UnsupportedVersion : InviteError.Malformed;
        var at = 4;
        var networkId = span.Slice(at, 16).ToArray(); at += 16;
        var inviteId = span.Slice(at, 16).ToArray(); at += 16;
        var secret = span.Slice(at, 16).ToArray(); at += 16;
        var expires = BinaryPrimitives.ReadInt64BigEndian(span[at..]); at += 8;
        var hostKey = span.Slice(at, 65).ToArray(); at += 65;
        if (!SpaceSigner.IsValidPublicKey(hostKey)) return InviteError.Malformed;
        var requiresApproval = span[at++] == 1;
        var nameLength = span[at++];
        if (nameLength is 0 or > MaxNameBytes || at + nameLength + 1 > span.Length) return InviteError.Malformed;
        var name = Encoding.UTF8.GetString(span.Slice(at, nameLength)); at += nameLength;
        var count = span[at++];
        if (count > MaxEndpoints) return InviteError.Malformed;
        var endpoints = new List<IPEndPoint>(count);
        for (var i = 0; i < count; i++)
        {
            if (at >= span.Length) return InviteError.Malformed;
            var family = span[at++];
            var size = family == 4 ? 4 : family == 6 ? 16 : 0;
            if (size == 0 || at + size + 2 > span.Length) return InviteError.Malformed;
            var address = new IPAddress(span.Slice(at, size)); at += size;
            var port = (span[at] << 8) | span[at + 1]; at += 2;
            if (port == 0 || !IsUsableEndpoint(address, allowLoopback)) return InviteError.Malformed;
            endpoints.Add(new IPEndPoint(address, port));
        }
        string? rendezvousUrl = null;
        if (v2)
        {
            if (at >= span.Length) return InviteError.Malformed;
            var urlLength = span[at++];
            if (urlLength == 0 || urlLength > MaxRendezvousBytes || at + urlLength > span.Length) return InviteError.Malformed;
            rendezvousUrl = Encoding.UTF8.GetString(span.Slice(at, urlLength)); at += urlLength;
            if (!IsValidRendezvous(rendezvousUrl)) return InviteError.Malformed;
        }
        if (span.Length - at != 64) return InviteError.Malformed;
        byte[] signed = [.. Encoding.ASCII.GetBytes("SF-NET-v1 invite|"), .. span[..at]];
        if (!SpaceSigner.Verify(hostKey, signed, span[at..])) return InviteError.BadSignature;
        var expiresAt = DateTimeOffset.FromUnixTimeSeconds(Math.Clamp(expires, 0, 253402300799));
        if (expiresAt <= now) return InviteError.Expired;
        invite = new Invite(networkId, inviteId, secret, expiresAt, hostKey, CleanNetworkName(name), endpoints, requiresApproval, rendezvousUrl);
        return InviteError.None;
    }

    /// <summary>Um endereço onde faz sentido contatar o host: nada de 0.0.0.0, multicast, broadcast, link-local (e loopback fora dos testes).</summary>
    public static bool IsUsableEndpoint(IPAddress address, bool allowLoopback = false)
    {
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (IPAddress.IsLoopback(address)) return allowLoopback;
        if (address.Equals(IPAddress.Any) || address.Equals(IPAddress.IPv6Any) || address.Equals(IPAddress.Broadcast)) return false;
        if (address.AddressFamily == AddressFamily.InterNetworkV6)
            return !address.IsIPv6Multicast && !address.IsIPv6LinkLocal && !address.IsIPv6SiteLocal && !address.IsIPv6UniqueLocal || address.IsIPv6UniqueLocal;
        var b = address.GetAddressBytes();
        if (b[0] >= 224) return false;
        return !(b[0] == 169 && b[1] == 254);
    }
}

/// <summary>O link <c>screenflow://network/join/&lt;token&gt;</c> e o convite colado como texto.</summary>
public static partial class InviteLink
{
    [GeneratedRegex("^[A-Za-z0-9_-]{40,1500}$")]
    private static partial Regex TokenPattern();

    /// <summary>
    /// Tira o token do link (ou do texto colado, que pode ter palavras em volta). Estrito: só o esquema, o host e o caminho
    /// esperados, sem usuário, porta, consulta nem fragmento. null para qualquer outra coisa.
    /// </summary>
    public static string? ExtractToken(string? text)
    {
        if (string.IsNullOrWhiteSpace(text) || text.Length > 4000) return null;
        var trimmed = text.Trim();
        var at = trimmed.IndexOf(Invite.LinkPrefix, StringComparison.OrdinalIgnoreCase);
        if (at < 0)
            return TokenPattern().IsMatch(trimmed) ? trimmed : null;
        var start = at + Invite.LinkPrefix.Length;
        var end = start;
        while (end < trimmed.Length && !char.IsWhiteSpace(trimmed[end]) && trimmed[end] is not ('"' or '\'' or '<' or '>')) end++;
        var token = trimmed[start..end];
        return TokenPattern().IsMatch(token) ? token : null;
    }

    /// <summary>O link que o sistema entrega ao app (argumento de linha de comando): valida antes de qualquer uso.</summary>
    public static string? FromCommandLine(IEnumerable<string> arguments)
    {
        foreach (var argument in arguments)
            if (argument.StartsWith(Invite.LinkPrefix, StringComparison.OrdinalIgnoreCase) && ExtractToken(argument) is { } token)
                return token;
        return null;
    }
}

internal static class Base64Url
{
    public static string Encode(byte[] data) => Convert.ToBase64String(data).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    public static byte[]? Decode(string text)
    {
        var padded = text.Replace('-', '+').Replace('_', '/');
        padded = padded.PadRight(padded.Length + (4 - padded.Length % 4) % 4, '=');
        try { return Convert.FromBase64String(padded); }
        catch (FormatException) { return null; }
    }
}
