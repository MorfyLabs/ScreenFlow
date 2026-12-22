namespace ScreenFlow.Core.Control;

/// <summary>
/// (1.6.3) Contas do controle remoto que não dependem do Windows, separadas para os testes: onde o mouse de quem assiste
/// cai sobre o vídeo, como uma tecla vira entrada no PC de quem transmite e o que o controle de jogo manda.
/// </summary>
public static class RemoteInputMapping
{
    /// <summary>
    /// A posição do mouse na tela de quem assiste (pixels físicos) vira 0..65535 sobre o vídeo. <paramref name="view"/> é a
    /// área do player na tela; o vídeo fica centralizado nela mantendo a proporção (<paramref name="videoWidth"/> x
    /// <paramref name="videoHeight"/>), com faixas pretas nas sobras. Null: fora do vídeo (numa faixa preta ou fora do player).
    /// </summary>
    public static (ushort X, ushort Y)? VideoPoint(int screenX, int screenY, ScreenRect view, int videoWidth, int videoHeight)
    {
        if (view.IsEmpty) return null;
        var (x, y, w, h) = (view.X, view.Y, view.Width, view.Height);
        if (videoWidth > 0 && videoHeight > 0)
        {
            var scale = Math.Min(w / (double)videoWidth, h / (double)videoHeight);
            var vw = (int)Math.Round(videoWidth * scale);
            var vh = (int)Math.Round(videoHeight * scale);
            x += (w - vw) / 2;
            y += (h - vh) / 2;
            (w, h) = (vw, vh);
            if (w <= 0 || h <= 0) return null;
        }
        if (screenX < x || screenY < y || screenX >= x + w || screenY >= y + h) return null;
        return ((ushort)((screenX - x) * 65535L / Math.Max(1, w - 1)), (ushort)((screenY - y) * 65535L / Math.Max(1, h - 1)));
    }

    /// <summary>
    /// Como uma tecla vai para o <c>SendInput</c> no PC de quem transmite. <paramref name="scanEx"/> é o que o Windows do host
    /// dá para a tecla (<c>MapVirtualKey</c> com <c>MAPVK_VK_TO_VSC_EX</c>: o byte alto 0xE0 ou 0xE1 marca o prefixo).
    /// Vai pelo código de varredura (que os jogos leem), com a marca de tecla estendida quando o Windows ou o teclado de
    /// quem assiste dizem que é (setas, Insert/Delete, Ctrl e Alt da direita, Enter do teclado numérico, Num Lock).
    /// Sem código de varredura, ou com o prefixo 0xE1 (Pause), vai pelo código virtual: o 0x1D do Pause sozinho seria o Ctrl.
    /// </summary>
    public static (bool UseScanCode, ushort Code, bool Extended) KeyPlan(ushort virtualKey, uint scanEx, bool extended)
    {
        var prefix = scanEx & 0xFF00;
        if (prefix == 0xE100) return (false, virtualKey, false);
        if ((scanEx & 0xFF) == 0) return (false, virtualKey, extended);
        return (true, (ushort)(scanEx & 0xFF), prefix == 0xE000 || extended);
    }
}

/// <summary>
/// (1.6.3) O controle de jogo de quem assiste: só manda quando o estado muda e, quando o controle é desligado (pilha, cabo)
/// com algo apertado, manda o controle parado uma vez. Sem isso, o botão ou o analógico ficavam presos no PC do host.
/// </summary>
public sealed class GamepadSampler
{
    private GamepadState _last;

    /// <summary>O que mandar agora (null: nada mudou). <paramref name="read"/> null: nenhum controle ligado.</summary>
    public GamepadState? Next(GamepadState? read)
    {
        var now = read ?? GamepadState.Neutral;
        if (now == _last) return null;
        _last = now;
        return now;
    }

    /// <summary>Esquece o último estado (o host já soltou tudo).</summary>
    public void Reset() => _last = GamepadState.Neutral;
}
