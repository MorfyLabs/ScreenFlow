using System.Security.Cryptography;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.6.0) A chave de assinatura desta pessoa nos servidores: um par ECDSA P-256 guardado (a privada cifrada pelo Windows,
/// nas configurações), separado da chave do chat privado (que é de troca, ECDH). Assina o que precisa provar quem fez:
/// ser o dono de um servidor, dar e tirar cargos, expulsar, mudar a foto, e entrar numa transmissão só para membros.
/// </summary>
/// <remarks>
/// A chave do servidor (a mesma para todo mundo dele) só prova que a pessoa está no servidor; não prova quem ela é.
/// Por isso o que depende de poder (cargos) vai assinado com esta chave, e quem recebe confere a assinatura.
/// </remarks>
public sealed class SpaceSigner : IDisposable
{
    public const int PublicKeyBytes = 65;
    public const int SignatureBytes = 64;
    private readonly ECDsa _key;

    private SpaceSigner(ECDsa key)
    {
        _key = key;
        var q = key.ExportParameters(false).Q;
        PublicKey = [0x04, .. q.X!, .. q.Y!];
    }

    /// <summary>A chave pública (65 bytes, formato não comprimido).</summary>
    public byte[] PublicKey { get; }

    /// <summary>A chave pública em base64 (para a presença e as mensagens de controle).</summary>
    public string PublicKeyText => Convert.ToBase64String(PublicKey);

    public static SpaceSigner Create() => new(ECDsa.Create(ECCurve.NamedCurves.nistP256));

    /// <summary>Abre a chave guardada. Null se não for uma chave P-256 válida.</summary>
    public static SpaceSigner? Import(byte[]? privateKey)
    {
        if (privateKey is not { Length: > 0 }) return null;
        ECDsa? key = null;
        try
        {
            key = ECDsa.Create();
            key.ImportECPrivateKey(privateKey, out _);
            if (key.KeySize != 256)
            {
                key.Dispose();
                return null;
            }
            return new SpaceSigner(key);
        }
        catch (CryptographicException)
        {
            key?.Dispose();
            return null;
        }
    }

    /// <summary>A chave privada, para guardar (cifrada) nas configurações.</summary>
    public byte[] Export() => _key.ExportECPrivateKey();

    /// <summary>Assina (SHA-256, 64 bytes no formato r||s).</summary>
    public byte[] Sign(ReadOnlySpan<byte> data)
    {
        // A mesma chave assina na thread da interface (cargos) e na da rede (prova para assistir): uma de cada vez.
        lock (_key) return _key.SignData(data, HashAlgorithmName.SHA256, DSASignatureFormat.IeeeP1363FixedFieldConcatenation);
    }

    /// <summary>A chave pública é um ponto P-256 bem formado (65 bytes começando com 0x04).</summary>
    public static bool IsValidPublicKey(ReadOnlySpan<byte> publicKey) => publicKey.Length == PublicKeyBytes && publicKey[0] == 0x04;

    /// <summary>Lê uma chave pública em base64. Null se não for uma chave bem formada.</summary>
    public static byte[]? DecodePublicKey(string? base64)
    {
        if (string.IsNullOrEmpty(base64) || base64.Length > 100) return null;
        try
        {
            var bytes = Convert.FromBase64String(base64);
            return IsValidPublicKey(bytes) ? bytes : null;
        }
        catch (FormatException) { return null; }
    }

    private static readonly object CacheGate = new();
    private static readonly Dictionary<string, ECDsa?> Cache = new(StringComparer.Ordinal);

    /// <summary>
    /// Confere a assinatura de <paramref name="data"/> com a chave pública. false para chave inválida (fora da curva),
    /// assinatura com tamanho errado ou que não bate. As chaves abertas ficam guardadas (poucas pessoas por servidor).
    /// </summary>
    public static bool Verify(ReadOnlySpan<byte> publicKey, ReadOnlySpan<byte> data, ReadOnlySpan<byte> signature)
    {
        if (!IsValidPublicKey(publicKey) || signature.Length != SignatureBytes) return false;
        var id = Convert.ToBase64String(publicKey);
        ECDsa? key;
        lock (CacheGate)
        {
            if (!Cache.TryGetValue(id, out key))
            {
                try
                {
                    key = ECDsa.Create(new ECParameters
                    {
                        Curve = ECCurve.NamedCurves.nistP256,
                        Q = new ECPoint { X = publicKey[1..33].ToArray(), Y = publicKey[33..].ToArray() },
                    });
                }
                catch (Exception exception) when (exception is CryptographicException or PlatformNotSupportedException) { key = null; } // CNG: ponto fora da curva
                if (Cache.Count >= 512)
                {
                    foreach (var old in Cache.Values) old?.Dispose();
                    Cache.Clear();
                }
                Cache[id] = key;
            }
            if (key is null) return false;
            try { return key.VerifyData(data, signature, HashAlgorithmName.SHA256, DSASignatureFormat.IeeeP1363FixedFieldConcatenation); }
            catch (CryptographicException) { return false; }
        }
    }

    /// <summary>"7F3A-91C2-04BD": um resumo curto da chave, para as pessoas conferirem quem é quem (o dono, por exemplo).</summary>
    public static string Fingerprint(ReadOnlySpan<byte> publicKey)
    {
        var hash = SHA256.HashData(publicKey);
        return $"{Convert.ToHexString(hash, 0, 2)}-{Convert.ToHexString(hash, 2, 2)}-{Convert.ToHexString(hash, 4, 2)}";
    }

    /// <summary>Os primeiros 8 bytes do SHA-256 da chave (vai no convite, para quem entra saber quem é o dono).</summary>
    public static byte[] ShortHash(ReadOnlySpan<byte> publicKey) => SHA256.HashData(publicKey)[..8];

    public void Dispose() => _key.Dispose();
}
