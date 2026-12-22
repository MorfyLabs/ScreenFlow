namespace ScreenFlow.Core.Media;

/// <summary>
/// Esperas crescentes entre tentativas de reabrir algo que falhou (captura ou saída de áudio): <c>TryNext</c> devolve a
/// próxima espera até acabar a lista, e então diz que é hora de desistir e avisar. Lógica pura, para testar sem áudio.
/// </summary>
public sealed class RetryBackoff
{
    /// <summary>Reabrir o áudio: 1, 2, 5 e 10 s, e mais duas vezes 10 s (uns 38 s no total) antes de desistir.</summary>
    public static IReadOnlyList<TimeSpan> AudioDelays { get; } = [.. new[] { 1, 2, 5, 10, 10, 10 }.Select(s => TimeSpan.FromSeconds(s))];

    private readonly IReadOnlyList<TimeSpan> _delays;
    private int _next;

    public RetryBackoff(IReadOnlyList<TimeSpan>? delays = null) => _delays = delays ?? AudioDelays;

    /// <summary>Quantas esperas já foram usadas (tentativas de novo depois da falha inicial).</summary>
    public int Retries => _next;

    /// <summary>Quantas tentativas de novo existem no total.</summary>
    public int MaxRetries => _delays.Count;

    /// <summary>A próxima espera. Falso: acabaram as tentativas, desista.</summary>
    public bool TryNext(out TimeSpan delay)
    {
        if (_next >= _delays.Count)
        {
            delay = TimeSpan.Zero;
            return false;
        }
        delay = _delays[_next++];
        return true;
    }

    public void Reset() => _next = 0;
}
