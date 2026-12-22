namespace ScreenFlow.Core.Settings;

/// <summary>
/// (1.7.3) "Abrir o ScreenFlow junto com o Windows": a linha que fica em HKCU\...\Run (só da conta da pessoa, sem pedir
/// permissão de administrador). O app abre direto na bandeja com <see cref="TrayArgument"/>.
/// </summary>
public static class WindowsStartup
{
    /// <summary>O nome do valor no registro.</summary>
    public const string ValueName = "ScreenFlow";

    /// <summary>A chave do registro (dentro de HKEY_CURRENT_USER).</summary>
    public const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";

    /// <summary>Abre escondido, só com o ícone perto do relógio.</summary>
    public const string TrayArgument = "--bandeja";

    /// <summary>O comando guardado: o caminho entre aspas (pode ter espaços) e o argumento da bandeja.</summary>
    public static string Command(string exePath)
    {
        if (string.IsNullOrWhiteSpace(exePath) || exePath.Contains('"')) throw new ArgumentException("Caminho do ScreenFlow inválido.", nameof(exePath));
        return $"\"{exePath}\" {TrayArgument}";
    }

    /// <summary>O comando que está no registro aponta para este executável (o mesmo caminho, sem diferença de maiúsculas).</summary>
    public static bool PointsTo(string? command, string exePath)
    {
        if (string.IsNullOrWhiteSpace(command)) return false;
        var text = command.Trim();
        string path;
        if (text.StartsWith('"'))
        {
            var end = text.IndexOf('"', 1);
            if (end <= 1) return false;
            path = text[1..end];
        }
        else
        {
            var space = text.IndexOf(' ');
            path = space < 0 ? text : text[..space];
        }
        return string.Equals(path, exePath, StringComparison.OrdinalIgnoreCase);
    }

    /// <summary>O app foi aberto pelo Windows (ou pedido) para ficar só na bandeja.</summary>
    public static bool StartsInTray(IEnumerable<string> args)
        => args.Any(a => string.Equals(a, TrayArgument, StringComparison.OrdinalIgnoreCase) || string.Equals(a, "--minimized", StringComparison.OrdinalIgnoreCase));
}
