namespace ScreenFlow.Core.Presence;

/// <summary>
/// (1.7.0) O nome que aparece em "jogando/usando" a partir do programa em primeiro plano. Só o nome do programa:
/// nunca o título da janela (que pode ter o nome de um documento, de uma página ou de uma conversa).
/// </summary>
public static class ActivityNames
{
    public const int MaxLength = 40;

    // Programas do próprio Windows e do ScreenFlow: não são "atividade" (sem extensão, em minúsculas).
    private static readonly HashSet<string> Ignored = new(StringComparer.OrdinalIgnoreCase)
    {
        "explorer", "searchhost", "searchapp", "shellexperiencehost", "startmenuexperiencehost", "lockapp", "applicationframehost",
        "textinputhost", "dwm", "winlogon", "logonui", "taskmgr", "systemsettings", "screenflow", "screenflow.app", "idle", "csrss",
        "consent", "credentialuibroker", "securityhealthsystray", "sihost", "widgets", "runtimebroker",
    };

    /// <summary>true para os programas que não contam como atividade.</summary>
    public static bool IsIgnored(string? executableName)
    {
        var name = Stem(executableName);
        return name.Length == 0 || Ignored.Contains(name);
    }

    /// <summary>
    /// Escolhe o nome para mostrar: o nome do produto do programa, depois a descrição do arquivo, depois o nome do
    /// executável sem ".exe". Vazio se o programa é ignorado ou não tem nome que sirva.
    /// </summary>
    public static string Friendly(string? executableName, string? productName, string? fileDescription)
    {
        if (IsIgnored(executableName)) return string.Empty;
        foreach (var candidate in new[] { productName, fileDescription, Stem(executableName) })
        {
            var clean = Clean(candidate);
            if (clean.Length > 0) return clean;
        }
        return string.Empty;
    }

    /// <summary>Tira controles e espaços repetidos, corta em <see cref="MaxLength"/> letras.</summary>
    public static string Clean(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return string.Empty;
        var kept = new System.Text.StringBuilder(text.Length);
        foreach (var c in text)
        {
            if (char.IsWhiteSpace(c)) kept.Append(' ');
            else if (!char.IsControl(c) && char.GetUnicodeCategory(c) != System.Globalization.UnicodeCategory.Format) kept.Append(c);
        }
        var joined = string.Join(' ', kept.ToString().Split(' ', StringSplitOptions.RemoveEmptyEntries));
        if (joined.Length <= MaxLength) return joined;
        var cut = joined[..MaxLength];
        if (char.IsHighSurrogate(cut[^1])) cut = cut[..^1];
        return cut.TrimEnd();
    }

    private static string Stem(string? executableName)
    {
        if (string.IsNullOrWhiteSpace(executableName)) return string.Empty;
        var trimmed = executableName.Trim();
        var name = trimmed[(trimmed.LastIndexOfAny(['\\', '/']) + 1)..];
        return name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) ? name[..^4] : name;
    }
}
