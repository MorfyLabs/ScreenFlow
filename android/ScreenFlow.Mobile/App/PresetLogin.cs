using System.Security.Cryptography;
using System.Text;

namespace ScreenFlow.Mobile;

/// <summary>
/// O login da VPS que já vem no APK publicado. O endereço e a senha vão cifrados (AES-GCM), para não aparecerem como texto
/// dentro do arquivo, e nunca ficam no repositório (o build os lê de um secret).
/// Atenção: a chave vai junto, porque o app precisa abrir sozinho. Quem desmontar o APK consegue ler: não é um cofre.
/// </summary>
public static class PresetLogin
{
    // Formato: chave (32) | nonce (12) | marca de autenticação (16) | "endereço\nsenha" cifrado.
    private const int KeyBytes = 32, NonceBytes = 12, TagBytes = 16, Header = KeyBytes + NonceBytes + TagBytes;

    /// <summary>"endereço senha" (o primeiro espaço separa; a senha pode ter espaços).</summary>
    public static (string Server, string Password)? Parse(string? text)
    {
        text = text?.Trim();
        var cut = text?.IndexOfAny([' ', '\t', '\r', '\n']) ?? -1;
        if (cut <= 0) return null;
        var password = text![(cut + 1)..].Trim();
        return password.Length == 0 ? null : (text[..cut], password);
    }

    public static byte[] Seal(string server, string password)
    {
        var plain = Encoding.UTF8.GetBytes(server + "\n" + password);
        var data = new byte[Header + plain.Length];
        RandomNumberGenerator.Fill(data.AsSpan(0, KeyBytes + NonceBytes));
        using var aes = new AesGcm(data.AsSpan(0, KeyBytes), TagBytes);
        aes.Encrypt(data.AsSpan(KeyBytes, NonceBytes), plain, data.AsSpan(Header), data.AsSpan(KeyBytes + NonceBytes, TagBytes));
        return data;
    }

    /// <summary>null se o arquivo não for um login selado inteiro.</summary>
    public static (string Server, string Password)? Open(byte[] data)
    {
        if (data.Length <= Header) return null;
        var plain = new byte[data.Length - Header];
        try
        {
            using var aes = new AesGcm(data.AsSpan(0, KeyBytes), TagBytes);
            aes.Decrypt(data.AsSpan(KeyBytes, NonceBytes), data.AsSpan(Header), data.AsSpan(KeyBytes + NonceBytes, TagBytes), plain);
        }
        catch (CryptographicException) { return null; }
        var parts = Encoding.UTF8.GetString(plain).Split('\n', 2);
        return parts.Length == 2 && parts[0].Length > 0 ? (parts[0], parts[1]) : null;
    }

    /// <summary>Diz se o login de fábrica mudou desde a última vez que foi aplicado.</summary>
    public static string Mark(string server, string password)
        => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(server + "\n" + password)));
}
