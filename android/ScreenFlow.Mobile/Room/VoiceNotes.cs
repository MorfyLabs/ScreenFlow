using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;

namespace ScreenFlow.Infrastructure.Room;

/// <summary>Uma mensagem de voz gravada, pronta para mandar.</summary>
public sealed record RecordedVoiceNote(byte[] Data, int DurationMs, byte[] Waveform);

/// <summary>
/// (1.5.0) Grava uma mensagem de voz do microfone escolhido para a voz (o mesmo das Configurações), com o mesmo
/// tratamento da voz da sala (ganho manual, ganho automático, compressor e limitador) e em Opus a 24 kbps. Guarda só os
/// quadros Opus (um minuto fica em ~190 KB); para sozinho nos 5 minutos.
/// </summary>
public sealed class VoiceNoteRecorder : IDisposable
{
    private readonly object _gate = new();
    private readonly IVoiceInput _input;
    private readonly VoiceProcessor _processor = new(VoiceFormat.SampleRate);
    private readonly VoiceEncoder _encoder;
    private readonly VoiceNoteBuilder _builder = new();
    private readonly float[] _work = new float[VoiceFormat.FrameSamples];
    private bool _paused;
    private bool _stopped;
    private bool _limitRaised;
    private bool _disposed;

    /// <summary>Grava de outra entrada (o autoteste usa um tom).</summary>
    public VoiceNoteRecorder(IVoiceInput input, double manualGainDb = 0, bool autoGain = true)
    {
        _input = input;
        try { _encoder = new VoiceEncoder(VoiceNote.BitrateKbps, packetLossPercent: 0); }
        catch
        {
            input.Dispose();
            throw;
        }
        _processor.ManualGainDb = manualGainDb;
        _processor.AutoGain = autoGain;
        _input.FrameReady += OnFrame;
    }

    public string Description => _input.Description;

    public int DurationMs
    {
        get { lock (_gate) return _builder.DurationMs; }
    }

    /// <summary>O volume de agora, de 0 a 1.</summary>
    public float Level
    {
        get { lock (_gate) return _builder.LastLevel; }
    }

    /// <summary>Pausado: os quadros do microfone são ignorados até continuar.</summary>
    public bool Paused
    {
        get { lock (_gate) return _paused; }
        set { lock (_gate) _paused = value; }
    }

    /// <summary>Chegou nos 5 minutos e parou de gravar (chamado uma vez, na thread do microfone).</summary>
    public event Action? LimitReached;

    /// <summary>As alturas dos últimos quadros (de 0 a 1), para a onda ao vivo, e quantos quadros a gravação tem.</summary>
    public float[] RecentLevels(int count, out int frames)
    {
        lock (_gate)
        {
            frames = _builder.Frames;
            return _builder.RecentLevels(count);
        }
    }

    public void Start() => _input.Start();

    private void OnFrame(float[] input)
    {
        var limit = false;
        lock (_gate)
        {
            if (_disposed || _stopped || _paused) return;
            var count = Math.Min(input.Length, _work.Length);
            input.AsSpan(0, count).CopyTo(_work);
            var frame = _work.AsSpan(0, count);
            _processor.ApplyManualGain(frame);
            _processor.Process(frame, speech: VoiceGate.RmsDb(frame) > -48);
            byte[]? data;
            try { data = _encoder.Encode(frame); }
            catch (Exception exception)
            {
                Log.Debug($"Quadro da mensagem de voz descartado: {exception.Message}");
                return;
            }
            if (data is { Length: > 0 }) _builder.Add(data, frame);
            if (_builder.IsFull && !_limitRaised)
            {
                _limitRaised = true;
                _stopped = true;
                limit = true;
            }
        }
        if (limit) LimitReached?.Invoke();
    }

    /// <summary>Para de gravar, fecha o microfone e devolve a mensagem (null se ficou curta demais para mandar).</summary>
    public RecordedVoiceNote? Finish()
    {
        RecordedVoiceNote? result = null;
        lock (_gate)
        {
            _stopped = true;
            if (!_disposed && _builder.DurationMs >= VoiceNote.MinDurationMs)
                result = new RecordedVoiceNote(_builder.Build(), _builder.DurationMs, _builder.Waveform());
        }
        Dispose();
        return result;
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
        }
        _input.FrameReady -= OnFrame;
        try { _input.Dispose(); }
        catch (Exception exception) { Log.Debug($"Microfone da mensagem de voz: {exception.Message}"); }
        lock (_gate) _encoder.Dispose();
    }
}

/// <summary>(1.5.0) Abre uma mensagem de voz para tocar.</summary>
public static class VoiceNoteAudio
{
    /// <summary>
    /// A mensagem inteira em mono, 48 kHz (5 minutos = ~58 MB; chame fora da thread da interface e solte quando parar de
    /// tocar). Um quadro que não decodifica vira silêncio.
    /// </summary>
    public static float[] Decode(VoiceNote note)
    {
        using var decoder = new VoiceDecoder();
        var output = new float[note.Packets.Count * VoiceFormat.FrameSamples];
        var offset = 0;
        foreach (var packet in note.Packets)
        {
            var stereo = decoder.Decode(packet.Span);
            var frames = Math.Min(stereo.Length / 2, output.Length - offset);
            if (frames <= 0)
            {
                offset = Math.Min(output.Length, offset + VoiceFormat.FrameSamples);
                continue;
            }
            for (var i = 0; i < frames; i++) output[offset + i] = stereo[i * 2];
            offset += frames;
        }
        return offset == output.Length ? output : output[..offset];
    }
}
