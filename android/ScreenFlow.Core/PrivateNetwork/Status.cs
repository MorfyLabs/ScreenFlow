using System.Net;
using System.Net.Sockets;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>O caminho real que os pacotes autenticados estão fazendo (nunca um palpite).</summary>
public enum PathKind
{
    /// <summary>Sem pacote autenticado recebido: ainda não há caminho confirmado.</summary>
    None,
    /// <summary>Conexão direta por IPv4 (rede local, IPv4 público ou porta mapeada).</summary>
    Ipv4Direct,
    /// <summary>Conexão direta por IPv6.</summary>
    Ipv6Direct,
    /// <summary>
    /// Pelo relay (TURN), com o trecho entre o relay e o outro lado em IPv4. Os dados continuam cifrados de ponta a ponta. A família
    /// descreve o endereço de relay em uso, não a ligação deste PC até o servidor TURN (que pode ser de outra família).
    /// </summary>
    RelayIpv4,
    /// <summary>Pelo relay (TURN), com o trecho entre o relay e o outro lado em IPv6 (ver <see cref="RelayIpv4"/>).</summary>
    RelayIpv6,
}

public enum PeerState { Offline, WaitingApproval, Online, Revoked }

/// <summary>Um membro como a tela do host mostra: estado, endereço, caminho e latência medidos de verdade (null = N/D).</summary>
public sealed record PeerStatus(
    string Id, string Name, string Fingerprint, PeerState State, uint Address, PathKind Path, double? RttMs,
    DateTimeOffset? LastSeen, long BytesIn, long BytesOut, MemberPermissions Permissions, bool FromInternet = false);

public enum ConnectionState { Stopped, Connecting, WaitingApproval, Connected, Reconnecting, Refused, Closed }

public enum JoinOutcomeKind { Connected, WaitingApproval, Refused, Unreachable, Incompatible, HostMismatch, PrefixConflict, InvalidInvite }

public sealed record JoinOutcome(JoinOutcomeKind Kind, JoinDecision? Decision = null, JoinReason Reason = JoinReason.None, string? Detail = null);

/// <summary>Nome da rede e dos outros membros que o host mostra ao convidado.</summary>
public sealed record RemotePeer(string Name, bool Online, uint Address);

/// <summary>Esconde o que não precisa aparecer em log nem em captura de tela (IP público inteiro).</summary>
public static class Privacy
{
    public static string Mask(IPAddress? address)
    {
        if (address is null) return "-";
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        var b = address.GetAddressBytes();
        return address.AddressFamily == AddressFamily.InterNetwork ? $"{b[0]}.{b[1]}.*.*" : $"{b[0]:x2}{b[1]:x2}:{b[2]:x2}{b[3]:x2}:****";
    }

    public static string Mask(IPEndPoint? endpoint) => endpoint is null ? "-" : $"{Mask(endpoint.Address)}:{endpoint.Port}";
}
