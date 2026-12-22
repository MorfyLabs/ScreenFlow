using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using ScreenFlow.Core.Network;

namespace ScreenFlow.Core.PrivateNetwork;

public enum CandidateSource
{
    /// <summary>IPv6 global deste PC: sem NAT, só o firewall decide.</summary>
    Ipv6Global,
    /// <summary>Endereço e porta externos que o roteador confirmou por UPnP (<see cref="PortMapper"/>).</summary>
    MappedPort,
    /// <summary>IPv4 público numa interface deste PC (PC ligado direto à operadora, sem NAT).</summary>
    PublicIpv4,
    /// <summary>IPv4 privado ou IPv6 local: só serve para quem está na mesma rede.</summary>
    Lan,
}

public sealed record LocalAddress(string Adapter, IPAddress Address, bool IsUp, bool IsTemporaryIpv6 = false);

public sealed record Candidate(IPEndPoint Endpoint, CandidateSource Source);

/// <summary>
/// Os endereços onde este host aceita conexão, para o convite (no máximo <see cref="Invite.MaxEndpoints"/>), na ordem em que
/// vale a pena tentar: IPv6, porta mapeada por UPnP, IPv4 público, rede local.
/// </summary>
/// <remarks>
/// O endereço que o STUN vê (mapeamento "de fora" do NAT) <b>não</b> entra aqui de propósito: ele só vale para furar NAT com o
/// outro lado também mandando pacotes, e listá-lo como contato direto seria prometer um caminho que ninguém provou. Redes do
/// Radmin e do Tailscale também ficam de fora: elas têm o caminho próprio do app, e o convite não precisa contar a quem o recebe
/// que este PC está nelas. O único endereço "de fora" que entra sem prova é o que a <b>pessoa digitou</b> (porta que ela mesma
/// encaminhou no roteador): <see cref="WithManualPublic"/>, só IPv4 realmente público e sem dizer que o caminho funciona.
/// </remarks>
public static class CandidateGatherer
{
    public static IReadOnlyList<Candidate> Gather(
        IEnumerable<LocalAddress> locals,
        int port,
        IPEndPoint? mappedByUpnp = null,
        Ipv4Prefix? ownPrefix = null,
        bool includeLan = true,
        int max = Invite.MaxEndpoints)
    {
        if (port is < 1 or > 65535 || max < 1) return [];
        var found = new List<Candidate>();
        var up = locals.Where(l => l.IsUp).ToList();

        var v6 = up.Where(l => l.Address.AddressFamily == AddressFamily.InterNetworkV6 && Connectivity.IsGlobalIpv6(l.Address)).ToList();
        // O endereço temporário (de privacidade) muda por dia: no convite só serve se não houver um estável.
        var chosenV6 = v6.Any(l => !l.IsTemporaryIpv6) ? v6.Where(l => !l.IsTemporaryIpv6) : v6;
        foreach (var local in chosenV6) Add(found, new IPEndPoint(local.Address, port), CandidateSource.Ipv6Global);

        if (mappedByUpnp is not null && mappedByUpnp.Port is >= 1 and <= 65535 && Connectivity.IsPublicIpv4(mappedByUpnp.Address))
            Add(found, mappedByUpnp, CandidateSource.MappedPort);

        // 26.0.0.0/8 (Radmin) não é privado para o `IsPublicIpv4`, mas também não é um IP público deste PC.
        foreach (var local in up.Where(l => l.Address.AddressFamily == AddressFamily.InterNetwork && Connectivity.IsPublicIpv4(l.Address)
                     && LocalNetworks.Classify(l.Adapter, null, l.Address) is not (NetworkKind.Radmin or NetworkKind.Tailscale)))
            Add(found, new IPEndPoint(local.Address, port), CandidateSource.PublicIpv4);

        if (includeLan)
        {
            foreach (var local in up)
            {
                var address = local.Address;
                if (address.AddressFamily == AddressFamily.InterNetwork)
                {
                    if (!LocalNetworks.IsPrivate(address)) continue;
                    if (LocalNetworks.Classify(local.Adapter, null, address) is NetworkKind.Radmin or NetworkKind.Tailscale) continue;
                    if (ownPrefix is { } own && own.Contains(address)) continue;
                    Add(found, new IPEndPoint(address, port), CandidateSource.Lan);
                }
                else if (address.AddressFamily == AddressFamily.InterNetworkV6 && address.IsIPv6UniqueLocal)
                {
                    Add(found, new IPEndPoint(address, port), CandidateSource.Lan);
                }
            }
        }
        return found.Take(max).ToList();
    }

    /// <summary>
    /// Acrescenta o IPv4 público que a <b>pessoa informou</b> (porta encaminhada no modem) com a porta do túnel, logo antes dos endereços de
    /// rede local. Não é uma prova de que o caminho existe: se a porta não estiver encaminhada, a tentativa só não responde, e a tela
    /// continua mostrando "sem caminho confirmado". Só entra IPv4 realmente público (nada de privado, CGNAT 100.64/10, loopback...).
    /// </summary>
    public static IReadOnlyList<IPEndPoint> WithManualPublic(IReadOnlyList<IPEndPoint> endpoints, IPAddress? manualPublic, int port, int max = Invite.MaxEndpoints)
    {
        if (manualPublic is null || port is < 1 or > 65535 || !Connectivity.IsPublicIpv4(manualPublic)) return endpoints.Take(max).ToList();
        var endpoint = new IPEndPoint(manualPublic.IsIPv4MappedToIPv6 ? manualPublic.MapToIPv4() : manualPublic, port);
        if (endpoints.Any(e => e.Equals(endpoint))) return endpoints.Take(max).ToList();
        var list = endpoints.ToList();
        var firstLan = list.FindIndex(e => e.Address.AddressFamily == AddressFamily.InterNetwork ? LocalNetworks.IsPrivate(e.Address) : e.Address.IsIPv6UniqueLocal);
        list.Insert(firstLan < 0 ? list.Count : firstLan, endpoint);
        return list.Take(max).ToList();
    }

    private static void Add(List<Candidate> list, IPEndPoint endpoint, CandidateSource source)
    {
        if (!Invite.IsUsableEndpoint(endpoint.Address)) return;
        if (list.Any(c => c.Endpoint.Equals(endpoint))) return;
        list.Add(new Candidate(endpoint, source));
    }

    /// <summary>Os endereços deste PC agora. Vazio (sem exceção) se o sistema não responde.</summary>
    public static IReadOnlyList<LocalAddress> EnumerateLocal()
    {
        var result = new List<LocalAddress>();
        NetworkInterface[] interfaces;
        try { interfaces = NetworkInterface.GetAllNetworkInterfaces(); }
        catch (NetworkInformationException) { return result; }
        foreach (var nic in interfaces)
        {
            if (nic.NetworkInterfaceType is NetworkInterfaceType.Loopback or NetworkInterfaceType.Tunnel) continue;
            IPInterfaceProperties properties;
            try { properties = nic.GetIPProperties(); }
            catch (Exception e) when (e is NetworkInformationException or PlatformNotSupportedException) { continue; }
            var up = nic.OperationalStatus == OperationalStatus.Up;
            foreach (var unicast in properties.UnicastAddresses)
            {
                var temporary = false;
                // SuffixOrigin só existe no Windows; em outros sistemas todo endereço conta como estável.
                if (OperatingSystem.IsWindows() && unicast.Address.AddressFamily == AddressFamily.InterNetworkV6)
                {
                    try { temporary = unicast.SuffixOrigin == SuffixOrigin.Random; }
                    catch (PlatformNotSupportedException) { }
                }
                result.Add(new LocalAddress(nic.Name, unicast.Address, up, temporary));
            }
        }
        return result;
    }
}
