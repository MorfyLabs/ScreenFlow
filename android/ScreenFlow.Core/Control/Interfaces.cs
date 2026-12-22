namespace ScreenFlow.Core.Control;

/// <summary>Executa no Windows os eventos que o <see cref="RemoteInputGate"/> deixou passar.</summary>
public interface IInputInjector
{
    void Inject(RemoteInputEvent e);

    /// <summary>
    /// (1.7.5) Onde está o ponteiro real do PC, na mesma escala do movimento com <see cref="RemoteInputEvent.VirtualDesk"/>
    /// (0 a 65535 sobre a área de trabalho inteira). Null quando não dá para saber (nos testes): aí o ponteiro não volta.
    /// </summary>
    (ushort X, ushort Y)? CursorPosition() => null;
}

/// <summary>Um controle virtual de Xbox 360 no PC do host: os jogos o veem como um controle de verdade.</summary>
public interface IVirtualPad : IDisposable
{
    void Submit(GamepadState state);
}

/// <summary>Cria controles virtuais. Precisa do driver de gamepad virtual instalado no Windows.</summary>
public interface IVirtualPadFactory : IDisposable
{
    /// <summary>O driver (ViGEmBus) está instalado e responde.</summary>
    bool DriverAvailable { get; }

    /// <summary>Cria um controle novo (o jogo o vê chegar). Null se o driver não responde ou o limite foi atingido.</summary>
    IVirtualPad? Create();
}
