namespace ScreenFlow.Core.Control;

/// <summary>Um retângulo da área de trabalho do Windows, em pixels físicos (pode começar em coordenadas negativas).</summary>
public readonly record struct ScreenRect(int X, int Y, int Width, int Height)
{
    public bool IsEmpty => Width <= 0 || Height <= 0;
    public int Right => X + Width;
    public int Bottom => Y + Height;

    /// <summary>A parte deste retângulo que também está em <paramref name="other"/> (vazio se não se tocam).</summary>
    public ScreenRect Intersect(ScreenRect other)
    {
        var x = Math.Max(X, other.X);
        var y = Math.Max(Y, other.Y);
        var right = Math.Min(Right, other.Right);
        var bottom = Math.Min(Bottom, other.Bottom);
        return right <= x || bottom <= y ? default : new ScreenRect(x, y, right - x, bottom - y);
    }
}

/// <summary>
/// (1.6.0, segurança) Onde o mouse de quem controla pode andar no PC de quem transmite: a área que está sendo
/// transmitida (o monitor, a janela ou o recorte escolhido), dentro da área de trabalho inteira do Windows.
/// </summary>
/// <remarks>
/// Quem assiste manda a posição do mouse sobre o vídeo (0 a 65535). Sem este mapa, o Windows lia esses números como
/// posição no monitor principal: transmitindo o segundo monitor, uma janela ou um recorte, o clique caía em outro lugar,
/// num pedaço da tela que quem controla nem vê. Com ele, o ponteiro fica sempre preso dentro do que está sendo mostrado.
/// </remarks>
public sealed record RemoteInputArea(ScreenRect Capture, ScreenRect VirtualScreen)
{
    /// <summary>A área onde o mouse pode andar: o que é transmitido e está de verdade na área de trabalho.</summary>
    public ScreenRect Allowed => Capture.Intersect(VirtualScreen);

    /// <summary>
    /// A posição do vídeo (0 a 65535) vira a posição na área de trabalho inteira do Windows (0 a 65535, como o
    /// <c>SendInput</c> com <c>MOUSEEVENTF_VIRTUALDESK</c> espera), presa dentro de <see cref="Allowed"/>. Null quando não
    /// há área (janela minimizada, fora da tela): o movimento é descartado.
    /// </summary>
    public (ushort X, ushort Y)? Map(ushort x, ushort y)
    {
        var allowed = Allowed;
        if (allowed.IsEmpty || Capture.IsEmpty || VirtualScreen.IsEmpty) return null;
        var px = Capture.X + (int)Math.Round(x / 65535.0 * (Capture.Width - 1));
        var py = Capture.Y + (int)Math.Round(y / 65535.0 * (Capture.Height - 1));
        px = Math.Clamp(px, allowed.X, allowed.Right - 1);
        py = Math.Clamp(py, allowed.Y, allowed.Bottom - 1);
        return (Normalize(px - VirtualScreen.X, VirtualScreen.Width), Normalize(py - VirtualScreen.Y, VirtualScreen.Height));
    }

    /// <summary>De volta para pixels (para conferir nos testes): o pixel que o Windows usa para a posição normalizada.</summary>
    public (int X, int Y) ToPixels(ushort x, ushort y)
        => (VirtualScreen.X + (int)(x * (long)VirtualScreen.Width / 65536), VirtualScreen.Y + (int)(y * (long)VirtualScreen.Height / 65536));

    // O Windows calcula o pixel como (n * largura) / 65536; o centro do pixel evita cair no vizinho por arredondamento.
    private static ushort Normalize(int offset, int size)
        => (ushort)Math.Clamp((long)((offset + 0.5) * 65536.0 / size), 0, 65535);

    /// <summary>
    /// A área transmitida: o retângulo da fonte (monitor ou janela) com o recorte escolhido em Transmitir, se houver.
    /// </summary>
    public static ScreenRect Crop(ScreenRect source, Media.RelativeRect? region)
    {
        if (region?.Clean() is not { } r || source.IsEmpty) return source;
        var x = source.X + (int)Math.Round(r.X * source.Width);
        var y = source.Y + (int)Math.Round(r.Y * source.Height);
        var w = Math.Max(1, (int)Math.Round(r.Width * source.Width));
        var h = Math.Max(1, (int)Math.Round(r.Height * source.Height));
        return new ScreenRect(x, y, w, h).Intersect(source);
    }
}
