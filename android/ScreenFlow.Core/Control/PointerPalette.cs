namespace ScreenFlow.Core.Control;

/// <summary>
/// (1.7.5) As cores das setas de quem controla o mouse: cada pessoa ganha uma cor sorteada, sem repetir enquanto sobrar cor
/// (todas bem visíveis sobre fundo claro e escuro, e bem diferentes entre si).
/// </summary>
public static class PointerPalette
{
    /// <summary>Cores opacas (0xFFRRGGBB).</summary>
    public static readonly uint[] Colors =
    [
        0xFFFF4D6D, 0xFFFF9F1C, 0xFFFFD60A, 0xFF2EC4B6, 0xFF2D9CFF, 0xFFA855F7,
        0xFFFF5CC8, 0xFF22C55E, 0xFF00D1FF, 0xFFFF6B35, 0xFF9B8CFF, 0xFF8AC926,
    ];

    /// <summary>Sorteia uma cor que ninguém está usando (se todas estão em uso, repete a que menos aparece).</summary>
    public static uint Pick(IReadOnlySet<uint> used, Random random)
    {
        var free = Colors.Where(c => !used.Contains(c)).ToArray();
        return free.Length > 0 ? free[random.Next(free.Length)] : Colors[random.Next(Colors.Length)];
    }
}
