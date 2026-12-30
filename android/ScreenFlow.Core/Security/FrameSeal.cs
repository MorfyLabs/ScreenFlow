using System.Security.Cryptography;
using System.Text;

namespace ScreenFlow.Core.Security;

/// <summary>
/// Abre os quadros que o PC manda cifrados (o mesmo do <c>frame_seal.rs</c>): os das transmissões de um servidor, com o
/// acesso dele, e os das abertas com senha quando passam pelo servidor ScreenFlow. Quadro sem selo passa como veio.
/// </summary>
public sealed class FrameSeal
{
    private const int Nonce = 12, Tag = 16;
    private static ReadOnlySpan<byte> Magic => [(byte)'S', (byte)'F', (byte)'S', (byte)'E', (byte)'L', (byte)'O', (byte)'1', 0xF7];

    private readonly AesGcm _aes;

    private FrameSeal(byte[] secret) => _aes = new AesGcm(
        HKDF.DeriveKey(HashAlgorithmName.SHA256, secret, 32, "ScreenFlow selo dos quadros v1"u8.ToArray(), "midia"u8.ToArray()), Tag);

    /// <summary>Do acesso do servidor (<see cref="Room.StreamAccess.ServerAccess"/>).</summary>
    public static FrameSeal FromAccess(string access)
    {
        var bytes = new byte[access.Length];
        return new FrameSeal(Convert.TryFromBase64String(access, bytes, out var written) ? bytes[..written] : Encoding.UTF8.GetBytes(access));
    }

    /// <summary>De uma senha digitada. As voltas do SHA-256 encarecem ficar tentando senhas.</summary>
    public static FrameSeal FromPassword(string password)
    {
        var hash = SHA256.HashData(Encoding.UTF8.GetBytes("senha|" + password));
        for (var i = 0; i < 200_000; i++) hash = SHA256.HashData(hash);
        return FromAccess(Convert.ToBase64String(hash));
    }

    public static bool IsSealed(ReadOnlySpan<byte> data) => data.StartsWith(Magic);

    /// <summary>Abre um quadro selado em <paramref name="plain"/>. Falso: a chave não é esta.</summary>
    public bool TryOpen(ReadOnlySpan<byte> data, Span<byte> plain, out int length)
    {
        length = 0;
        if (!IsSealed(data) || data.Length < Magic.Length + Nonce + Tag) return false;
        var sealedPart = data[(Magic.Length + Nonce)..];
        var size = sealedPart.Length - Tag;
        if (plain.Length < size) return false;
        try
        {
            // A tela, a câmera e o som chegam em threads diferentes.
            lock (_aes) _aes.Open(data.Slice(Magic.Length, Nonce), sealedPart[..size], sealedPart[size..], plain[..size]);
        }
        catch (AuthenticationTagMismatchException) { return false; }
        length = size;
        return true;
    }
}
