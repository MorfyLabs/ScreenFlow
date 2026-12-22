using System.Globalization;
using System.Text;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.7.0) Nomes parecidos nos pedidos de amizade. O nome é escolhido por cada um e não prova nada: alguém pode pedir
/// amizade com o nome de um amigo seu. Dois nomes "se parecem" quando ficam iguais sem maiúsculas, acentos, espaços
/// repetidos, caracteres invisíveis, as trocas mais comuns de letra por número (0/o, 1/l/i, 3/e, 4/a, 5/s) e as letras
/// cirílicas e gregas que desenham igual às latinas (а, е, о, р, с, у, х, к, і, ο, α, ν, κ, ρ).
/// </summary>
public static class FriendNames
{
    /// <summary>O nome reduzido ao que se vê: o que sobra para comparar.</summary>
    public static string Fold(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return string.Empty;
        var decomposed = name.Normalize(NormalizationForm.FormKD);
        var kept = new StringBuilder(decomposed.Length);
        foreach (var c in decomposed)
        {
            var category = CharUnicodeInfo.GetUnicodeCategory(c);
            if (category is UnicodeCategory.NonSpacingMark or UnicodeCategory.SpacingCombiningMark or UnicodeCategory.EnclosingMark
                or UnicodeCategory.Format or UnicodeCategory.Control) continue;
            if (char.IsWhiteSpace(c) || c is '_' or '-' or '.')
            {
                if (kept.Length > 0 && kept[^1] != ' ') kept.Append(' ');
                continue;
            }
            kept.Append(char.ToLowerInvariant(c) switch
            {
                '0' => 'o',
                '1' or 'i' or '|' => 'l',
                '3' => 'e',
                '4' or '@' => 'a',
                '5' or '$' => 's',
                'а' or 'α' => 'a',
                'е' or 'ε' => 'e',
                'о' or 'ο' => 'o',
                'р' or 'ρ' => 'p',
                'с' => 'c',
                'у' or 'γ' => 'y',
                'х' or 'χ' => 'x',
                'к' or 'κ' => 'k',
                'і' or 'ι' => 'l',
                'ѕ' => 's',
                'ј' => 'j',
                'ν' => 'v',
                'т' or 'τ' => 't',
                'н' or 'η' => 'n',
                var other => other,
            });
        }
        return kept.ToString().Trim();
    }

    /// <summary>Os dois nomes se confundem na tela.</summary>
    public static bool LookAlike(string? first, string? second)
    {
        var a = Fold(first);
        return a.Length > 0 && a == Fold(second);
    }
}
