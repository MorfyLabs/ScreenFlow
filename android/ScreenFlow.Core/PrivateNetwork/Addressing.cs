using System.Net;
using System.Net.Sockets;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Um prefixo IPv4 (rede e tamanho), como 10.77.3.0/24. A rede virtual do ScreenFlow é só IPv4 e roteada (camada 3).</summary>
public readonly record struct Ipv4Prefix
{
    public Ipv4Prefix(uint network, int length)
    {
        if (length is < 8 or > 30) throw new ArgumentOutOfRangeException(nameof(length), "O prefixo precisa ter de /8 a /30.");
        Length = length;
        Network = network & MaskOf(length);
    }

    public uint Network { get; }
    public int Length { get; }

    public uint Mask => MaskOf(Length);
    public uint Last => Network | ~Mask;

    /// <summary>Quantos endereços de aparelho cabem (sem o da rede e o de broadcast).</summary>
    public int HostCapacity => (int)Math.Min(int.MaxValue, (long)(1UL << (32 - Length)) - 2);

    private static uint MaskOf(int length) => length == 0 ? 0 : uint.MaxValue << (32 - length);

    public bool Contains(uint address) => (address & Mask) == Network;

    public bool Contains(IPAddress address) => ToUInt(address) is { } value && Contains(value);

    public bool Overlaps(Ipv4Prefix other) => Network <= other.Last && other.Network <= Last;

    /// <summary>O endereço de número <paramref name="index"/> dentro do prefixo (1 = primeiro aparelho, o host).</summary>
    public uint Address(int index) => Network + (uint)index;

    public override string ToString() => $"{ToIPAddress(Network)}/{Length}";

    public static IPAddress ToIPAddress(uint value) => new([(byte)(value >> 24), (byte)(value >> 16), (byte)(value >> 8), (byte)value]);

    public static uint? ToUInt(IPAddress? address)
    {
        if (address is null) return null;
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        if (address.AddressFamily != AddressFamily.InterNetwork) return null;
        var b = address.GetAddressBytes();
        return ((uint)b[0] << 24) | ((uint)b[1] << 16) | ((uint)b[2] << 8) | b[3];
    }

    public static bool TryParse(string? text, out Ipv4Prefix prefix)
    {
        prefix = default;
        if (string.IsNullOrWhiteSpace(text) || text.Length > 20) return false;
        var slash = text.IndexOf('/');
        if (slash <= 0) return false;
        if (!IPAddress.TryParse(text.AsSpan(0, slash), out var address) || ToUInt(address) is not { } value) return false;
        if (!int.TryParse(text.AsSpan(slash + 1), out var length) || length is < 8 or > 30) return false;
        prefix = new Ipv4Prefix(value, length);
        return true;
    }
}

/// <summary>
/// Escolhe o prefixo da rede virtual sem conflito com o que este PC já usa (redes locais, Radmin 26.0.0.0/8, Tailscale e
/// CGNAT 100.64.0.0/10, link-local) e distribui os endereços entre os membros.
/// </summary>
public static class PrefixPicker
{
    /// <summary>Faixas que nunca viram a rede virtual: loopback, link-local, Radmin VPN, Tailscale/CGNAT, multicast e reservadas.</summary>
    public static readonly IReadOnlyList<Ipv4Prefix> Reserved =
    [
        new(0x7F000000, 8), new(0xA9FE0000, 16), new(0x1A000000, 8), new(0x64400000, 10), new(0xE0000000, 8), new(0xF0000000, 8),
        new(0x00000000, 8),
    ];

    /// <summary>
    /// Um prefixo /<paramref name="length"/> dentro de 10.0.0.0/8, fora das <paramref name="inUse"/> e das <see cref="Reserved"/>.
    /// Parte de um ponto sorteado (<paramref name="random"/>) para duas redes do mesmo PC dificilmente caírem na mesma faixa.
    /// Null quando não sobra nenhum (praticamente impossível).
    /// </summary>
    public static Ipv4Prefix? Pick(IEnumerable<Ipv4Prefix> inUse, int length = 24, Random? random = null)
    {
        var taken = inUse.Concat(Reserved).ToList();
        var space = new Ipv4Prefix(0x0A000000, 8);
        var step = 1u << (32 - length);
        var slots = (uint)((space.Last - space.Network + 1UL) / step);
        random ??= Random.Shared;
        var start = (uint)random.NextInt64(slots);
        // Evita as faixas mais comuns de roteadores caseiros (10.0.0.x, 10.0.1.x, 10.1.1.x, 10.10.10.x...) começando longe delas.
        for (uint i = 0; i < slots; i++)
        {
            var candidate = new Ipv4Prefix(space.Network + ((start + i) % slots) * step, length);
            if (candidate.Network is >= 0x0A000000 and < 0x0A000200 or 0x0A010100 or 0x0A0A0A00) continue;
            if (taken.All(t => !t.Overlaps(candidate))) return candidate;
        }
        return null;
    }

    /// <summary>O prefixo (deste PC) que conflita com <paramref name="network"/>, ou null se não há conflito.</summary>
    public static Ipv4Prefix? FindConflict(Ipv4Prefix network, IEnumerable<Ipv4Prefix> localNetworks)
    {
        foreach (var local in localNetworks)
            if (local.Overlaps(network)) return local;
        return null;
    }

    /// <summary>As redes locais (/24 presumido, ou o tamanho informado) de uma lista de endereços deste PC.</summary>
    public static IReadOnlyList<Ipv4Prefix> FromAddresses(IEnumerable<(IPAddress Address, int PrefixLength)> addresses)
    {
        var list = new List<Ipv4Prefix>();
        foreach (var (address, length) in addresses)
        {
            if (Ipv4Prefix.ToUInt(address) is not { } value) continue;
            var clamped = Math.Clamp(length, 8, 30);
            list.Add(new Ipv4Prefix(value, clamped));
        }
        return list;
    }
}

/// <summary>
/// Os endereços da rede virtual (no host). O primeiro aparelho (.1) é do host; cada membro ganha o menor livre e o mesmo
/// membro (mesma chave) recebe sempre o mesmo endereço enquanto não for liberado.
/// </summary>
public sealed class LeaseTable
{
    private readonly Dictionary<string, uint> _byMember = new(StringComparer.Ordinal);
    private readonly HashSet<uint> _used = [];
    private readonly object _gate = new();

    public LeaseTable(Ipv4Prefix prefix, int maxMembers = 20)
    {
        Prefix = prefix;
        MaxMembers = Math.Min(maxMembers, prefix.HostCapacity - 1);
        HostAddress = prefix.Address(1);
        _used.Add(HostAddress);
    }

    public Ipv4Prefix Prefix { get; }
    public uint HostAddress { get; }
    public int MaxMembers { get; }

    public int Count { get { lock (_gate) return _byMember.Count; } }

    /// <summary>O endereço do membro (já tinha ou um novo). Null se a rede está cheia.</summary>
    public uint? Lease(string memberId)
    {
        lock (_gate)
        {
            if (_byMember.TryGetValue(memberId, out var existing)) return existing;
            if (_byMember.Count >= MaxMembers) return null;
            for (var index = 2; index <= Prefix.HostCapacity; index++)
            {
                var candidate = Prefix.Address(index);
                if (_used.Contains(candidate)) continue;
                _used.Add(candidate);
                _byMember[memberId] = candidate;
                return candidate;
            }
            return null;
        }
    }

    /// <summary>Reserva o endereço de um membro vindo de uma lista guardada. false se ficou fora do prefixo ou já é de outro.</summary>
    public bool Restore(string memberId, uint address)
    {
        lock (_gate)
        {
            if (!Prefix.Contains(address) || address == HostAddress || address == Prefix.Network || address == Prefix.Last) return false;
            if (_byMember.TryGetValue(memberId, out var current)) return current == address;
            if (!_used.Add(address)) return false;
            _byMember[memberId] = address;
            return true;
        }
    }

    public void Release(string memberId)
    {
        lock (_gate)
        {
            if (_byMember.Remove(memberId, out var address)) _used.Remove(address);
        }
    }

    public uint? Find(string memberId)
    {
        lock (_gate) return _byMember.TryGetValue(memberId, out var address) ? address : null;
    }
}
