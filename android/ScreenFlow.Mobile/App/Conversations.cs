using ScreenFlow.Core.Room;

namespace ScreenFlow.Mobile;

/// <summary>Uma linha da lista de conversas.</summary>
public sealed record Conversation(Guid Peer, string Name, string? Avatar, bool Online, FriendState Friend, int Unread, DirectRecord? Last, bool Mine, bool KeyChanged);

/// <summary>
/// A resposta numa mensagem direta. O protocolo das diretas não tem um campo de citação, então ela vai na primeira linha do
/// texto: o celular desenha como citação e o PC mostra a linha como está.
/// </summary>
public static class DirectQuote
{
    private const string Mark = "↪ ";

    public static string Compose(string author, string snippet, string text)
        => $"{Mark}{ChatReplies.Snippet(author).Replace(": ", " ")}: {ChatReplies.Snippet(snippet)}\n{text}";

    public static (string? Author, string Snippet, string Text) Split(string text)
    {
        if (!text.StartsWith(Mark, StringComparison.Ordinal)) return (null, "", text);
        var end = text.IndexOf('\n');
        var line = end < 0 ? text : text[..end];
        var colon = line.IndexOf(": ", StringComparison.Ordinal);
        if (colon <= Mark.Length || end < 0) return (null, "", text);
        return (line[Mark.Length..colon], line[(colon + 2)..], text[(end + 1)..]);
    }
}

public static class ChatText
{
    /// <summary>Só emojis (até três): aparecem grandes.</summary>
    public static bool IsBigEmoji(string text)
    {
        var clean = text.Trim();
        if (clean.Length is 0 or > 40) return false;
        var info = new System.Globalization.StringInfo(clean);
        if (info.LengthInTextElements > 3) return false;
        return clean.EnumerateRunes().All(r => r.Value is >= 0x1F000 or 0x200D or 0xFE0F or (>= 0x2190 and <= 0x2BFF) or (>= 0xE0020 and <= 0xE007F));
    }

    /// <summary>A hora na lista de conversas: hoje a hora, ontem "Ontem", na semana o dia, antes a data.</summary>
    public static string When(DateTimeOffset time, DateTime now)
    {
        var local = time.LocalDateTime;
        var days = (now.Date - local.Date).Days;
        return days <= 0 ? $"{local:HH:mm}" : days == 1 ? "Ontem" : days < 7 ? Week[(int)local.DayOfWeek] : $"{local:dd/MM/yyyy}";
    }

    /// <summary>O dia no meio da conversa.</summary>
    public static string Day(DateTime day, DateTime now)
    {
        var days = (now.Date - day.Date).Days;
        return days <= 0 ? "Hoje" : days == 1 ? "Ontem" : days < 7 ? Week[(int)day.DayOfWeek] : $"{day.Day} de {Months[day.Month - 1]} de {day.Year}";
    }

    private static readonly string[] Week = ["Domingo", "Segunda-feira", "Terça-feira", "Quarta-feira", "Quinta-feira", "Sexta-feira", "Sábado"];
    private static readonly string[] Months = ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"];
}
