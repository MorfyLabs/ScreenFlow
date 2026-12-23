using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Infrastructure.Session;

/// <summary>
/// (Segurança) Os limites de quem ainda não provou nada: quantos handshakes ao mesmo tempo (<see cref="ConnectionGate"/>),
/// o prazo do handshake inteiro e quantas pessoas do mesmo IP podem esperar a aprovação de quem transmite. E a prova de
/// quem transmite ("host-auth-v1"): o Challenge vai assinado com a chave persistente deste PC (<see cref="Identity"/>).
/// </summary>
public sealed partial class HostSession
{
    /// <summary>Prazo do handshake inteiro (Hello, Challenge, Auth e as respostas), contado desde a conexão.</summary>
    internal static readonly TimeSpan HandshakeTimeout = TimeSpan.FromSeconds(20);

    /// <summary>(1.8.0) Prazo para a resposta ao Challenge (o PIN ou a confirmação da chave do host são digitados por uma pessoa).</summary>
    internal static readonly TimeSpan AuthTimeout = TimeSpan.FromSeconds(120);

    /// <summary>Quantas pessoas do mesmo IP podem esperar a aprovação de quem transmite ao mesmo tempo.</summary>
    public const int MaxWaitingApprovalPerAddress = 2;

    private readonly ConnectionGate _handshakes = new();

    /// <summary>Uma vaga no limite de handshakes, ou null (a conexão é fechada na hora).</summary>
    private ConnectionGate.Lease? TryEnterHandshake(TcpClient client)
    {
        var address = (client.Client.RemoteEndPoint as IPEndPoint)?.Address ?? IPAddress.None;
        if (_handshakes.TryEnter(address) is { } lease) return lease;
        Log.Debug($"Conexão de {address} recusada: handshakes demais ao mesmo tempo.");
        client.Dispose();
        return null;
    }

    private bool TooManyWaitingFrom(string ip)
        => _viewers.Values.Count(v => v.State == ViewerState.WaitingApproval && v.Address == ip) >= MaxWaitingApprovalPerAddress;

    /// <summary>
    /// A chave de assinatura persistente deste PC (a mesma da presença), que assina o Challenge para quem assiste anunciar
    /// <see cref="HostAuth.Feature"/>. Null: o Challenge vai sem assinatura, como nas versões antigas.
    /// </summary>
    public SpaceSigner? Identity { get; init; }

    /// <summary>A chave e a assinatura do Challenge desta conexão (null, null: quem assiste não pediu, ou não há identidade).</summary>
    private (string? Key, string? Signature) SignChallenge(HelloMessage hello, string hostPublicKey, string nonce, bool pinRequired, bool membersOnly)
    {
        if (Identity is not { } identity || !hello.Supports(HostAuth.Feature)) return (null, null);
        var transcript = SessionCrypto.Transcript(hello.PublicKey, hostPublicKey, nonce);
        return HostAuth.Sign(identity, transcript, pinRequired, membersOnly, _options.DeviceName);
    }
}
