using ScreenFlow.Core.Network;
using ScreenFlow.Core.PrivateNetwork;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Mobile;

public enum LinkKind { None, Space, PrivateRoom, Computer, PrivateNetwork, Invalid }

/// <summary>O que um link pede. Nada acontece antes de a pessoa confirmar na tela.</summary>
public sealed record AppLink(LinkKind Kind, string? Code = null, string? Name = null, WatchTarget? Computer = null, string? Problem = null);

/// <summary>
/// Os links <c>screenflow://</c> e os códigos colados. Aceita só o que entende por inteiro: convite de servidor (SF2, SF3),
/// de sala privada (SF1) e "assistir este endereço" (só de rede privada ou VPN).
/// </summary>
public static class InviteLinks
{
    public const string Scheme = "screenflow";
    private const int MaxLength = 512;

    public static string ForCode(string code) => $"{Scheme}://convite/{code}";
    public static string ForComputer(string host, int port) => $"{Scheme}://assistir/{host}:{port}";

    public static AppLink Parse(string? text)
    {
        text = text?.Trim();
        if (string.IsNullOrEmpty(text)) return new(LinkKind.None);
        if (text.Length > MaxLength || text.Any(char.IsControl)) return Bad("O link é grande demais ou tem caracteres estranhos.");
        if (!text.StartsWith(Scheme + ":", StringComparison.OrdinalIgnoreCase)) return Code(text);
        if (DeepLink.Parse([text]) is { Kind: DeepLinkKind.Invite }) return new(LinkKind.PrivateNetwork, Problem: "Este convite é da rede privada do ScreenFlow 1.9, que só existe no PC. Peça um convite de servidor ou use o Tailscale.");
        if (!Uri.TryCreate(text, UriKind.Absolute, out var uri) || uri.UserInfo.Length > 0 || uri.Query.Length > 0 || uri.Fragment.Length > 0) return Bad("O link não é um convite do ScreenFlow.");
        var value = Uri.UnescapeDataString(uri.AbsolutePath.Trim('/'));
        return uri.Host.ToLowerInvariant() switch
        {
            "convite" => Code(value),
            "assistir" => Watch(value),
            _ => Bad("O link não é um convite do ScreenFlow."),
        };
    }

    private static AppLink Code(string code)
    {
        if (SpaceInvite.TryParse(code, out var space)) return new(LinkKind.Space, code, space.Name);
        if (RoomInvite.TryParse(code, out _)) return new(LinkKind.PrivateRoom, code, "Sala privada");
        return Bad("O convite não abriu: confira se ele foi copiado inteiro.");
    }

    private static AppLink Watch(string value)
    {
        if (ComputerFinder.Parse(value) is not { } target || !System.Net.IPAddress.TryParse(target.Host, out var address)) return Bad("O endereço do link não é válido.");
        // Um link de fora não pode apontar o celular para um endereço qualquer da internet.
        return LocalNetworks.Classify(null, null, address) == NetworkKind.Other ? Bad("O link aponta para fora das suas redes. Digite o endereço à mão se confia nele.") : new(LinkKind.Computer, Name: target.Host, Computer: target);
    }

    private static AppLink Bad(string problem) => new(LinkKind.Invalid, Problem: problem);
}
