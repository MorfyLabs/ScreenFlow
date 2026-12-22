namespace ScreenFlow.Core;

/// <summary>
/// (1.8.3) "Todos os monitores": uma transmissão só com a área de trabalho de todas as telas lado a lado, do jeito que o
/// Windows as organiza (cada monitor na posição dele; o que não é tela fica preto). Aqui só a conta, sem Windows.
/// </summary>
public static class MonitorLayout
{
    /// <summary>O "nome do dispositivo" do monitor sintético que representa todos eles (nenhum monitor real tem esse nome).</summary>
    public const string AllId = "*todos*";

    /// <summary>Só vale juntar quando há mais de um monitor.</summary>
    public static bool CanCombine(IReadOnlyList<DisplayMonitor> monitors) => monitors.Count(m => m is { Width: > 0, Height: > 0 }) >= 2;

    /// <summary>O retângulo (no desktop do Windows) que cobre todos os monitores, com tamanho par.</summary>
    public static (int X, int Y, int Width, int Height) BoundingBox(IReadOnlyList<DisplayMonitor> monitors)
    {
        var real = monitors.Where(m => m is { Width: > 0, Height: > 0 }).ToArray();
        if (real.Length == 0) return (0, 0, 0, 0);
        var left = real.Min(m => m.X);
        var top = real.Min(m => m.Y);
        var right = real.Max(m => m.X + m.Width);
        var bottom = real.Max(m => m.Y + m.Height);
        return (left, top, (right - left + 1) & ~1, (bottom - top + 1) & ~1);
    }

    /// <summary>Onde o monitor fica dentro da imagem que junta todos (canto de cima, à esquerda).</summary>
    public static (int X, int Y) OffsetOf(DisplayMonitor monitor, IReadOnlyList<DisplayMonitor> monitors)
    {
        var box = BoundingBox(monitors);
        return (monitor.X - box.X, monitor.Y - box.Y);
    }

    /// <summary>O monitor "de mentira" que cobre todos: serve de moldura para o recorte, o mouse remoto e a miniatura.</summary>
    public static DisplayMonitor Combine(IReadOnlyList<DisplayMonitor> monitors)
    {
        var box = BoundingBox(monitors);
        return new DisplayMonitor(AllId, "Todos os monitores", box.Width, box.Height, monitors.Max(m => m.RefreshRateHz), IsPrimary: false, box.X, box.Y);
    }

    public static bool IsAll(string? id) => id == AllId;

    /// <summary>Acha o monitor do alvo: o real pelo nome do dispositivo, ou o que cobre todos.</summary>
    public static DisplayMonitor? Find(IReadOnlyList<DisplayMonitor> monitors, string? id)
        => IsAll(id) ? (CanCombine(monitors) ? Combine(monitors) : null) : monitors.FirstOrDefault(m => m.DeviceName == id);
}
