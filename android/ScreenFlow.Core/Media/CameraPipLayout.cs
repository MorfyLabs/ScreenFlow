namespace ScreenFlow.Core.Media;

/// <summary>
/// (1.7.5) Onde e de que tamanho fica o quadrinho da câmera dentro do player, para quem assiste arrastá-lo e redimensioná-lo
/// onde quiser. A posição guardada é uma fração do espaço livre (não pixels), então ela vale em qualquer tamanho de janela:
/// o quadrinho nunca passa para fora do player.
/// </summary>
public static class CameraPipLayout
{
    public const double MinFraction = 0.08, MaxFraction = 0.8, MinWidth = 140, Gap = 24, BottomGap = 96;

    /// <summary>A largura: a escolhida (fração do player) ou uns 22% (entre 200 e 440). Cabe no player e respeita a proporção da câmera.</summary>
    public static double Width(double areaWidth, double areaHeight, double aspect, double fraction)
    {
        if (areaWidth <= 0 || areaHeight <= 0) return MinWidth;
        aspect = Math.Clamp(double.IsFinite(aspect) ? aspect : 9 / 16.0, 0.4, 1.4);
        var width = fraction > 0 ? areaWidth * fraction : Math.Clamp(areaWidth * 0.22, 200, 440);
        var max = Math.Min(areaWidth * MaxFraction, areaHeight * MaxFraction / aspect);
        return Math.Round(Math.Clamp(width, Math.Min(MinWidth, max), max));
    }

    /// <summary>A largura como fração do player (o que fica guardado).</summary>
    public static double FractionOf(double width, double areaWidth)
        => areaWidth <= 0 ? 0 : Math.Clamp(width / areaWidth, MinFraction, MaxFraction);

    /// <summary>
    /// O canto de cima à esquerda do quadrinho. Sem posição escolhida (<paramref name="fx"/> ou <paramref name="fy"/> negativo),
    /// vale o canto: 0 em cima à direita, 1 embaixo à direita, 2 embaixo à esquerda.
    /// </summary>
    public static (double X, double Y) Place(double areaWidth, double areaHeight, double width, double height, double fx, double fy, int corner)
    {
        var freeX = Math.Max(0, areaWidth - width);
        var freeY = Math.Max(0, areaHeight - height);
        double x, y;
        if (fx < 0 || fy < 0 || !double.IsFinite(fx) || !double.IsFinite(fy))
        {
            (x, y) = corner switch
            {
                1 => (areaWidth - width - Gap, areaHeight - height - BottomGap),
                2 => (Gap, areaHeight - height - BottomGap),
                _ => (areaWidth - width - Gap, Gap),
            };
        }
        else (x, y) = (fx * freeX, fy * freeY);
        return (Math.Round(Math.Clamp(x, 0, freeX)), Math.Round(Math.Clamp(y, 0, freeY)));
    }

    /// <summary>De volta: a posição (canto de cima à esquerda) como fração do espaço livre, presa entre 0 e 1.</summary>
    public static (double Fx, double Fy) Fractions(double areaWidth, double areaHeight, double width, double height, double x, double y)
    {
        var freeX = areaWidth - width;
        var freeY = areaHeight - height;
        return (freeX <= 0 ? 0 : Math.Clamp(x / freeX, 0, 1), freeY <= 0 ? 0 : Math.Clamp(y / freeY, 0, 1));
    }
}
