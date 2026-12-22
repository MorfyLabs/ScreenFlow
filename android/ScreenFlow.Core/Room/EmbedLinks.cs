using System.Text.RegularExpressions;

namespace ScreenFlow.Core.Room;

/// <summary>(1.6.3) Um link de vídeo/arquivo que o chat sabe mostrar num player: o site, o nome e o endereço oficial de "incorporar".</summary>
public sealed record EmbedInfo(string Provider, string Title, Uri EmbedUrl, Uri Source, string[] AllowedHosts);

/// <summary>
/// (1.6.3) Decide se um link do chat tem player embutido. Só vale para uma lista fixa de sites (YouTube, Instagram, TikTok,
/// Vimeo, Dailymotion, Streamable e os arquivos do Google: Drive, Docs, Planilhas e Apresentações). O endereço do player é
/// montado aqui a partir do identificador extraído do link, nunca copiado do texto da mensagem; qualquer outro site (ou um
/// formato que não casa exatamente) devolve false e o link continua só como link.
/// </summary>
public static partial class EmbedLinks
{
    private static readonly string[] YouTubeHosts = ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be", "www.youtu.be"];

    [GeneratedRegex(@"^[A-Za-z0-9_-]{11}$")]
    private static partial Regex YouTubeId();

    [GeneratedRegex(@"^[A-Za-z0-9_-]{5,64}$")]
    private static partial Regex GenericId();

    [GeneratedRegex(@"^\d{5,25}$")]
    private static partial Regex Digits();

    [GeneratedRegex(@"^[A-Za-z0-9._]{1,40}$")]
    private static partial Regex UserName();

    /// <summary>O player do link, ou false se o site não está na lista ou o link não aponta para um vídeo/arquivo.</summary>
    public static bool TryResolve(Uri? url, out EmbedInfo info)
    {
        info = null!;
        if (url is null || !url.IsAbsoluteUri || url.Scheme != Uri.UriSchemeHttps && url.Scheme != Uri.UriSchemeHttp) return false;
        if (!string.IsNullOrEmpty(url.UserInfo) || !url.IsDefaultPort) return false;
        var host = url.IdnHost.ToLowerInvariant();
        var segments = url.AbsolutePath.Split('/', StringSplitOptions.RemoveEmptyEntries);
        var query = ParseQuery(url.Query);

        if (Array.IndexOf(YouTubeHosts, host) >= 0) return YouTube(url, host, segments, query, out info);
        switch (host)
        {
            case "instagram.com" or "www.instagram.com":
                // /p/CODE, /reel/CODE, /tv/CODE (e /usuario/p/CODE, /usuario/reel/CODE).
                var i = segments.Length >= 3 && UserName().IsMatch(segments[0]) ? 1 : 0;
                if (segments.Length == i + 2 && segments[i] is "p" or "reel" or "reels" or "tv" && GenericId().IsMatch(segments[i + 1]))
                    return Make("Instagram", "Vídeo do Instagram", $"https://www.instagram.com/p/{segments[i + 1]}/embed/", url, ["www.instagram.com", "instagram.com", "static.cdninstagram.com", "scontent.cdninstagram.com"], out info);
                return false;
            case "tiktok.com" or "www.tiktok.com" or "m.tiktok.com":
                // /@usuario/video/ID (os links curtos vm.tiktok.com precisariam de rede para abrir: ficam só como link).
                if (segments.Length == 3 && segments[0].StartsWith('@') && segments[1] == "video" && Digits().IsMatch(segments[2]))
                    return Make("TikTok", "Vídeo do TikTok", $"https://www.tiktok.com/embed/v2/{segments[2]}", url, ["www.tiktok.com", "tiktok.com"], out info);
                return false;
            case "vimeo.com" or "www.vimeo.com" or "player.vimeo.com":
                var vid = segments.Length > 0 && segments[^1] is { } last && Digits().IsMatch(last) && segments.Length <= 2 && (segments.Length == 1 || segments[0] == "video") ? segments[^1] : null;
                return vid is not null && Make("Vimeo", "Vídeo do Vimeo", $"https://player.vimeo.com/video/{vid}", url, ["player.vimeo.com", "vimeo.com"], out info);
            case "dailymotion.com" or "www.dailymotion.com":
                if (segments.Length == 2 && segments[0] == "video" && GenericId().IsMatch(segments[1]))
                    return Make("Dailymotion", "Vídeo do Dailymotion", $"https://www.dailymotion.com/embed/video/{segments[1]}", url, ["www.dailymotion.com", "dailymotion.com", "geo.dailymotion.com"], out info);
                return false;
            case "streamable.com" or "www.streamable.com":
                var sid = segments.Length == 1 ? segments[0] : segments.Length == 2 && segments[0] == "e" ? segments[1] : null;
                return sid is not null && Regex.IsMatch(sid, "^[a-z0-9]{4,12}$") && Make("Streamable", "Vídeo do Streamable", $"https://streamable.com/e/{sid}", url, ["streamable.com"], out info);
            case "drive.google.com":
                // /file/d/ID/view e /file/d/ID/preview (não links de pasta, nem de "uc?export=download").
                if (segments.Length >= 3 && segments[0] == "file" && segments[1] == "d" && GenericId().IsMatch(segments[2]))
                    return Make("Google Drive", "Arquivo do Google Drive", $"https://drive.google.com/file/d/{segments[2]}/preview", url, ["drive.google.com", "drive.usercontent.google.com", "accounts.google.com", "docs.google.com"], out info);
                return false;
            case "docs.google.com":
                if (segments.Length >= 3 && segments[1] == "d" && GenericId().IsMatch(segments[2]))
                {
                    var (kind, tail) = segments[0] switch
                    {
                        "document" => ("Documento do Google", "preview"),
                        "spreadsheets" => ("Planilha do Google", "preview"),
                        "presentation" => ("Apresentação do Google", "embed"),
                        _ => (null, null),
                    };
                    if (kind is not null) return Make("Google Docs", kind, $"https://docs.google.com/{segments[0]}/d/{segments[2]}/{tail}", url, ["docs.google.com", "accounts.google.com", "drive.google.com"], out info);
                }
                return false;
            default:
                return false;
        }
    }

    private static bool YouTube(Uri url, string host, string[] segments, Dictionary<string, string> query, out EmbedInfo info)
    {
        info = null!;
        string? id = null;
        if (host.EndsWith("youtu.be", StringComparison.Ordinal)) id = segments.Length == 1 ? segments[0] : null;
        else if (segments.Length == 1 && segments[0] == "watch") query.TryGetValue("v", out id);
        else if (segments.Length == 2 && segments[0] is "shorts" or "embed" or "live" or "v") id = segments[1];
        if (id is null || !YouTubeId().IsMatch(id)) return false;
        var embed = $"https://www.youtube-nocookie.com/embed/{id}?rel=0&playsinline=1";
        if (query.TryGetValue("t", out var t) || query.TryGetValue("start", out t))
        {
            var seconds = ParseSeconds(t);
            if (seconds > 0) embed += $"&start={seconds}";
        }
        return Make("YouTube", "Vídeo do YouTube", embed, url, ["www.youtube-nocookie.com", "youtube-nocookie.com", "www.youtube.com", "youtube.com", "accounts.google.com"], out info);
    }

    private static bool Make(string provider, string title, string embed, Uri source, string[] hosts, out EmbedInfo info)
    {
        info = new EmbedInfo(provider, title, new Uri(embed), source, hosts);
        return true;
    }

    /// <summary>"90", "90s" ou "1h2m3s" em segundos (no máximo 24 h; o resto é 0).</summary>
    public static int ParseSeconds(string? text)
    {
        if (string.IsNullOrEmpty(text)) return 0;
        if (int.TryParse(text, out var plain)) return Math.Clamp(plain, 0, 86400);
        var match = Regex.Match(text, @"^(?:(\d{1,2})h)?(?:(\d{1,3})m)?(?:(\d{1,5})s)?$");
        if (!match.Success) return 0;
        var total = 0L;
        if (match.Groups[1].Success) total += long.Parse(match.Groups[1].Value) * 3600;
        if (match.Groups[2].Success) total += long.Parse(match.Groups[2].Value) * 60;
        if (match.Groups[3].Success) total += long.Parse(match.Groups[3].Value);
        return (int)Math.Clamp(total, 0, 86400);
    }

    private static Dictionary<string, string> ParseQuery(string query)
    {
        var result = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var pair in query.TrimStart('?').Split('&', StringSplitOptions.RemoveEmptyEntries))
        {
            var eq = pair.IndexOf('=');
            if (eq <= 0) continue;
            result.TryAdd(Uri.UnescapeDataString(pair[..eq]), Uri.UnescapeDataString(pair[(eq + 1)..]));
        }
        return result;
    }

    /// <summary>
    /// (1.6.4) A página local mínima que carrega o player. O YouTube recusa o embed sem um site de origem (erro 153), então o
    /// player nunca é aberto direto: ele vai num iframe desta página, servida por um nome de site virtual em https. A página
    /// só pode carregar o iframe dos sites daquele player (CSP) e não tem scripts.
    /// </summary>
    public static string BuildHostPage(EmbedInfo info)
    {
        var sources = string.Join(' ', info.AllowedHosts.Select(host => "https://" + host));
        return "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"referrer\" content=\"strict-origin-when-cross-origin\">" +
               $"<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; frame-src {sources}; style-src 'unsafe-inline'\">" +
               "<style>html,body{margin:0;height:100%;background:#000;overflow:hidden}iframe{border:0;width:100%;height:100%}</style></head><body>" +
               $"<iframe src=\"{System.Net.WebUtility.HtmlEncode(info.EmbedUrl.AbsoluteUri)}\" referrerpolicy=\"strict-origin-when-cross-origin\" " +
               "allow=\"autoplay; clipboard-write; encrypted-media; fullscreen; picture-in-picture; web-share\" allowfullscreen></iframe></body></html>";
    }
}
