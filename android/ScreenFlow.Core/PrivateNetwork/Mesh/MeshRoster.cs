using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;
using System.Text;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork.Mesh;

/// <summary>Um integrante da malha como o proprietário o registrou: chave, nome, endereço virtual, permissões e se foi revogado.</summary>
public sealed record MeshMember(byte[] PublicKey, string Name, uint Address, MemberPermissions Permissions, bool Revoked)
{
    public string Id => PrivateNetwork.Fingerprint.Id(PublicKey);
    public string Fingerprint => PrivateNetwork.Fingerprint.Display(PublicKey);
    public bool Active => !Revoked && Address != 0;
}

/// <summary>
/// A lista de integrantes da malha, assinada pelo proprietário. É a única autoridade sobre quem é membro, qual endereço virtual
/// cada um usa e o que pode alcançar. Cada integrante guarda a última versão e só aceita outra <b>maior</b>, da mesma rede e
/// assinada pela mesma chave do proprietário: um integrante que repassa a lista não consegue alterá-la, e ninguém vira
/// administrador porque o proprietário caiu (sem a chave dele não sai versão nova).
/// </summary>
/// <remarks>
/// Formato: "SFR1" | rede (16) | chave do proprietário (65) | versão (8) | emitida (ms, 8) | prefixo (4 + 1) | nome |
/// n | n × (chave 65, endereço 4, permissões 1, revogado 1, nome) | assinatura ECDSA P-256 (64) sobre "SF-MESH-v1 roster|" + tudo.
/// </remarks>
public sealed record MeshRoster(byte[] NetworkId, string NetworkName, Ipv4Prefix Prefix, byte[] OwnerKey, ulong Version, DateTimeOffset Issued, IReadOnlyList<MeshMember> Members)
{
    /// <summary>Participantes ativos ao mesmo tempo (proprietário incluído): 10 PCs = 45 enlaces na malha completa.</summary>
    public const int MaxActive = 10;
    /// <summary>Entradas guardadas (ativos + revogados), para a lista caber num datagrama do túnel.</summary>
    public const int MaxEntries = 16;
    public const int MaxNameBytes = 32;
    private static readonly byte[] Magic = "SFR1"u8.ToArray();
    private static readonly byte[] Context = "SF-MESH-v1 roster|"u8.ToArray();

    public MeshMember? Find(string id) => Members.FirstOrDefault(m => m.Id == id);
    public MeshMember? Find(ReadOnlySpan<byte> key) => Find(PrivateNetwork.Fingerprint.Id(key));
    public MeshMember? FindActive(uint address) => Members.FirstOrDefault(m => m.Active && m.Address == address);
    public IEnumerable<MeshMember> ActiveMembers => Members.Where(m => m.Active);
    public string OwnerId => PrivateNetwork.Fingerprint.Id(OwnerKey);

    /// <summary>
    /// Dois integrantes podem trocar tráfego? Com o proprietário basta <see cref="MemberPermissions.ReachHost"/> do outro;
    /// entre dois integrantes comuns os dois precisam de <see cref="MemberPermissions.ReachPeers"/>.
    /// </summary>
    public bool Allowed(MeshMember a, MeshMember b)
    {
        if (!a.Active || !b.Active || a.Id == b.Id) return false;
        if (a.Id == OwnerId) return b.Permissions.HasFlag(MemberPermissions.ReachHost);
        if (b.Id == OwnerId) return a.Permissions.HasFlag(MemberPermissions.ReachHost);
        return a.Permissions.HasFlag(MemberPermissions.ReachPeers) && b.Permissions.HasFlag(MemberPermissions.ReachPeers);
    }

    public byte[] Encode(SpaceSigner owner)
    {
        if (!owner.PublicKey.AsSpan().SequenceEqual(OwnerKey)) throw new ArgumentException("A lista precisa ser assinada pela chave do proprietário.", nameof(owner));
        if (NetworkId.Length != 16 || Members.Count > MaxEntries || Members.Count(m => m.Active) > MaxActive) throw new ArgumentException("Lista de integrantes inválida.");
        var body = new List<byte>(1400);
        body.AddRange(Magic);
        body.AddRange(NetworkId);
        body.AddRange(OwnerKey);
        Span<byte> number = stackalloc byte[8];
        BinaryPrimitives.WriteUInt64BigEndian(number, Version);
        body.AddRange(number.ToArray());
        BinaryPrimitives.WriteInt64BigEndian(number, Issued.ToUnixTimeMilliseconds());
        body.AddRange(number.ToArray());
        BinaryPrimitives.WriteUInt32BigEndian(number, Prefix.Network);
        body.AddRange(number[..4].ToArray());
        body.Add((byte)Prefix.Length);
        AddName(body, Invite.CleanNetworkName(NetworkName), Invite.MaxNameBytes);
        body.Add((byte)Members.Count);
        foreach (var member in Members)
        {
            if (!SpaceSigner.IsValidPublicKey(member.PublicKey)) throw new ArgumentException("Chave de integrante inválida.");
            body.AddRange(member.PublicKey);
            BinaryPrimitives.WriteUInt32BigEndian(number, member.Revoked ? 0 : member.Address);
            body.AddRange(number[..4].ToArray());
            body.Add((byte)member.Permissions);
            body.Add((byte)(member.Revoked ? 1 : 0));
            AddName(body, HandshakeCodec.CleanName(member.Name), MaxNameBytes);
        }
        body.AddRange(owner.Sign([.. Context, .. body]));
        return body.ToArray();
    }

    /// <summary>
    /// Lê e confere. Só aceita a lista da rede <paramref name="networkId"/> assinada por <paramref name="ownerKey"/> (os dois vêm do
    /// convite ou da lista já guardada, nunca da própria mensagem), com endereços dentro do prefixo e sem repetição.
    /// </summary>
    public static MeshRoster? TryDecode(ReadOnlySpan<byte> data, ReadOnlySpan<byte> networkId, ReadOnlySpan<byte> ownerKey)
    {
        try { return Decode(data, networkId, ownerKey); }
        catch (Exception e) when (e is ArgumentException or IndexOutOfRangeException or ArgumentOutOfRangeException or DecoderFallbackException) { return null; }
    }

    private static MeshRoster? Decode(ReadOnlySpan<byte> data, ReadOnlySpan<byte> networkId, ReadOnlySpan<byte> ownerKey)
    {
        if (data.Length is < 4 + 16 + 65 + 16 + 5 + 2 + 1 + 64 or > NetProtocol.MaxDatagram || !data[..4].SequenceEqual(Magic)) return null;
        var at = 4;
        if (!data.Slice(at, 16).SequenceEqual(networkId)) return null;
        at += 16;
        if (!data.Slice(at, 65).SequenceEqual(ownerKey)) return null;
        var owner = data.Slice(at, 65).ToArray(); at += 65;
        var version = BinaryPrimitives.ReadUInt64BigEndian(data[at..]); at += 8;
        var millis = BinaryPrimitives.ReadInt64BigEndian(data[at..]); at += 8;
        if (millis is < 0 or > 253402300799000) return null;
        var network = BinaryPrimitives.ReadUInt32BigEndian(data[at..]); at += 4;
        var length = data[at++];
        if (length is < 8 or > 30) return null;
        var prefix = new Ipv4Prefix(network, length);
        var name = ReadName(data, ref at, Invite.MaxNameBytes);
        if (name is null) return null;
        var count = data[at++];
        if (count > MaxEntries) return null;
        var members = new List<MeshMember>(count);
        var ids = new HashSet<string>(StringComparer.Ordinal);
        var addresses = new HashSet<uint>();
        for (var i = 0; i < count; i++)
        {
            var key = data.Slice(at, 65).ToArray(); at += 65;
            if (!SpaceSigner.IsValidPublicKey(key)) return null;
            var address = BinaryPrimitives.ReadUInt32BigEndian(data[at..]); at += 4;
            var permissions = (MemberPermissions)data[at++];
            var revoked = data[at++];
            if (revoked > 1 || ((int)permissions & ~3) != 0) return null;
            var memberName = ReadName(data, ref at, MaxNameBytes);
            if (memberName is null) return null;
            var member = new MeshMember(key, HandshakeCodec.CleanName(memberName), revoked == 1 ? 0 : address, permissions, revoked == 1);
            if (!ids.Add(member.Id)) return null;
            if (member.Active && (!prefix.Contains(address) || address == prefix.Network || address == prefix.Last || !addresses.Add(address))) return null;
            members.Add(member);
        }
        if (members.Count(m => m.Active) > MaxActive) return null;
        if (members.FirstOrDefault(m => m.PublicKey.AsSpan().SequenceEqual(owner)) is not { Active: true }) return null;
        if (data.Length - at != SpaceSigner.SignatureBytes) return null;
        if (!SpaceSigner.Verify(owner, [.. Context, .. data[..at]], data[at..])) return null;
        return new MeshRoster(networkId.ToArray(), Invite.CleanNetworkName(name), prefix, owner, version, DateTimeOffset.FromUnixTimeMilliseconds(millis), members);
    }

    private static void AddName(List<byte> body, string name, int max)
    {
        var bytes = Encoding.UTF8.GetBytes(name);
        var cut = name;
        while (bytes.Length > max) { cut = cut[..^1]; bytes = Encoding.UTF8.GetBytes(cut); }
        body.Add((byte)bytes.Length);
        body.AddRange(bytes);
    }

    private static string? ReadName(ReadOnlySpan<byte> data, ref int at, int max)
    {
        var length = data[at++];
        if (length > max || at + length > data.Length) return null;
        var text = new UTF8Encoding(false, true).GetString(data.Slice(at, length));
        at += length;
        return text;
    }
}

/// <summary>
/// Onde um integrante pode ser contatado (rede local, IPv6, porta mapeada, endereço visto pelo STUN), assinado por ele mesmo.
/// Circula pela malha (fofoca): quem repassa não consegue trocar os endereços, e a sequência (hora em ms) faz a mais nova vencer.
/// </summary>
public sealed record MeshAnnouncement(byte[] NetworkId, byte[] MemberKey, ulong Sequence, IReadOnlyList<IPEndPoint> Endpoints)
{
    public const int MaxEndpoints = 8;
    private static readonly byte[] Magic = "SFA1"u8.ToArray();
    private static readonly byte[] Context = "SF-MESH-v1 endpoints|"u8.ToArray();

    public string MemberId => Fingerprint.Id(MemberKey);

    public byte[] Encode(SpaceSigner member)
    {
        if (!member.PublicKey.AsSpan().SequenceEqual(MemberKey) || NetworkId.Length != 16) throw new ArgumentException("Anúncio inválido.");
        var body = new List<byte>(320);
        body.AddRange(Magic);
        body.AddRange(NetworkId);
        body.AddRange(MemberKey);
        Span<byte> number = stackalloc byte[8];
        BinaryPrimitives.WriteUInt64BigEndian(number, Sequence);
        body.AddRange(number.ToArray());
        var endpoints = Endpoints.Take(MaxEndpoints).ToList();
        body.Add((byte)endpoints.Count);
        foreach (var endpoint in endpoints)
        {
            var address = endpoint.Address.IsIPv4MappedToIPv6 ? endpoint.Address.MapToIPv4() : endpoint.Address;
            body.Add((byte)(address.AddressFamily == AddressFamily.InterNetwork ? 4 : 6));
            body.AddRange(address.GetAddressBytes());
            body.Add((byte)(endpoint.Port >> 8));
            body.Add((byte)endpoint.Port);
        }
        body.AddRange(member.Sign([.. Context, .. body]));
        return body.ToArray();
    }

    /// <summary>Lê e confere a assinatura pela chave que veio junto. Quem chama confere se a chave é de um integrante ativo.</summary>
    public static MeshAnnouncement? TryDecode(ReadOnlySpan<byte> data, ReadOnlySpan<byte> networkId, bool allowLoopback = false)
    {
        try
        {
            if (data.Length is < 4 + 16 + 65 + 8 + 1 + 64 or > 600 || !data[..4].SequenceEqual(Magic) || !data.Slice(4, 16).SequenceEqual(networkId)) return null;
            var at = 20;
            var key = data.Slice(at, 65).ToArray(); at += 65;
            if (!SpaceSigner.IsValidPublicKey(key)) return null;
            var sequence = BinaryPrimitives.ReadUInt64BigEndian(data[at..]); at += 8;
            var count = data[at++];
            if (count > MaxEndpoints) return null;
            var endpoints = new List<IPEndPoint>(count);
            for (var i = 0; i < count; i++)
            {
                var family = data[at++];
                var size = family == 4 ? 4 : family == 6 ? 16 : 0;
                if (size == 0 || at + size + 2 > data.Length) return null;
                var address = new IPAddress(data.Slice(at, size)); at += size;
                var port = (data[at] << 8) | data[at + 1]; at += 2;
                // Endereço que não serve para contato (multicast, 0.0.0.0, link-local) é ignorado, não derruba o anúncio inteiro.
                if (port != 0 && Invite.IsUsableEndpoint(address, allowLoopback)) endpoints.Add(new IPEndPoint(address, port));
            }
            if (data.Length - at != SpaceSigner.SignatureBytes) return null;
            if (!SpaceSigner.Verify(key, [.. Context, .. data[..at]], data[at..])) return null;
            return new MeshAnnouncement(networkId.ToArray(), key, sequence, endpoints);
        }
        catch (Exception e) when (e is ArgumentException or IndexOutOfRangeException or ArgumentOutOfRangeException) { return null; }
    }
}
