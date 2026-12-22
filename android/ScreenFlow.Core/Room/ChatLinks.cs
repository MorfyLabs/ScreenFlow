using System.Text;
using System.Text.RegularExpressions;

namespace ScreenFlow.Core.Room;

/// <summary>Um pedaço do texto de uma mensagem: texto comum ou um link (<see cref="Url"/> preenchido).</summary>
public readonly record struct ChatTextPart(string Text, Uri? Url, SpaceEmoji? Emoji = null)
{
    public bool IsLink => Url is not null;

    /// <summary>(1.7.0) O pedaço é um emoji do servidor (":nome:").</summary>
    public bool IsEmoji => Emoji is not null;
}

/// <summary>
/// (1.6.0) Acha os links no texto de uma mensagem. Só "http://", "https://" e "www." viram link, e só abrem no navegador
/// padrão do Windows: qualquer outro esquema (file:, javascript:, ms-settings:, um programa...) nunca vira link.
/// </summary>
public static partial class ChatLinks
{
    public const int MaxUrlLength = 2048;

    [GeneratedRegex(@"(?i)(?<![\p{L}\p{N}])(?:https?://|www\.)[^\s<>""]+")]
    private static partial Regex Candidate();

    /// <summary>O texto em pedaços, na ordem, com os links separados (um texto sem link volta como um pedaço só).</summary>
    public static IReadOnlyList<ChatTextPart> Split(string? text)
    {
        if (string.IsNullOrEmpty(text)) return [];
        var parts = new List<ChatTextPart>();
        var last = 0;
        foreach (Match match in Candidate().Matches(text))
        {
            var token = Trim(match.Value);
            if (!TryParse(token, out var uri)) continue;
            if (match.Index > last) parts.Add(new ChatTextPart(text[last..match.Index], null));
            parts.Add(new ChatTextPart(token, uri));
            last = match.Index + token.Length;
        }
        if (last < text.Length) parts.Add(new ChatTextPart(text[last..], null));
        return parts;
    }

    /// <summary>
    /// O endereço como o navegador vai abrir, ou false se não for http/https claro (sem usuário e senha no endereço, que
    /// servem para enganar, e com um nome de site de verdade).
    /// </summary>
    public static bool TryParse(string? text, out Uri uri)
    {
        uri = null!;
        if (string.IsNullOrWhiteSpace(text) || text.Length > MaxUrlLength) return false;
        var raw = text.Trim();
        if (raw.StartsWith("www.", StringComparison.OrdinalIgnoreCase)) raw = "https://" + raw;
        if (!Uri.TryCreate(raw, UriKind.Absolute, out var parsed)) return false;
        if (parsed.Scheme != Uri.UriSchemeHttp && parsed.Scheme != Uri.UriSchemeHttps) return false;
        if (!string.IsNullOrEmpty(parsed.UserInfo) || string.IsNullOrEmpty(parsed.Host)) return false;
        // "https://abc" sem ponto só vale para "localhost" e para endereços de IP.
        if (!parsed.Host.Contains('.') && !parsed.Host.Contains(':') && !parsed.Host.Equals("localhost", StringComparison.OrdinalIgnoreCase)) return false;
        if (parsed.AbsoluteUri.Length > MaxUrlLength) return false;
        uri = parsed;
        return true;
    }

    /// <summary>Tira a pontuação do fim ("veja https://a.com/x." não leva o ponto) e parêntese sem par.</summary>
    private static string Trim(string token)
    {
        var end = token.Length;
        while (end > 0)
        {
            var c = token[end - 1];
            if (c is '.' or ',' or ';' or ':' or '!' or '?' or '\'' or '"' or '…') end--;
            else if (c is ')' or ']' or '}' && Count(token, end, c == ')' ? '(' : c == ']' ? '[' : '{') < Count(token, end, c)) end--;
            else break;
        }
        return token[..end];
    }

    private static int Count(string token, int end, char c)
    {
        var count = 0;
        for (var i = 0; i < end; i++) if (token[i] == c) count++;
        return count;
    }
}

/// <summary>(1.6.0) Acha um convite de servidor ("SF2-"/"SF3-") no texto de uma mensagem, para o chat mostrar "Entrar no servidor".</summary>
public static class ChatInvites
{
    /// <summary>O convite que está na mensagem (precisa abrir de verdade: um texto qualquer que começa com "SF3-" não vale).</summary>
    public static bool TryFind(string? text, out string code, out SpaceInvite invite)
    {
        code = string.Empty;
        invite = null!;
        if (string.IsNullOrWhiteSpace(text) || text.Length > RoomPacket.MaxTextLength + 64) return false;
        foreach (var token in text.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries))
        {
            var candidate = token.Trim('.', ',', ';', '!', '?', '(', ')', '"', '\'');
            if (!SpaceInvite.LooksLikeCode(candidate) || !SpaceInvite.TryParse(candidate, out var parsed)) continue;
            code = candidate;
            invite = parsed;
            return true;
        }
        return false;
    }
}
