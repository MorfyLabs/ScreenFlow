using System.Buffers.Binary;
using System.Text;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.Security;

/// <summary>
/// (Segurança) O host prova quem é no handshake ("host-auth-v1"). Até a 1.7.8 só quem assiste provava algo (o HMAC do PIN):
/// quem se pusesse no meio do caminho fazia o papel do host, recebia a prova e podia testar PINs fora da rede (o PIN tem
/// poucos dígitos). Agora, quando quem assiste anuncia <see cref="Feature"/> no Hello, o host assina o Challenge com a
/// chave de assinatura persistente dele (<see cref="SpaceSigner"/>, a mesma da presença), e quem assiste confere
/// <b>antes</b> de pedir o PIN ou mandar o Auth.
/// </summary>
/// <remarks>
/// O que é assinado (<see cref="Statement"/>): um rótulo próprio ("SF host transmite1|", diferente do de quem assiste em
/// <see cref="StreamAccess.MemberStatement"/>), a transcrição do ECDH (as duas chaves públicas e o nonce), PinRequired,
/// MembersOnly e o nome do host. Assim a assinatura não vale para outra conexão, não deixa trocar "pede PIN" por "não pede"
/// nem o nome, e uma assinatura de membro não passa por assinatura de host. O <see cref="AppInfo.ProtocolVersion"/> não
/// muda: os campos novos do Challenge são opcionais e hosts antigos simplesmente não mandam.
/// </remarks>
public static class HostAuth
{
    public const string Feature = "host-auth-v1";

    private static ReadOnlySpan<byte> Label => "SF host transmite1|"u8;

    /// <summary>O que o host assina. Cada parte vai com o tamanho na frente (nada se confunde com a parte seguinte).</summary>
    public static byte[] Statement(ReadOnlySpan<byte> transcript, bool pinRequired, bool membersOnly, string hostName)
    {
        var name = Encoding.UTF8.GetBytes(hostName ?? string.Empty);
        var data = new byte[Label.Length + 4 + transcript.Length + 1 + 4 + name.Length];
        var at = 0;
        Label.CopyTo(data);
        at += Label.Length;
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(at), transcript.Length);
        at += 4;
        transcript.CopyTo(data.AsSpan(at));
        at += transcript.Length;
        data[at++] = (byte)((pinRequired ? 1 : 0) | (membersOnly ? 2 : 0));
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(at), name.Length);
        at += 4;
        name.CopyTo(data.AsSpan(at));
        return data;
    }

    /// <summary>A chave pública (base64) e a assinatura (base64) que vão no Challenge.</summary>
    public static (string HostKey, string HostSignature) Sign(SpaceSigner signer, ReadOnlySpan<byte> transcript, bool pinRequired, bool membersOnly, string hostName)
        => (signer.PublicKeyText, Convert.ToBase64String(signer.Sign(Statement(transcript, pinRequired, membersOnly, hostName))));

    /// <summary>
    /// Confere a assinatura do host. false para chave ou assinatura mal formadas ou que não batem com esta conexão (outra
    /// transcrição, outro PinRequired/MembersOnly ou outro nome).
    /// </summary>
    public static bool Verify(string? hostKey, string? hostSignature, ReadOnlySpan<byte> transcript, bool pinRequired, bool membersOnly, string hostName,
        out byte[] publicKey)
    {
        publicKey = [];
        if (SpaceSigner.DecodePublicKey(hostKey) is not { } key || string.IsNullOrEmpty(hostSignature) || hostSignature.Length > 200) return false;
        byte[] signature;
        try { signature = Convert.FromBase64String(hostSignature); }
        catch (FormatException) { return false; }
        if (!SpaceSigner.Verify(key, Statement(transcript, pinRequired, membersOnly, hostName), signature)) return false;
        publicKey = key;
        return true;
    }
}

/// <summary>O que fazer com a chave que o host mostrou (<see cref="HostTrust.Evaluate"/>).</summary>
public enum HostTrustDecision
{
    /// <summary>A chave é a esperada: segue.</summary>
    Match,
    /// <summary>Primeira vez com este host (nada esperado) e ele assinou: a chave fica fixada e a impressão digital é mostrada.</summary>
    New,
    /// <summary>A chave é outra: bloqueia com aviso claro. Só a ação explícita de quem assiste aceita a chave nova.</summary>
    Changed,
    /// <summary>Havia uma chave fixada, mas o host não assinou: bloqueia (alguém no meio tirando a assinatura).</summary>
    Downgrade,
    /// <summary>Host antigo, nunca visto com chave: só segue com a confirmação de quem assiste (o PIN pode vazar).</summary>
    Legacy,
}

/// <summary>Uma chave de host fixada (TOFU): a chave pública em base64 e a última vez que foi vista.</summary>
public sealed record TrustedHostKey(string Key, DateTimeOffset LastSeen);

/// <summary>(Segurança) A decisão sobre a identidade do host, em função pura (fácil de conferir nos testes).</summary>
public static class HostTrust
{
    /// <summary>
    /// <paramref name="presenceKey"/>: a chave que a presença da pessoa anuncia (conexão vinda de uma pessoa conhecida).
    /// <paramref name="pinnedKey"/>: a chave fixada para este endereço:porta. <paramref name="presentedKey"/>: a chave cuja
    /// assinatura já foi conferida (null: o host não assinou). (Revisão 1.8.0) A chave mostrada precisa bater com TODAS as
    /// que este PC conhece: a fixada nunca é sobreposta pela da presença (que outra pessoa da sala poderia anunciar), e
    /// qualquer divergência é <see cref="HostTrustDecision.Changed"/>, que só segue com a confirmação de quem assiste.
    /// </summary>
    public static HostTrustDecision Evaluate(ReadOnlySpan<byte> presenceKey, ReadOnlySpan<byte> pinnedKey, ReadOnlySpan<byte> presentedKey)
    {
        if (presentedKey.IsEmpty) return pinnedKey.IsEmpty ? HostTrustDecision.Legacy : HostTrustDecision.Downgrade;
        if (!pinnedKey.IsEmpty && !pinnedKey.SequenceEqual(presentedKey)) return HostTrustDecision.Changed;
        if (!presenceKey.IsEmpty && !presenceKey.SequenceEqual(presentedKey)) return HostTrustDecision.Changed;
        return presenceKey.IsEmpty && pinnedKey.IsEmpty ? HostTrustDecision.New : HostTrustDecision.Match;
    }
}

/// <summary>
/// (Segurança) As chaves de host fixadas na primeira conexão (TOFU), por "endereço:porta", guardadas nas configurações.
/// No máximo <see cref="Capacity"/>: as vistas há mais tempo saem primeiro.
/// </summary>
public static class HostKeyPins
{
    public const int Capacity = 256;

    /// <summary>A chave do dicionário: endereço em minúsculas e a porta.</summary>
    public static string Key(string host, int port) => $"{host.Trim().ToLowerInvariant()}:{port}";

    /// <summary>A chave fixada para este host (null: nenhuma, ou guardada mal formada).</summary>
    public static byte[]? Find(IReadOnlyDictionary<string, TrustedHostKey>? pins, string key)
        => pins is not null && pins.TryGetValue(key, out var pinned) ? SpaceSigner.DecodePublicKey(pinned?.Key) : null;

    /// <summary>Fixa (ou atualiza a hora de) uma chave. Passou do limite: saem as vistas há mais tempo.</summary>
    public static void Pin(IDictionary<string, TrustedHostKey> pins, string key, ReadOnlySpan<byte> publicKey, DateTimeOffset now)
    {
        if (!SpaceSigner.IsValidPublicKey(publicKey)) throw new ArgumentException("Chave pública inválida.", nameof(publicKey));
        pins[key] = new TrustedHostKey(Convert.ToBase64String(publicKey), now);
        if (pins.Count <= Capacity) return;
        foreach (var old in pins.Where(p => p.Key != key).OrderBy(p => p.Value?.LastSeen ?? DateTimeOffset.MinValue).Take(pins.Count - Capacity).Select(p => p.Key).ToList())
            pins.Remove(old);
    }
}

/// <summary>Onde ficam as chaves de host fixadas (no app, as configurações).</summary>
public interface IHostKeyStore
{
    /// <summary>A chave fixada para "endereço:porta" (<see cref="HostKeyPins.Key"/>), ou null.</summary>
    byte[]? Find(string key);

    /// <summary>Fixa (ou atualiza) a chave deste host.</summary>
    void Pin(string key, byte[] publicKey);
}

/// <summary>
/// O que quem assiste precisa decidir (ou só ver) sobre a identidade do host: <see cref="HostTrustDecision.New"/> só
/// informa a impressão digital; <see cref="HostTrustDecision.Changed"/> e <see cref="HostTrustDecision.Legacy"/> pedem uma
/// decisão explícita (a resposta padrão é não seguir).
/// </summary>
public sealed record HostIdentityCheck(HostTrustDecision Decision, string HostName, string Address, string? Fingerprint, string? PreviousFingerprint, bool PinRequired);
