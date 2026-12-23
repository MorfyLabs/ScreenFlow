using System.Security.Cryptography;

namespace ScreenFlow.Core.Security;

/// <summary>
/// AES-GCM que aceita conteúdo vazio no Android. Lá o .NET passa um ponteiro nulo para um span vazio e a biblioteca
/// nativa derruba o processo (pal_cipher.c, CipherUpdate) — é o caso da confirmação "recebido" das mensagens privadas.
/// Um span vazio tirado de um array de verdade tem endereço, e o resultado é o mesmo nas outras plataformas.
/// </summary>
internal static class Gcm
{
    private static readonly byte[] Anchor = new byte[1];

    private static Span<byte> Safe(Span<byte> span) => span.IsEmpty ? Anchor.AsSpan(0, 0) : span;

    private static ReadOnlySpan<byte> Safe(ReadOnlySpan<byte> span) => span.IsEmpty ? Anchor.AsSpan(0, 0) : span;

    public static void Seal(this AesGcm aes, ReadOnlySpan<byte> nonce, ReadOnlySpan<byte> plain, Span<byte> cipher, Span<byte> tag, ReadOnlySpan<byte> associated = default) =>
        aes.Encrypt(nonce, Safe(plain), Safe(cipher), tag, associated);

    public static void Open(this AesGcm aes, ReadOnlySpan<byte> nonce, ReadOnlySpan<byte> cipher, ReadOnlySpan<byte> tag, Span<byte> plain, ReadOnlySpan<byte> associated = default) =>
        aes.Decrypt(nonce, Safe(cipher), tag, Safe(plain), associated);
}
