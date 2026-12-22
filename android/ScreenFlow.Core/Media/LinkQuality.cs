using System.Globalization;

namespace ScreenFlow.Core.Media;

/// <summary>
/// (1.7.6) Como está a conexão de quem assiste, para o aviso "AO VIVO" de quem transmite mostrar ao lado da foto de quem está
/// com problema: perda de pacotes de vídeo ou ping alto. O que passa dos limites abaixo aparece; o resto fica limpo.
/// </summary>
public readonly record struct LinkQuality(double LossPercent, double PingMs)
{
    /// <summary>Perda a partir da qual aparece (abaixo disso é ruído: a correção de erros (FEC) recupera sem ninguém notar).</summary>
    public const double LossThresholdPercent = 0.5;

    /// <summary>O ping (ida e volta) acima do qual aparece.</summary>
    public const double PingThresholdMs = 100;

    public bool LossHigh => LossPercent >= LossThresholdPercent;
    public bool PingHigh => PingMs > PingThresholdMs;

    /// <summary>Tem algo a mostrar (perdendo pacotes ou com o ping alto).</summary>
    public bool Poor => LossHigh || PingHigh;

    /// <summary>Pior (vermelho) quando a perda é grande ou o ping passa de 250 ms; senão aviso (amarelo).</summary>
    public bool Severe => LossPercent >= 3 || PingMs > 250;

    /// <summary>"2,3% perda" e, com o ping alto, "· 134 ms". Vazio quando está tudo bem.</summary>
    public string Describe()
    {
        if (!Poor) return string.Empty;
        var culture = CultureInfo.GetCultureInfo("pt-BR");
        var loss = string.Create(culture, $"{Math.Round(LossPercent, 1):0.#}% perda");
        return PingHigh ? string.Create(culture, $"{loss} · {PingMs:0} ms") : loss;
    }

    /// <summary>De uma taxa de perda (0 a 1, como o <c>ViewerInfo.LossRate</c>) e um ping em ms.</summary>
    public static LinkQuality From(double lossRate, double roundTripMs)
        => new(double.IsFinite(lossRate) ? Math.Clamp(lossRate, 0, 1) * 100 : 0, double.IsFinite(roundTripMs) ? Math.Max(0, roundTripMs) : 0);
}
