namespace ScreenFlow.Core.Chat;

/// <summary>
/// (1.7.3) As larguras das colunas do chat (canais à esquerda, membros à direita), que a pessoa ajusta arrastando a
/// divisa. Sem escolha guardada, valem as automáticas. A conversa no meio nunca fica estreita demais: se a janela não
/// tiver espaço, as colunas encolhem (até o mínimo), sem mudar o que ficou guardado.
/// </summary>
public static class ChatColumns
{
    public const double MinChannels = 180;
    public const double MaxChannels = 420;
    public const double MinMembers = 200;
    public const double MaxMembers = 440;

    /// <summary>A conversa no meio fica com pelo menos isto.</summary>
    public const double MinConversation = 380;

    /// <summary>A largura guardada dentro dos limites (null quando não há escolha ou o número não presta).</summary>
    public static double? CleanChannels(double? width) => Clean(width, MinChannels, MaxChannels);

    public static double? CleanMembers(double? width) => Clean(width, MinMembers, MaxMembers);

    private static double? Clean(double? width, double min, double max)
        => width is { } value && double.IsFinite(value) && value > 0 ? Math.Round(Math.Clamp(value, min, max)) : null;

    /// <summary>
    /// As larguras que cabem: <paramref name="available"/> é a largura da área (canais + conversa + membros);
    /// <paramref name="members"/> 0 quando a coluna de membros está fechada. Encolhe primeiro os membros, depois os canais.
    /// </summary>
    public static (double Channels, double Members) Fit(double available, double channels, double members)
    {
        if (!double.IsFinite(available) || available <= 0) return (channels, members);
        var excess = channels + members + MinConversation - available;
        if (excess <= 0) return (channels, members);
        if (members > 0)
        {
            var take = Math.Min(excess, Math.Max(0, members - MinMembers));
            members -= take;
            excess -= take;
        }
        if (excess > 0) channels -= Math.Min(excess, Math.Max(0, channels - MinChannels));
        return (channels, members);
    }
}
