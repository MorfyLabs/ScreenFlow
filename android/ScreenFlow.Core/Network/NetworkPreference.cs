namespace ScreenFlow.Core.Network;

/// <summary>
/// (1.6.0) A rede que a pessoa prefere para transmitir e para a call: "auto", "radmin", "tailscale" ou "local".
/// A escolha só decide qual rede vem primeiro; se ela não estiver ligada, cai no automático. (1.7.3) O automático põe o
/// Tailscale primeiro e só usa o Radmin VPN quando o Tailscale não está ligado (depois a rede local).
/// </summary>
public static class NetworkPreference
{
    public const string Auto = "auto";

    public static readonly IReadOnlyList<string> Values = [Auto, "radmin", "tailscale", "local"];

    /// <summary>O valor guardado, ou "auto" quando vier vazio ou desconhecido (arquivo de configuração editado à mão).</summary>
    public static string Clean(string? value)
    {
        var text = value?.Trim().ToLowerInvariant();
        return text is not null && Values.Contains(text) ? text : Auto;
    }

    public static NetworkKind? KindOf(string? value) => Clean(value) switch
    {
        "radmin" => NetworkKind.Radmin,
        "tailscale" => NetworkKind.Tailscale,
        "local" => NetworkKind.Local,
        _ => null,
    };

    public static string Label(string? value) => Clean(value) switch
    {
        "radmin" => "Radmin VPN",
        "tailscale" => "Tailscale",
        "local" => "Rede local",
        _ => "Automática (Tailscale primeiro)",
    };

    /// <summary>
    /// A opção que vale: a da rede preferida (se existir), senão a primeira na ordem <see cref="AutoOrder"/>.
    /// Null quando não há opção nenhuma.
    /// </summary>
    /// <summary>(1.7.3) A ordem do automático: Tailscale, Radmin VPN, rede local, outras.</summary>
    public static readonly IReadOnlyList<NetworkKind> AutoOrder = [NetworkKind.Tailscale, NetworkKind.Radmin, NetworkKind.Local, NetworkKind.Other];

    /// <summary>(1.7.3) Posição da rede no automático (menor vem antes).</summary>
    public static int Rank(NetworkKind kind) => kind switch
    {
        NetworkKind.Tailscale => 0,
        NetworkKind.Radmin => 1,
        NetworkKind.Local => 2,
        _ => 3,
    };

    public static T? Pick<T>(string? preference, IReadOnlyList<T> options, Func<T, NetworkKind> kindOf) where T : class
    {
        if (KindOf(preference) is { } wanted && options.FirstOrDefault(o => kindOf(o) == wanted) is { } chosen) return chosen;
        foreach (var kind in AutoOrder)
            if (options.FirstOrDefault(o => kindOf(o) == kind) is { } found) return found;
        return options.FirstOrDefault();
    }
}
