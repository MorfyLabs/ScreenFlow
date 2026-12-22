namespace ScreenFlow.Core.Media;

/// <summary>
/// (1.7.3) O som escolhido em "O que transmitir", antes de entrar ao vivo: sem som, o som do PC ou só o som de um app.
/// </summary>
public sealed record StreamSound(bool On, MutedApp? OnlyApp)
{
    public static readonly StreamSound Off = new(false, null);
    public static readonly StreamSound WholePc = new(true, null);
    public static StreamSound App(MutedApp app) => new(true, app);

    public string Label => !On ? "Sem som" : OnlyApp is { } app ? $"Só o som de {app.Name}" : "Som do PC (sem a voz da chamada)";
}

public static class StreamPicks
{
    /// <summary>
    /// O som que já vem marcado ao escolher uma fonte: numa janela, só o som do app dela (se ele aparece na lista e o
    /// Windows separa som por app); num monitor, o som do PC. Sem som continua sem som.
    /// </summary>
    public static StreamSound DefaultSound(CaptureKind kind, string? windowExe, IReadOnlyList<MutedApp> apps, bool perAppSupported, bool soundWanted)
    {
        if (!soundWanted) return StreamSound.Off;
        if (kind == CaptureKind.Window && perAppSupported && windowExe is not null
            && apps.FirstOrDefault(a => string.Equals(a.Exe, MutedApp.NormalizeExe(windowExe), StringComparison.OrdinalIgnoreCase)) is { } app)
            return StreamSound.App(app);
        return StreamSound.WholePc;
    }

    /// <summary>As opções de som da lista: sem som (fora da festa), o PC e cada app (os que tocam agora primeiro, sem repetir).</summary>
    public static IReadOnlyList<StreamSound> SoundOptions(IEnumerable<(MutedApp App, bool Playing)> running, bool perAppSupported, bool allowOff)
    {
        var list = new List<StreamSound>();
        if (allowOff) list.Add(StreamSound.Off);
        list.Add(StreamSound.WholePc);
        if (!perAppSupported) return list;
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var (app, _) in running.OrderByDescending(r => r.Playing).ThenBy(r => r.App.Name, StringComparer.CurrentCultureIgnoreCase))
            if (seen.Add(app.Exe)) list.Add(StreamSound.App(app));
        return list;
    }
}
