namespace ScreenFlow.Core.Media;

/// <summary>Medida de rede reportada pelo viewer em janelas de ~1 s.</summary>
/// <param name="SentFps">Frames que o host mandou no mesmo segundo (0 = desconhecido, compara com o FPS do perfil).</param>
/// <param name="SentKbps">O que o host mandou para cada viewer no mesmo segundo (0 = desconhecido: não compara com <paramref name="ReceivedKbps"/>).</param>
/// <param name="JitterMs">Jitter de chegada dos pacotes (RFC 3550) no pior viewer. Alto, bloqueia a subida de qualidade.</param>
/// <param name="RttExcessMs">Quanto o RTT do pior viewer passou da linha de base do próprio viewer (NaN: o controle usa a própria linha de base).</param>
public readonly record struct NetworkSample(double LossRate, double RoundTripMs, double ReceivedKbps, double DecodeFps, double SentFps = 0,
    double SentKbps = 0, double JitterMs = 0, double RttExcessMs = double.NaN);

public sealed record StreamTarget(int BitrateKbps, int Fps, Resolution Resolution)
{
    public override string ToString() => $"{Resolution.Label} {Fps} FPS {BitrateKbps / 1000.0:0.#} Mbps";
}

/// <summary>
/// Controle de qualidade adaptativo. Quando a rede não aguenta, reduz primeiro o bitrate (até 50% do perfil),
/// depois o FPS e por último a resolução. Sobe de volta devagar quando a rede fica estável.
/// </summary>
/// <remarks>
/// Uma chamada de <see cref="Update"/> por segundo (é o ritmo das estatísticas do viewer); os tempos abaixo contam chamadas.
/// Congestionamento: perda acima de 2%, RTT 40 ms acima da linha de base do viewer ou o viewer recebendo menos que
/// 0,85 do que foi enviado por duas amostras seguidas. Jitter alto segura a subida. A subida tem histerese: se a qualidade
/// cai até 30 s depois de subir, a próxima subida exige o dobro de amostras boas (5, 10, 20, 60); depois de 60 s sem
/// congestionamento e sem mudança de qualidade volta a exigir 5.
/// </remarks>
public sealed class AdaptiveBitrateController
{
    /// <summary>Amostras boas seguidas para subir, em ordem: cada subida que não se sustenta passa para a próxima.</summary>
    public static readonly int[] UpThresholds = [5, 10, 20, 60];

    /// <summary>Recebeu menos que esta fração do que foi enviado: a rede está segurando pacotes.</summary>
    public const double StarvedRatio = 0.85;

    /// <summary>Jitter (RFC 3550) a partir do qual não se sobe de qualidade.</summary>
    public const double HighJitterMs = 30;

    /// <summary>Cair em até tantos segundos depois de subir conta como subida que não se sustentou.</summary>
    public const int UnstableWindowSeconds = 30;

    /// <summary>Sem congestionamento nem subida por tantos segundos, o limiar de subida volta ao mínimo.</summary>
    public const int CalmResetSeconds = 60;

    /// <summary>Abaixo disso o ritmo de envio é pequeno demais para a comparação recebido/enviado ser confiável.</summary>
    private const double MinSentKbpsToJudge = 500;

    private readonly StreamTarget _profile;
    private readonly VideoCodec _codec;
    private int _goodStreak;
    private int _slowStreak;
    private int _starvedStreak;
    private int _thresholdIndex;
    private long _tick;
    private long _lastUpTick = long.MinValue;
    private long _lastChangeTick;
    private double _baselineRtt = double.NaN;

    public AdaptiveBitrateController(StreamTarget profile, VideoCodec codec)
    {
        _profile = profile;
        _codec = codec;
        Current = profile;
    }

    public StreamTarget Current { get; private set; }
    public string LastReason { get; private set; } = "perfil inicial";

    /// <summary>Quantas amostras boas seguidas faltam para a próxima subida valer (5 até virar 60, com a histerese).</summary>
    public int UpThreshold => UpThresholds[_thresholdIndex];

    /// <summary>Recebe uma amostra (uma por segundo) e retorna o novo alvo quando ele muda; senão null.</summary>
    public StreamTarget? Update(NetworkSample sample)
    {
        _tick++;
        double rttExcess;
        if (!double.IsNaN(sample.RttExcessMs))
        {
            rttExcess = sample.RttExcessMs;
        }
        else
        {
            if (double.IsNaN(_baselineRtt) || sample.RoundTripMs < _baselineRtt)
                _baselineRtt = sample.RoundTripMs;
            else
                _baselineRtt = _baselineRtt * 0.98 + sample.RoundTripMs * 0.02;
            rttExcess = sample.RoundTripMs - _baselineRtt;
        }

        // Recebeu bem menos do que foi enviado, por duas amostras seguidas: a rede está segurando pacotes mesmo sem perda
        // visível (fila cheia, Wi-Fi). Uma amostra só é ruído da janela de 1 s de cada lado.
        var starved = sample.SentKbps >= MinSentKbpsToJudge && sample.ReceivedKbps < sample.SentKbps * StarvedRatio;
        _starvedStreak = starved ? _starvedStreak + 1 : 0;
        var receivingLess = _starvedStreak >= 2;

        var congested = sample.LossRate > 0.02 || rttExcess > 40 || receivingLess;
        // O viewer só está lento se decodifica bem menos do que recebeu, por dois segundos seguidos. Com a tela parada
        // (ou um vídeo de 30 FPS) o host manda menos frames, e isso não é motivo para baixar a qualidade.
        var sent = sample.SentFps > 0 ? Math.Min(sample.SentFps, Current.Fps) : Current.Fps;
        _slowStreak = sample.DecodeFps > 0 && sent >= 5 && sample.DecodeFps < sent * 0.8 ? _slowStreak + 1 : 0;
        var viewerSlow = _slowStreak >= 2;

        if (congested || viewerSlow)
        {
            _goodStreak = 0;
            if (viewerSlow) _slowStreak = 0;
            // Caiu logo depois de subir: a subida foi cedo demais, a próxima precisa de mais amostras boas.
            if (_lastUpTick != long.MinValue && _tick - _lastUpTick <= UnstableWindowSeconds)
                _thresholdIndex = Math.Min(_thresholdIndex + 1, UpThresholds.Length - 1);
            _lastUpTick = long.MinValue;
            _lastChangeTick = _tick;
            var reason = !congested ? $"viewer decodifica {sample.DecodeFps:0} FPS"
                : receivingLess && sample.LossRate <= 0.02 && rttExcess <= 40 ? $"viewer recebe {sample.ReceivedKbps:0} de {sample.SentKbps:0} kbps"
                : $"perda {sample.LossRate:P1}, RTT {sample.RoundTripMs:0} ms";
            return Apply(StepDown(viewerSlow && !congested), reason);
        }

        // Jitter alto não é perda, mas é o sinal de que a fila da rede está enchendo: não sobe agora.
        if (sample.JitterMs > HighJitterMs)
        {
            _goodStreak = 0;
            ForgetDistrustWhenCalm();
            return null;
        }

        if (sample.LossRate < 0.005 && ++_goodStreak >= UpThreshold)
        {
            _goodStreak = 0;
            var next = Apply(StepUp(), "rede estável");
            if (next is not null)
            {
                _lastUpTick = _tick;
                _lastChangeTick = _tick;
                return next;
            }
        }
        ForgetDistrustWhenCalm();
        return null;
    }

    /// <summary>
    /// 60 s sem congestionar e sem mudar a qualidade (a última subida se sustentou): esquece a desconfiança e volta ao
    /// limiar de 5. Roda depois da decisão de subir, senão o limiar de 60 nunca valeria.
    /// </summary>
    private void ForgetDistrustWhenCalm()
    {
        if (_thresholdIndex > 0 && _tick - _lastChangeTick >= CalmResetSeconds) _thresholdIndex = 0;
    }

    private StreamTarget? Apply(StreamTarget next, string reason)
    {
        if (next == Current) return null;
        Current = next;
        LastReason = reason;
        return next;
    }

    private StreamTarget StepDown(bool decoderBound)
    {
        var floorBitrate = Quality.TargetBitrateKbps(Current.Resolution, Current.Fps, _codec) / 2;
        if (!decoderBound && Current.BitrateKbps > floorBitrate)
            return Current with { BitrateKbps = Math.Max(floorBitrate, (int)(Current.BitrateKbps * 0.8)) };

        var fpsIndex = IndexOfFps(Current.Fps);
        // FPS acima de 60 cai antes da resolução; em 720p o FPS é o único eixo que sobra.
        if (fpsIndex > 0 && (Current.Fps > 60 || Current.Resolution == Resolution.P720))
        {
            var fps = Quality.FrameRates[fpsIndex - 1];
            return Current with { Fps = fps, BitrateKbps = Math.Min(Current.BitrateKbps, Quality.TargetBitrateKbps(Current.Resolution, fps, _codec)) };
        }

        var resIndex = IndexOfResolution(Current.Resolution);
        if (resIndex > 0)
        {
            var resolution = Resolution.All[resIndex - 1];
            return Current with { Resolution = resolution, BitrateKbps = Math.Min(Current.BitrateKbps, Quality.TargetBitrateKbps(resolution, Current.Fps, _codec)) };
        }

        if (fpsIndex > 0)
            return Current with { Fps = Quality.FrameRates[fpsIndex - 1] };
        return Current with { BitrateKbps = Math.Max(1_500, (int)(Current.BitrateKbps * 0.8)) };
    }

    private StreamTarget StepUp()
    {
        // Sobe na ordem inversa: resolução, depois FPS, depois bitrate, nunca acima do perfil escolhido.
        var resIndex = IndexOfResolution(Current.Resolution);
        if (resIndex < IndexOfResolution(_profile.Resolution))
        {
            var resolution = Resolution.All[resIndex + 1];
            return Current with { Resolution = resolution };
        }
        var fpsIndex = IndexOfFps(Current.Fps);
        if (Current.Fps < _profile.Fps)
        {
            var nextFps = Math.Min(_profile.Fps, Quality.FrameRates[Math.Min(fpsIndex + 1, Quality.FrameRates.Count - 1)]);
            return Current with { Fps = nextFps };
        }
        if (Current.BitrateKbps < _profile.BitrateKbps)
            return Current with { BitrateKbps = Math.Min(_profile.BitrateKbps, (int)(Current.BitrateKbps * 1.1) + 500) };
        return Current;
    }

    private static int IndexOfFps(int fps)
    {
        var index = 0;
        for (var i = 0; i < Quality.FrameRates.Count; i++) if (Quality.FrameRates[i] <= fps) index = i;
        return index;
    }

    private static int IndexOfResolution(Resolution resolution)
    {
        var index = 0;
        for (var i = 0; i < Resolution.All.Count; i++) if (Resolution.All[i].Pixels <= resolution.Pixels) index = i;
        return index;
    }
}
