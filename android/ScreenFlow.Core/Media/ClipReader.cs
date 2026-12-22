namespace ScreenFlow.Core.Media;

/// <summary>
/// (1.5.0) Lê um trecho de áudio na memória (mensagem de voz, som de figurinha) para tocar: pausar, continuar, pular,
/// mudar a velocidade (sem mudar o tom, <see cref="TimeStretcher"/>) e parar. A saída é sempre estéreo intercalada.
/// Seguro para chamar de qualquer thread.
/// <para>
/// O fim é avisado na mesma leitura em que o trecho acaba (quando a leitura devolve menos do que foi pedido). O mixer do
/// NAudio tira do mix, sem ler de novo, todo som que devolve menos do que ele pediu; antes, o fim só era avisado numa
/// leitura seguinte que devolvesse zero, que nunca acontecia: a mensagem de voz em 1× e o som das figurinhas ficavam
/// "tocando" para sempre na interface.
/// </para>
/// </summary>
public sealed class ClipReader
{
    public const int Channels = 2;

    /// <summary>Quantos quadros dura a rampa de volta depois de um pulo ou de mudar a velocidade (5 ms a 48 kHz).</summary>
    private const int FadeFrames = 240;

    private readonly object _gate = new();
    private readonly float[] _source;
    private readonly int _sourceChannels;
    private readonly int _sampleRate;
    private readonly TimeStretcher _stretcher;
    private float[] _scratch = [];
    private int _position; // em quadros (amostra por canal)
    private double _speed;
    private bool _paused;
    private bool _stopped;
    private bool _finished;
    private bool _endedRaised;
    private float _fade = 1f;

    /// <param name="samples">48 kHz (<paramref name="sampleRate"/>); estéreo intercalado ou mono.</param>
    /// <param name="channels">2 = estéreo intercalado; 1 = mono (sai igual nos dois lados).</param>
    public ClipReader(float[] samples, int channels, int sampleRate, double speed, TimeSpan start)
    {
        if (channels is not (1 or Channels)) throw new ArgumentOutOfRangeException(nameof(channels));
        _source = samples;
        _sourceChannels = channels;
        _sampleRate = sampleRate;
        _stretcher = new TimeStretcher(sampleRate, channels);
        _speed = TimeStretcher.CleanSpeed(speed);
        _position = Math.Clamp((int)(start.TotalSeconds * sampleRate), 0, Frames);
    }

    private int Frames => _source.Length / _sourceChannels;

    public TimeSpan Duration => TimeSpan.FromSeconds(Frames / (double)_sampleRate);

    public TimeSpan Position
    {
        get { lock (_gate) return TimeSpan.FromSeconds(_position / (double)_sampleRate); }
    }

    public bool Paused
    {
        get { lock (_gate) return _paused; }
        set { lock (_gate) _paused = value; }
    }

    /// <summary>Chegou ao fim (ou começou nele) ou foi parado: não toca mais nada. O aviso de fim sai na primeira leitura.</summary>
    public bool IsFinished
    {
        get { lock (_gate) return _stopped || _finished || _position >= Frames; }
    }

    /// <summary>Velocidade (0,5 a 2), sem mudar o tom.</summary>
    public double Speed
    {
        get { lock (_gate) return _speed; }
        set
        {
            lock (_gate)
            {
                _speed = TimeStretcher.CleanSpeed(value);
                _stretcher.Reset();
                _fade = 0f;
            }
        }
    }

    public void Seek(TimeSpan position)
    {
        lock (_gate)
        {
            _position = Math.Clamp((int)(position.TotalSeconds * _sampleRate), 0, Frames);
            _stretcher.Reset();
            _fade = 0f; // volta em rampa no ponto novo (sem estalo)
        }
    }

    public void Stop()
    {
        lock (_gate) _stopped = true;
    }

    /// <summary>
    /// Enche <paramref name="output"/> (estéreo intercalado). Devolve quantas amostras escreveu: menos que o pedido só
    /// quando o trecho acabou (ou foi parado), e aí <paramref name="ended"/> vem true, uma única vez. Pausado, devolve
    /// silêncio do tamanho pedido (continua no mix).
    /// </summary>
    public int Read(Span<float> output, out bool ended)
    {
        lock (_gate)
        {
            var done = _stopped || _finished;
            if (_paused && !done)
            {
                output.Clear();
                ended = false;
                return output.Length;
            }
            var produced = 0;
            if (!done)
            {
                var whole = output[..(output.Length - output.Length % Channels)];
                var written = _sourceChannels == Channels ? ReadStereo(whole) : ReadMono(whole);
                // Rampa curta depois de um pulo ou de mudar a velocidade.
                for (var f = 0; f < written && _fade < 1f; f++)
                {
                    _fade = Math.Min(1f, _fade + 1f / FadeFrames);
                    for (var c = 0; c < Channels; c++) whole[f * Channels + c] *= _fade;
                }
                produced = written * Channels;
                if (produced == whole.Length && whole.Length < output.Length)
                {
                    // Um pedido com número ímpar de amostras: completa com silêncio para não parecer o fim.
                    output[whole.Length..].Clear();
                    produced = output.Length;
                }
            }
            if (produced < output.Length) _finished = true;
            ended = (_finished || _stopped) && !_endedRaised;
            if (ended) _endedRaised = true;
            return produced;
        }
    }

    private int ReadStereo(Span<float> output)
    {
        if (Math.Abs(_speed - 1) >= 0.001) return _stretcher.Process(_source, ref _position, output, _speed);
        var floats = Math.Min(output.Length, (Frames - _position) * Channels);
        _source.AsSpan(_position * Channels, floats).CopyTo(output);
        var written = floats / Channels;
        _position += written;
        return written;
    }

    /// <summary>Mono (a mensagem de voz): lê um lado só e copia para os dois.</summary>
    private int ReadMono(Span<float> output)
    {
        var frames = output.Length / Channels;
        if (_scratch.Length < frames) _scratch = new float[frames];
        var mono = _scratch.AsSpan(0, frames);
        int written;
        if (Math.Abs(_speed - 1) >= 0.001) written = _stretcher.Process(_source, ref _position, mono, _speed);
        else
        {
            written = Math.Max(0, Math.Min(frames, Frames - _position));
            _source.AsSpan(_position, written).CopyTo(mono);
            _position += written;
        }
        for (var f = 0; f < written; f++) output[f * Channels] = output[f * Channels + 1] = mono[f];
        return written;
    }
}
