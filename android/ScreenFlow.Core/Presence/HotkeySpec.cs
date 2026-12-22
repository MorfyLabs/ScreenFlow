namespace ScreenFlow.Core.Presence;

[Flags]
public enum HotkeyModifiers { None = 0, Alt = 1, Control = 2, Shift = 4, Windows = 8 }

/// <summary>
/// (1.7.0) Um atalho global como texto ("Ctrl+Shift+M"): modificadores e uma tecla. Sempre com pelo menos um
/// modificador, para não tomar uma tecla comum do teclado de todos os apps.
/// </summary>
public readonly record struct HotkeySpec(HotkeyModifiers Modifiers, string Key)
{
    public const int MaxLength = 40;

    /// <summary>Nomes de tecla aceitos além de letras, números e F1 a F24.</summary>
    private static readonly HashSet<string> NamedKeys = new(StringComparer.OrdinalIgnoreCase)
    {
        "Space", "Enter", "Tab", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "Up", "Down", "Left", "Right",
        "OemTilde", "OemMinus", "OemPlus", "OemComma", "OemPeriod", "Pause", "Scroll",
    };

    public static bool TryParse(string? text, out HotkeySpec spec)
    {
        spec = default;
        if (string.IsNullOrWhiteSpace(text) || text.Length > MaxLength) return false;
        var modifiers = HotkeyModifiers.None;
        string? key = null;
        foreach (var raw in text.Split('+', StringSplitOptions.TrimEntries))
        {
            if (raw.Length == 0) return false;
            var modifier = raw.ToLowerInvariant() switch
            {
                "ctrl" or "control" => HotkeyModifiers.Control,
                "alt" => HotkeyModifiers.Alt,
                "shift" => HotkeyModifiers.Shift,
                "win" or "windows" => HotkeyModifiers.Windows,
                _ => HotkeyModifiers.None,
            };
            if (modifier != HotkeyModifiers.None)
            {
                if (modifiers.HasFlag(modifier)) return false;
                modifiers |= modifier;
                continue;
            }
            if (key is not null || !IsKeyName(raw)) return false;
            key = Normalize(raw);
        }
        if (key is null || modifiers == HotkeyModifiers.None) return false;
        spec = new HotkeySpec(modifiers, key);
        return true;
    }

    /// <summary>O texto de volta, sempre na mesma ordem (Ctrl, Alt, Shift, Win, tecla).</summary>
    public override string ToString()
    {
        var parts = new List<string>(5);
        if (Modifiers.HasFlag(HotkeyModifiers.Control)) parts.Add("Ctrl");
        if (Modifiers.HasFlag(HotkeyModifiers.Alt)) parts.Add("Alt");
        if (Modifiers.HasFlag(HotkeyModifiers.Shift)) parts.Add("Shift");
        if (Modifiers.HasFlag(HotkeyModifiers.Windows)) parts.Add("Win");
        parts.Add(Key);
        return string.Join('+', parts);
    }

    /// <summary>O texto de um atalho já limpo, ou vazio se não vale.</summary>
    public static string Clean(string? text) => TryParse(text, out var spec) ? spec.ToString() : string.Empty;

    private static bool IsKeyName(string name)
    {
        if (name.Length == 1) return char.IsAsciiLetterOrDigit(name[0]);
        if (NamedKeys.Contains(name)) return true;
        return (name[0] is 'F' or 'f') && int.TryParse(name.AsSpan(1), out var number) && number is >= 1 and <= 24;
    }

    private static string Normalize(string name)
    {
        if (name.Length == 1) return name.ToUpperInvariant();
        if (name[0] is 'F' or 'f' && int.TryParse(name.AsSpan(1), out _)) return "F" + name[1..];
        return NamedKeys.First(k => k.Equals(name, StringComparison.OrdinalIgnoreCase));
    }
}
