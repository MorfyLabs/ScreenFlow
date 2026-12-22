namespace ScreenFlow.Core.Media;

/// <summary>O que fazer com um quadro de áudio (voz da sala, festa de música) que chegou, pelo número dele.</summary>
public enum AudioFrameAction
{
    /// <summary>O primeiro de alguém, ou o seguinte (ou depois de uma perda grande): toca.</summary>
    Play,
    /// <summary>Faltou exatamente o anterior: toca a cópia dele que veio junto e depois este.</summary>
    RecoverPrevious,
    /// <summary>Repetido ou atrasado (fora de ordem): descarta.</summary>
    Drop,
    /// <summary>
    /// A pessoa recomeçou a contar do zero (saiu e voltou para a voz, ou reabriu o ScreenFlow) sem este PC ver a saída:
    /// recomeça a voz dela.
    /// </summary>
    Restart,
}

/// <summary>
/// (1.5.0) Ordem dos quadros de áudio que vêm numerados (a voz de uma pessoa na sala, o som da festa de música). A
/// contagem recomeça do zero quando alguém entra de novo na voz, ou quando o host começa outra transmissão. Antes, todo
/// quadro da contagem nova parecia "atrasado" em relação ao último da antiga e era descartado: a voz de quem saiu e
/// voltou rápido (sem este PC ver a saída), ou a festa nova que quem assiste seguiu sozinho, ficavam mudas até o número
/// passar do antigo (minutos).
/// </summary>
public static class AudioSequence
{
    /// <summary>
    /// Até quantos quadros para trás ainda é só um pacote fora de ordem (1 s em quadros de 20 ms). Mais que isso
    /// é a pessoa recomeçando a contagem.
    /// </summary>
    public const uint ReorderWindow = 50;

    public static AudioFrameAction Classify(uint? last, uint sequence, bool hasPrevious)
    {
        if (last is not { } previous) return AudioFrameAction.Play;
        var gap = sequence - previous; // aritmética de uint: volta pelo zero sem problema
        if (gap == 0) return AudioFrameAction.Drop;
        if (gap > int.MaxValue)
        {
            // Para trás: um pouco é fora de ordem; muito é uma contagem nova.
            var behind = previous - sequence;
            return behind <= ReorderWindow ? AudioFrameAction.Drop : AudioFrameAction.Restart;
        }
        return gap == 2 && hasPrevious ? AudioFrameAction.RecoverPrevious : AudioFrameAction.Play;
    }
}
