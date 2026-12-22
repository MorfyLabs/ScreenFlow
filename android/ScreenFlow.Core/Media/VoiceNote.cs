using System.Buffers.Binary;

namespace ScreenFlow.Core.Media;

/// <summary>
/// (1.5.0) Uma mensagem de voz gravada: quadros Opus de 20 ms (48 kHz, mono, ~24 kbps) num contêiner simples
/// ("SFV1"): [SFV1][versão][ms por quadro][reservado (2)][duração em ms (4)][quadros (4)][barras (1)][barras...] e depois
/// cada quadro como [tamanho (2)][Opus]. A forma da onda (as barras) vai junto para o player desenhar antes de tocar. Um
/// minuto fica em ~190 KB; o limite é <see cref="MaxDurationMs"/>.
/// </summary>
public sealed class VoiceNote
{
    public const int SampleRate = 48_000;
    public const int FrameMs = 20;
    public const int FrameSamples = SampleRate * FrameMs / 1000;
    public const int BitrateKbps = 24;
    public const int MaxDurationMs = 5 * 60 * 1000;
    public const int MaxFrames = MaxDurationMs / FrameMs;
    /// <summary>O maior pacote Opus que existe (RFC 6716).</summary>
    public const int MaxPacketBytes = 1275;
    public const int WaveformBars = 48;
    /// <summary>A mais curta que vale mandar (um clique sem querer não vira mensagem).</summary>
    public const int MinDurationMs = 500;

    private const byte Version = 1;
    private const int HeaderBytes = 4 + 1 + 1 + 2 + 4 + 4 + 1;
    private static ReadOnlySpan<byte> Magic => "SFV1"u8;

    private VoiceNote(int durationMs, byte[] waveform, ReadOnlyMemory<byte>[] packets)
    {
        DurationMs = durationMs;
        Waveform = waveform;
        Packets = packets;
    }

    public int DurationMs { get; }

    /// <summary>A forma da onda: até <see cref="WaveformBars"/> alturas de 0 a 255.</summary>
    public byte[] Waveform { get; }

    /// <summary>Os quadros Opus, em ordem (cada um é 20 ms).</summary>
    public IReadOnlyList<ReadOnlyMemory<byte>> Packets { get; }

    /// <summary>O maior arquivo possível (5 minutos no maior pacote médio que o Opus gera a 24 kbps, com folga).</summary>
    public static int MaxBytes => 2 * 1024 * 1024 - 64;

    public static byte[] Encode(IReadOnlyList<byte[]> packets, ReadOnlySpan<byte> waveform)
    {
        if (packets.Count is 0 or > MaxFrames) throw new ArgumentOutOfRangeException(nameof(packets));
        if (waveform.Length > WaveformBars) throw new ArgumentOutOfRangeException(nameof(waveform));
        var total = HeaderBytes + waveform.Length + packets.Sum(p => 2 + p.Length);
        if (total > MaxBytes) throw new ArgumentException("A mensagem de voz passou do tamanho máximo.", nameof(packets));
        var data = new byte[total];
        Magic.CopyTo(data);
        data[4] = Version;
        data[5] = FrameMs;
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(8), packets.Count * FrameMs);
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(12), packets.Count);
        data[16] = (byte)waveform.Length;
        waveform.CopyTo(data.AsSpan(HeaderBytes));
        var offset = HeaderBytes + waveform.Length;
        foreach (var packet in packets)
        {
            if (packet.Length is 0 or > MaxPacketBytes) throw new ArgumentException("Quadro Opus inválido.", nameof(packets));
            BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(offset), (ushort)packet.Length);
            packet.CopyTo(data, offset + 2);
            offset += 2 + packet.Length;
        }
        return data;
    }

    /// <summary>Lê o contêiner (o que veio de outro PC passa por aqui). Null se qualquer coisa estiver fora do lugar.</summary>
    public static VoiceNote? TryDecode(ReadOnlyMemory<byte> memory)
    {
        var data = memory.Span;
        if (data.Length < HeaderBytes || data.Length > MaxBytes || !data[..4].SequenceEqual(Magic) || data[4] != Version || data[5] != FrameMs) return null;
        var duration = BinaryPrimitives.ReadInt32BigEndian(data[8..]);
        var count = BinaryPrimitives.ReadInt32BigEndian(data[12..]);
        var bars = data[16];
        if (count is <= 0 or > MaxFrames || duration != count * FrameMs || bars > WaveformBars || HeaderBytes + bars > data.Length) return null;
        var waveform = data.Slice(HeaderBytes, bars).ToArray();
        var packets = new ReadOnlyMemory<byte>[count];
        var offset = HeaderBytes + bars;
        for (var i = 0; i < count; i++)
        {
            if (offset + 2 > data.Length) return null;
            var length = BinaryPrimitives.ReadUInt16BigEndian(data[offset..]);
            offset += 2;
            if (length is 0 or > MaxPacketBytes || offset + length > data.Length) return null;
            packets[i] = memory.Slice(offset, length);
            offset += length;
        }
        return offset == data.Length ? new VoiceNote(duration, waveform, packets) : null;
    }

    /// <summary>"0:07", "1:32".</summary>
    public static string Clock(int milliseconds)
    {
        var seconds = Math.Max(0, (int)Math.Round(milliseconds / 1000.0, MidpointRounding.AwayFromZero));
        return $"{seconds / 60}:{seconds % 60:00}";
    }

    public static string Clock(TimeSpan time) => Clock((int)Math.Min(int.MaxValue, Math.Max(0, time.TotalMilliseconds)));

    /// <summary>As velocidades do botão do player, em ordem.</summary>
    public static IReadOnlyList<double> Speeds { get; } = [1, 1.5, 2];

    /// <summary>A velocidade mais perto da pedida, entre as do botão (1 se vier lixo).</summary>
    public static double CleanSpeed(double speed)
        => double.IsFinite(speed) ? Speeds.MinBy(s => Math.Abs(s - speed)) : 1;

    /// <summary>A próxima velocidade do botão (depois do 2× volta para 1×).</summary>
    public static double NextSpeed(double speed)
    {
        var index = -1;
        for (var i = 0; i < Speeds.Count; i++)
            if (Math.Abs(Speeds[i] - CleanSpeed(speed)) < 0.001) index = i;
        return Speeds[(index + 1) % Speeds.Count];
    }

    /// <summary>"1×", "1,5×", "2×".</summary>
    public static string SpeedText(double speed)
        => CleanSpeed(speed).ToString("0.#", System.Globalization.CultureInfo.GetCultureInfo("pt-BR")) + "×";
}

/// <summary>
/// Junta a gravação de uma mensagem de voz: cada quadro de 20 ms (o Opus e o volume dele) e, no fim, monta o
/// contêiner com a forma da onda. Não é seguro entre threads: quem grava chama de uma thread só (ou com trava).
/// </summary>
public sealed class VoiceNoteBuilder
{
    private const double FloorDb = -52;
    private readonly List<byte[]> _packets = [];
    private readonly List<float> _levels = [];
    private int _bytes;

    public int Frames => _packets.Count;

    public int DurationMs => _packets.Count * VoiceNote.FrameMs;

    /// <summary>Chegou nos 5 minutos (ou no tamanho máximo, que a 24 kbps não chega antes).</summary>
    public bool IsFull => _packets.Count >= VoiceNote.MaxFrames || _bytes + 2 + VoiceNote.MaxPacketBytes > VoiceNote.MaxBytes - 64 - VoiceNote.WaveformBars;

    /// <summary>O volume do último quadro, de 0 a 1 (para o medidor enquanto grava).</summary>
    public float LastLevel { get; private set; }

    /// <summary>Guarda um quadro: o Opus dele e as amostras (para o volume). false quando chegou no limite.</summary>
    public bool Add(byte[] packet, ReadOnlySpan<float> samples)
    {
        if (IsFull || packet.Length is 0 or > VoiceNote.MaxPacketBytes) return false;
        _packets.Add(packet);
        _bytes += 2 + packet.Length;
        var level = Level(samples);
        _levels.Add(level);
        LastLevel = level;
        return true;
    }

    /// <summary>As alturas das barras das últimas gravações (de 0 a 1), para desenhar a onda ao vivo.</summary>
    public float[] RecentLevels(int count)
    {
        var start = Math.Max(0, _levels.Count - count);
        return _levels.Skip(start).ToArray();
    }

    /// <summary>A forma da onda com <paramref name="bars"/> barras (o pico de cada pedaço, de 0 a 255).</summary>
    public byte[] Waveform(int bars = VoiceNote.WaveformBars) => Bars(_levels, bars);

    /// <summary>
    /// As barras da onda ao vivo (de 0 a 255), da mais antiga para a mais nova: cada uma é o pico de
    /// <paramref name="framesPerBar"/> quadros, contados desde o começo da gravação (assim as barras não tremem enquanto
    /// a gravação anda); a última, ainda enchendo, também aparece. <paramref name="recent"/> são os volumes dos últimos
    /// quadros e <paramref name="totalFrames"/>, quantos quadros a gravação tem.
    /// </summary>
    public static byte[] LiveBars(IReadOnlyList<float> recent, int totalFrames, int framesPerBar, int bars)
    {
        if (recent.Count == 0 || totalFrames <= 0 || framesPerBar <= 0 || bars <= 0) return [];
        var first = totalFrames - recent.Count; // o quadro de recent[0], contado desde o começo
        var lastBar = (totalFrames - 1) / framesPerBar;
        var firstBar = Math.Max(lastBar - bars + 1, (int)Math.Ceiling(first / (double)framesPerBar));
        if (firstBar > lastBar) return [];
        var result = new byte[lastBar - firstBar + 1];
        for (var b = 0; b < result.Length; b++)
        {
            var from = (firstBar + b) * framesPerBar;
            var to = Math.Min(totalFrames, from + framesPerBar);
            var max = 0f;
            for (var f = Math.Max(from, first); f < to; f++) max = Math.Max(max, recent[f - first]);
            result[b] = (byte)Math.Round(Math.Clamp(max, 0, 1) * 255);
        }
        return result;
    }

    public byte[] Build() => VoiceNote.Encode(_packets, Waveform());

    public void Clear()
    {
        _packets.Clear();
        _levels.Clear();
        _bytes = 0;
        LastLevel = 0;
    }

    /// <summary>De 0 (silêncio, abaixo de −52 dBFS) a 1 (0 dBFS), pelo RMS do quadro.</summary>
    public static float Level(ReadOnlySpan<float> samples)
    {
        if (samples.IsEmpty) return 0;
        double sum = 0;
        foreach (var sample in samples) sum += sample * sample;
        var rms = Math.Sqrt(sum / samples.Length);
        var db = rms <= 1e-9 ? -120 : 20 * Math.Log10(rms);
        return (float)Math.Clamp((db - FloorDb) / -FloorDb, 0, 1);
    }

    internal static byte[] Bars(IReadOnlyList<float> levels, int bars)
    {
        if (levels.Count == 0 || bars <= 0) return [];
        bars = Math.Min(bars, levels.Count);
        var peaks = new float[bars];
        var peak = 0f;
        for (var b = 0; b < bars; b++)
        {
            var from = (int)((long)b * levels.Count / bars);
            var to = Math.Max(from + 1, (int)((long)(b + 1) * levels.Count / bars));
            var max = 0f;
            for (var i = from; i < to; i++) max = Math.Max(max, Math.Clamp(levels[i], 0, 1));
            peaks[b] = max;
            peak = Math.Max(peak, max);
        }
        // Uma gravação baixa ainda aparece com altura (a onda mostra o desenho da fala, não o volume absoluto).
        var scale = peak is > 0.05f and < 0.9f ? 0.9 / peak : 1;
        var result = new byte[bars];
        for (var b = 0; b < bars; b++) result[b] = (byte)Math.Min(255, Math.Round(peaks[b] * scale * 255));
        return result;
    }
}
