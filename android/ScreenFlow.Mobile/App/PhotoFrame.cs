namespace ScreenFlow.Mobile;

/// <summary>
/// O enquadramento da foto de perfil: o quadrado da imagem que vira a foto, movido, ampliado e girado pelo dedo.
/// Só contas (sem Android), para dar para testar. As posições são da imagem já girada.
/// </summary>
public sealed class PhotoFrame
{
    public const double MaxZoom = 6;
    private readonly int _width, _height;

    /// <summary>saved: o que <see cref="Save"/> devolveu da última vez; sem ele, começa centralizado.</summary>
    public PhotoFrame(int width, int height, double[]? saved = null)
    {
        _width = Math.Max(1, width);
        _height = Math.Max(1, height);
        if (saved is { Length: 4 } && saved.All(double.IsFinite))
        {
            Turns = ((int)saved[3] % 4 + 4) % 4;
            Zoom = saved[0];
            (CenterX, CenterY) = (saved[1] * Width, saved[2] * Height);
        }
        else (CenterX, CenterY) = (Width / 2.0, Height / 2.0);
        Clamp();
    }

    /// <summary>Quartos de volta no sentido do relógio (0 a 3).</summary>
    public int Turns { get; private set; }
    public int Width => Turns % 2 == 0 ? _width : _height;
    public int Height => Turns % 2 == 0 ? _height : _width;
    public double Zoom { get; private set; } = 1;
    public double CenterX { get; private set; }
    public double CenterY { get; private set; }
    /// <summary>O lado do quadrado recortado, em pontos da imagem.</summary>
    public double Side => Math.Min(_width, _height) / Zoom;
    public double Left => CenterX - Side / 2;
    public double Top => CenterY - Side / 2;

    /// <summary>O dedo andou (dx, dy) numa moldura de lado viewSide: a imagem acompanha.</summary>
    public void Drag(double dx, double dy, double viewSide)
    {
        if (viewSide <= 0) return;
        CenterX -= dx * Side / viewSide;
        CenterY -= dy * Side / viewSide;
        Clamp();
    }

    /// <summary>Aproxima ou afasta mantendo parado o ponto entre os dedos (focusX, focusY contados do canto da moldura).</summary>
    public void Pinch(double factor, double focusX, double focusY, double viewSide)
    {
        if (viewSide <= 0 || factor <= 0 || !double.IsFinite(factor)) return;
        var x = Left + focusX * Side / viewSide;
        var y = Top + focusY * Side / viewSide;
        Zoom = Math.Clamp(Zoom * factor, 1, MaxZoom);
        CenterX = x - focusX * Side / viewSide + Side / 2;
        CenterY = y - focusY * Side / viewSide + Side / 2;
        Clamp();
    }

    /// <summary>Gira um quarto de volta; o que estava no meio continua no meio.</summary>
    public void Rotate()
    {
        var (x, y, height) = (CenterX, CenterY, Height);
        Turns = (Turns + 1) % 4;
        (CenterX, CenterY) = (height - y, x);
        Clamp();
    }

    public double[] Save() => [Zoom, CenterX / Width, CenterY / Height, Turns];

    private void Clamp()
    {
        Zoom = Math.Clamp(Zoom, 1, MaxZoom);
        var half = Side / 2;
        CenterX = Math.Clamp(CenterX, half, Math.Max(half, Width - half));
        CenterY = Math.Clamp(CenterY, half, Math.Max(half, Height - half));
    }
}
