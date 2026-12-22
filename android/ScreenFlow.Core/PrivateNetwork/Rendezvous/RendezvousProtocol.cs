using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace ScreenFlow.Core.PrivateNetwork.Rendezvous;

/// <summary>
/// O protocolo do servidor de sinalização (rendezvous) do P2P: WebSocket com mensagens JSON pequenas. O servidor só apresenta os
/// dois lados e repassa os sinais ICE (bytes assinados de ponta a ponta, que ele não consegue alterar): nunca passa mídia nem
/// pacotes do túnel.
/// </summary>
/// <remarks>
/// Fluxo: o servidor manda <c>challenge</c> (nonce). O host responde <c>host</c> com a chave pública e a assinatura do nonce: a
/// sala é derivada da chave (ninguém ocupa a sala de outro host). O convidado responde <c>guest</c> com a sala do convite. O
/// servidor responde <c>ready</c> com os servidores STUN/TURN (credenciais TURN temporárias). Depois só <c>signal</c> (convidado →
/// host da sala, host → um convidado da sala) e <c>ping</c>/<c>pong</c>.
/// </remarks>
public static class RendezvousProtocol
{
    public const int Version = 1;
    public const int MaxMessageBytes = 8192;
    public const string HostProofContext = "SFRV1 host|";

    public static class Types
    {
        public const string Challenge = "challenge";
        public const string Host = "host";
        public const string Guest = "guest";
        public const string Ready = "ready";
        public const string Signal = "signal";
        public const string Error = "error";
        public const string Ping = "ping";
        public const string Pong = "pong";
        public const string Left = "left";
    }

    public static class Errors
    {
        public const string BadRequest = "bad-request";
        public const string Unauthorized = "unauthorized";
        public const string HostOffline = "host-offline";
        public const string RateLimited = "rate-limited";
        public const string TooLarge = "too-large";
        public const string Version = "version";
        public const string Full = "full";
        public const string Replaced = "replaced";
    }

    /// <summary>A sala de um host: os primeiros 16 bytes do SHA-256 da chave pública, em hexadecimal minúsculo.</summary>
    public static string RoomOf(ReadOnlySpan<byte> hostKey) => Convert.ToHexStringLower(SHA256.HashData(hostKey)[..16]);

    public static bool IsRoom(string? room) => room is { Length: 32 } && room.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');

    /// <summary>O que o host assina para provar a chave: contexto + nonce do servidor (não serve para outro servidor nem outra conexão).</summary>
    public static byte[] HostProof(ReadOnlySpan<byte> nonce) => [.. Encoding.ASCII.GetBytes(HostProofContext), .. nonce];

    private static readonly JsonSerializerOptions Json = new()
    {
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        MaxDepth = 8,
    };

    public static byte[] Serialize(RvMessage message) => JsonSerializer.SerializeToUtf8Bytes(message, Json);

    public static RvMessage? Parse(ReadOnlySpan<byte> utf8)
    {
        if (utf8.Length is 0 or > MaxMessageBytes) return null;
        try { return JsonSerializer.Deserialize<RvMessage>(utf8, Json); }
        catch (JsonException) { return null; }
    }
}

/// <summary>Uma mensagem do protocolo. Os campos usados dependem do tipo (<see cref="T"/>).</summary>
public sealed record RvMessage
{
    public int V { get; init; } = RendezvousProtocol.Version;
    public required string T { get; init; }
    public string? Nonce { get; init; }
    public string? Key { get; init; }
    public string? Sig { get; init; }
    public string? Room { get; init; }
    public string? To { get; init; }
    public string? From { get; init; }
    public string? Data { get; init; }
    public string? Code { get; init; }
    public string? Message { get; init; }
    public RvIceServers? Ice { get; init; }
}

/// <summary>Servidores STUN/TURN que o rendezvous entrega (TURN com usuário/senha temporários, no padrão "REST API" do coturn).</summary>
public sealed record RvIceServers
{
    public IReadOnlyList<string> Stun { get; init; } = [];
    public IReadOnlyList<RvTurnServer> Turn { get; init; } = [];
    public int TtlSeconds { get; init; }
}

public sealed record RvTurnServer
{
    /// <summary>"turn:nome:porta" (só UDP; TURN por TCP/TLS não é usado pelo túnel).</summary>
    public required string Url { get; init; }
    public required string Username { get; init; }
    public required string Credential { get; init; }
    public string Region { get; init; } = "";
}

/// <summary>Credenciais TURN temporárias (coturn <c>use-auth-secret</c>): usuário "validade:id", senha = base64(HMAC-SHA1(segredo, usuário)).</summary>
public static class TurnRestCredentials
{
    public static (string Username, string Credential) Create(byte[] secret, string id, DateTimeOffset expires)
    {
        var username = $"{expires.ToUnixTimeSeconds()}:{id}";
        var credential = Convert.ToBase64String(HMACSHA1.HashData(secret, Encoding.UTF8.GetBytes(username)));
        return (username, credential);
    }

    /// <summary>Lê "turn:host:porta" (ou "turn:[v6]:porta"). Sem porta = 3478. null para turns:, transporte TCP ou texto inválido.</summary>
    public static (string Host, int Port)? ParseUrl(string? url)
    {
        if (url is null || !url.StartsWith("turn:", StringComparison.OrdinalIgnoreCase)) return null;
        var rest = url[5..];
        var query = rest.IndexOf('?');
        if (query >= 0)
        {
            if (!rest[(query + 1)..].Equals("transport=udp", StringComparison.OrdinalIgnoreCase)) return null;
            rest = rest[..query];
        }
        string host;
        var port = 3478;
        if (rest.StartsWith('['))
        {
            var close = rest.IndexOf(']');
            if (close < 0) return null;
            host = rest[1..close];
            if (close + 1 < rest.Length && (rest[close + 1] != ':' || !int.TryParse(rest[(close + 2)..], out port))) return null;
        }
        else
        {
            var colon = rest.LastIndexOf(':');
            host = colon < 0 ? rest : rest[..colon];
            if (colon >= 0 && !int.TryParse(rest[(colon + 1)..], out port)) return null;
        }
        if (host.Length is 0 or > 253 || port is < 1 or > 65535) return null;
        return (host, port);
    }

    /// <summary>Lê "stun:host:porta". Sem porta = 3478.</summary>
    public static (string Host, int Port)? ParseStunUrl(string? url)
        => url is not null && url.StartsWith("stun:", StringComparison.OrdinalIgnoreCase) ? ParseUrl("turn:" + url[5..]) : null;
}
