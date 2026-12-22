using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Network;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Quanta confiança dá cada conclusão do diagnóstico. Nunca se afirma CGNAT só porque um teste falhou.</summary>
public enum Certainty { Low, Medium, High }

public enum Finding
{
    /// <summary>O endereço WAN do roteador (UPnP) está em 100.64.0.0/10: CGNAT da operadora.</summary>
    CgnatSharedSpace,
    /// <summary>O endereço WAN do roteador é privado (10/8, 172.16/12, 192.168/16): este roteador está atrás de outro NAT.</summary>
    DoubleNat,
    /// <summary>O WAN do roteador é público mas diferente do que o STUN viu: outro NAT, VPN ou mais de uma saída.</summary>
    WanDiffersFromObserved,
    /// <summary>O endereço de fora visto pelo STUN está em 100.64.0.0/10.</summary>
    ObservedInSharedSpace,
    /// <summary>O WAN do roteador é igual ao que o STUN viu: tem IPv4 público.</summary>
    PublicIpv4,
    /// <summary>Não deu para comparar o WAN do roteador (sem UPnP): CGNAT não pode ser confirmado nem descartado.</summary>
    WanUnknown,
    /// <summary>O NAT usa uma porta diferente para cada destino (simétrico): furar NAT dificilmente funciona.</summary>
    SymmetricNat,
    /// <summary>O NAT usa a mesma porta para qualquer destino: dá para furar com a ajuda de um terceiro.</summary>
    ConeNat,
    /// <summary>Há IPv6 global neste PC (o alcance de fora não foi comprovado).</summary>
    GlobalIpv6,
    /// <summary>Não há IPv6 global.</summary>
    NoGlobalIpv6,
    /// <summary>O mapeamento UPnP foi criado e confirmado.</summary>
    UpnpMapped,
    UpnpNotFound,
    UpnpFailed,
    /// <summary>O STUN não respondeu (sem internet, bloqueado ou servidor fora do ar).</summary>
    StunUnavailable,
}

public sealed record Evidence(Finding Finding, Certainty Certainty, string Reason);

/// <summary>Próximas ações recomendadas. Só entram as que fazem sentido para o diagnóstico (ex.: nada de abrir porta em CGNAT).</summary>
public enum NextAction
{
    /// <summary>Nada a fazer: o host tem como receber conexões.</summary>
    None,
    CheckWindowsFirewall,
    EnableUpnp,
    ReserveLocalAddress,
    ForwardUdpPort,
    AskIspForPublicIpv4OrIpv6,
    AllowIpv6InFirewall,
    CheckModemWanAddress,
    UseRelayIfAvailable,
}

public sealed record ConnectivityInputs(
    IReadOnlyList<IPAddress> LocalIpv4,
    IReadOnlyList<IPAddress> LocalIpv6,
    IPEndPoint? StunMapped,
    NatMapping Mapping,
    UpnpStatus Upnp,
    bool StunTried);

public sealed record ConnectivityReport(
    IReadOnlyList<Evidence> Evidence,
    IReadOnlyList<NextAction> Actions,
    IPAddress? PublicIpv4,
    bool HostLikelyReachableFromInternet,
    bool NeedsThirdPartyToConnect)
{
    public bool Has(Finding finding) => Evidence.Any(e => e.Finding == finding);

    public Certainty? CertaintyOf(Finding finding) => Evidence.FirstOrDefault(e => e.Finding == finding)?.Certainty;

    /// <summary>O IP público de forma que dê para mostrar em tela sem entregar tudo (por padrão, mascarado).</summary>
    public string PublicIpv4Masked => PublicIpv4 is null ? "N/D" : Privacy.Mask(PublicIpv4);
}

public static class Connectivity
{
    public static bool IsSharedAddressSpace(IPAddress address)
    {
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (address.AddressFamily != AddressFamily.InterNetwork) return false;
        var b = address.GetAddressBytes();
        return b[0] == 100 && (b[1] & 0xC0) == 64;
    }

    /// <summary>IPv6 que pode ser alcançado da internet em princípio: não é loopback, link-local (fe80::), local único (fc00::/7), multicast, 6to4 nem Teredo.</summary>
    public static bool IsGlobalIpv6(IPAddress address)
    {
        if (address.AddressFamily != AddressFamily.InterNetworkV6 || address.IsIPv4MappedToIPv6) return false;
        if (IPAddress.IsLoopback(address) || address.IsIPv6LinkLocal || address.IsIPv6SiteLocal || address.IsIPv6UniqueLocal || address.IsIPv6Multicast || address.Equals(IPAddress.IPv6Any)) return false;
        var b = address.GetAddressBytes();
        if (b[0] == 0x20 && b[1] == 0x02) return false;                                   // 6to4
        if (b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && b[3] == 0) return false;          // Teredo
        if (b[0] == 0x20 && b[1] == 0x01 && b[2] == 0x0D && b[3] == 0xB8) return false;    // documentação
        return (b[0] & 0xE0) == 0x20;                                                       // 2000::/3
    }

    /// <summary>
    /// Endereço de alguém na internet (não LAN, não CGNAT/Tailscale, não Radmin 26/8): IPv4 público ou IPv6 global. Um par autenticado
    /// que chegou direto de um desses comprova que este PC recebe conexões diretas de fora.
    /// </summary>
    public static bool IsInternetAddress(IPAddress address)
    {
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        return address.AddressFamily == AddressFamily.InterNetwork ? IsPublicIpv4(address) && !RadminAddress.IsRadmin(address) : IsGlobalIpv6(address);
    }

    public static bool IsPublicIpv4(IPAddress address)
    {
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (address.AddressFamily != AddressFamily.InterNetwork || LocalNetworks.IsPrivate(address) || IsSharedAddressSpace(address) || IPAddress.IsLoopback(address)) return false;
        var b = address.GetAddressBytes();
        return !(b[0] == 0 || b[0] >= 224 || b[0] == 169 && b[1] == 254);
    }

    /// <summary>Junta o que foi medido e conclui com o grau de certeza de cada coisa, e só sugere o que ajuda no caso.</summary>
    public static ConnectivityReport Analyze(ConnectivityInputs input)
    {
        var evidence = new List<Evidence>();
        var wan = input.Upnp.ExternalAddress;
        var observed = input.StunMapped?.Address;
        IPAddress? publicIpv4 = null;
        var behindCgnat = false;

        if (!input.StunTried || input.StunMapped is null)
            evidence.Add(new Evidence(Finding.StunUnavailable, Certainty.High, "Nenhum servidor STUN respondeu: sem internet, bloqueio ou servidores fora do ar."));

        if (wan is not null)
        {
            if (IsSharedAddressSpace(wan))
            {
                evidence.Add(new Evidence(Finding.CgnatSharedSpace, Certainty.High, $"O roteador informa o endereço WAN {Privacy.Mask(wan)}, na faixa 100.64.0.0/10 reservada ao CGNAT."));
                behindCgnat = true;
            }
            else if (LocalNetworks.IsPrivate(wan))
            {
                evidence.Add(new Evidence(Finding.DoubleNat, Certainty.High, $"O roteador informa o endereço WAN {Privacy.Mask(wan)}, que é privado: há outro NAT antes dele (modem da operadora em modo roteador ou CGNAT)."));
                behindCgnat = true;
            }
            else if (observed is not null && !wan.Equals(observed))
            {
                evidence.Add(new Evidence(Finding.WanDiffersFromObserved, Certainty.Medium, $"O WAN do roteador ({Privacy.Mask(wan)}) é diferente do endereço visto de fora ({Privacy.Mask(observed)}): pode haver CGNAT com faixa pública, VPN ou mais de uma saída."));
                behindCgnat = true;
            }
            else if (observed is not null && IsPublicIpv4(wan))
            {
                evidence.Add(new Evidence(Finding.PublicIpv4, Certainty.High, "O endereço do roteador é o mesmo que a internet enxerga: há IPv4 público."));
                publicIpv4 = wan;
            }
        }
        else
        {
            if (observed is not null && IsSharedAddressSpace(observed))
            {
                evidence.Add(new Evidence(Finding.ObservedInSharedSpace, Certainty.High, "O endereço visto de fora está em 100.64.0.0/10: CGNAT."));
                behindCgnat = true;
            }
            else if (observed is not null)
            {
                evidence.Add(new Evidence(Finding.WanUnknown, Certainty.Low, "Sem UPnP não dá para ler o endereço WAN do roteador: não é possível confirmar nem descartar CGNAT. Confira o endereço de WAN na página do modem e compare com o endereço público."));
                // Mesmo endereço local e visto de fora (PC ligado direto): IPv4 público.
                if (input.LocalIpv4.Any(a => a.Equals(observed)) && IsPublicIpv4(observed))
                {
                    publicIpv4 = observed;
                    evidence.Add(new Evidence(Finding.PublicIpv4, Certainty.High, "Este PC tem o endereço público direto (sem NAT)."));
                }
            }
        }

        switch (input.Mapping)
        {
            case NatMapping.EndpointDependent:
                evidence.Add(new Evidence(Finding.SymmetricNat, Certainty.High, "O NAT escolhe uma porta de fora diferente para cada destino (simétrico): furar o NAT dificilmente funciona."));
                break;
            case NatMapping.EndpointIndependent:
                evidence.Add(new Evidence(Finding.ConeNat, Certainty.Medium, "O NAT mantém a mesma porta de fora para qualquer destino: furar o NAT é possível com a ajuda de um terceiro (a filtragem não foi medida)."));
                break;
        }

        var hasIpv6 = input.LocalIpv6.Any(IsGlobalIpv6);
        evidence.Add(hasIpv6
            ? new Evidence(Finding.GlobalIpv6, Certainty.Medium, "Este PC tem IPv6 global. Se ele é alcançável de fora depende do firewall do modem e do Windows (não comprovado sem um teste externo).")
            : new Evidence(Finding.NoGlobalIpv6, Certainty.High, "Este PC não tem endereço IPv6 global."));

        switch (input.Upnp.State)
        {
            case UpnpState.Mapped: evidence.Add(new Evidence(Finding.UpnpMapped, Certainty.High, $"O roteador confirmou o mapeamento UDP {input.Upnp.ExternalPort}.")); break;
            case UpnpState.NotFound: evidence.Add(new Evidence(Finding.UpnpNotFound, Certainty.Medium, "Nenhum roteador respondeu ao UPnP (desligado ou não suportado).")); break;
            case UpnpState.Failed: evidence.Add(new Evidence(Finding.UpnpFailed, Certainty.High, input.Upnp.Detail ?? "O roteador recusou o mapeamento.")); break;
        }

        // Alcançável por IPv4 só com IPv4 público e a porta aberta de verdade (mapeamento confirmado, ou o PC com o endereço público direto).
        // O IPv6 nunca entra aqui: o alcance de fora dele só se prova com um teste externo.
        var directPublic = observed is not null && input.LocalIpv4.Any(a => a.Equals(observed)) && IsPublicIpv4(observed);
        var reachable = !behindCgnat && publicIpv4 is not null && (input.Upnp.State == UpnpState.Mapped || directPublic);
        var needsThirdParty = !reachable;
        return new ConnectivityReport(evidence, Advise(input, evidence, behindCgnat, hasIpv6, publicIpv4 is not null, reachable), publicIpv4, reachable, needsThirdParty);
    }

    private static IReadOnlyList<NextAction> Advise(ConnectivityInputs input, List<Evidence> evidence, bool behindCgnat, bool hasIpv6, bool hasPublicIpv4, bool reachable)
    {
        var actions = new List<NextAction>();
        if (reachable) return [NextAction.None];
        if (evidence.Any(e => e.Finding == Finding.StunUnavailable)) actions.Add(NextAction.CheckWindowsFirewall);
        if (behindCgnat)
        {
            // Encaminhar porta no modem de casa não resolve CGNAT: o caminho é a operadora, ou IPv6.
            if (hasIpv6) actions.Add(NextAction.AllowIpv6InFirewall);
            actions.Add(NextAction.AskIspForPublicIpv4OrIpv6);
            actions.Add(NextAction.UseRelayIfAvailable);
            return actions;
        }
        if (evidence.Any(e => e.Finding == Finding.WanUnknown))
        {
            actions.Add(NextAction.CheckModemWanAddress);
        }
        if (hasPublicIpv4 || evidence.Any(e => e.Finding is Finding.WanUnknown or Finding.UpnpNotFound or Finding.UpnpFailed))
        {
            if (input.Upnp.State != UpnpState.Mapped)
            {
                actions.Add(NextAction.EnableUpnp);
                actions.Add(NextAction.ReserveLocalAddress);
                actions.Add(NextAction.ForwardUdpPort);
            }
            actions.Add(NextAction.CheckWindowsFirewall);
        }
        if (hasIpv6) actions.Add(NextAction.AllowIpv6InFirewall);
        if (evidence.Any(e => e.Finding == Finding.SymmetricNat)) actions.Add(NextAction.UseRelayIfAvailable);
        return actions.Distinct().ToList();
    }
}
