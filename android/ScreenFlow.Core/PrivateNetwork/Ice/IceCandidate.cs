using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using ScreenFlow.Core.Network;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

public enum IceCandidateType { Host, ServerReflexive, PeerReflexive, Relayed }

public enum IceRole { Controlling, Controlled }

/// <summary>Um candidato ICE (RFC 8445 §5.1): endereço, tipo, prioridade e fundação. Componente sempre 1 e transporte sempre UDP.</summary>
public sealed record IceCandidate(IceCandidateType Type, IPEndPoint Endpoint, uint Priority, string Foundation)
{
    public const int MaxFoundationLength = 32;

    /// <summary>Preferência de tipo recomendada (RFC 8445 §5.1.2.2).</summary>
    public static int TypePreference(IceCandidateType type) => type switch
    {
        IceCandidateType.Host => 126,
        IceCandidateType.PeerReflexive => 110,
        IceCandidateType.ServerReflexive => 100,
        _ => 0,
    };

    /// <summary>priority = 2^24·tipo + 2^8·local + (256 − componente) (RFC 8445 §5.1.2.1), componente 1.</summary>
    public static uint ComputePriority(IceCandidateType type, int localPreference)
        => (uint)((TypePreference(type) << 24) + (Math.Clamp(localPreference, 0, 65535) << 8) + 255);

    /// <summary>Prioridade do par (RFC 8445 §6.1.2.3): G é a do candidato de quem controla, D a do controlado.</summary>
    public static ulong PairPriority(uint controlling, uint controlled)
        => ((ulong)Math.Min(controlling, controlled) << 32) + 2UL * Math.Max(controlling, controlled) + (controlling > controlled ? 1UL : 0UL);

    public bool IsRelay => Type == IceCandidateType.Relayed;

    /// <summary>Texto curto para a sinalização: "tipo ip porta prioridade fundação".</summary>
    public string Encode() => $"{TypeCode(Type)} {Endpoint.Address} {Endpoint.Port} {Priority} {Foundation}";

    public static IceCandidate? Decode(string? text)
    {
        if (string.IsNullOrEmpty(text) || text.Length > 120) return null;
        var parts = text.Split(' ');
        if (parts.Length != 5) return null;
        IceCandidateType? type = parts[0] switch { "host" => IceCandidateType.Host, "srflx" => IceCandidateType.ServerReflexive, "prflx" => IceCandidateType.PeerReflexive, "relay" => IceCandidateType.Relayed, _ => null };
        if (type is null || !IPAddress.TryParse(parts[1], out var address)) return null;
        if (!int.TryParse(parts[2], NumberStyles.None, CultureInfo.InvariantCulture, out var port) || port is < 1 or > 65535) return null;
        if (!uint.TryParse(parts[3], NumberStyles.None, CultureInfo.InvariantCulture, out var priority) || priority == 0) return null;
        var foundation = parts[4];
        if (foundation.Length is 0 or > MaxFoundationLength || !foundation.All(c => char.IsAsciiLetterOrDigit(c) || c is '+' or '/')) return null;
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (!IsAcceptableRemote(address)) return null;
        return new IceCandidate(type.Value, new IPEndPoint(address, port), priority, foundation);
    }

    private static string TypeCode(IceCandidateType type) => type switch
    {
        IceCandidateType.Host => "host",
        IceCandidateType.ServerReflexive => "srflx",
        IceCandidateType.PeerReflexive => "prflx",
        _ => "relay",
    };

    /// <summary>
    /// Endereço que o outro lado pode anunciar e que vale testar: nada de 0.0.0.0, loopback, multicast, broadcast, link-local,
    /// documentação, nem dos túneis do Radmin (26/8) e do Tailscale (100.64/10 é também o CGNAT: endereço que nunca é alcançável
    /// por quem está fora daquele provedor). Protege contra um convite ou sinalização que faça este PC mandar verificações para a
    /// rede interna dele mesmo.
    /// </summary>
    public static bool IsAcceptableRemote(IPAddress address)
    {
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (IPAddress.IsLoopback(address) || address.Equals(IPAddress.Any) || address.Equals(IPAddress.IPv6Any)) return false;
        if (address.AddressFamily == AddressFamily.InterNetwork)
        {
            var b = address.GetAddressBytes();
            if (b[0] is 0 or 127 or >= 224 || b[0] == 169 && b[1] == 254) return false;
            if (b[0] == 100 && (b[1] & 0xC0) == 64) return false;
            if (b[0] == 26) return false;
            return true;
        }
        if (address.IsIPv6LinkLocal || address.IsIPv6Multicast || address.IsIPv6SiteLocal) return false;
        var v6 = address.GetAddressBytes();
        if (v6[0] == 0x20 && v6[1] == 0x01 && v6[2] == 0x0d && v6[3] == 0xb8) return false; // documentação
        if (v6[0] == 0x20 && v6[1] == 0x02) return false; // 6to4
        if (v6[0] == 0x20 && v6[1] == 0x01 && v6[2] == 0x00 && v6[3] == 0x00) return false; // Teredo
        if (v6[0] == 0xfd && v6[1] == 0x7a && v6[2] == 0x11 && v6[3] == 0x5c) return false; // Tailscale
        return true;
    }

    /// <summary>A fundação: igual para candidatos do mesmo tipo, mesma base e mesmo servidor (RFC 8445 §5.1.1.3).</summary>
    public static string MakeFoundation(IceCandidateType type, string baseKey, string server = "")
    {
        var hash = SHA256.HashData(System.Text.Encoding.UTF8.GetBytes($"{type}|{baseKey}|{server}"));
        return Convert.ToBase64String(hash, 0, 6);
    }
}

/// <summary>Como o NAT trata o mapeamento desta porta (RFC 4787), visto pelo STUN no socket do túnel.</summary>
public enum NatBehavior
{
    /// <summary>Sem resposta de STUN nessa família (UDP bloqueado, sem servidor, sem endereço).</summary>
    Unknown,
    /// <summary>O endereço que os servidores veem é o deste PC: não há NAT (só firewall).</summary>
    NoNat,
    /// <summary>O mesmo endereço e porta externos para todos os destinos: furar o NAT costuma funcionar.</summary>
    EndpointIndependent,
    /// <summary>Muda conforme o destino (NAT simétrico): o endereço que o STUN viu não serve para o outro lado.</summary>
    EndpointDependent,
    /// <summary>Só um servidor respondeu: não dá para comparar.</summary>
    SingleObservation,
}

/// <summary>O que a coleta achou: candidatos, alocações de relay e o comportamento do NAT em cada família.</summary>
public sealed record IceGathering(
    IReadOnlyList<IceCandidate> Candidates,
    IReadOnlyList<TurnAllocation> Relays,
    NatBehavior Ipv4Mapping,
    NatBehavior Ipv6Mapping,
    IReadOnlyList<(IPEndPoint Server, IPEndPoint Mapped, double RttMs)> StunObservations,
    IReadOnlyList<string> Problems);

/// <summary>
/// Coleta os candidatos de um <see cref="IceTransport"/> (RFC 8445 §5.1.1): endereços de host (IPv4 e IPv6, sem loopback,
/// link-local, Radmin, Tailscale e IPv6 temporário quando há um estável), reflexivos pelo STUN <b>na porta do túnel</b> e de relay
/// pelo TURN. Vários servidores STUN são consultados em paralelo: nenhum é ponto único de falha.
/// </summary>
public static class IceGatherer
{
    public static async Task<IceGathering> GatherAsync(
        IceTransport mux,
        IEnumerable<LocalAddress> locals,
        IReadOnlyList<IPEndPoint> stunServers,
        IReadOnlyList<TurnServer> turnServers,
        Ipv4Prefix? ownPrefix,
        CancellationToken cancellation,
        TimeSpan? stunTimeout = null,
        TimeSpan? turnGrace = null)
    {
        var port = mux.LocalEndPoint.Port;
        var problems = new List<string>();
        var candidates = new List<IceCandidate>();
        var dualSocket = mux.LocalEndPoint.AddressFamily == AddressFamily.InterNetworkV6;

        var up = locals.Where(l => l.IsUp).ToList();
        var v6Global = up.Where(l => l.Address.AddressFamily == AddressFamily.InterNetworkV6 && Connectivity.IsGlobalIpv6(l.Address)).ToList();
        var stableV6 = v6Global.Any(l => !l.IsTemporaryIpv6) ? v6Global.Where(l => !l.IsTemporaryIpv6) : v6Global;
        var index = 0;
        if (dualSocket)
            foreach (var local in stableV6.Take(3))
                AddHost(candidates, local.Address, port, 60000 - index++);
        index = 0;
        foreach (var local in up.Where(l => l.Address.AddressFamily == AddressFamily.InterNetwork))
        {
            var address = local.Address;
            if (IPAddress.IsLoopback(address) || address.GetAddressBytes() is [169, 254, ..]) continue;
            if (LocalNetworks.Classify(local.Adapter, null, address) is NetworkKind.Radmin or NetworkKind.Tailscale) continue;
            if (ownPrefix is { } own && own.Contains(address)) continue;
            if (!Connectivity.IsPublicIpv4(address) && !LocalNetworks.IsPrivate(address)) continue;
            AddHost(candidates, address, port, 59000 - index++);
        }
        if (dualSocket)
            foreach (var local in up.Where(l => l.Address.AddressFamily == AddressFamily.InterNetworkV6 && l.Address.IsIPv6UniqueLocal).Take(2))
                AddHost(candidates, local.Address, port, 58000 - index++);

        // STUN em paralelo, todos pelo socket do túnel.
        var timeout = stunTimeout ?? TimeSpan.FromMilliseconds(300);
        var usable = stunServers.Where(s => dualSocket || s.AddressFamily == AddressFamily.InterNetwork).Distinct().Take(8).ToList();
        var observations = (await Task.WhenAll(usable.Select(server => QueryStun(mux, server, timeout, cancellation))).ConfigureAwait(false))
            .OfType<(IPEndPoint Server, IPEndPoint Mapped, double RttMs)>().ToList();
        if (usable.Count == 0) problems.Add("Nenhum servidor STUN configurado.");
        else if (observations.Count == 0) problems.Add("Nenhum servidor STUN respondeu pela porta do túnel (UDP bloqueado ou servidores fora do ar).");

        var localSet = up.Select(l => l.Address).ToHashSet();
        foreach (var observation in observations.OrderBy(o => o.RttMs))
        {
            var mapped = observation.Mapped;
            if (localSet.Contains(mapped.Address) && mapped.Port == port) continue; // sem NAT: já é candidato de host
            if (candidates.Any(c => c.Endpoint.Equals(mapped))) continue;
            if (!IceCandidate.IsAcceptableRemote(mapped.Address)) continue;
            var preference = mapped.AddressFamily == AddressFamily.InterNetworkV6 ? 60000 : 59000;
            candidates.Add(new IceCandidate(IceCandidateType.ServerReflexive, mapped,
                IceCandidate.ComputePriority(IceCandidateType.ServerReflexive, preference - candidates.Count),
                IceCandidate.MakeFoundation(IceCandidateType.ServerReflexive, mapped.AddressFamily.ToString(), observation.Server.Address.ToString())));
        }

        // TURN: só como contingência; os candidatos de relay têm a menor prioridade de tipo.
        var relays = new List<TurnAllocation>();
        // Todos os servidores (regiões) em paralelo. Assim que um responde, os outros têm um pouco de tempo (TurnGrace) e o que
        // ainda estiver pendurado é cancelado: uma região fora do ar não atrasa a conexão. Alocação que falhou é liberada.
        using var slow = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        var firstDone = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var allocations = turnServers.Take(4).Select(async server =>
        {
            if (!dualSocket && server.Endpoint.AddressFamily == AddressFamily.InterNetworkV6) return null;
            var allocation = new TurnAllocation(mux, server);
            var ok = false;
            try { ok = await allocation.AllocateAsync(slow.Token).ConfigureAwait(false); }
            catch (OperationCanceledException) when (!cancellation.IsCancellationRequested) { }
            if (!ok) { allocation.Dispose(); return null; }
            firstDone.TrySetResult();
            return allocation;
        }).ToList();
        if (allocations.Count > 0)
        {
            var all = Task.WhenAll(allocations);
            await Task.WhenAny(all, firstDone.Task).ConfigureAwait(false);
            if (!all.IsCompleted)
            {
                await Task.WhenAny(all, Task.Delay(turnGrace ?? TimeSpan.FromMilliseconds(750), cancellation)).ConfigureAwait(false);
                slow.Cancel();
            }
        }
        foreach (var allocation in (await Task.WhenAll(allocations).ConfigureAwait(false)).OfType<TurnAllocation>()
                     .OrderBy(a => a.RttMs ?? double.MaxValue))
        {
            relays.Add(allocation);
            foreach (var relayed in allocation.RelayedEndpoints)
                candidates.Add(new IceCandidate(IceCandidateType.Relayed, relayed,
                    IceCandidate.ComputePriority(IceCandidateType.Relayed, (relayed.AddressFamily == AddressFamily.InterNetworkV6 ? 60000 : 59000) - relays.Count),
                    IceCandidate.MakeFoundation(IceCandidateType.Relayed, relayed.AddressFamily.ToString(), allocation.Server.ToString())));
        }
        if (turnServers.Count > 0 && relays.Count == 0) problems.Add("Nenhum relay TURN aceitou a alocação (credencial vencida, servidor fora do ar ou UDP bloqueado).");

        return new IceGathering(candidates, relays,
            Classify(observations, AddressFamily.InterNetwork, localSet, port),
            Classify(observations, AddressFamily.InterNetworkV6, localSet, port),
            observations, problems);
    }

    private static void AddHost(List<IceCandidate> list, IPAddress address, int port, int preference)
    {
        var endpoint = new IPEndPoint(address, port);
        if (list.Any(c => c.Endpoint.Equals(endpoint)) || !IceCandidate.IsAcceptableRemote(address) && !LocalNetworks.IsPrivate(address) && !address.IsIPv6UniqueLocal) return;
        list.Add(new IceCandidate(IceCandidateType.Host, endpoint, IceCandidate.ComputePriority(IceCandidateType.Host, preference),
            IceCandidate.MakeFoundation(IceCandidateType.Host, address.ToString())));
    }

    /// <summary>Compara o que servidores diferentes viram: igual = mapeamento independente do destino; diferente = NAT simétrico.</summary>
    public static NatBehavior Classify(IReadOnlyList<(IPEndPoint Server, IPEndPoint Mapped, double RttMs)> observations, AddressFamily family, ISet<IPAddress> localAddresses, int localPort)
    {
        var seen = observations.Where(o => o.Mapped.AddressFamily == family).ToList();
        if (seen.Count == 0) return NatBehavior.Unknown;
        if (seen.All(o => localAddresses.Contains(o.Mapped.Address) && o.Mapped.Port == localPort)) return NatBehavior.NoNat;
        var distinctServers = seen.Select(o => o.Server.Address).Distinct().Count();
        if (distinctServers < 2) return NatBehavior.SingleObservation;
        return seen.Select(o => o.Mapped).Distinct().Count() == 1 ? NatBehavior.EndpointIndependent : NatBehavior.EndpointDependent;
    }

    private static async Task<(IPEndPoint Server, IPEndPoint Mapped, double RttMs)?> QueryStun(IceTransport mux, IPEndPoint server, TimeSpan rto, CancellationToken cancellation)
    {
        var started = System.Diagnostics.Stopwatch.GetTimestamp();
        var request = new StunBuilder(StunMethod.Binding, StunClass.Request).Build(fingerprint: true);
        var answer = await mux.TransactAsync(request, server, null, rto, 4, cancellation).ConfigureAwait(false);
        if (answer is not { } reply || reply.Message.Class != StunClass.Success || reply.Message.GetMappedAddress() is not { } mapped) return null;
        if (mapped.Address.IsIPv4MappedToIPv6) mapped = new IPEndPoint(mapped.Address.MapToIPv4(), mapped.Port);
        return (server, mapped, System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds);
    }
}
