namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.7.0) O status que a pessoa escolhe (ou que o app põe sozinho, no caso de Ausente) e que a sala mostra ao lado da foto.
/// Os números vão no pacote de presença: não mudar.
/// </summary>
public enum UserStatus : byte
{
    Available = 0,
    Idle = 1,
    DoNotDisturb = 2,
    /// <summary>
    /// Aparece como desconectada para quem tem o ScreenFlow 1.7 ou mais novo. Versões antigas não conhecem o campo e
    /// continuam vendo a pessoa online: a presença ainda circula, porque é por ela que voz, chat e transmissão funcionam.
    /// </summary>
    Invisible = 3,
}

public static class UserStatuses
{
    /// <summary>(1.7.0) Letras do status personalizado (o emoji conta como as letras dele).</summary>
    public const int MaxCustomLength = 40;

    /// <summary>
    /// (1.7.0) O status personalizado ("🎮 jogando até tarde") sem quebras de linha, caracteres de controle nem invisíveis
    /// (as marcas de direção viram o texto ao contrário), com até <see cref="MaxCustomLength"/> letras. Vazio: sem status.
    /// </summary>
    public static string CleanCustom(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return string.Empty;
        var builder = new System.Text.StringBuilder(text.Length);
        foreach (var c in text.Trim())
        {
            if (char.IsWhiteSpace(c)) builder.Append(' ');
            else if (!char.IsControl(c) && (c == '\u200D' || c == '\uFE0F' || char.GetUnicodeCategory(c) != System.Globalization.UnicodeCategory.Format)) builder.Append(c);
        }
        var clean = builder.ToString().Trim();
        while (clean.Contains("  ", StringComparison.Ordinal)) clean = clean.Replace("  ", " ", StringComparison.Ordinal);
        if (clean.Length <= MaxCustomLength) return clean;
        var cut = MaxCustomLength;
        if (char.IsHighSurrogate(clean[cut - 1])) cut--;
        return clean[..cut].TrimEnd();
    }

    /// <summary>O nome do status em português, como aparece nos menus.</summary>
    public static string Label(UserStatus status) => status switch
    {
        UserStatus.Idle => "Ausente",
        UserStatus.DoNotDisturb => "Não perturbar",
        UserStatus.Invisible => "Invisível",
        _ => "Disponível",
    };

    /// <summary>Uma explicação curta do que o status faz.</summary>
    public static string Description(UserStatus status) => status switch
    {
        UserStatus.Idle => "Mostra que você se afastou do PC.",
        UserStatus.DoNotDisturb => "Sem sons nem avisos de mensagens neste PC.",
        UserStatus.Invisible => "Você aparece como desconectado para os outros.",
        _ => "Você aparece online para todo mundo.",
    };

    /// <summary>Converte o byte do pacote; valor que não existe vira Disponível.</summary>
    public static UserStatus FromByte(byte value) => Enum.IsDefined((UserStatus)value) ? (UserStatus)value : UserStatus.Available;

    /// <summary>Quem vê esta presença a mostra como online (Invisível aparece como desconectado).</summary>
    public static bool AppearsOnline(UserStatus status) => status != UserStatus.Invisible;

    /// <summary>Texto de uma linha para a lista de pessoas: o status (se não é o normal) e o que a pessoa está fazendo.</summary>
    public static string Summary(UserStatus status, string? activity)
    {
        var activityText = string.IsNullOrWhiteSpace(activity) ? null : activity.Trim();
        return status switch
        {
            UserStatus.Invisible => "Offline",
            UserStatus.Idle => activityText is null ? "Ausente" : $"Ausente · {activityText}",
            UserStatus.DoNotDisturb => activityText is null ? "Não perturbar" : $"Não perturbar · {activityText}",
            _ => activityText ?? string.Empty,
        };
    }
}
