using System.Buffers.Binary;

namespace ScreenFlow.Core.Media;

/// <summary>Um quadro de um WebP animado: onde fica, quanto tempo, como mistura e sai, e a imagem como um WebP sozinho.</summary>
public sealed record WebPFrame(int X, int Y, int Width, int Height, int DurationMs, bool Blend, bool DisposeToBackground, byte[] Image);

/// <summary>
/// (1.5.0) Lê o contêiner do WebP (RIFF) sem decodificar as imagens: diz se é animado, o tamanho, as repetições e, num
/// animado, separa cada quadro como um WebP estático (que qualquer decodificador de WebP abre). As figurinhas do WhatsApp
/// são WebP animados assim. Tudo é conferido (tamanhos dos pedaços, quadros dentro da tela, limite de quadros).
/// </summary>
public sealed class WebPFile
{
    public const int MaxFrames = 2000;
    public const int MaxSide = 16383;

    private WebPFile(bool animated, int width, int height, int loops, IReadOnlyList<WebPFrame> frames)
    {
        IsAnimated = animated;
        Width = width;
        Height = height;
        Loops = loops;
        Frames = frames;
    }

    public bool IsAnimated { get; }
    public int Width { get; }
    public int Height { get; }

    /// <summary>Quantas vezes a animação toca (0: sem parar).</summary>
    public int Loops { get; }

    /// <summary>Os quadros (só num animado; num estático, a lista fica vazia e o arquivo inteiro é a imagem).</summary>
    public IReadOnlyList<WebPFrame> Frames { get; }

    /// <summary>Começa com "RIFF....WEBP".</summary>
    public static bool IsWebP(ReadOnlySpan<byte> data)
        => data.Length >= 12 && data[..4].SequenceEqual("RIFF"u8) && data.Slice(8, 4).SequenceEqual("WEBP"u8);

    /// <summary>Lê o contêiner. Null se não for WebP ou se algo estiver fora do lugar.</summary>
    public static WebPFile? TryRead(ReadOnlySpan<byte> data)
    {
        if (!IsWebP(data)) return null;
        var riffSize = BinaryPrimitives.ReadUInt32LittleEndian(data[4..]);
        var end = (int)Math.Min(data.Length, 8L + riffSize);
        var offset = 12;
        var width = 0;
        var height = 0;
        var loops = 0;
        var extended = false;
        var animationFlag = false;
        var frames = new List<WebPFrame>();
        var simple = false;
        while (offset + 8 <= end)
        {
            var tag = data.Slice(offset, 4);
            var size = BinaryPrimitives.ReadUInt32LittleEndian(data[(offset + 4)..]);
            var payload = offset + 8;
            if (size > (uint)(end - payload)) return null;
            var chunk = data.Slice(payload, (int)size);
            if (tag.SequenceEqual("VP8X"u8))
            {
                if (size < 10) return null;
                extended = true;
                animationFlag = (chunk[0] & 0x02) != 0;
                width = ReadUInt24(chunk[4..]) + 1;
                height = ReadUInt24(chunk[7..]) + 1;
            }
            else if (tag.SequenceEqual("ANIM"u8))
            {
                if (size < 6) return null;
                loops = BinaryPrimitives.ReadUInt16LittleEndian(chunk[4..]);
            }
            else if (tag.SequenceEqual("ANMF"u8))
            {
                if (size < 16 || frames.Count >= MaxFrames) return null;
                var frame = ReadFrame(chunk, width, height);
                if (frame is null) return null;
                frames.Add(frame);
            }
            else if (tag.SequenceEqual("VP8 "u8) || tag.SequenceEqual("VP8L"u8))
            {
                simple = true;
                if (!extended && ImageSize(tag, chunk) is { } dimensions) (width, height) = dimensions;
            }
            offset = payload + (int)size + (int)(size & 1);
        }
        if (width is <= 0 or > MaxSide || height is <= 0 or > MaxSide) return null;
        if (animationFlag)
        {
            if (frames.Count == 0) return null;
            return new WebPFile(true, width, height, loops, frames);
        }
        return simple ? new WebPFile(false, width, height, 0, []) : null;
    }

    private static WebPFrame? ReadFrame(ReadOnlySpan<byte> chunk, int canvasWidth, int canvasHeight)
    {
        var x = ReadUInt24(chunk) * 2;
        var y = ReadUInt24(chunk[3..]) * 2;
        var width = ReadUInt24(chunk[6..]) + 1;
        var height = ReadUInt24(chunk[9..]) + 1;
        var duration = ReadUInt24(chunk[12..]);
        var flags = chunk[15];
        if (x + width > canvasWidth || y + height > canvasHeight) return null;
        ReadOnlySpan<byte> alpha = default;
        ReadOnlySpan<byte> image = default;
        var lossless = false;
        var offset = 16;
        while (offset + 8 <= chunk.Length)
        {
            var tag = chunk.Slice(offset, 4);
            var size = BinaryPrimitives.ReadUInt32LittleEndian(chunk[(offset + 4)..]);
            if (size > (uint)(chunk.Length - offset - 8)) return null;
            var whole = chunk.Slice(offset, 8 + (int)size);
            if (tag.SequenceEqual("ALPH"u8)) alpha = whole;
            else if (tag.SequenceEqual("VP8 "u8)) image = whole;
            else if (tag.SequenceEqual("VP8L"u8)) { image = whole; lossless = true; }
            offset += 8 + (int)size + (int)(size & 1);
        }
        if (image.IsEmpty) return null;
        return new WebPFrame(x, y, width, height, duration, Blend: (flags & 0x02) == 0, DisposeToBackground: (flags & 0x01) != 0,
            Standalone(width, height, lossless ? default : alpha, image));
    }

    /// <summary>Um WebP estático com a imagem do quadro (com o VP8X quando tem a transparência separada).</summary>
    private static byte[] Standalone(int width, int height, ReadOnlySpan<byte> alpha, ReadOnlySpan<byte> image)
    {
        var extended = !alpha.IsEmpty;
        var body = 4 + (extended ? 18 + Padded(alpha.Length) : 0) + Padded(image.Length);
        var file = new byte[8 + body];
        "RIFF"u8.CopyTo(file);
        BinaryPrimitives.WriteUInt32LittleEndian(file.AsSpan(4), (uint)body);
        "WEBP"u8.CopyTo(file.AsSpan(8));
        var offset = 12;
        if (extended)
        {
            "VP8X"u8.CopyTo(file.AsSpan(offset));
            BinaryPrimitives.WriteUInt32LittleEndian(file.AsSpan(offset + 4), 10);
            file[offset + 8] = 0x10; // tem transparência
            WriteUInt24(file.AsSpan(offset + 12), width - 1);
            WriteUInt24(file.AsSpan(offset + 15), height - 1);
            offset += 18;
            alpha.CopyTo(file.AsSpan(offset));
            offset += Padded(alpha.Length);
        }
        image.CopyTo(file.AsSpan(offset));
        return file;
    }

    private static int Padded(int length) => length + (length & 1);

    private static (int, int)? ImageSize(ReadOnlySpan<byte> tag, ReadOnlySpan<byte> chunk)
    {
        if (tag.SequenceEqual("VP8 "u8) && chunk.Length >= 10 && chunk[3] == 0x9D && chunk[4] == 0x01 && chunk[5] == 0x2A)
            return (BinaryPrimitives.ReadUInt16LittleEndian(chunk[6..]) & 0x3FFF, BinaryPrimitives.ReadUInt16LittleEndian(chunk[8..]) & 0x3FFF);
        if (tag.SequenceEqual("VP8L"u8) && chunk.Length >= 5 && chunk[0] == 0x2F)
        {
            var bits = BinaryPrimitives.ReadUInt32LittleEndian(chunk[1..]);
            return ((int)(bits & 0x3FFF) + 1, (int)((bits >> 14) & 0x3FFF) + 1);
        }
        return null;
    }

    private static int ReadUInt24(ReadOnlySpan<byte> data) => data[0] | (data[1] << 8) | (data[2] << 16);

    private static void WriteUInt24(Span<byte> data, int value)
    {
        data[0] = (byte)value;
        data[1] = (byte)(value >> 8);
        data[2] = (byte)(value >> 16);
    }
}
