using System.Diagnostics;
using Concentus;
using Concentus.Enums;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Infrastructure.Media;

namespace ScreenFlow.Infrastructure.Room;

/// <summary>Formato da voz da rede: 48 kHz, mono, quadros de 20 ms.</summary>
public static class VoiceFormat
{
    public const int SampleRate = 48_000;
    public const int FrameMs = 20;
    public const int FrameSamples = SampleRate * FrameMs / 1000;
    public const int BitrateKbps = 32;
}

/// <summary>De onde vem a voz: o microfone ou, no autoteste, um tom.</summary>
public interface IVoiceInput : IDisposable
{
    string Description { get; }

    /// <summary>Um quadro de <see cref="VoiceFormat.FrameSamples"/> amostras mono. O array é reaproveitado.</summary>
    event Action<float[]>? FrameReady;

    void Start();
}

/// <summary>Voz de teste: "fala" (um tom com vibrato) por um tempo e fica em silêncio, em ciclo. Usada no autoteste.</summary>
/// <param name="amplitude">O pico do tom: 0,25 é uma voz normal; 0,02 imita um microfone bem baixo (−37 dBFS).</param>
public sealed class ToneVoiceInput(double amplitude = 0.25) : IVoiceInput
{
    private readonly CancellationTokenSource _stop = new();
    private readonly float[] _frame = new float[VoiceFormat.FrameSamples];
    private Thread? _thread;

    public string Description => amplitude < 0.1 ? "voz de teste (tom baixo)" : "voz de teste (tom)";
    public long FramesProduced { get; private set; }

    public event Action<float[]>? FrameReady;

    public void Start()
    {
        _thread = new Thread(Run) { IsBackground = true, Name = "ScreenFlow voz de teste" };
        _thread.Start();
    }

    private void Run()
    {
        var clock = Stopwatch.StartNew();
        long position = 0;
        var frames = 0L;
        while (!_stop.IsCancellationRequested)
        {
            var talking = position / VoiceFormat.SampleRate % 3 != 2; // 2 s falando, 1 s quieto
            for (var i = 0; i < _frame.Length; i++)
            {
                var t = (position + i) / (double)VoiceFormat.SampleRate;
                _frame[i] = talking ? (float)(amplitude * Math.Sin(2 * Math.PI * (220 + 30 * Math.Sin(2 * Math.PI * 5 * t)) * t)) : 0f;
            }
            position += _frame.Length;
            FrameReady?.Invoke(_frame);
            FramesProduced++;
            frames++;
            var wait = frames * VoiceFormat.FrameMs - clock.ElapsedMilliseconds;
            if (wait > 0) _stop.Token.WaitHandle.WaitOne((int)wait);
        }
    }

    public void Dispose()
    {
        _stop.Cancel();
        _thread?.Join(1000);
    }
}

/// <summary>Opus para voz (Concentus, modo "voip", mono, 20 ms, VBR).</summary>
internal sealed class VoiceEncoder : IDisposable
{
    private readonly IOpusEncoder _encoder;
    private readonly byte[] _packet = new byte[1500];

    /// <param name="packetLossPercent">A perda que o Opus espera (gasta bits para disfarçar); 0 numa mensagem gravada.</param>
    public VoiceEncoder(int bitrateKbps = VoiceFormat.BitrateKbps, int packetLossPercent = 8)
    {
        _encoder = OpusCodecFactory.CreateEncoder(VoiceFormat.SampleRate, 1, OpusApplication.OPUS_APPLICATION_VOIP);
        _encoder.Bitrate = bitrateKbps * 1000;
        _encoder.UseVBR = true;
        _encoder.PacketLossPercent = Math.Clamp(packetLossPercent, 0, 100);
        _encoder.Complexity = 5;
    }

    public byte[]? Encode(ReadOnlySpan<float> mono)
    {
        if (mono.Length < VoiceFormat.FrameSamples) return null;
        var length = _encoder.Encode(mono[..VoiceFormat.FrameSamples], VoiceFormat.FrameSamples, _packet, _packet.Length);
        return length > 0 ? _packet.AsSpan(0, length).ToArray() : null;
    }

    public void Dispose() => _encoder.Dispose();
}

/// <summary>Decoder Opus de uma pessoa. Entrega estéreo intercalado (a voz mono vai igual nos dois lados).</summary>
internal sealed class VoiceDecoder : IDisposable
{
    private const int MaxSamples = VoiceFormat.SampleRate * 120 / 1000; // o maior quadro que o Opus permite
    private readonly IOpusDecoder _decoder = OpusCodecFactory.CreateDecoder(VoiceFormat.SampleRate, 1);
    private readonly float[] _mono = new float[MaxSamples];
    private readonly float[] _output = new float[MaxSamples * 2];

    /// <summary>Esquece o estado do Opus (a voz recomeçou do zero do outro lado).</summary>
    public void Reset() => _decoder.ResetState();

    /// <summary>Decodifica um quadro e devolve as amostras estéreo (válidas até a próxima chamada; podem ser ajustadas no lugar).</summary>
    public Span<float> Decode(ReadOnlySpan<byte> data)
    {
        if (data.IsEmpty) return default;
        int samples;
        try { samples = _decoder.Decode(data, _mono, MaxSamples); }
        catch (Exception exception)
        {
            // Quadro corrompido ou malicioso: vira silêncio, nunca derruba a voz.
            Log.Debug($"Quadro de voz não abriu: {exception.Message}");
            return default;
        }
        for (var i = 0; i < samples; i++) _output[i * 2] = _output[i * 2 + 1] = _mono[i];
        return _output.AsSpan(0, Math.Max(0, samples) * 2);
    }

    public void Dispose() => _decoder.Dispose();
}

/// <summary>Sons curtos da voz (como os do Discord): alguém entrou, saiu, microfone mudo ou ligado.</summary>
public enum VoiceCue { Join, Leave, Mute, Unmute }

/// <summary>
/// Saída da voz: cada pessoa tem um buffer de jitter, todos são mixados e tocam por uma saída só do aparelho. Os avisos
/// não passam pelo "ensurdecer"; no fim, um limitador impede o estouro quando várias pessoas falam alto juntas.
/// </summary>
internal sealed class VoiceOutput : IDisposable
{
    private readonly object _gate = new();
    private readonly List<JitterBuffer> _voices = [];
    private readonly List<CueTone> _cues = [];
    private readonly PeakLimiter _limiter = new(VoiceFormat.SampleRate, 0.97f, releaseMs: 80, channels: AudioProfile.Channels);
    private readonly IDisposable _device;
    private float[] _scratch = [];
    private volatile float _level = 1f;
    private volatile bool _deafened;
    private float _voiceGain = 1f;

    public VoiceOutput(float volume, Func<AudioRead, IDisposable> open)
    {
        Volume = volume;
        _device = open(Read);
    }

    public float Volume
    {
        get => _level;
        set => _level = Math.Clamp(value, 0f, 1.5f);
    }

    public bool Deafened
    {
        get => _deafened;
        set => _deafened = value;
    }

    public long LimiterEngaged => _limiter.Engaged;

    public JitterBuffer AddStream()
    {
        // Voz em quadros de 20 ms: começa em 40 ms e só cresce se a voz de alguém falhar no meio da fala.
        var buffer = new JitterBuffer(40, 240, talkspurts: true);
        lock (_gate) _voices.Add(buffer);
        return buffer;
    }

    public void RemoveStream(JitterBuffer buffer)
    {
        lock (_gate) _voices.Remove(buffer);
    }

    public void Play(VoiceCue cue)
    {
        lock (_gate) _cues.Add(new CueTone(cue));
    }

    internal int Read(float[] buffer, int offset, int count)
    {
        Array.Clear(buffer, offset, count);
        lock (_gate)
        {
            if (_scratch.Length < count) _scratch = new float[count];
            foreach (var voice in _voices)
            {
                voice.Read(_scratch, 0, count);
                for (var i = 0; i < count; i++) buffer[offset + i] += _scratch[i];
            }
            // Ensurdecer desce em rampa, sem estalo.
            var from = _voiceGain;
            var to = _deafened ? 0f : 1f;
            for (var i = 0; i < count; i++) buffer[offset + i] *= from + (to - from) * (i / 2) / Math.Max(1, count / 2);
            _voiceGain = to;
            for (var c = _cues.Count - 1; c >= 0; c--)
            {
                var read = _cues[c].Read(_scratch, count);
                for (var i = 0; i < read; i++) buffer[offset + i] += _scratch[i];
                if (read < count) _cues.RemoveAt(c);
            }
            var level = _level;
            for (var i = 0; i < count; i++) buffer[offset + i] *= level;
            _limiter.Process(buffer.AsSpan(offset, count));
        }
        return count;
    }

    public void Dispose() => _device.Dispose();
}

/// <summary>Um aviso curto de duas notas.</summary>
internal sealed class CueTone
{
    private readonly float[] _samples;
    private int _position;

    public CueTone(VoiceCue cue)
    {
        (double Hz, int Ms)[] notes = cue switch
        {
            VoiceCue.Join => [(587.33, 85), (880.00, 140)],
            VoiceCue.Leave => [(880.00, 85), (587.33, 140)],
            VoiceCue.Mute => [(523.25, 70), (392.00, 90)],
            _ => [(392.00, 70), (523.25, 90)],
        };
        var amplitude = cue is VoiceCue.Mute or VoiceCue.Unmute ? 0.12 : 0.16;
        var total = notes.Sum(n => n.Ms) * VoiceFormat.SampleRate / 1000;
        _samples = new float[total * 2];
        var offset = 0;
        foreach (var (hz, ms) in notes)
        {
            var count = ms * VoiceFormat.SampleRate / 1000;
            for (var i = 0; i < count; i++)
            {
                var t = i / (double)VoiceFormat.SampleRate;
                var attack = Math.Min(1, i / (VoiceFormat.SampleRate * 0.006));
                var release = Math.Min(1, (count - i) / (VoiceFormat.SampleRate * 0.03));
                var tone = Math.Sin(2 * Math.PI * hz * t) + 0.25 * Math.Sin(4 * Math.PI * hz * t);
                var value = (float)(tone * amplitude * attack * release);
                _samples[(offset + i) * 2] = value;
                _samples[(offset + i) * 2 + 1] = value;
            }
            offset += count;
        }
    }

    public int Read(float[] buffer, int count)
    {
        var n = Math.Min(count, _samples.Length - _position);
        if (n <= 0) return 0;
        Array.Copy(_samples, _position, buffer, 0, n);
        _position += n;
        return n;
    }
}
