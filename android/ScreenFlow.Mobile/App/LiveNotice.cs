namespace ScreenFlow.Mobile;

public enum LiveAction { Pause, Microphone, AppSound, Stop }

/// <summary>Um botão do aviso: <paramref name="Off"/> marca o que está cortado (microfone mudo, pausado).</summary>
public sealed record LiveButton(LiveAction Action, string Label, bool Off);

/// <summary>
/// O que o aviso fixo da transmissão mostra. O microfone e o som dos apps só aparecem quando a transmissão os capturou
/// (<c>null</c> = não há essa fonte).
/// </summary>
public sealed record LiveNotice(string Title, string Text, IReadOnlyList<LiveButton> Buttons, bool Controlled = false)
{
    public static LiveNotice Describe(bool paused, int watching, string summary, bool? micMuted, bool? appSoundMuted, string? controller = null)
    {
        var buttons = new List<LiveButton> { new(LiveAction.Pause, paused ? "Continuar" : "Pausar", paused) };
        if (micMuted is { } mic) buttons.Add(new(LiveAction.Microphone, mic ? "Mic mudo" : "Microfone", mic));
        if (appSoundMuted is { } sound) buttons.Add(new(LiveAction.AppSound, sound ? "Som mudo" : "Som", sound));
        buttons.Add(new(LiveAction.Stop, "Parar", false));
        var who = watching switch { 0 => "ninguém assistindo", 1 => "1 assistindo", _ => $"{watching} assistindo" };
        var text = controller is null ? $"{who} · {summary}" : $"{controller} está controlando o celular · {who}";
        return new(paused ? "Transmissão pausada" : "Você está transmitindo", text, buttons, controller is not null);
    }

    /// <summary>Muda quando algo visível muda (para não redesenhar o aviso a cada segundo à toa).</summary>
    public string Signature => $"{Title}|{Text}|{string.Join(",", Buttons.Select(b => b.Label))}";
}
