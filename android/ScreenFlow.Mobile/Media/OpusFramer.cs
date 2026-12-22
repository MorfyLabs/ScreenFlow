using Concentus;
using Concentus.Enums;
using ScreenFlow.Core.Media;

namespace ScreenFlow.Infrastructure.Media;

/// <summary>Opus da transmissão (Concentus), estéreo de 48 kHz. Um quadro entra, um pacote sai, sem fila.</summary>
public sealed class StreamOpusEncoder : IDisposable
{
    private readonly IOpusEncoder _encoder;
    private readonly byte[] _packet = new byte[4000];

    public StreamOpusEncoder(AudioProfile profile)
    {
        FrameSamples = profile.FrameSamples;
        _encoder = OpusCodecFactory.CreateEncoder(AudioProfile.SampleRate, AudioProfile.Channels,
            profile.Music ? OpusApplication.OPUS_APPLICATION_AUDIO : OpusApplication.OPUS_APPLICATION_RESTRICTED_LOWDELAY);
        _encoder.Bitrate = profile.BitrateKbps * 1000;
        _encoder.UseVBR = profile.Music;
        _encoder.UseConstrainedVBR = profile.Music;
        // O Concentus é C# puro: complexidade média mantém a CPU do celular folgada.
        _encoder.Complexity = 5;
    }

    public int FrameSamples { get; }

    public byte[]? Encode(ReadOnlySpan<float> interleaved)
    {
        var length = _encoder.Encode(interleaved, FrameSamples, _packet, _packet.Length);
        return length > 0 ? _packet.AsSpan(0, length).ToArray() : null;
    }

    public void Dispose() => _encoder.Dispose();
}

/// <summary>Junta o som capturado em quadros do tamanho do perfil e codifica cada um.</summary>
public sealed class OpusFramer : IDisposable
{
    private readonly StreamOpusEncoder _encoder;
    private readonly AudioMeter _meter;
    private readonly float[] _frame;
    private int _fill;
    private long _frameStartUs;

    public OpusFramer(AudioProfile profile, AudioMeter meter)
    {
        _encoder = new StreamOpusEncoder(profile);
        _meter = meter;
        _frame = new float[_encoder.FrameSamples * AudioProfile.Channels];
    }

    public bool Paused { get; set; }

    public event Action<AudioPacket>? PacketReady;

    /// <param name="startUs">Instante (relógio de mídia) da primeira amostra do bloco.</param>
    public void Push(ReadOnlySpan<float> interleaved, long startUs)
    {
        _meter.AddInterleaved(interleaved);
        if (Paused)
        {
            _fill = 0;
            return;
        }
        var offset = 0;
        while (offset < interleaved.Length)
        {
            if (_fill == 0) _frameStartUs = startUs + offset / AudioProfile.Channels * 1_000_000L / AudioProfile.SampleRate;
            var take = Math.Min(_frame.Length - _fill, interleaved.Length - offset);
            interleaved.Slice(offset, take).CopyTo(_frame.AsSpan(_fill));
            _fill += take;
            offset += take;
            if (_fill < _frame.Length) break;
            _fill = 0;
            var data = _encoder.Encode(_frame);
            if (data is not null) PacketReady?.Invoke(new AudioPacket(data, _frameStartUs));
        }
    }

    public void Dispose() => _encoder.Dispose();
}
