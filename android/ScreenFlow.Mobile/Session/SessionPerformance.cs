namespace ScreenFlow.Infrastructure.Session;

/// <summary>No PC ajusta o relógio do Windows e a prioridade; no celular não há o que ajustar.</summary>
public static class SessionPerformance
{
    public static IDisposable Request() => new Nothing();

    private sealed class Nothing : IDisposable { public void Dispose() { } }
}
