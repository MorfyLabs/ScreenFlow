namespace ScreenFlow.Core.Media;

/// <summary>
/// Jitter de chegada como na RFC 3550 (seção 6.4.1): para cada pacote, D = (chegada − chegada anterior) − (timestamp −
/// timestamp anterior), e J += (|D| − J) / 16. O relógio do host e o do viewer andam em ritmos quase iguais, então o
/// deslocamento entre eles some na diferença. Usa pacotes que o host manda sem ritmo próprio (áudio, a cada 10 ou 20 ms);
/// sem áudio, o primeiro pacote de cada frame de vídeo.
/// </summary>
public sealed class JitterEstimator
{
    /// <summary>Uma diferença acima disso é reinício do stream ou salto de relógio, não jitter: reinicia a referência.</summary>
    private const long ResetAboveUs = 1_000_000;

    private double _jitterUs;
    private long _lastArrivalUs;
    private long _lastTimestampUs;
    private bool _hasLast;

    /// <summary>Jitter atual em milissegundos (leitura de outra thread é segura: o double é atômico em 64 bits).</summary>
    public double JitterMs => Volatile.Read(ref _jitterUs) / 1000.0;

    /// <summary>Acrescenta um pacote. Chamar sempre da mesma thread (a do recebimento).</summary>
    /// <param name="arrivalUs">Chegada no relógio local, em microssegundos.</param>
    /// <param name="timestampUs">Timestamp de captura que o host pôs no cabeçalho, em microssegundos.</param>
    public void Add(long arrivalUs, long timestampUs)
    {
        if (!_hasLast)
        {
            (_lastArrivalUs, _lastTimestampUs, _hasLast) = (arrivalUs, timestampUs, true);
            return;
        }
        var transitDelta = (arrivalUs - _lastArrivalUs) - (timestampUs - _lastTimestampUs);
        (_lastArrivalUs, _lastTimestampUs) = (arrivalUs, timestampUs);
        var magnitude = Math.Abs(transitDelta);
        if (magnitude > ResetAboveUs) return;
        Volatile.Write(ref _jitterUs, _jitterUs + (magnitude - _jitterUs) / 16.0);
    }
}
