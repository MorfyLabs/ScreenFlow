namespace ScreenFlow.Core.Media;

/// <summary>
/// Depois de um quadro perdido, os seguintes dependem dele: decodificá-los mostra lixo na tela. O portão segura a última
/// imagem boa até chegar um quadro-chave, por no máximo <see cref="LimitUs"/> (um host que não mande nenhum não congela
/// a imagem para sempre). Quem usa pede o quadro-chave de novo enquanto <see cref="Admit"/> recusar.
/// </summary>
public sealed class KeyframeGate
{
    public const long LimitUs = 2_000_000;
    private long? _since;

    /// <summary>Um quadro ficou de fora (perdido no caminho ou descartado pela fila).</summary>
    public void Break(long nowUs) => _since ??= nowUs;

    /// <summary>true: pode decodificar. false: fica de fora.</summary>
    public bool Admit(bool keyframe, bool afterGap, long nowUs)
    {
        if (keyframe) { _since = null; return true; }
        if (afterGap) Break(nowUs);
        if (_since is not { } since) return true;
        if (nowUs - since < LimitUs) return false;
        _since = null;
        return true;
    }
}
