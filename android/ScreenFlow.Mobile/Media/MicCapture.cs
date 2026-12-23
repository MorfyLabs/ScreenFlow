namespace ScreenFlow.Infrastructure.Media;

/// <summary>
/// Entrega a voz do microfone no formato que a rede e o PC esperam (48 kHz, mono, quadros de 960 amostras = 20 ms), seja
/// qual for o que o aparelho realmente entregou. Alguns celulares aceitam "48 kHz mono" ao abrir o AudioRecord mas
/// entregam outra taxa (ou canais intercalados); tocado como 48 kHz, isso vira voz em câmera lenta e distorcida.
/// Por isso o ritmo é medido pelo relógio (amostras recebidas / tempo real) e corrigido:
/// - o dobro do esperado em "mono" = o aparelho entregou estéreo intercalado (lido como mono, a voz fica o dobro mais
///   longa e uma oitava abaixo: a câmera lenta distorcida); passa a tratar como estéreo e mistura para mono;
/// - qualquer outra taxa padrão (44,1 kHz, 16 kHz...) é reamostrada para 48 kHz.
/// </summary>
public sealed class MicCapture
{
    public const int OutputRate = 48_000;
    public const int FrameSamples = OutputRate * 20 / 1000;
    /// <summary>Primeira medição: um segundo de captura (menos que isso, uma leitura atrasada engana a conta).</summary>
    public const long FirstCheckUs = 1_000_000;
    /// <summary>Segurar o começo (mensagem de voz) no máximo isso se a medição não fechar.</summary>
    public const long MaxHoldUs = 3_500_000;
    /// <summary>Quantas medições seguidas precisam concordar para trocar a taxa ou os canais.</summary>
    public const int AgreeingChecks = 2;
    private static readonly int[] Standard = [8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 96_000];

    private int _channels;
    private readonly int _reportedChannels;
    private readonly int _reportedRate;
    private readonly Action<float[]> _frameReady;
    private readonly float[] _out = new float[FrameSamples];
    private float[] _pending = new float[4096];
    private int _pendingCount;
    private double _position;
    private int _outFill;
    private long _startUs = -1;
    private long _inputSamples;
    private long _nextCheckUs = FirstCheckUs;
    private readonly long _holdUs;
    private bool _decided;
    private (int Channels, int Rate)? _candidate;
    private int _candidateVotes;
    private float[]? _held;
    private int _heldCount;

    /// <param name="holdFirstMs">
    /// Maior que 0: segura o começo até o ritmo ser decidido (no máximo <see cref="MaxHoldUs"/>; nada se perde, só atrasa), e
    /// uma mensagem de voz sai certa desde o 1º quadro. 0 (voz ao vivo): o começo sai com o ritmo informado.
    /// </param>
    public MicCapture(int reportedRate, int reportedChannels, Action<float[]> frameReady, int holdFirstMs = 0)
    {
        _holdUs = holdFirstMs * 1000L;
        _reportedRate = reportedRate > 0 ? reportedRate : OutputRate;
        _reportedChannels = _channels = Math.Max(1, reportedChannels);
        _frameReady = frameReady;
        InputRate = _reportedRate;
    }

    /// <summary>A taxa que está valendo para o que chega (a informada até medir, depois a medida).</summary>
    public int InputRate { get; private set; }

    /// <summary>Quantos canais intercalados estão chegando de fato (pode ser mais que os informados).</summary>
    public int InputChannels => _channels;

    /// <summary>A taxa medida pelo relógio (0 até a primeira medição).</summary>
    public double MeasuredRate { get; private set; }

    /// <summary>Quadros de 20 ms entregues.</summary>
    public long FramesDelivered { get; private set; }

    /// <param name="interleaved">As amostras como vieram (<see cref="InputChannels"/> canais intercalados).</param>
    /// <param name="nowUs">Relógio de mídia (µs) do fim da leitura.</param>
    public void Push(ReadOnlySpan<float> interleaved, long nowUs)
    {
        if (interleaved.IsEmpty) return;
        if (_startUs < 0) _startUs = nowUs - interleaved.Length * 1_000_000L / (_reportedRate * (long)_reportedChannels);
        _inputSamples += interleaved.Length;
        var elapsed = nowUs - _startUs;
        if (elapsed >= _nextCheckUs)
        {
            _nextCheckUs = elapsed + 1_000_000;
            Check(_inputSamples * 1_000_000.0 / elapsed);
        }
        if (!_decided && _holdUs > 0 && elapsed < MaxHoldUs)
        {
            Hold(interleaved);
            return;
        }
        if (_held is { } held)
        {
            _held = null;
            Ingest(held.AsSpan(0, _heldCount));
        }
        Ingest(interleaved);
    }

    private void Hold(ReadOnlySpan<float> interleaved)
    {
        _held ??= new float[Math.Max(4096, interleaved.Length * 8)];
        if (_held.Length - _heldCount < interleaved.Length) Array.Resize(ref _held, Math.Max(_held.Length * 2, _heldCount + interleaved.Length));
        interleaved.CopyTo(_held.AsSpan(_heldCount));
        _heldCount += interleaved.Length;
    }

    /// <summary>
    /// Decide o ritmo a partir das amostras recebidas por segundo (de todos os canais). Sem mudança, vale na hora; uma mudança
    /// só vale quando duas medições seguidas apontam o mesmo (uma leitura atrasada não troca nada), e dá para voltar atrás.
    /// </summary>
    private void Check(double samplesPerSecond)
    {
        var ratio = samplesPerSecond / (_reportedRate * (double)_reportedChannels);
        var times = (int)Math.Round(ratio);
        (int Channels, int Rate) found;
        if (_reportedChannels == 1 && times is >= 2 and <= 4 && Math.Abs(ratio / times - 1) < 0.10)
        {
            found = (times, _reportedRate);          // estéreo (ou mais) intercalado entregue como se fosse mono
            MeasuredRate = samplesPerSecond / times;
        }
        else
        {
            MeasuredRate = samplesPerSecond / _reportedChannels;
            found = (_reportedChannels, Snap(MeasuredRate, _reportedRate));
        }
        var current = (_channels, InputRate);
        if (found == current) { _candidate = null; _candidateVotes = 0; _decided = true; return; }
        if (_candidate == found) _candidateVotes++;
        else { _candidate = found; _candidateVotes = 1; }
        if (_candidateVotes < AgreeingChecks) return;
        (_channels, InputRate) = found;
        _pendingCount = 0;   // o que sobrou no rascunho está no ritmo antigo
        _position = 0;
        _candidate = null;
        _candidateVotes = 0;
        _decided = true;
    }

    /// <summary>A taxa padrão mais perto da medida (até 10% de diferença); senão fica a informada.</summary>
    public static int Snap(double measured, int reported)
    {
        var best = reported;
        var bestError = double.MaxValue;
        foreach (var rate in Standard)
        {
            var error = Math.Abs(measured / rate - 1);
            if (error < bestError) { best = rate; bestError = error; }
        }
        return bestError < 0.10 ? best : reported;
    }

    private void Ingest(ReadOnlySpan<float> interleaved)
    {
        var frames = interleaved.Length / _channels;
        if (_pending.Length - _pendingCount < frames) Array.Resize(ref _pending, Math.Max(_pending.Length * 2, _pendingCount + frames));
        for (var i = 0; i < frames; i++)
        {
            var sum = 0f;
            for (var c = 0; c < _channels; c++) sum += interleaved[i * _channels + c];
            _pending[_pendingCount++] = sum / _channels;
        }
        Drain();
    }

    private void Drain()
    {
        var step = InputRate / (double)OutputRate; // amostras de entrada por amostra de saída
        if (InputRate == OutputRate)
        {
            for (var i = 0; i < _pendingCount; i++) Emit(_pending[i]);
            _pendingCount = 0;
            _position = 0;
            return;
        }
        while (_position + 1 < _pendingCount)
        {
            var index = (int)_position;
            var fraction = (float)(_position - index);
            Emit(_pending[index] + (_pending[index + 1] - _pending[index]) * fraction);
            _position += step;
        }
        var used = Math.Min(_pendingCount, (int)_position);
        if (used > 0)
        {
            Array.Copy(_pending, used, _pending, 0, _pendingCount - used);
            _pendingCount -= used;
            _position -= used;
        }
    }

    private void Emit(float sample)
    {
        _out[_outFill++] = sample;
        if (_outFill < _out.Length) return;
        _outFill = 0;
        FramesDelivered++;
        _frameReady(_out);
    }
}
