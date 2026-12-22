using ScreenFlow.Core.Control;

namespace ScreenFlow.Mobile;

/// <summary>
/// Onde o vídeo aparece no player: encaixado (com faixas) ou preenchendo a tela, com zoom e arraste. Converte o toque em
/// posição no vídeo, sem erro com as faixas, o zoom e o celular girado.
/// </summary>
public sealed class VideoViewport
{
    public const float MaxZoom = 6;
    public float ViewWidth { get; private set; }
    public float ViewHeight { get; private set; }
    public float VideoWidth { get; private set; }
    public float VideoHeight { get; private set; }
    public bool Fill { get; private set; }
    public float Zoom { get; private set; } = 1;
    public float PanX { get; private set; }
    public float PanY { get; private set; }

    public bool Ready => ViewWidth > 0 && ViewHeight > 0 && VideoWidth > 0 && VideoHeight > 0;

    private float Base => !Ready ? 1 : Fill ? Math.Max(ViewWidth / VideoWidth, ViewHeight / VideoHeight) : Math.Min(ViewWidth / VideoWidth, ViewHeight / VideoHeight);
    public float Width => VideoWidth * Base * Zoom;
    public float Height => VideoHeight * Base * Zoom;
    public float Left => (ViewWidth - Width) / 2 + PanX;
    public float Top => (ViewHeight - Height) / 2 + PanY;

    public void Resize(float width, float height) { ViewWidth = width; ViewHeight = height; Clamp(); }
    public void SetVideo(float width, float height) { VideoWidth = width; VideoHeight = height; Clamp(); }
    public void SetFill(bool fill) { Fill = fill; Reset(); }
    public void Reset() { Zoom = 1; PanX = PanY = 0; Clamp(); }
    public void Pan(float dx, float dy) { PanX += dx; PanY += dy; Clamp(); }

    /// <summary>Zoom com o ponto debaixo dos dedos parado.</summary>
    public void ZoomBy(float factor, float focusX, float focusY)
    {
        if (!Ready || !float.IsFinite(factor) || factor <= 0) return;
        var before = Zoom;
        var fx = (focusX - Left) / Width;
        var fy = (focusY - Top) / Height;
        Zoom = Math.Clamp(Zoom * factor, 1, MaxZoom);
        if (Zoom == before) return;
        PanX = focusX - fx * Width - (ViewWidth - Width) / 2;
        PanY = focusY - fy * Height - (ViewHeight - Height) / 2;
        Clamp();
    }

    private void Clamp()
    {
        if (!Ready) return;
        var x = Math.Max(0, (Width - ViewWidth) / 2);
        var y = Math.Max(0, (Height - ViewHeight) / 2);
        PanX = Math.Clamp(PanX, -x, x);
        PanY = Math.Clamp(PanY, -y, y);
    }

    /// <summary>O ponto do vídeo (0 a 1) debaixo do toque; null nas faixas.</summary>
    public (double X, double Y)? ToVideo(float x, float y)
    {
        if (!Ready) return null;
        var vx = (x - Left) / Width;
        var vy = (y - Top) / Height;
        return vx is < 0 or > 1 || vy is < 0 or > 1 ? null : (vx, vy);
    }

    public (float X, float Y) ToView(double x, double y) => ((float)(Left + x * Width), (float)(Top + y * Height));
}

/// <summary>
/// Transforma gestos em entrada do PC (coordenadas de 0 a 65535 no vídeo). Guarda o que está apertado para soltar tudo quando o
/// controle acaba ou a conexão cai: nenhuma tecla fica presa no PC.
/// </summary>
public sealed class RemoteTouch(Action<IReadOnlyList<RemoteInputEvent>> send)
{
    private readonly HashSet<int> _buttons = [];
    private readonly HashSet<ushort> _keys = [];
    private double _scrollX, _scrollY;

    /// <summary>O ponteiro, de 0 a 1 no vídeo. Começa no meio.</summary>
    public double X { get; private set; } = 0.5;
    public double Y { get; private set; } = 0.5;
    public double Speed { get; set; } = 1.4;
    public double ScrollSpeed { get; set; } = 1;
    public bool NaturalScroll { get; set; } = true;
    public IReadOnlyCollection<ushort> HeldKeys => _keys;
    public bool ButtonHeld => _buttons.Count > 0;

    private RemoteInputEvent Point() => RemoteInputEvent.Move((ushort)Math.Round(X * 65535), (ushort)Math.Round(Y * 65535));

    /// <summary>Toque direto: o ponteiro vai para onde o dedo está.</summary>
    public void MoveTo(double x, double y)
    {
        X = Math.Clamp(x, 0, 1);
        Y = Math.Clamp(y, 0, 1);
        send([Point()]);
    }

    /// <summary>Touchpad: o ponteiro anda o quanto o dedo andou, com aceleração leve. Medidas em pixels do vídeo na tela.</summary>
    public void MoveBy(double dx, double dy, double videoWidth, double videoHeight)
    {
        if (videoWidth <= 0 || videoHeight <= 0) return;
        var distance = Math.Sqrt(dx * dx + dy * dy);
        var gain = Speed * (1 + Math.Min(distance / 40, 1.5));
        MoveTo(X + dx * gain / videoWidth, Y + dy * gain / videoHeight);
    }

    public void Button(int button, bool down)
    {
        if (down ? !_buttons.Add(button) : !_buttons.Remove(button)) return;
        send([Point(), RemoteInputEvent.MouseButtonEvent(button, down)]);
    }

    public void Click(int button = RemoteInputEvent.MouseButtonLeft, int times = 1)
    {
        var events = new List<RemoteInputEvent> { Point() };
        for (var i = 0; i < times; i++)
        {
            events.Add(RemoteInputEvent.MouseButtonEvent(button, true));
            events.Add(RemoteInputEvent.MouseButtonEvent(button, false));
        }
        send(events);
    }

    /// <summary>Rolagem: 120 é um degrau da roda. O que sobra do gesto fica para o próximo.</summary>
    public void Scroll(double dx, double dy, double density = 1)
    {
        var sign = NaturalScroll ? 1 : -1;
        _scrollX += -dx / density * 3 * ScrollSpeed * sign;
        _scrollY += dy / density * 3 * ScrollSpeed * sign;
        var events = new List<RemoteInputEvent>();
        Take(ref _scrollY, false);
        Take(ref _scrollX, true);
        if (events.Count > 0) send(events);

        void Take(ref double amount, bool horizontal)
        {
            if (Math.Abs(amount) < 30) return;
            var delta = (short)Math.Clamp(amount, -1200, 1200);
            amount -= delta;
            events.Add(RemoteInputEvent.WheelEvent(delta, horizontal));
        }
    }

    public void Key(ushort vk, bool down)
    {
        if (down ? !_keys.Add(vk) : !_keys.Remove(vk)) return;
        send([KeyEvent(vk, down)]);
    }

    /// <summary>Um atalho inteiro (Ctrl+C): aperta na ordem e solta ao contrário. O que já estava preso continua.</summary>
    public void Press(params ushort[] keys)
    {
        var fresh = keys.Where(k => !_keys.Contains(k)).ToArray();
        send([.. fresh.Select(k => KeyEvent(k, true)), .. fresh.Reverse().Select(k => KeyEvent(k, false))]);
    }

    /// <summary>Solta tudo (perdeu o controle, girou, saiu do player).</summary>
    public void ReleaseAll()
    {
        if (_buttons.Count == 0 && _keys.Count == 0) return;
        _buttons.Clear();
        _keys.Clear();
        send([RemoteInputEvent.ReleaseAll]);
    }

    /// <summary>A conexão caiu ou o host tirou o controle: ele já soltou tudo; só esquece.</summary>
    public void Forget()
    {
        _buttons.Clear();
        _keys.Clear();
        _scrollX = _scrollY = 0;
    }

    private static RemoteInputEvent KeyEvent(ushort vk, bool down) => RemoteInputEvent.KeyEvent(vk, 0, down, PcKeys.IsExtended(vk));
}

/// <summary>As teclas do Windows (virtual-key) usadas pelo teclado do player.</summary>
public static class PcKeys
{
    public const ushort Back = 0x08, Tab = 0x09, Enter = 0x0D, Shift = 0x10, Ctrl = 0x11, Alt = 0x12, CapsLock = 0x14, Esc = 0x1B, Space = 0x20,
        PageUp = 0x21, PageDown = 0x22, End = 0x23, Home = 0x24, Left = 0x25, Up = 0x26, Right = 0x27, Down = 0x28, PrintScreen = 0x2C, Insert = 0x2D, Delete = 0x2E,
        Win = 0x5B, F1 = 0x70, F4 = 0x73, F5 = 0x74, F11 = 0x7A;

    public static bool IsExtended(ushort vk) => vk is >= PageUp and <= Down or Insert or Delete or Win or PrintScreen;

    /// <summary>
    /// As teclas que escrevem este caractere num teclado ABNT2 (letras, números, espaço, pontuação comum e as letras com
    /// acento por tecla morta). Null: o caractere não tem tecla.
    /// </summary>
    public static ushort[][]? ForChar(char c)
    {
        if (c is >= 'a' and <= 'z') return [[(ushort)(c - 32)]];
        if (c is >= 'A' and <= 'Z') return [[Shift, c]];
        if (c is >= '0' and <= '9') return [[c]];
        if (Plain.TryGetValue(c, out var plain)) return [plain];
        if (Accents.TryGetValue(c, out var accent)) return [accent.Dead, .. ForChar(accent.Letter)!];
        return null;
    }

    private const ushort Plus = 0xBB, Comma = 0xBC, Minus = 0xBD, Period = 0xBE, Slash = 0xBF, C1 = 0xC1, Cedilla = 0xBA, Quote = 0xC0, Acute = 0xDB, BracketOpen = 0xDD, BracketClose = 0xDC, Tilde = 0xDE, Backslash = 0xE2;

    private static readonly Dictionary<char, ushort[]> Plain = new()
    {
        [' '] = [Space], ['\n'] = [Enter], ['\t'] = [Tab], ['\b'] = [Back],
        ['!'] = [Shift, '1'], ['@'] = [Shift, '2'], ['#'] = [Shift, '3'], ['$'] = [Shift, '4'], ['%'] = [Shift, '5'], ['&'] = [Shift, '7'], ['*'] = [Shift, '8'], ['('] = [Shift, '9'], [')'] = [Shift, '0'],
        ['-'] = [Minus], ['_'] = [Shift, Minus], ['='] = [Plus], ['+'] = [Shift, Plus], [','] = [Comma], ['<'] = [Shift, Comma], ['.'] = [Period], ['>'] = [Shift, Period],
        [';'] = [Slash], [':'] = [Shift, Slash], ['/'] = [C1], ['?'] = [Shift, C1], ['ç'] = [Cedilla], ['Ç'] = [Shift, Cedilla], ['\''] = [Quote], ['"'] = [Shift, Quote],
        ['['] = [BracketOpen], ['{'] = [Shift, BracketOpen], [']'] = [BracketClose], ['}'] = [Shift, BracketClose], ['\\'] = [Backslash], ['|'] = [Shift, Backslash],
    };

    private static readonly Dictionary<char, (ushort[] Dead, char Letter)> Accents = Build();

    private static Dictionary<char, (ushort[], char)> Build()
    {
        var map = new Dictionary<char, (ushort[], char)>();
        void Add(string accented, string letters, params ushort[] dead) { for (var i = 0; i < accented.Length; i++) map[accented[i]] = (dead, letters[i]); }
        Add("áéíóúÁÉÍÓÚ", "aeiouAEIOU", Acute);
        Add("àÀ", "aA", Shift, Acute);
        Add("ãõñÃÕÑ", "aonAON", Tilde);
        Add("âêôÂÊÔ", "aeoAEO", Shift, Tilde);
        Add("üÜ", "uU", Shift, '6');
        return map;
    }
}
