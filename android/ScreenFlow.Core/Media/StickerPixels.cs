namespace ScreenFlow.Core.Media;

/// <summary>Uma imagem BGRA (não pré-multiplicada, 4 bytes por pixel, sem sobra no fim da linha) e quanto tempo ela fica.</summary>
public sealed class BgraFrame
{
    public BgraFrame(int width, int height, byte[]? pixels = null, int delayMs = 0)
    {
        if (width <= 0 || height <= 0) throw new ArgumentOutOfRangeException(nameof(width));
        if (pixels is not null && pixels.Length != width * height * 4) throw new ArgumentException("Tamanho dos pixels não bate.", nameof(pixels));
        Width = width;
        Height = height;
        Pixels = pixels ?? new byte[width * height * 4];
        DelayMs = delayMs;
    }

    public int Width { get; }
    public int Height { get; }
    public byte[] Pixels { get; }
    public int DelayMs { get; set; }

    public BgraFrame Clone(int? delayMs = null) => new(Width, Height, (byte[])Pixels.Clone(), delayMs ?? DelayMs);
}

/// <summary>
/// (1.5.0) As contas de pixels do criador de figurinhas (cortar, mudar o tamanho, tirar o fundo, achar o que mudou entre
/// dois quadros). Tudo em C# puro, sem depender do Windows, para dar o mesmo resultado em qualquer PC.
/// </summary>
public static class StickerPixels
{
    /// <summary>
    /// Recorta <paramref name="crop"/> (em pixels da origem, pode ter fração e sair da imagem: fora vira transparente) e
    /// redimensiona para <paramref name="width"/>×<paramref name="height"/>. Diminuindo, faz a média da área (sem
    /// serrilhado); aumentando, interpola. A média é feita com a transparência pesando (sem borda escura).
    /// </summary>
    public static BgraFrame Resample(BgraFrame source, double cropX, double cropY, double cropWidth, double cropHeight, int width, int height)
    {
        if (cropWidth <= 0 || cropHeight <= 0) throw new ArgumentOutOfRangeException(nameof(cropWidth));
        var result = new BgraFrame(width, height, delayMs: source.DelayMs);
        var scaleX = cropWidth / width;
        var scaleY = cropHeight / height;
        var src = source.Pixels;
        var dst = result.Pixels;
        var sw = source.Width;
        var sh = source.Height;
        if (scaleX >= 1 && scaleY >= 1)
        {
            // Média da área de cada pixel de destino (com as frações das bordas).
            for (var y = 0; y < height; y++)
            {
                var y0 = cropY + y * scaleY;
                var y1 = y0 + scaleY;
                for (var x = 0; x < width; x++)
                {
                    var x0 = cropX + x * scaleX;
                    var x1 = x0 + scaleX;
                    double b = 0, g = 0, r = 0, a = 0, area = 0;
                    for (var sy = (int)Math.Floor(y0); sy < y1; sy++)
                    {
                        var wy = Math.Min(y1, sy + 1) - Math.Max(y0, sy);
                        if (wy <= 0) continue;
                        for (var sx = (int)Math.Floor(x0); sx < x1; sx++)
                        {
                            var wx = Math.Min(x1, sx + 1) - Math.Max(x0, sx);
                            if (wx <= 0) continue;
                            var weight = wx * wy;
                            area += weight;
                            if ((uint)sx >= (uint)sw || (uint)sy >= (uint)sh) continue; // fora: transparente
                            var i = (sy * sw + sx) * 4;
                            var alpha = src[i + 3] * weight;
                            b += src[i] * alpha;
                            g += src[i + 1] * alpha;
                            r += src[i + 2] * alpha;
                            a += alpha;
                        }
                    }
                    Store(dst, (y * width + x) * 4, b, g, r, a, area);
                }
            }
        }
        else
        {
            // Aumentando (ou esticando num eixo só): interpolação bilinear do centro de cada pixel.
            for (var y = 0; y < height; y++)
            {
                var fy = cropY + (y + 0.5) * scaleY - 0.5;
                var y0 = (int)Math.Floor(fy);
                var ty = fy - y0;
                for (var x = 0; x < width; x++)
                {
                    var fx = cropX + (x + 0.5) * scaleX - 0.5;
                    var x0 = (int)Math.Floor(fx);
                    var tx = fx - x0;
                    double b = 0, g = 0, r = 0, a = 0;
                    Sample(src, sw, sh, x0, y0, (1 - tx) * (1 - ty), ref b, ref g, ref r, ref a);
                    Sample(src, sw, sh, x0 + 1, y0, tx * (1 - ty), ref b, ref g, ref r, ref a);
                    Sample(src, sw, sh, x0, y0 + 1, (1 - tx) * ty, ref b, ref g, ref r, ref a);
                    Sample(src, sw, sh, x0 + 1, y0 + 1, tx * ty, ref b, ref g, ref r, ref a);
                    Store(dst, (y * width + x) * 4, b, g, r, a, 1);
                }
            }
        }
        return result;
    }

    private static void Sample(byte[] src, int sw, int sh, int x, int y, double weight, ref double b, ref double g, ref double r, ref double a)
    {
        if (weight <= 0) return;
        if ((uint)x >= (uint)sw || (uint)y >= (uint)sh) return;
        var i = (y * sw + x) * 4;
        var alpha = src[i + 3] * weight;
        b += src[i] * alpha;
        g += src[i + 1] * alpha;
        r += src[i + 2] * alpha;
        a += alpha;
    }

    private static void Store(byte[] dst, int i, double b, double g, double r, double a, double area)
    {
        if (a <= 0 || area <= 0)
        {
            dst[i] = dst[i + 1] = dst[i + 2] = dst[i + 3] = 0;
            return;
        }
        dst[i] = ToByte(b / a);
        dst[i + 1] = ToByte(g / a);
        dst[i + 2] = ToByte(r / a);
        dst[i + 3] = ToByte(a / area);
    }

    private static byte ToByte(double value) => (byte)Math.Clamp((int)Math.Round(value), 0, 255);

    /// <summary>O tamanho que cabe em <paramref name="maxSide"/>×<paramref name="maxSide"/> mantendo a proporção (nunca menos de 1).</summary>
    public static (int Width, int Height) Fit(double width, double height, int maxSide)
    {
        if (width <= 0 || height <= 0) return (1, 1);
        var scale = maxSide / Math.Max(width, height);
        return (Math.Max(1, (int)Math.Round(width * scale)), Math.Max(1, (int)Math.Round(height * scale)));
    }

    /// <summary>A cor de fundo mais comum na borda da imagem (para tirar o fundo de cor lisa). Null se a borda já é transparente.</summary>
    public static (byte B, byte G, byte R)? BorderColor(BgraFrame frame)
    {
        var counts = new Dictionary<int, int>();
        void Count(int x, int y)
        {
            var i = (y * frame.Width + x) * 4;
            if (frame.Pixels[i + 3] < 128) return;
            // Agrupa cores parecidas (5 bits por canal) para achar o fundo mesmo com ruído do JPEG.
            var key = (frame.Pixels[i] >> 3) | (frame.Pixels[i + 1] >> 3 << 5) | (frame.Pixels[i + 2] >> 3 << 10);
            counts[key] = counts.GetValueOrDefault(key) + 1;
        }
        for (var x = 0; x < frame.Width; x++) { Count(x, 0); Count(x, frame.Height - 1); }
        for (var y = 1; y < frame.Height - 1; y++) { Count(0, y); Count(frame.Width - 1, y); }
        if (counts.Count == 0) return null;
        var best = counts.MaxBy(p => p.Value).Key;
        // Média real das cores desse grupo.
        long b = 0, g = 0, r = 0, n = 0;
        void Sum(int x, int y)
        {
            var i = (y * frame.Width + x) * 4;
            if (frame.Pixels[i + 3] < 128) return;
            var key = (frame.Pixels[i] >> 3) | (frame.Pixels[i + 1] >> 3 << 5) | (frame.Pixels[i + 2] >> 3 << 10);
            if (key != best) return;
            b += frame.Pixels[i]; g += frame.Pixels[i + 1]; r += frame.Pixels[i + 2]; n++;
        }
        for (var x = 0; x < frame.Width; x++) { Sum(x, 0); Sum(x, frame.Height - 1); }
        for (var y = 1; y < frame.Height - 1; y++) { Sum(0, y); Sum(frame.Width - 1, y); }
        return ((byte)(b / n), (byte)(g / n), (byte)(r / n));
    }

    /// <summary>
    /// Tira o fundo de cor lisa: a partir das bordas, tudo o que é parecido com <paramref name="color"/> (até
    /// <paramref name="tolerance"/>, de 0 a 255) e está ligado à borda fica transparente; a borda do que sobrou fica
    /// suave. Uma cor parecida no meio do desenho, cercada por ele, fica.
    /// </summary>
    public static void RemoveBackground(BgraFrame frame, (byte B, byte G, byte R) color, int tolerance)
    {
        var w = frame.Width;
        var h = frame.Height;
        var px = frame.Pixels;
        var limit = Math.Clamp(tolerance, 0, 255);
        var removed = new bool[w * h];
        var queue = new Queue<int>();
        bool Near(int index)
        {
            var i = index * 4;
            if (px[i + 3] == 0) return true;
            var d = Math.Max(Math.Abs(px[i] - color.B), Math.Max(Math.Abs(px[i + 1] - color.G), Math.Abs(px[i + 2] - color.R)));
            return d <= limit;
        }
        void Seed(int x, int y)
        {
            var index = y * w + x;
            if (removed[index] || !Near(index)) return;
            removed[index] = true;
            queue.Enqueue(index);
        }
        for (var x = 0; x < w; x++) { Seed(x, 0); Seed(x, h - 1); }
        for (var y = 0; y < h; y++) { Seed(0, y); Seed(w - 1, y); }
        while (queue.Count > 0)
        {
            var index = queue.Dequeue();
            var x = index % w;
            var y = index / w;
            if (x > 0) Seed(x - 1, y);
            if (x < w - 1) Seed(x + 1, y);
            if (y > 0) Seed(x, y - 1);
            if (y < h - 1) Seed(x, y + 1);
        }
        for (var index = 0; index < removed.Length; index++)
            if (removed[index]) px[index * 4 + 3] = 0;
        // Borda suave: o que encosta no fundo tirado fica meio transparente, conforme a cor se parece com o fundo.
        for (var y = 0; y < h; y++)
        {
            for (var x = 0; x < w; x++)
            {
                var index = y * w + x;
                if (removed[index]) continue;
                var touches = (x > 0 && removed[index - 1]) || (x < w - 1 && removed[index + 1]) || (y > 0 && removed[index - w]) || (y < h - 1 && removed[index + w]);
                if (!touches) continue;
                var i = index * 4;
                var d = Math.Max(Math.Abs(px[i] - color.B), Math.Max(Math.Abs(px[i + 1] - color.G), Math.Abs(px[i + 2] - color.R)));
                var keep = Math.Clamp((d - limit) / (double)Math.Max(1, 2 * Math.Max(limit, 16)), 0.35, 1);
                px[i + 3] = (byte)Math.Round(px[i + 3] * keep);
            }
        }
    }

    /// <summary>Algum pixel não é totalmente opaco.</summary>
    public static bool HasTransparency(BgraFrame frame)
    {
        var px = frame.Pixels;
        for (var i = 3; i < px.Length; i += 4)
            if (px[i] != 255) return true;
        return false;
    }

    /// <summary>
    /// O menor retângulo onde <paramref name="current"/> é diferente de <paramref name="previous"/> (vazio se forem
    /// iguais). Diferenças de até <paramref name="tolerance"/> por canal (ruído de vídeo) contam como iguais.
    /// </summary>
    public static PixelRect ChangedRect(BgraFrame previous, BgraFrame current, int tolerance = 0)
    {
        if (previous.Width != current.Width || previous.Height != current.Height) return new PixelRect(0, 0, current.Width, current.Height);
        var w = current.Width;
        var a = previous.Pixels;
        var b = current.Pixels;
        int minX = w, minY = current.Height, maxX = -1, maxY = -1;
        for (var y = 0; y < current.Height; y++)
        {
            var row = y * w * 4;
            for (var x = 0; x < w; x++)
            {
                var i = row + x * 4;
                if (Math.Abs(a[i] - b[i]) <= tolerance && Math.Abs(a[i + 1] - b[i + 1]) <= tolerance && Math.Abs(a[i + 2] - b[i + 2]) <= tolerance
                    && Math.Abs(a[i + 3] - b[i + 3]) <= tolerance)
                    continue;
                if (x < minX) minX = x;
                if (x > maxX) maxX = x;
                if (y < minY) minY = y;
                if (y > maxY) maxY = y;
            }
        }
        return maxX < 0 ? default : new PixelRect(minX, minY, maxX - minX + 1, maxY - minY + 1);
    }

    /// <summary>Copia um pedaço da imagem.</summary>
    public static BgraFrame Crop(BgraFrame frame, PixelRect rect)
    {
        var result = new BgraFrame(rect.Width, rect.Height, delayMs: frame.DelayMs);
        for (var y = 0; y < rect.Height; y++)
            Buffer.BlockCopy(frame.Pixels, ((rect.Y + y) * frame.Width + rect.X) * 4, result.Pixels, y * rect.Width * 4, rect.Width * 4);
        return result;
    }

    /// <summary>Cola <paramref name="patch"/> em <paramref name="target"/> na posição (x, y), trocando os pixels (sem misturar).</summary>
    public static void Paste(BgraFrame target, BgraFrame patch, int x, int y)
    {
        var rows = Math.Min(patch.Height, target.Height - y);
        var columns = Math.Min(patch.Width, target.Width - x);
        if (rows <= 0 || columns <= 0 || x < 0 || y < 0) return;
        for (var row = 0; row < rows; row++)
            Buffer.BlockCopy(patch.Pixels, row * patch.Width * 4, target.Pixels, ((y + row) * target.Width + x) * 4, columns * 4);
    }

    /// <summary>
    /// Escolhe os quadros de uma animação para a figurinha: o trecho de <paramref name="startMs"/> com até
    /// <paramref name="durationMs"/>, sem passar de <paramref name="maxFps"/> (um quadro que ficaria menos tempo que isso
    /// junta com o seguinte). Mantém o tempo original de cada quadro. Devolve (índice do quadro, tempo na tela).
    /// </summary>
    public static List<(int Index, int DelayMs)> PickFrames(IReadOnlyList<int> delaysMs, int startMs, int durationMs, double maxFps)
    {
        var picked = new List<(int Index, int DelayMs)>();
        if (delaysMs.Count == 0) return picked;
        var step = 1000.0 / Math.Clamp(maxFps, 1, 60);
        var end = startMs + Math.Max(1, durationMs);
        long time = 0;
        double next = startMs;
        for (var i = 0; i < delaysMs.Count; i++)
        {
            var delay = Math.Max(1, delaysMs[i]);
            var frameStart = time;
            var frameEnd = time + delay;
            time = frameEnd;
            if (frameEnd <= startMs) continue;
            if (frameStart >= end) break;
            var visibleFrom = Math.Max(frameStart, startMs);
            var visibleTo = Math.Min(frameEnd, end);
            if (picked.Count == 0 || visibleFrom >= next - 0.5)
            {
                picked.Add((i, (int)(visibleTo - visibleFrom)));
                next = visibleFrom + step;
            }
            else
            {
                // Rápido demais: o tempo dele vai para o quadro anterior.
                var last = picked[^1];
                picked[^1] = (last.Index, last.DelayMs + (int)(visibleTo - visibleFrom));
            }
        }
        return picked;
    }
}

/// <summary>Como um quadro de GIF ou WebP sai da tela antes do próximo.</summary>
public enum FrameDisposal
{
    /// <summary>Fica como está (o próximo desenha por cima).</summary>
    Keep,

    /// <summary>A área do quadro volta a ser transparente.</summary>
    Clear,

    /// <summary>A área volta a ser o que era antes deste quadro (só GIF).</summary>
    Restore,
}

/// <summary>
/// (1.5.0) Monta os quadros inteiros de um GIF ou WebP animado, que guardam só o pedaço que muda de um quadro para o
/// outro e dizem como cada pedaço sai da tela.
/// </summary>
public sealed class AnimationCanvas
{
    private readonly BgraFrame _canvas;
    private PixelRect _pending;
    private FrameDisposal _disposal;
    private byte[]? _saved;

    public AnimationCanvas(int width, int height) => _canvas = new BgraFrame(width, height);

    public int Width => _canvas.Width;
    public int Height => _canvas.Height;

    /// <summary>
    /// Desenha o próximo pedaço (pixels BGRA de <paramref name="rect"/>), misturando pela transparência ou trocando os
    /// pixels, e devolve a imagem inteira como fica na tela. O pedaço sai da tela como <paramref name="disposal"/> manda
    /// antes do próximo.
    /// </summary>
    public BgraFrame Draw(byte[] patch, PixelRect rect, bool blend, FrameDisposal disposal, int delayMs)
    {
        Apply();
        var clipped = Clip(rect);
        if (disposal == FrameDisposal.Restore) _saved = (byte[])_canvas.Pixels.Clone();
        if (!clipped.IsEmpty)
        {
            var px = _canvas.Pixels;
            for (var y = clipped.Y; y < clipped.Bottom; y++)
            {
                for (var x = clipped.X; x < clipped.Right; x++)
                {
                    var s = ((y - rect.Y) * rect.Width + (x - rect.X)) * 4;
                    var d = (y * _canvas.Width + x) * 4;
                    var alpha = patch[s + 3];
                    if (!blend || alpha == 255)
                    {
                        px[d] = patch[s];
                        px[d + 1] = patch[s + 1];
                        px[d + 2] = patch[s + 2];
                        px[d + 3] = alpha;
                    }
                    else if (alpha > 0)
                    {
                        // Por cima (src-over), sem pré-multiplicar.
                        var sa = alpha / 255.0;
                        var da = px[d + 3] / 255.0;
                        var oa = sa + da * (1 - sa);
                        for (var c = 0; c < 3; c++)
                            px[d + c] = (byte)Math.Round((patch[s + c] * sa + px[d + c] * da * (1 - sa)) / oa);
                        px[d + 3] = (byte)Math.Round(oa * 255);
                    }
                }
            }
        }
        _pending = clipped;
        _disposal = disposal;
        return _canvas.Clone(delayMs);
    }

    private void Apply()
    {
        if (_pending.IsEmpty) return;
        if (_disposal == FrameDisposal.Clear)
        {
            for (var y = _pending.Y; y < _pending.Bottom; y++)
                Array.Clear(_canvas.Pixels, (y * _canvas.Width + _pending.X) * 4, _pending.Width * 4);
        }
        else if (_disposal == FrameDisposal.Restore && _saved is not null)
        {
            Buffer.BlockCopy(_saved, 0, _canvas.Pixels, 0, _saved.Length);
        }
        _saved = null;
        _pending = default;
    }

    private PixelRect Clip(PixelRect rect)
    {
        var x = Math.Max(0, rect.X);
        var y = Math.Max(0, rect.Y);
        var right = Math.Min(_canvas.Width, rect.Right);
        var bottom = Math.Min(_canvas.Height, rect.Bottom);
        return right <= x || bottom <= y ? default : new PixelRect(x, y, right - x, bottom - y);
    }
}
