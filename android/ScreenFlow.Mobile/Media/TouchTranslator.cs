using ScreenFlow.Core.Control;

namespace ScreenFlow.Infrastructure.Media;

/// <summary>O que o mouse e o teclado de quem controla viram num celular. Pontos em pixels da tela.</summary>
public abstract record TouchAction
{
    public sealed record Stroke(IReadOnlyList<(float X, float Y)> Points, int DurationMs, bool Scroll = false) : TouchAction;
    public sealed record Back : TouchAction;
    public sealed record Home : TouchAction;
    public sealed record Recents : TouchAction;
    public sealed record Type(string Text) : TouchAction;
    public sealed record Erase(bool Forward) : TouchAction;
    public sealed record Enter : TouchAction;
}

/// <summary>
/// Botão esquerdo é o dedo (apertar, arrastar e soltar viram um gesto), o direito é Voltar, o do meio é Início, a rodinha
/// rola e o teclado escreve no campo aberto. Teclas no padrão ABNT2.
/// </summary>
public sealed class TouchTranslator(Func<long> clockMs)
{
    private const int MaxPoints = 200, MinStrokeMs = 40, MaxStrokeMs = 5000, ScrollMs = 150;
    private List<(float X, float Y)>? _finger;
    private long _down;
    private float _x, _y;
    private bool _shift, _control, _alt, _caps;

    public void Reset()
    {
        _finger = null;
        _shift = _control = _alt = false;
    }

    public List<TouchAction> Translate(IReadOnlyList<RemoteInputEvent> events, int videoWidth, int videoHeight, int screenWidth, int screenHeight)
    {
        var actions = new List<TouchAction>();
        var wheel = (Vertical: 0, Horizontal: 0);
        foreach (var e in events)
        {
            switch (e.Kind)
            {
                case RemoteInputKind.MouseMove:
                    (_x, _y) = Map(e.X, e.Y, videoWidth, videoHeight, screenWidth, screenHeight);
                    if (_finger is { } path) Extend(path);
                    break;
                case RemoteInputKind.MouseButton when e.Button == RemoteInputEvent.MouseButtonLeft:
                    if (e.Down) { _finger = [(_x, _y)]; _down = clockMs(); }
                    else if (_finger is { } finger)
                    {
                        Extend(finger);
                        actions.Add(new TouchAction.Stroke(finger, (int)Math.Clamp(clockMs() - _down, MinStrokeMs, MaxStrokeMs)));
                        _finger = null;
                    }
                    break;
                case RemoteInputKind.MouseButton when e.Down:
                    actions.Add(e.Button switch
                    {
                        RemoteInputEvent.MouseButtonMiddle => new TouchAction.Home(),
                        RemoteInputEvent.MouseButtonX2 => new TouchAction.Recents(),
                        _ => new TouchAction.Back(),
                    });
                    break;
                case RemoteInputKind.Wheel:
                    if (e.Horizontal) wheel.Horizontal += e.Delta;
                    else wheel.Vertical += e.Delta;
                    break;
                case RemoteInputKind.Key:
                    if (Key(e) is { } action) actions.Add(action);
                    break;
                case RemoteInputKind.ReleaseAll:
                    Reset();
                    break;
            }
        }
        // Rodinha para cima: o conteúdo desce, como um dedo descendo. Um quarto da tela por "clique" (120).
        if (wheel.Vertical != 0) actions.Add(Scroll(0, Math.Clamp(wheel.Vertical / 120f * 0.25f, -0.5f, 0.5f), screenWidth, screenHeight));
        if (wheel.Horizontal != 0) actions.Add(Scroll(Math.Clamp(-wheel.Horizontal / 120f * 0.3f, -0.6f, 0.6f), 0, screenWidth, screenHeight));
        return actions;
    }

    /// <summary>A tela cabe no vídeo sem esticar; o que sobra nas bordas é preto.</summary>
    private static (float, float) Map(ushort x, ushort y, int videoWidth, int videoHeight, int screenWidth, int screenHeight)
    {
        float vw = videoWidth > 0 ? videoWidth : screenWidth, vh = videoHeight > 0 ? videoHeight : screenHeight;
        var scale = Math.Min(vw / screenWidth, vh / screenHeight);
        var px = (x / 65535f * vw - (vw - screenWidth * scale) / 2) / scale;
        var py = (y / 65535f * vh - (vh - screenHeight * scale) / 2) / scale;
        return (Math.Clamp(px, 0, screenWidth - 1), Math.Clamp(py, 0, screenHeight - 1));
    }

    private void Extend(List<(float X, float Y)> path)
    {
        var (x, y) = path[^1];
        if (Math.Abs(x - _x) < 2 && Math.Abs(y - _y) < 2) return;
        // Um arrasto comprido fica com metade dos pontos e segue igual no formato.
        if (path.Count >= MaxPoints)
            for (var i = path.Count - 2; i > 0; i -= 2) path.RemoveAt(i);
        path.Add((_x, _y));
    }

    private TouchAction.Stroke Scroll(float fractionX, float fractionY, int width, int height)
    {
        var (x, y) = (_x > 0 || _y > 0 ? _x : width / 2f, _x > 0 || _y > 0 ? _y : height / 2f);
        float dx = fractionX * width, dy = fractionY * height;
        (float, float) Point(float px, float py) => (Math.Clamp(px, 1, width - 2), Math.Clamp(py, 1, height - 2));
        return new TouchAction.Stroke([Point(x - dx / 2, y - dy / 2), Point(x + dx / 2, y + dy / 2)], ScrollMs, Scroll: true);
    }

    private TouchAction? Key(RemoteInputEvent e)
    {
        var vk = e.VirtualKey;
        switch (vk)
        {
            case 0x10 or 0xA0 or 0xA1: _shift = e.Down; return null;
            case 0x11 or 0xA2 or 0xA3: _control = e.Down; return null;
            case 0x12 or 0xA4: _alt = e.Down; return null;
        }
        if (!e.Down) return null;
        switch (vk)
        {
            case 0x14: _caps = !_caps; return null;
            case 0x1B: return new TouchAction.Back();
            case 0x08: return new TouchAction.Erase(false);
            case 0x2E: return new TouchAction.Erase(true);
            case 0x0D: return new TouchAction.Enter();
        }
        if (_control || _alt) return null;
        var text = vk switch
        {
            >= 0x41 and <= 0x5A => ((char)(vk + (_shift ^ _caps ? 0 : 32))).ToString(),
            >= 0x30 and <= 0x39 => (_shift ? ")!@#$%¨&*(" : "0123456789")[vk - 0x30].ToString(),
            >= 0x60 and <= 0x69 => ((char)('0' + vk - 0x60)).ToString(),
            0x20 => " ",
            0xBC => _shift ? "<" : ",",
            0xBE => _shift ? ">" : ".",
            0xBD => _shift ? "_" : "-",
            0xBB => _shift ? "+" : "=",
            0xBA => _shift ^ _caps ? "Ç" : "ç",
            0xBF => _shift ? ":" : ";",
            0xC1 => _shift ? "?" : "/",
            0xDC => _shift ? "}" : "]",
            _ => null,
        };
        return text is null ? null : new TouchAction.Type(text);
    }
}
