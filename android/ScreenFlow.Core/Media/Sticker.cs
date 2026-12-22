using System.Buffers.Binary;

namespace ScreenFlow.Core.Media;

/// <summary>Como um quadro da figurinha está guardado.</summary>
public enum StickerFrameFormat : byte
{
    /// <summary>PNG (cor e transparência juntas, sem perda).</summary>
    Png = 1,

    /// <summary>JPEG (sem transparência).</summary>
    Jpeg = 2,

    /// <summary>JPEG para a cor e um PNG em tons de cinza para a transparência (bem menor que um PNG numa animação).</summary>
    JpegAlpha = 3,
}

/// <summary>
/// Um quadro da figurinha: fica <see cref="DelayMs"/> na tela e troca só o retângulo (X, Y, Width, Height) do quadro
/// anterior (o primeiro cobre a figurinha inteira).
/// </summary>
public sealed record StickerFrame(int DelayMs, int X, int Y, int Width, int Height, StickerFrameFormat Format, ReadOnlyMemory<byte> Color,
    ReadOnlyMemory<byte> Alpha = default);

/// <summary>
/// (1.5.0) Uma figurinha: estática, animada ou com som. Um arquivo só ("SFS1") com tudo o que quem recebe precisa (nada
/// depende de arquivos do PC de quem mandou):
/// <code>
/// [SFS1][versão][marcas][largura (2)][altura (2)][repetições][0][atraso do som em ms (2)][quadros (2)][duração em ms (4)][som (4)]
/// quadros × [tempo em ms (2)][x (2)][y (2)][largura (2)][altura (2)][formato][cor (4)][transparência (4)]
/// os bytes de cada quadro (a cor e a transparência) e, no fim, o som (o contêiner da <see cref="VoiceNote"/>, em Opus).
/// </code>
/// Tudo é conferido antes de abrir (o tamanho que o PNG e o JPEG dizem ter também), então um arquivo malfeito ou grande
/// demais nunca chega no decodificador.
/// </summary>
public sealed class Sticker
{
    public const int MaxSide = 512;
    public const int MinSide = 8;
    public const int MaxFrames = 300;
    public const int MinDelayMs = 20;
    public const int MaxDelayMs = 10_000;
    /// <summary>A animação mais longa que um arquivo pode ter (quem cria fica no limite das Configurações, até 10 s).</summary>
    public const int MaxAnimationMs = 20_000;
    /// <summary>O som mais longo (quem cria fica no limite das Configurações).</summary>
    public const int MaxAudioMs = 30_000;
    public const int MaxAudioDelayMs = 5_000;
    /// <summary>O maior arquivo: cabe como anexo da sala, mesmo cifrado para o chat privado.</summary>
    public const int MaxBytes = Room.RoomBlob.MaxImageBytes - 64;
    public const int MaxLoops = 255;

    [Flags]
    private enum Marks : byte
    {
        Animated = 1,
        Audio = 2,
        Alpha = 4,
    }

    private const byte Version = 1;
    private const int HeaderBytes = 24;
    private const int FrameEntryBytes = 2 + 2 + 2 + 2 + 2 + 1 + 4 + 4;
    private static ReadOnlySpan<byte> Magic => "SFS1"u8;
    private static ReadOnlySpan<byte> PngSignature => [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

    private Sticker(int width, int height, int loops, int audioDelayMs, IReadOnlyList<StickerFrame> frames, VoiceNote? audio, ReadOnlyMemory<byte> audioBytes)
    {
        Width = width;
        Height = height;
        Loops = loops;
        AudioDelayMs = audioDelayMs;
        Frames = frames;
        Audio = audio;
        AudioBytes = audioBytes;
        DurationMs = frames.Count > 1 ? frames.Sum(f => f.DelayMs) : 0;
        HasAlpha = frames.Any(f => f.Format != StickerFrameFormat.Jpeg);
    }

    public int Width { get; }
    public int Height { get; }

    /// <summary>Quantas vezes a animação toca (0: sem parar).</summary>
    public int Loops { get; }

    /// <summary>Quanto o som espera depois que a animação começa.</summary>
    public int AudioDelayMs { get; }

    public IReadOnlyList<StickerFrame> Frames { get; }
    public bool IsAnimated => Frames.Count > 1;

    /// <summary>A duração de uma volta da animação (0 numa estática).</summary>
    public int DurationMs { get; }

    /// <summary>O som (null sem som). Só existe se o contêiner do som abriu inteiro.</summary>
    public VoiceNote? Audio { get; }
    public ReadOnlyMemory<byte> AudioBytes { get; }
    public bool HasAudio => Audio is not null;
    public int AudioMs => Audio?.DurationMs ?? 0;
    public bool HasAlpha { get; }

    /// <summary>Monta o arquivo. Lança se algo estiver fora dos limites (o mesmo que <see cref="TryRead"/> confere).</summary>
    public static byte[] Write(int width, int height, IReadOnlyList<StickerFrame> frames, int loops = 0, ReadOnlySpan<byte> audio = default, int audioDelayMs = 0)
    {
        if (width is < MinSide or > MaxSide || height is < MinSide or > MaxSide) throw new ArgumentOutOfRangeException(nameof(width), "Tamanho da figurinha fora do limite.");
        if (frames.Count is 0 or > MaxFrames) throw new ArgumentOutOfRangeException(nameof(frames));
        if (loops is < 0 or > MaxLoops) throw new ArgumentOutOfRangeException(nameof(loops));
        if (audioDelayMs is < 0 or > MaxAudioDelayMs) throw new ArgumentOutOfRangeException(nameof(audioDelayMs));
        var animated = frames.Count > 1;
        var marks = (animated ? Marks.Animated : 0) | (audio.Length > 0 ? Marks.Audio : 0)
            | (frames.Any(f => f.Format != StickerFrameFormat.Jpeg) ? Marks.Alpha : 0);
        long total = HeaderBytes + (long)frames.Count * FrameEntryBytes + audio.Length;
        var duration = 0;
        for (var i = 0; i < frames.Count; i++)
        {
            var frame = frames[i];
            if (!IsValidFrame(frame, i, width, height, animated)) throw new ArgumentException($"Quadro {i + 1} da figurinha inválido.", nameof(frames));
            total += frame.Color.Length + frame.Alpha.Length;
            duration += frame.DelayMs;
        }
        if (duration > MaxAnimationMs) throw new ArgumentException("A animação passou do tempo máximo.", nameof(frames));
        if (audio.Length > 0 && VoiceNote.TryDecode(audio.ToArray()) is not { DurationMs: <= MaxAudioMs })
            throw new ArgumentException("O som da figurinha é inválido ou longo demais.", nameof(audio));
        if (total > MaxBytes) throw new ArgumentException("A figurinha passou do tamanho máximo.", nameof(frames));

        var data = new byte[total];
        Magic.CopyTo(data);
        data[4] = Version;
        data[5] = (byte)marks;
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(6), (ushort)width);
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(8), (ushort)height);
        data[10] = (byte)loops;
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(12), (ushort)audioDelayMs);
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(14), (ushort)frames.Count);
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(16), animated ? duration : 0);
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(20), audio.Length);
        var entry = HeaderBytes;
        var offset = HeaderBytes + frames.Count * FrameEntryBytes;
        foreach (var frame in frames)
        {
            var span = data.AsSpan(entry, FrameEntryBytes);
            BinaryPrimitives.WriteUInt16BigEndian(span, (ushort)frame.DelayMs);
            BinaryPrimitives.WriteUInt16BigEndian(span[2..], (ushort)frame.X);
            BinaryPrimitives.WriteUInt16BigEndian(span[4..], (ushort)frame.Y);
            BinaryPrimitives.WriteUInt16BigEndian(span[6..], (ushort)frame.Width);
            BinaryPrimitives.WriteUInt16BigEndian(span[8..], (ushort)frame.Height);
            span[10] = (byte)frame.Format;
            BinaryPrimitives.WriteInt32BigEndian(span[11..], frame.Color.Length);
            BinaryPrimitives.WriteInt32BigEndian(span[15..], frame.Alpha.Length);
            entry += FrameEntryBytes;
            frame.Color.Span.CopyTo(data.AsSpan(offset));
            offset += frame.Color.Length;
            frame.Alpha.Span.CopyTo(data.AsSpan(offset));
            offset += frame.Alpha.Length;
        }
        audio.CopyTo(data.AsSpan(offset));
        return data;
    }

    /// <summary>Lê e confere o arquivo (o que veio de outro PC passa por aqui). Null se qualquer coisa estiver fora do lugar.</summary>
    public static Sticker? TryRead(ReadOnlyMemory<byte> memory)
    {
        var data = memory.Span;
        if (data.Length < HeaderBytes || data.Length > MaxBytes || !data[..4].SequenceEqual(Magic) || data[4] != Version) return null;
        var marks = (Marks)data[5];
        if ((marks & ~(Marks.Animated | Marks.Audio | Marks.Alpha)) != 0 || data[11] != 0) return null;
        var width = BinaryPrimitives.ReadUInt16BigEndian(data[6..]);
        var height = BinaryPrimitives.ReadUInt16BigEndian(data[8..]);
        var loops = data[10];
        var audioDelay = BinaryPrimitives.ReadUInt16BigEndian(data[12..]);
        var count = BinaryPrimitives.ReadUInt16BigEndian(data[14..]);
        var duration = BinaryPrimitives.ReadInt32BigEndian(data[16..]);
        var audioLength = BinaryPrimitives.ReadInt32BigEndian(data[20..]);
        var animated = marks.HasFlag(Marks.Animated);
        if (width is < MinSide or > MaxSide || height is < MinSide or > MaxSide || count is 0 or > MaxFrames || animated != count > 1
            || audioDelay > MaxAudioDelayMs || audioLength < 0 || marks.HasFlag(Marks.Audio) != audioLength > 0
            || (!animated && duration != 0) || (animated && duration is < MinDelayMs or > MaxAnimationMs))
            return null;
        if (HeaderBytes + (long)count * FrameEntryBytes > data.Length) return null;

        var frames = new StickerFrame[count];
        long offset = HeaderBytes + (long)count * FrameEntryBytes;
        var sum = 0;
        var alpha = false;
        for (var i = 0; i < count; i++)
        {
            var span = data.Slice(HeaderBytes + i * FrameEntryBytes, FrameEntryBytes);
            var colorLength = BinaryPrimitives.ReadInt32BigEndian(span[11..]);
            var alphaLength = BinaryPrimitives.ReadInt32BigEndian(span[15..]);
            if (colorLength <= 0 || alphaLength < 0 || offset + colorLength + (long)alphaLength > data.Length - (long)audioLength) return null;
            var frame = new StickerFrame(BinaryPrimitives.ReadUInt16BigEndian(span), BinaryPrimitives.ReadUInt16BigEndian(span[2..]),
                BinaryPrimitives.ReadUInt16BigEndian(span[4..]), BinaryPrimitives.ReadUInt16BigEndian(span[6..]), BinaryPrimitives.ReadUInt16BigEndian(span[8..]),
                (StickerFrameFormat)span[10], memory.Slice((int)offset, colorLength), memory.Slice((int)(offset + colorLength), alphaLength));
            if (!IsValidFrame(frame, i, width, height, animated)) return null;
            offset += colorLength + alphaLength;
            sum += frame.DelayMs;
            alpha |= frame.Format != StickerFrameFormat.Jpeg;
            frames[i] = frame;
        }
        if (offset + audioLength != data.Length || (animated && sum != duration) || alpha != marks.HasFlag(Marks.Alpha)) return null;
        VoiceNote? audio = null;
        var audioBytes = ReadOnlyMemory<byte>.Empty;
        if (audioLength > 0)
        {
            audioBytes = memory.Slice((int)offset, audioLength);
            audio = VoiceNote.TryDecode(audioBytes);
            if (audio is null || audio.DurationMs > MaxAudioMs) return null;
        }
        return new Sticker(width, height, loops, audioDelay, frames, audio, audioBytes);
    }

    private static bool IsValidFrame(StickerFrame frame, int index, int width, int height, bool animated)
    {
        if (animated ? frame.DelayMs is < MinDelayMs or > MaxDelayMs : frame.DelayMs != 0) return false;
        if (frame.Width < 1 || frame.Height < 1 || frame.X < 0 || frame.Y < 0 || frame.X + frame.Width > width || frame.Y + frame.Height > height) return false;
        // O primeiro quadro cobre tudo: a animação sempre começa de uma imagem inteira.
        if (index == 0 && (frame.X != 0 || frame.Y != 0 || frame.Width != width || frame.Height != height)) return false;
        return frame.Format switch
        {
            StickerFrameFormat.Png => frame.Alpha.IsEmpty && PngSize(frame.Color.Span) == (frame.Width, frame.Height),
            StickerFrameFormat.Jpeg => frame.Alpha.IsEmpty && JpegSize(frame.Color.Span) == (frame.Width, frame.Height),
            StickerFrameFormat.JpegAlpha => JpegSize(frame.Color.Span) == (frame.Width, frame.Height) && PngSize(frame.Alpha.Span) == (frame.Width, frame.Height),
            _ => false,
        };
    }

    /// <summary>A largura e a altura que um PNG diz ter (do cabeçalho IHDR), sem abrir a imagem. Null se não for PNG.</summary>
    public static (int Width, int Height)? PngSize(ReadOnlySpan<byte> png)
    {
        if (png.Length < 33 || !png[..8].SequenceEqual(PngSignature)) return null;
        if (BinaryPrimitives.ReadInt32BigEndian(png[8..]) != 13 || !png.Slice(12, 4).SequenceEqual("IHDR"u8)) return null;
        var width = BinaryPrimitives.ReadInt32BigEndian(png[16..]);
        var height = BinaryPrimitives.ReadInt32BigEndian(png[20..]);
        return width > 0 && height > 0 ? (width, height) : null;
    }

    /// <summary>A largura e a altura que um JPEG diz ter (do marcador SOF), sem abrir a imagem. Null se não for JPEG.</summary>
    public static (int Width, int Height)? JpegSize(ReadOnlySpan<byte> jpeg)
    {
        if (jpeg.Length < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8) return null;
        var offset = 2;
        while (offset + 4 <= jpeg.Length)
        {
            if (jpeg[offset] != 0xFF) return null;
            var marker = jpeg[offset + 1];
            if (marker == 0xFF) { offset++; continue; }
            if (marker is 0xD8 or 0x01 or (>= 0xD0 and <= 0xD7)) { offset += 2; continue; }
            if (marker is 0xD9 or 0xDA) return null; // fim ou começo dos dados sem ter dito o tamanho
            var length = BinaryPrimitives.ReadUInt16BigEndian(jpeg[(offset + 2)..]);
            if (length < 2 || offset + 2 + length > jpeg.Length) return null;
            // SOF0..SOF15, menos DHT (C4), JPG (C8) e DAC (CC).
            if (marker is >= 0xC0 and <= 0xCF and not 0xC4 and not 0xC8 and not 0xCC)
            {
                if (length < 7) return null;
                var height = BinaryPrimitives.ReadUInt16BigEndian(jpeg[(offset + 5)..]);
                var width = BinaryPrimitives.ReadUInt16BigEndian(jpeg[(offset + 7)..]);
                return width > 0 && height > 0 ? (width, height) : null;
            }
            offset += 2 + length;
        }
        return null;
    }

    /// <summary>Qual quadro mostrar <paramref name="elapsedMs"/> depois de começar (respeitando as repetições).</summary>
    public static int FrameAt(IReadOnlyList<int> delaysMs, int loops, long elapsedMs)
    {
        if (delaysMs.Count <= 1 || elapsedMs <= 0) return 0;
        long total = 0;
        foreach (var delay in delaysMs) total += Math.Max(1, delay);
        if (loops > 0 && elapsedMs >= total * loops) return delaysMs.Count - 1;
        var position = elapsedMs % total;
        for (var i = 0; i < delaysMs.Count; i++)
        {
            position -= Math.Max(1, delaysMs[i]);
            if (position < 0) return i;
        }
        return delaysMs.Count - 1;
    }

    /// <summary>"Animada · com som (0:04)" para a dica de uma figurinha.</summary>
    public static string Describe(bool animated, int audioMs)
        => (animated, audioMs > 0) switch
        {
            (true, true) => $"Animada · com som ({VoiceNote.Clock(audioMs)})",
            (true, false) => "Animada",
            (false, true) => $"Com som ({VoiceNote.Clock(audioMs)})",
            _ => "Estática",
        };
}
