using System.Text.Json;

namespace ScreenFlow.Core.Chat;

/// <summary>(1.7.2) O que buscar no KLIPY.</summary>
public enum KlipyKind
{
    Gifs,
    Stickers,
}

/// <summary>Um GIF ou figurinha do KLIPY: a miniatura para a grade e o arquivo que vai para o chat.</summary>
public sealed record KlipyItem(string Slug, string Title, Uri Preview, Uri File, int Width, int Height, long Size);

/// <summary>Uma página de resultados e se há mais.</summary>
public sealed record KlipyPage(IReadOnlyList<KlipyItem> Items, bool HasNext);

/// <summary>
/// (1.7.2) A biblioteca pública de GIFs e figurinhas do KLIPY (a Tenor fechou a API em junho de 2026 e a GIPHY é paga).
/// A chave é grátis e cada pessoa usa a sua (ela vai no caminho da URL, como manda a documentação em docs.klipy.com).
/// Aqui só ficam as URLs e a leitura das respostas; quem baixa é o app. As regras do KLIPY pedem "Search KLIPY" como
/// texto da caixa de busca.
/// </summary>
public static class KlipyApi
{
    public const string BaseUrl = "https://api.klipy.com/api/v1/";

    /// <summary>O texto da caixa de busca (obrigatório pelas regras de uso do KLIPY).</summary>
    public const string SearchPlaceholder = "Search KLIPY";

    /// <summary>Onde pegar a chave grátis.</summary>
    public const string KeyPage = "https://klipy.com/developers";

    /// <summary>
    /// (1.8.3) A chave do ScreenFlow para todo mundo: quem não colou a própria usa esta, e os GIFs funcionam de primeira.
    /// Ela vai dentro do programa (e deste repositório público): qualquer pessoa consegue ler. É uma chave grátis só de busca de
    /// GIFs; se for abusada, é só gerar outra no painel do KLIPY e trocar aqui.
    /// </summary>
    public const string BuiltInKey = "qrkJ4CreOIG5twQiDAZN25QARDTgtO0BoGeoLtQoTOmb4xtSQMnnvPJDbYmvx4kM";

    /// <summary>O maior arquivo que vai para o chat (o chat aceita imagens até esse tamanho sem pesar a rede).</summary>
    public const long MaxFileBytes = 8 * 1024 * 1024;

    public const int PageSize = 24;

    /// <summary>A chave tem cara de chave (letras, números, - e _): nada que mude o caminho da URL.</summary>
    public static bool IsValidKey(string? key)
        => key is { Length: >= 8 and <= 128 } && key.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '_');

    /// <summary>
    /// A busca (ou os em alta, sem <paramref name="query"/>). <paramref name="customerId"/> é o id aleatório deste app;
    /// <paramref name="locale"/>, o país (duas letras).
    /// </summary>
    public static Uri SearchUri(string key, KlipyKind kind, string? query, int page, string customerId, string? locale, int perPage = PageSize)
    {
        if (!IsValidKey(key)) throw new ArgumentException("Chave do KLIPY inválida.", nameof(key));
        var path = kind == KlipyKind.Stickers ? "stickers" : "gifs";
        var search = !string.IsNullOrWhiteSpace(query);
        var parameters = new List<string>
        {
            $"page={Math.Max(1, page)}",
            $"per_page={Math.Clamp(perPage, 8, 50)}",
            $"customer_id={Uri.EscapeDataString(customerId)}",
            "content_filter=medium",
            // Só os formatos que o app mostra e manda sem conversor (o WPF não abre WebP sozinho).
            kind == KlipyKind.Stickers ? "format_filter=gif,png" : "format_filter=gif,jpg",
        };
        if (search) parameters.Insert(0, $"q={Uri.EscapeDataString(query!.Trim()[..Math.Min(100, query.Trim().Length)])}");
        if (locale is { Length: 2 } && locale.All(char.IsAsciiLetter)) parameters.Add($"locale={locale.ToLowerInvariant()}");
        return new Uri($"{BaseUrl}{key}/{path}/{(search ? "search" : "trending")}?{string.Join('&', parameters)}");
    }

    /// <summary>
    /// Lê a resposta: <c>{ result, data: { data: [ { slug, title, type, file: { hd|md|sm|xs: { gif|png|jpg: { url, width,
    /// height, size } } } } ], has_next } }</c>. Anúncios e itens sem arquivo utilizável ficam de fora, e só valem URLs
    /// https do próprio KLIPY.
    /// </summary>
    public static KlipyPage Parse(string json)
    {
        using var document = JsonDocument.Parse(json);
        var root = document.RootElement;
        if (root.ValueKind != JsonValueKind.Object) return new KlipyPage([], false);
        if (root.TryGetProperty("result", out var result) && result.ValueKind == JsonValueKind.False)
            throw new InvalidOperationException(ErrorOf(root));
        if (!root.TryGetProperty("data", out var data) || data.ValueKind != JsonValueKind.Object) return new KlipyPage([], false);
        var hasNext = data.TryGetProperty("has_next", out var next) && next.ValueKind == JsonValueKind.True;
        if (!data.TryGetProperty("data", out var list) || list.ValueKind != JsonValueKind.Array) return new KlipyPage([], hasNext);
        var items = new List<KlipyItem>();
        foreach (var entry in list.EnumerateArray())
        {
            if (entry.ValueKind != JsonValueKind.Object) continue;
            if (Text(entry, "type") is { } type && type.Equals("ad", StringComparison.OrdinalIgnoreCase)) continue; // anúncios
            if (!entry.TryGetProperty("file", out var file) || file.ValueKind != JsonValueKind.Object) continue;
            var slug = Text(entry, "slug") ?? Text(entry, "id");
            if (slug is not { Length: > 0 }) continue;
            var preview = Pick(file, ["xs", "sm", "md"], ["gif", "png", "jpg"], long.MaxValue);
            var send = Pick(file, ["md", "sm", "hd", "xs"], ["gif", "png"], MaxFileBytes);
            if (preview is null || send is null) continue;
            items.Add(new KlipyItem(slug, Text(entry, "title") ?? string.Empty, preview.Value.Url, send.Value.Url, send.Value.Width, send.Value.Height, send.Value.Size));
        }
        return new KlipyPage(items, hasNext);
    }

    /// <summary>A URL é https e de um endereço do KLIPY (nada de baixar de outro lugar por causa de uma resposta estranha).</summary>
    public static bool IsKlipyUrl(Uri uri)
        => uri.Scheme == Uri.UriSchemeHttps && (uri.Host.Equals("klipy.com", StringComparison.OrdinalIgnoreCase)
            || uri.Host.EndsWith(".klipy.com", StringComparison.OrdinalIgnoreCase));

    private static (Uri Url, int Width, int Height, long Size)? Pick(JsonElement file, string[] sizes, string[] formats, long maxBytes)
    {
        foreach (var size in sizes)
        {
            if (!file.TryGetProperty(size, out var variants) || variants.ValueKind != JsonValueKind.Object) continue;
            foreach (var format in formats)
            {
                if (!variants.TryGetProperty(format, out var media) || media.ValueKind != JsonValueKind.Object) continue;
                if (Text(media, "url") is not { } url || !Uri.TryCreate(url, UriKind.Absolute, out var uri) || !IsKlipyUrl(uri)) continue;
                var bytes = Number(media, "size");
                if (bytes > maxBytes) continue;
                return (uri, (int)Number(media, "width"), (int)Number(media, "height"), bytes);
            }
        }
        return null;
    }

    private static string? Text(JsonElement element, string name)
        => element.TryGetProperty(name, out var value) ? value.ValueKind switch
        {
            JsonValueKind.String => value.GetString(),
            JsonValueKind.Number => value.GetRawText(),
            _ => null,
        } : null;

    private static long Number(JsonElement element, string name)
        => element.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.Number && value.TryGetInt64(out var number) ? Math.Max(0, number) : 0;

    private static string ErrorOf(JsonElement root)
    {
        if (root.TryGetProperty("errors", out var errors) && errors.ValueKind == JsonValueKind.Object
            && errors.TryGetProperty("message", out var messages) && messages.ValueKind == JsonValueKind.Array)
            foreach (var message in messages.EnumerateArray())
                if (message.ValueKind == JsonValueKind.String && message.GetString() is { Length: > 0 } text)
                    return text.Contains("key", StringComparison.OrdinalIgnoreCase) ? "A chave do KLIPY não foi aceita. Confira se copiou a chave inteira." : text;
        return "O KLIPY não respondeu direito. Tente de novo daqui a pouco.";
    }
}

/// <summary>(1.7.2) Um emoji do padrão Unicode, o nome em inglês (para a busca) e o grupo.</summary>
public sealed record EmojiEntry(string Emoji, string Name, string Group);

/// <summary>
/// (1.7.2) Os emojis do padrão Unicode (a lista pública emoji-test.txt do unicode.org, até a versão 15.0, sem os tons de
/// pele), guardados no app. Formato: "#Grupo" (sem tab) abre um grupo; cada linha é "emoji\tnome"; "# " é comentário.
/// </summary>
public static class EmojiCatalog
{
    public static IReadOnlyList<EmojiEntry> Parse(string text)
    {
        var list = new List<EmojiEntry>();
        string? group = null;
        foreach (var raw in text.Split('\n'))
        {
            var line = raw.TrimEnd('\r');
            if (line.Length == 0 || line.StartsWith("# ", StringComparison.Ordinal)) continue;
            // "#️⃣" (o emoji do jogo da velha) também começa com #: grupo é só a linha sem tab.
            if (line[0] == '#' && !line.Contains('\t'))
            {
                group = line[1..].Trim();
                continue;
            }
            var tab = line.IndexOf('\t');
            if (group is null || tab <= 0) continue;
            list.Add(new EmojiEntry(line[..tab], line[(tab + 1)..].Trim(), group));
        }
        return list;
    }

    /// <summary>Os que têm todas as palavras da busca no nome (sem diferença de maiúsculas).</summary>
    public static IEnumerable<EmojiEntry> Search(IEnumerable<EmojiEntry> all, string query)
    {
        var words = query.Split(' ', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        return words.Length == 0 ? all : all.Where(e => words.All(w => e.Name.Contains(w, StringComparison.OrdinalIgnoreCase)));
    }
}
