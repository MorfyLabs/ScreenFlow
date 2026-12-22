using System.Security.Cryptography;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Core.Control;

/// <summary>
/// Sela os eventos de entrada com AES-GCM antes de irem pelo canal de controle (que é TCP em JSON, sem cifra própria).
/// A chave é derivada da chave da sessão (HKDF, "screenflow-input-v1"), então só quem fez a troca de chaves e passou pela
/// senha consegue mandar entrada; uma mensagem adulterada, repetida ou fora de ordem é recusada. Uma chave só vale na
/// direção viewer→host, por isso nunca repete nonce com a mídia (host→viewer).
/// </summary>
public sealed class InputSealer : IDisposable
{
    private readonly PacketCipher _cipher;
    private ulong _nextSend = 1;
    private ulong _lastReceived;
    private readonly object _gate = new();
    private static readonly byte[] Header = "sf-input-v1"u8.ToArray();

    public InputSealer(byte[] sessionKey)
    {
        var material = HKDF.DeriveKey(HashAlgorithmName.SHA256, sessionKey, 36, null, "screenflow-input-v1"u8.ToArray());
        _cipher = new PacketCipher(material[..32], material[32..36]);
    }

    /// <summary>Sela um pacote de eventos. Devolve o número e os bytes (cifra + etiqueta).</summary>
    public (ulong Sequence, byte[] Sealed) Seal(ReadOnlySpan<byte> plain)
    {
        ulong sequence;
        lock (_gate) sequence = _nextSend++;
        var data = new byte[plain.Length + PacketCipher.TagSize];
        _cipher.Encrypt(sequence, Header, plain, data);
        return (sequence, data);
    }

    /// <summary>Abre um pacote. Só aceita número maior que o último aceito (sem repetição e sem volta).</summary>
    public bool TryOpen(ulong sequence, ReadOnlySpan<byte> sealedData, out byte[] plain)
    {
        plain = [];
        if (sequence == 0 || sealedData.Length <= PacketCipher.TagSize || sealedData.Length > RemoteInputCodec.MaxPacketBytes + PacketCipher.TagSize) return false;
        lock (_gate)
        {
            if (sequence <= _lastReceived) return false;
            var buffer = new byte[sealedData.Length - PacketCipher.TagSize];
            if (!_cipher.TryDecrypt(sequence, Header, sealedData, buffer)) return false;
            _lastReceived = sequence;
            plain = buffer;
            return true;
        }
    }

    public void Dispose() => _cipher.Dispose();
}
