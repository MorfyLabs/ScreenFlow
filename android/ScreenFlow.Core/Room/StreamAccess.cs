using System.Security.Cryptography;

namespace ScreenFlow.Core.Room;

/// <summary>(1.6.0) Quem está entrando numa transmissão só para membros: o id, a chave de assinatura e a assinatura.</summary>
public sealed record StreamMemberProof(Guid Member, string PublicKey, string Signature);

/// <summary>
/// (1.6.0) Transmissões só para quem está no servidor.
/// </summary>
/// <remarks>
/// <para>Duas provas, as duas presas ao handshake de cada conexão (a transcrição tem as chaves públicas e o nonce do
/// host, então nada pode ser reaproveitado):</para>
/// <list type="number">
/// <item>A chave do servidor: entra na prova do PIN (<see cref="ProofSecret"/>) como um segredo que só quem tem a chave do
/// servidor calcula (<see cref="ServerAccess"/>). Quem não está no servidor nem passa do handshake.</item>
/// <item>Quem é a pessoa: ela assina a transcrição com a chave de assinatura (<see cref="CreateMemberProof"/>). O host
/// confere a assinatura e pergunta aos cargos do servidor se ela pode assistir (não expulsa, com "Assistir").</item>
/// </list>
/// <para>O PIN da transmissão, se tiver, continua valendo junto (as duas coisas entram na mesma prova).</para>
/// </remarks>
public static class StreamAccess
{
    private static readonly byte[] Salt = "ScreenFlow transmissão só para membros v1"u8.ToArray();

    /// <summary>
    /// O segredo de acesso às transmissões de <paramref name="host"/> neste servidor: igual para todo mundo que tem a
    /// chave do servidor, diferente para cada host e cada servidor.
    /// </summary>
    public static string ServerAccess(ReadOnlySpan<byte> serverSecret, Guid host)
    {
        if (serverSecret.Length != RoomKeys.SecretBytes) throw new ArgumentException("Chave do servidor com tamanho errado.", nameof(serverSecret));
        var info = new byte[16 + 9];
        "transmite"u8.CopyTo(info);
        host.TryWriteBytes(info.AsSpan(9, 16), bigEndian: true, out _);
        return Convert.ToBase64String(HKDF.DeriveKey(HashAlgorithmName.SHA256, serverSecret.ToArray(), 24, Salt, info));
    }

    /// <summary>
    /// O que entra na prova do handshake (<see cref="Security.SessionCrypto.CreateProof"/>) no lugar do PIN: o PIN
    /// sozinho (como antes), o acesso do servidor sozinho, ou os dois juntos. Null quando não tem nenhum.
    /// </summary>
    public static string? ProofSecret(string? userPin, string? serverAccess)
    {
        var pin = string.IsNullOrEmpty(userPin) ? null : userPin;
        if (string.IsNullOrEmpty(serverAccess)) return pin;
        return pin is null ? "servidor|" + serverAccess : "servidor|" + serverAccess + "|pin|" + pin;
    }

    /// <summary>O que a pessoa assina para entrar: a transcrição do handshake e o id dela.</summary>
    public static byte[] MemberStatement(ReadOnlySpan<byte> transcript, Guid member)
    {
        var data = new byte[19 + 16 + transcript.Length];
        "SF membro assiste1|"u8.CopyTo(data);
        member.TryWriteBytes(data.AsSpan(19, 16), bigEndian: true, out _);
        transcript.CopyTo(data.AsSpan(35));
        return data;
    }

    public static StreamMemberProof CreateMemberProof(SpaceSigner signer, Guid member, ReadOnlySpan<byte> transcript)
        => new(member, signer.PublicKeyText, Convert.ToBase64String(signer.Sign(MemberStatement(transcript, member))));

    /// <summary>
    /// Confere a prova de quem está entrando. false se faltar algo, a chave estiver malformada ou a assinatura não bater.
    /// <paramref name="key"/> sai com a chave (65 bytes) para o host conferir se é a chave conhecida dessa pessoa.
    /// </summary>
    public static bool VerifyMemberProof(string? member, string? publicKey, string? signature, ReadOnlySpan<byte> transcript, out Guid id, out byte[] key)
    {
        id = Guid.Empty;
        key = [];
        if (!Guid.TryParseExact(member, "N", out id) || id == Guid.Empty) return false;
        if (SpaceSigner.DecodePublicKey(publicKey) is not { } bytes) return false;
        byte[] signed;
        try { signed = Convert.FromBase64String(signature ?? string.Empty); }
        catch (FormatException) { return false; }
        if (!SpaceSigner.Verify(bytes, MemberStatement(transcript, id), signed)) return false;
        key = bytes;
        return true;
    }

    /// <summary>A transcrição do handshake, igual dos dois lados (a mesma de <see cref="Security.SessionCrypto.Transcript"/>).</summary>
    public static byte[] Transcript(string viewerPublicKey, string hostPublicKey, string nonce) => Security.SessionCrypto.Transcript(viewerPublicKey, hostPublicKey, nonce);
}
