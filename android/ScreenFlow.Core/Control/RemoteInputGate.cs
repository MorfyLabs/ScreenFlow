namespace ScreenFlow.Core.Control;

/// <summary>O que o host libera para uma pessoa (cada um é ligado só por quem transmite).</summary>
[Flags]
public enum RemoteControlScope
{
    None = 0,
    Mouse = 1,
    Keyboard = 2,
    Gamepad = 4,
    All = Mouse | Keyboard | Gamepad,
}

/// <summary>
/// Ponto de integração com os cargos do servidor: diz se esta pessoa tem a permissão de pedir controle remoto
/// (<c>SpacePermission.RequestRemoteControl</c>). Fora de transmissões só para membros o padrão é <see cref="HostOnlyAuthority"/>
/// (qualquer um pode pedir). Ter a permissão nunca liga nada: quem libera é sempre quem transmite.
/// </summary>
public interface IRemoteControlAuthority
{
    /// <param name="member">O id da pessoa no servidor (null quando a transmissão não é só para membros).</param>
    bool MayRequestRemoteControl(Guid? member);
}

public sealed class HostOnlyAuthority : IRemoteControlAuthority
{
    public bool MayRequestRemoteControl(Guid? member) => true;
}

/// <summary>
/// A porta de entrada de tudo que quem assiste manda: só passa o que a pessoa tem liberado, no ritmo permitido e sem teclas
/// perigosas, e lembra o que está pressionado para soltar tudo quando o controle acaba (sem tecla presa no PC do host).
/// Uma instância por pessoa. Não mexe no Windows: devolve os eventos aceitos.
/// </summary>
public sealed class RemoteInputGate(RemoteControlScope scope, int eventsPerSecond = 1500, int burst = 400)
{
    private readonly object _gate = new();
    private readonly bool[] _keys = new bool[256];
    private readonly ushort[] _scans = new ushort[256];
    private readonly bool[] _extended = new bool[256];
    private readonly bool[] _buttons = new bool[5];
    private bool _padActive;
    private double _tokens = burst;
    private long _lastMs = long.MinValue;
    private volatile int _scope = (int)scope;

    public RemoteControlScope Scope => (RemoteControlScope)_scope;

    /// <summary>Teclas que nunca são injetadas: Windows (menu Iniciar e atalhos), suspender e o marcador de texto sintético.</summary>
    public static bool IsBlockedKey(ushort vk) => vk is 0 or 0x5B or 0x5C or 0x5F or 0xE7 or 0xFF || vk > 0xFF;

    /// <summary>Algum botão do mouse desta pessoa está pressionado agora.</summary>
    public bool AnyButtonHeld
    {
        get { lock (_gate) return _buttons.Any(b => b); }
    }

    /// <summary>Esquece os botões do mouse pressionados (o host já os soltou) e devolve os eventos que os soltariam.</summary>
    public List<RemoteInputEvent> ReleaseButtons()
    {
        var events = new List<RemoteInputEvent>();
        lock (_gate)
            for (var b = 0; b < _buttons.Length; b++)
                if (_buttons[b]) { events.Add(RemoteInputEvent.MouseButtonEvent(b, false)); _buttons[b] = false; }
        return events;
    }

    public void SetScope(RemoteControlScope scope) => _scope = (int)scope;

    /// <summary>Filtra um pacote: devolve só o que pode ser executado agora.</summary>
    public List<RemoteInputEvent> Filter(IReadOnlyList<RemoteInputEvent> events, long nowMs)
    {
        var accepted = new List<RemoteInputEvent>(events.Count);
        lock (_gate)
        {
            Refill(nowMs);
            var granted = (RemoteControlScope)_scope;
            foreach (var e in events)
            {
                if (_tokens < 1) break;
                switch (e.Kind)
                {
                    case RemoteInputKind.MouseMove:
                        if (!granted.HasFlag(RemoteControlScope.Mouse)) continue;
                        break;
                    case RemoteInputKind.MouseButton:
                        if (!granted.HasFlag(RemoteControlScope.Mouse) || e.Button >= _buttons.Length) continue;
                        // Soltar o que não está pressionado é ruído; pressionar de novo é ignorado.
                        if (_buttons[e.Button] == e.Down) continue;
                        _buttons[e.Button] = e.Down;
                        break;
                    case RemoteInputKind.Wheel:
                        if (!granted.HasFlag(RemoteControlScope.Mouse) || e.Delta == 0) continue;
                        break;
                    case RemoteInputKind.Key:
                        if (!granted.HasFlag(RemoteControlScope.Keyboard) || IsBlockedKey(e.VirtualKey)) continue;
                        // Repetição de tecla pressionada (autorepeat) passa; solta sem estar pressionada não.
                        if (!e.Down && !_keys[e.VirtualKey]) continue;
                        _keys[e.VirtualKey] = e.Down;
                        _scans[e.VirtualKey] = e.ScanCode;
                        _extended[e.VirtualKey] = e.Extended;
                        break;
                    case RemoteInputKind.Gamepad:
                        if (!granted.HasFlag(RemoteControlScope.Gamepad)) continue;
                        _padActive = !e.Pad.IsNeutral;
                        break;
                    case RemoteInputKind.ReleaseAll:
                        foreach (var release in ReleaseAllCore()) accepted.Add(release);
                        continue;
                    default:
                        continue;
                }
                _tokens -= 1;
                accepted.Add(e);
            }
        }
        return accepted;
    }

    /// <summary>Os eventos que soltam tudo que está pressionado (teclas, botões do mouse e o controle) e zera o estado.</summary>
    public List<RemoteInputEvent> ReleaseAll()
    {
        lock (_gate) return ReleaseAllCore();
    }

    private List<RemoteInputEvent> ReleaseAllCore()
    {
        var events = new List<RemoteInputEvent>();
        for (var b = 0; b < _buttons.Length; b++)
            if (_buttons[b]) { events.Add(RemoteInputEvent.MouseButtonEvent(b, false)); _buttons[b] = false; }
        for (var k = 0; k < _keys.Length; k++)
            if (_keys[k]) { events.Add(RemoteInputEvent.KeyEvent((ushort)k, _scans[k], false, _extended[k])); _keys[k] = false; }
        if (_padActive) { events.Add(RemoteInputEvent.PadEvent(GamepadState.Neutral)); _padActive = false; }
        return events;
    }

    private void Refill(long nowMs)
    {
        if (_lastMs != long.MinValue && nowMs > _lastMs) _tokens = Math.Min(burst, _tokens + (nowMs - _lastMs) / 1000.0 * eventsPerSecond);
        if (_lastMs == long.MinValue || nowMs > _lastMs) _lastMs = nowMs;
    }
}
