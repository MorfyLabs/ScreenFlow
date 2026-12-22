using System.Buffers.Binary;

namespace ScreenFlow.Core.PrivateNetwork;

public enum RouteAction { Drop, DeliverLocal, ForwardToPeer, SendToHost }

/// <summary>
/// Roteamento por chave criptográfica (como o WireGuard): o endereço de origem de um pacote interno precisa ser o que o host deu
/// àquele membro, e o destino precisa ser permitido. Nada fora do prefixo da rede virtual passa por aqui (não há rota padrão).
/// </summary>
public static class PacketRouter
{
    /// <summary>Lê origem e destino de um pacote IPv4 bem formado. false para IPv6, cabeçalho inválido, tamanho que não bate ou fragmento suspeito.</summary>
    public static bool TryParseIpv4(ReadOnlySpan<byte> packet, out uint source, out uint destination)
    {
        source = destination = 0;
        if (packet.Length < 20 || packet[0] >> 4 != 4) return false;
        var headerLength = (packet[0] & 0x0F) * 4;
        if (headerLength < 20 || packet.Length < headerLength) return false;
        var total = BinaryPrimitives.ReadUInt16BigEndian(packet[2..]);
        if (total < headerLength || total > packet.Length) return false;
        source = BinaryPrimitives.ReadUInt32BigEndian(packet[12..]);
        destination = BinaryPrimitives.ReadUInt32BigEndian(packet[16..]);
        return true;
    }

    /// <summary>Host recebendo de um membro: de quem é a origem e para onde vai.</summary>
    public static RouteAction HostInbound(ReadOnlySpan<byte> packet, Member from, LeaseTable leases, MemberBook members, out Member? target)
    {
        target = null;
        if (from.State != MemberState.Active || !from.Permissions.HasFlag(MemberPermissions.ReachHost)) return RouteAction.Drop;
        if (!TryParseIpv4(packet, out var source, out var destination)) return RouteAction.Drop;
        if (source != from.Lease) return RouteAction.Drop; // falsificação: só o endereço do próprio membro
        if (destination == leases.HostAddress) return RouteAction.DeliverLocal;
        if (!leases.Prefix.Contains(destination) || destination == leases.Prefix.Network || destination == leases.Prefix.Last) return RouteAction.Drop;
        if (!from.Permissions.HasFlag(MemberPermissions.ReachPeers)) return RouteAction.Drop;
        var other = members.FindByAddress(destination);
        if (other is null || other.Id == from.Id || !other.Permissions.HasFlag(MemberPermissions.ReachPeers)) return RouteAction.Drop;
        target = other;
        return RouteAction.ForwardToPeer;
    }

    /// <summary>Host mandando o que o sistema dele gerou: só para um membro ativo.</summary>
    public static RouteAction HostOutbound(ReadOnlySpan<byte> packet, MemberBook members, out Member? target)
    {
        target = null;
        if (!TryParseIpv4(packet, out _, out var destination)) return RouteAction.Drop;
        var member = members.FindByAddress(destination);
        if (member is null || !member.Permissions.HasFlag(MemberPermissions.ReachHost)) return RouteAction.Drop;
        target = member;
        return RouteAction.ForwardToPeer;
    }

    /// <summary>Convidado recebendo do host: a origem é o host (ou outro membro, se o host permite) e o destino é este PC.</summary>
    public static RouteAction GuestInbound(ReadOnlySpan<byte> packet, JoinDecision lease)
    {
        if (lease.Prefix is not { } prefix || !TryParseIpv4(packet, out var source, out var destination)) return RouteAction.Drop;
        if (destination != lease.LeaseAddress) return RouteAction.Drop;
        if (source == lease.HostAddress) return RouteAction.DeliverLocal;
        return lease.PeersAllowed && prefix.Contains(source) && source != lease.LeaseAddress ? RouteAction.DeliverLocal : RouteAction.Drop;
    }

    /// <summary>Convidado mandando: só o que vai para dentro do prefixo da rede virtual (nunca a internet).</summary>
    public static RouteAction GuestOutbound(ReadOnlySpan<byte> packet, JoinDecision lease)
    {
        if (lease.Prefix is not { } prefix || !TryParseIpv4(packet, out var source, out var destination)) return RouteAction.Drop;
        if (source != lease.LeaseAddress) return RouteAction.Drop;
        if (!prefix.Contains(destination) || destination == lease.LeaseAddress || destination == prefix.Network || destination == prefix.Last) return RouteAction.Drop;
        if (destination == lease.HostAddress) return RouteAction.SendToHost;
        return lease.PeersAllowed ? RouteAction.SendToHost : RouteAction.Drop;
    }
}
