using Concentus;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Protocol;

namespace ScreenFlow.Infrastructure.Media;

/// <summary>
/// Som da transmissão: Opus (Concentus) para um buffer de atraso adaptativo que a saída do aparelho puxa. O som muito
/// atrasado em relação ao vídeo é descartado; na festa de música a redundância cobre perdas isoladas.
/// </summary>
public sealed class AudioPlayer : IDisposable
{
    private readonly object _gate = new();
    private readonly IOpusDecoder _decoder = OpusCodecFactory.CreateDecoder(AudioProfile.SampleRate, AudioProfile.Channels);
    private readonly float[] _pcm = new float[AudioProfile.SampleRate * 120 / 1000 * AudioProfile.Channels];
    private readonly JitterBuffer _buffer;
    private readonly IDisposable? _output;
    private uint? _lastSequence;
    private bool _disposed;

    public AudioPlayer(float volume, AudioProfile profile, bool outputEnabled = true)
    {
        Profile = profile;
        _buffer = new JitterBuffer(profile.PlaybackMinMs, profile.PlaybackMaxTargetMs) { Volume = Math.Clamp(volume, 0f, 1f) };
        if (outputEnabled) _output = AudioDevices.OpenStreamOutput?.Invoke(_buffer.Read);
    }

    public event Action<string>? Notice;
    public AudioProfile Profile { get; }
    public AudioMeter Meter { get; } = new();
    public long PacketsDecoded { get; private set; }
    public long PacketsRecovered { get; private set; }
    public long Underruns => _buffer.Underruns;
    public TimeSpan Buffered => _output is null ? TimeSpan.Zero : _buffer.Buffered;

    public float Volume
    {
        get => _buffer.Volume;
        set => _buffer.Volume = Math.Clamp(value, 0f, 1f);
    }

    public void Play(ReadOnlySpan<byte> data, double lagMs)
    {
        if (lagMs > 80) return;
        lock (_gate) Decode(data);
    }

    public void NewStream()
    {
        lock (_gate)
        {
            _lastSequence = null;
            _decoder.ResetState();
            _buffer.Clear();
        }
    }

    public void PlayPair(uint sequence, ReadOnlySpan<byte> payload)
    {
        if (!AudioPair.TryUnpack(payload, out var current, out var previous)) return;
        lock (_gate)
        {
            switch (AudioSequence.Classify(_lastSequence, sequence, !previous.IsEmpty))
            {
                case AudioFrameAction.Drop:
                    return;
                case AudioFrameAction.RecoverPrevious:
                    Decode(previous);
                    PacketsRecovered++;
                    break;
                case AudioFrameAction.Restart:
                    _decoder.ResetState();
                    break;
            }
            _lastSequence = sequence;
            Decode(current);
        }
    }

    private void Decode(ReadOnlySpan<byte> data)
    {
        if (data.IsEmpty || _disposed) return;
        int samples;
        try { samples = _decoder.Decode(data, _pcm, _pcm.Length / AudioProfile.Channels); }
        catch (Exception exception)
        {
            if (PacketsDecoded == 0) Notice?.Invoke($"O som não abriu: {exception.Message}");
            Log.Debug($"Áudio: {exception.Message}");
            return;
        }
        if (samples <= 0) return;
        var span = _pcm.AsSpan(0, samples * AudioProfile.Channels);
        Meter.AddInterleaved(span);
        PacketsDecoded++;
        if (_output is not null) _buffer.Write(span);
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
        }
        _output?.Dispose();
        lock (_gate) _decoder.Dispose();
    }
}
