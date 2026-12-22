using ScreenFlow.Core.Protocol;

namespace ScreenFlow.Core.Media;

/// <summary>
/// Junta as estatísticas de todos os viewers no pior caso que o controle adaptativo usa. Descarta amostras velhas (um
/// viewer que parou de mandar não pode prender o alvo numa medida de 10 segundos atrás) e guarda a linha de base de RTT
/// de cada viewer: um viewer longe (150 ms) não parece congestionado ao lado de um perto (10 ms); só o excesso sobre o
/// RTT normal do próprio viewer conta. Quem transmite vendo a própria tela não entra (não passa pela rede).
/// </summary>
public sealed class LinkAggregator
{
    /// <summary>Amostra mais velha que isso é ignorada.</summary>
    public static readonly TimeSpan MaxSampleAge = TimeSpan.FromSeconds(3);

    private readonly object _gate = new();
    private readonly Dictionary<Guid, Link> _links = new();

    private sealed class Link
    {
        public StatsMessage Stats = null!;
        public TimeSpan At;
        public double BaselineRtt = double.NaN;
        public double RttExcess;
    }

    /// <summary>Quantos viewers têm estatística guardada.</summary>
    public int Count
    {
        get { lock (_gate) return _links.Count; }
    }

    /// <summary>Linha de base de RTT do viewer, ou NaN se ainda não mandou nada.</summary>
    public double BaselineRtt(Guid viewer)
    {
        lock (_gate) return _links.TryGetValue(viewer, out var link) ? link.BaselineRtt : double.NaN;
    }

    /// <summary>Uma estatística nova de um viewer, recebida em <paramref name="now"/>.</summary>
    public void Report(Guid viewer, StatsMessage stats, TimeSpan now)
    {
        lock (_gate)
        {
            if (!_links.TryGetValue(viewer, out var link)) _links[viewer] = link = new Link();
            // Mínimo vira a base; acima dele a base sobe devagar (a rede de casa muda de RTT ao longo do dia).
            if (double.IsNaN(link.BaselineRtt) || stats.RoundTripMs < link.BaselineRtt) link.BaselineRtt = stats.RoundTripMs;
            else link.BaselineRtt = link.BaselineRtt * 0.98 + stats.RoundTripMs * 0.02;
            link.RttExcess = stats.RoundTripMs - link.BaselineRtt;
            link.Stats = stats;
            link.At = now;
        }
    }

    public void Remove(Guid viewer)
    {
        lock (_gate) _links.Remove(viewer);
    }

    /// <summary>
    /// O pior caso entre os viewers de <paramref name="active"/> com amostra recente, ou null sem nenhum.
    /// </summary>
    /// <param name="sentFps">Frames por segundo que o host codificou.</param>
    /// <param name="sentKbpsPerViewer">O que o host mandou para cada viewer no último segundo, em kbps (0: não sabe).</param>
    public NetworkSample? Worst(TimeSpan now, IEnumerable<Guid> active, double sentFps, double sentKbpsPerViewer = 0)
    {
        double loss = 0, rtt = 0, excess = double.MinValue, jitter = 0;
        double received = double.MaxValue, decode = double.MaxValue;
        var any = false;
        lock (_gate)
        {
            foreach (var id in active)
            {
                if (!_links.TryGetValue(id, out var link) || now - link.At > MaxSampleAge) continue;
                any = true;
                var s = link.Stats;
                loss = Math.Max(loss, s.LossRate);
                rtt = Math.Max(rtt, s.RoundTripMs);
                excess = Math.Max(excess, link.RttExcess);
                received = Math.Min(received, s.ReceivedKbps);
                decode = Math.Min(decode, s.DecodeFps);
                jitter = Math.Max(jitter, s.JitterMs);
            }
        }
        return any ? new NetworkSample(loss, rtt, received, decode, sentFps, sentKbpsPerViewer, jitter, excess) : null;
    }
}
