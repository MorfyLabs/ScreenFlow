using ScreenFlow.Core.Protocol;

namespace ScreenFlow.Mobile;

/// <summary>Uma opção do menu de qualidade: o que mostrar, se é a atual e o que pedir ao host.</summary>
public sealed record QualityChoice(string Label, bool Current, string Resolution, int Fps, bool Adaptive);

/// <summary>
/// As opções de qualidade que o player oferece (as mesmas do PC): na tela, resolução e FPS separados; na câmera, os
/// formatos juntos; e "Automática", que deixa o host baixar sozinho quando a rede aperta.
/// </summary>
public static class QualityMenu
{
    public static IReadOnlyList<QualityChoice> Choices(RemoteStateMessage remote)
    {
        var list = new List<QualityChoice>();
        if (!remote.CanChangeQuality) return list;
        var fps = remote.Fps > 0 ? remote.Fps : 30;
        bool Fixed(string resolution, int rate) => !remote.Adaptive && string.Equals(remote.Resolution, resolution, StringComparison.OrdinalIgnoreCase) && remote.Fps == rate;
        if (remote.CameraQualities.Length > 0)
        {
            foreach (var q in remote.CameraQualities) list.Add(new($"{q.Resolution} · {q.Fps} FPS", Fixed(q.Resolution, q.Fps), q.Resolution, q.Fps, false));
        }
        else
        {
            foreach (var r in remote.Resolutions)
                list.Add(new(r, !remote.Adaptive && string.Equals(r, remote.Resolution, StringComparison.OrdinalIgnoreCase), r, fps, false));
            foreach (var f in remote.FrameRates)
                list.Add(new($"{f} FPS", !remote.Adaptive && f == remote.Fps, remote.Resolution, f, false));
        }
        if (list.Count == 0) return list;
        list.Add(new("Automática", remote.Adaptive, remote.Resolution, fps, true));
        return list;
    }

    /// <summary>"1080p · 60 FPS" (e "fixa" quando não baixa sozinha); "Qualidade" enquanto o host não disse.</summary>
    public static string Describe(RemoteStateMessage remote)
        => remote.Resolution.Length > 0 && remote.Fps > 0 ? $"{remote.Resolution} · {remote.Fps} FPS{(remote.Adaptive ? "" : " fixa")}" : "Qualidade";
}
