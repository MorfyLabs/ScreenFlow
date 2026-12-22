namespace ScreenFlow.Core.Media;

/// <summary>O que fazer depois de uma falha da captura.</summary>
/// <param name="GiveUp">Desistir: avisar quem assiste e parar o pipeline de forma limpa.</param>
/// <param name="Wait">Quanto esperar antes de tentar de novo (zero quando desiste).</param>
/// <param name="Failures">Quantas falhas seguidas já houve (esta incluída).</param>
public readonly record struct CaptureRecoveryStep(bool GiveUp, TimeSpan Wait, int Failures);

/// <summary>
/// Conta as falhas seguidas de recriar a captura (janela fechada, monitor desligado, erro do encoder) para o pipeline não
/// tentar para sempre. Antes um Item.Closed do Windows.Graphics.Capture virava "tamanho mudou" e a captura era recriada
/// sem parar, com um device de GPU novo a cada volta, enquanto quem assistia ficava com a imagem congelada e sem aviso.
/// Lógica pura (o tempo entra por parâmetro) para testar sem GPU.
/// </summary>
public sealed class CaptureRecoveryPolicy
{
    /// <summary>Tentativas seguidas aceitas numa janela (se ela fechou, não volta).</summary>
    public const int WindowMaxFailures = 4;

    /// <summary>Tentativas seguidas aceitas num monitor ou na câmera (podem voltar: cabo, driver, bloqueio de tela).</summary>
    public const int ScreenMaxFailures = 10;

    /// <summary>Uma captura que ficou no ar por este tempo sem falhar zera a contagem.</summary>
    public static readonly TimeSpan StableAfter = TimeSpan.FromSeconds(5);

    private static readonly int[] BackoffSeconds = [1, 1, 2, 3, 5];

    private readonly int _maxFailures;
    private long _startedMs = -1;

    public CaptureRecoveryPolicy(int maxFailures)
    {
        _maxFailures = Math.Max(1, maxFailures);
    }

    /// <summary>O limite certo para o que está sendo capturado.</summary>
    public static CaptureRecoveryPolicy For(bool window) => new(window ? WindowMaxFailures : ScreenMaxFailures);

    /// <summary>Falhas seguidas até agora.</summary>
    public int Failures { get; private set; }

    public int MaxFailures => _maxFailures;

    /// <summary>A captura foi criada agora (<paramref name="nowMs"/> em milissegundos de um relógio monotônico).</summary>
    public void Started(long nowMs) => _startedMs = nowMs;

    /// <summary>Zera a contagem (alguém novo entrou, o host trocou de alvo).</summary>
    public void Reset()
    {
        Failures = 0;
        _startedMs = -1;
    }

    /// <summary>Registra uma falha e diz se vale tentar de novo.</summary>
    public CaptureRecoveryStep Failed(long nowMs)
    {
        // Funcionou por um bom tempo antes de cair: é uma queda nova, não a mesma falha se repetindo.
        if (_startedMs >= 0 && nowMs - _startedMs >= StableAfter.TotalMilliseconds) Failures = 0;
        _startedMs = -1;
        Failures++;
        if (Failures >= _maxFailures) return new CaptureRecoveryStep(true, TimeSpan.Zero, Failures);
        return new CaptureRecoveryStep(false, TimeSpan.FromSeconds(BackoffSeconds[Math.Min(Failures - 1, BackoffSeconds.Length - 1)]), Failures);
    }
}
