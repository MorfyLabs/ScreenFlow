namespace ScreenFlow.Core.Protocol;

/// <summary>
/// Orçamento de retransmissão de um viewer (balde de fichas). Cada NACK custa o tamanho dos pacotes que pede de volta; o
/// balde enche a uma fração do bitrate do stream (25% por padrão) e guarda meio segundo de saldo. O que passa do saldo é
/// descartado. Sem isso, um viewer com a rede ruim (ou mal-intencionado) que manda NACK sem parar faz o host reenviar o
/// mesmo frame em laço e tira a banda dos outros viewers e do próprio vídeo novo.
/// </summary>
public sealed class RetransmitBudget
{
    /// <summary>Fração do bitrate do stream que uma pessoa pode gastar em retransmissão.</summary>
    public const double DefaultShare = 0.25;

    /// <summary>Piso do orçamento (1 Mbps): com bitrate baixo ainda dá para repor alguns pacotes.</summary>
    public const double MinBytesPerSecond = 125_000;

    /// <summary>Quanto o balde guarda, em segundos do ritmo (um keyframe perdido inteiro precisa caber).</summary>
    public const double BurstSeconds = 0.5;

    /// <summary>Menor tamanho do balde: 64 KB, ou umas 50 retransmissões de uma vez.</summary>
    public const double MinBurstBytes = 64 * 1024;

    private readonly object _gate = new();
    private readonly double _share;
    private double _tokens = -1;
    private TimeSpan _last;

    public RetransmitBudget(double share = DefaultShare) => _share = Math.Clamp(share, 0.01, 1);

    /// <summary>Bytes de retransmissão que passaram.</summary>
    public long AllowedBytes { get; private set; }

    /// <summary>Bytes de retransmissão descartados por estourar o orçamento.</summary>
    public long DroppedBytes { get; private set; }

    /// <summary>Pedidos de pacotes descartados.</summary>
    public long DroppedPackets { get; private set; }

    /// <summary>O ritmo permitido, em bytes por segundo, para um stream de <paramref name="streamKbps"/>.</summary>
    public double RateFor(int streamKbps) => Math.Max(MinBytesPerSecond, streamKbps * 1000.0 / 8 * _share);

    /// <summary>Tenta gastar <paramref name="bytes"/>. Falso: estourou, descarte o pedido.</summary>
    /// <param name="now">Relógio monotônico (<c>MediaClock.Now</c>).</param>
    /// <param name="streamKbps">O bitrate atual do stream deste viewer (vídeo e câmera).</param>
    public bool TryTake(int bytes, TimeSpan now, int streamKbps)
    {
        lock (_gate)
        {
            var rate = RateFor(streamKbps);
            var capacity = Math.Max(MinBurstBytes, rate * BurstSeconds);
            if (_tokens < 0)
            {
                _tokens = capacity; // primeiro uso: balde cheio
            }
            else
            {
                var elapsed = (now - _last).TotalSeconds;
                if (elapsed > 0) _tokens = Math.Min(capacity, _tokens + elapsed * rate);
            }
            _last = now;
            if (_tokens >= bytes)
            {
                _tokens -= bytes;
                AllowedBytes += bytes;
                return true;
            }
            DroppedBytes += bytes;
            DroppedPackets++;
            return false;
        }
    }
}
