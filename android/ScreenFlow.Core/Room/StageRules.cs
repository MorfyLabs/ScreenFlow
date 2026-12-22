namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.7.0) O canal de voz "Palco": num servidor com dono, só fala quem modera (o dono, ou um cargo com a permissão de
/// expulsar, ou Administrador); os outros ouvem. Quem recebe a voz é que confere (o ScreenFlow 1.7 não toca a voz de quem não pode
/// falar), então o protocolo não muda: versões antigas continuam ouvindo todo mundo. Na sala da rede (sem dono nem
/// cargos) o Palco é só o jeito de mostrar: todo mundo pode falar.
/// </summary>
public static class StageRules
{
    public const string ChannelName = "Palco";

    /// <summary>
    /// A permissão que deixa falar no Palco: expulsar (quem modera). Criar canais não serve: o "@todos" já tem por padrão.
    /// </summary>
    public const SpacePermission SpeakPermission = SpacePermission.Kick;

    /// <summary>O canal de voz com este nome é um Palco.</summary>
    public static bool IsStage(string? channelName)
        => channelName is not null && string.Equals(channelName.Trim(), ChannelName, StringComparison.OrdinalIgnoreCase);

    /// <summary>
    /// <paramref name="member"/> pode falar no Palco. Sem cargos (sala da rede, ou servidor ainda sem dono) todo mundo pode.
    /// </summary>
    public static bool CanSpeak(SpaceGovernanceState? rules, Guid member)
    {
        if (rules?.Charter is null) return true;
        return rules.IsOwner(member) || rules.Can(member, SpeakPermission);
    }
}
