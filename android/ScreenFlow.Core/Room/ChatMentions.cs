namespace ScreenFlow.Core.Room;

/// <summary>(1.7.0) Menções com @ no texto do chat: "@Nome" chama uma pessoa e "@todos" chama a sala inteira.</summary>
public static class ChatMentions
{
    public const string Everyone = "todos";

    /// <summary>O texto chama <paramref name="name"/> (ou todos) com @. A comparação ignora maiúsculas e acentos de caixa.</summary>
    public static bool Mentions(string? text, string? name)
    {
        if (string.IsNullOrEmpty(text) || text.IndexOf('@') < 0) return false;
        return Find(text, Everyone) || (!string.IsNullOrWhiteSpace(name) && Find(text, name.Trim()));
    }

    private static bool Find(string text, string word)
    {
        var from = 0;
        while (from < text.Length)
        {
            var at = text.IndexOf('@', from);
            if (at < 0 || at + 1 + word.Length > text.Length) return false;
            var before = at == 0 || !char.IsLetterOrDigit(text[at - 1]);
            var end = at + 1 + word.Length;
            var after = end == text.Length || !char.IsLetterOrDigit(text[end]);
            if (before && after && string.Compare(text, at + 1, word, 0, word.Length, StringComparison.CurrentCultureIgnoreCase) == 0) return true;
            from = at + 1;
        }
        return false;
    }

    /// <summary>
    /// Se o cursor está no fim de uma palavra que começa com @ (sem espaço no meio), devolve o começo dela (a posição do @) e o
    /// que já foi digitado depois do @; senão -1.
    /// </summary>
    public static int Partial(string text, int caret, out string typed)
    {
        typed = string.Empty;
        if (caret < 1 || caret > text.Length) return -1;
        for (var i = caret - 1; i >= 0 && caret - i <= 33; i--)
        {
            var c = text[i];
            if (c == '@')
            {
                if (i > 0 && char.IsLetterOrDigit(text[i - 1])) return -1;
                typed = text[(i + 1)..caret];
                return i;
            }
            if (char.IsWhiteSpace(c)) return -1;
        }
        return -1;
    }
}
