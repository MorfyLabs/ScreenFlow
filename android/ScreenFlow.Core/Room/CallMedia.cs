using ScreenFlow.Core.Security;
using System.Buffers.Binary;
using System.Security.Cryptography;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.8.0) A cifra do áudio de uma chamada. Cada quadro de voz (o atual e o anterior, que vai de reforço) é lacrado com
/// AES-256-GCM, com uma chave por remetente derivada (HKDF) do segredo da chamada, que só quem foi convidado tem. O
/// número do quadro e o remetente entram na conferência da cifra; o nonce vem de uma época aleatória (muda a cada
/// entrada na voz) e do número do quadro. Quadros que não abrem, repetidos ou de uma época antiga são descartados.
/// O nível de voz (para o indicador de quem fala) continua em claro no pacote. Seguro para usar de várias threads.
/// </summary>
public sealed class CallMediaCipher
{
    public const int EpochBytes = 4;
    public const int TagBytes = 16;
    /// <summary>O que a cifra acrescenta a cada quadro.</summary>
    public const int Overhead = EpochBytes + 2 + TagBytes;
    private const int Window = 64;
    private const int OldEpochs = 8;
    private static readonly byte[] Salt = "ScreenFlow chamada midia v1"u8.ToArray();
    private readonly byte[] _secret;
    private readonly Guid _callId;
    private readonly Guid _self;
    private uint _epoch = NewEpoch();
    // (Revisão) A sequência dos quadros vem do VoiceEngine e volta a 0 quando a voz é religada (troca de microfone ou de
    // alto-falante). Com a mesma chave, repetir (época, sequência) repetiria o nonce do AES-GCM: por isso a cifra guarda a
    // última sequência lacrada e troca de época sozinha quando a sequência não anda para a frente.
    private uint _lastSealed;
    private bool _sealedAny;
    private readonly Dictionary<Guid, byte[]> _keys = [];
    private readonly Dictionary<Guid, Track> _tracks = [];
    private readonly object _gate = new();

    public CallMediaCipher(byte[] secret, Guid callId, Guid self)
    {
        if (secret is not { Length: CallSignal.SecretBytes }) throw new ArgumentException("O segredo da chamada tem 32 bytes.", nameof(secret));
        _secret = (byte[])secret.Clone();
        _callId = callId;
        _self = self;
    }

    /// <summary>Lacra um quadro. Se com o reforço passar do tamanho máximo de um quadro, vai só o atual.</summary>
    public byte[] Seal(uint sequence, ReadOnlySpan<byte> current, ReadOnlySpan<byte> previous)
    {
        if (current.Length == 0) throw new ArgumentException("Quadro vazio.", nameof(current));
        if (Overhead + current.Length + previous.Length > RoomPacket.MaxVoiceFrameBytes) previous = default;
        if (Overhead + current.Length > RoomPacket.MaxVoiceFrameBytes) throw new ArgumentException("O quadro cifrado não cabe no pacote.", nameof(current));
        var plain = new byte[2 + current.Length + previous.Length];
        BinaryPrimitives.WriteUInt16BigEndian(plain, (ushort)current.Length);
        current.CopyTo(plain.AsSpan(2));
        previous.CopyTo(plain.AsSpan(2 + current.Length));
        var output = new byte[EpochBytes + plain.Length + TagBytes];
        uint epoch;
        lock (_gate)
        {
            if (_sealedAny && sequence <= _lastSealed)
            {
                var fresh = NewEpoch();
                while (fresh == _epoch) fresh = NewEpoch();
                _epoch = fresh;
            }
            _sealedAny = true;
            _lastSealed = sequence;
            epoch = _epoch;
        }
        BinaryPrimitives.WriteUInt32BigEndian(output, epoch);
        Span<byte> nonce = stackalloc byte[12];
        Nonce(epoch, sequence, nonce);
        using var aes = new AesGcm(KeyOf(_self), TagBytes);
        aes.Seal(nonce, plain, output.AsSpan(EpochBytes, plain.Length), output.AsSpan(output.Length - TagBytes), Associated(_self, sequence));
        return output;
    }

    /// <summary>Abre o quadro de <paramref name="sender"/>. false se não abre (outra chave ou foi mexido), se é repetido ou de época antiga.</summary>
    public bool TryOpen(Guid sender, uint sequence, ReadOnlySpan<byte> sealedFrame, out byte[] current, out byte[] previous)
    {
        current = previous = [];
        if (sender == Guid.Empty || sender == _self || sealedFrame.Length < Overhead + 1) return false;
        var epoch = BinaryPrimitives.ReadUInt32BigEndian(sealedFrame);
        var cipher = sealedFrame.Slice(EpochBytes, sealedFrame.Length - EpochBytes - TagBytes);
        var plain = new byte[cipher.Length];
        Span<byte> nonce = stackalloc byte[12];
        Nonce(epoch, sequence, nonce);
        try
        {
            using var aes = new AesGcm(KeyOf(sender), TagBytes);
            aes.Open(nonce, cipher, sealedFrame[^TagBytes..], plain, Associated(sender, sequence));
        }
        catch (CryptographicException) { return false; }
        var length = BinaryPrimitives.ReadUInt16BigEndian(plain);
        if (length == 0 || 2 + length > plain.Length) return false;
        // Só depois de abrir (autêntico) é que o quadro conta para a janela de repetição.
        lock (_gate)
        {
            if (!_tracks.TryGetValue(sender, out var track)) _tracks[sender] = track = new Track { Epoch = epoch };
            if (!track.Accept(epoch, sequence)) return false;
        }
        current = plain[2..(2 + length)];
        previous = plain[(2 + length)..];
        return true;
    }

    private byte[] KeyOf(Guid sender)
    {
        lock (_gate)
        {
            if (_keys.TryGetValue(sender, out var key)) return key;
            var info = new byte[32];
            _callId.TryWriteBytes(info.AsSpan(0, 16), bigEndian: true, out _);
            sender.TryWriteBytes(info.AsSpan(16, 16), bigEndian: true, out _);
            key = HKDF.DeriveKey(HashAlgorithmName.SHA256, _secret, 32, Salt, info);
            _keys[sender] = key;
            return key;
        }
    }

    private static uint NewEpoch() => BinaryPrimitives.ReadUInt32BigEndian(RandomNumberGenerator.GetBytes(EpochBytes));

    private static void Nonce(uint epoch, uint sequence, Span<byte> nonce)
    {
        nonce.Clear();
        BinaryPrimitives.WriteUInt32BigEndian(nonce, epoch);
        BinaryPrimitives.WriteUInt32BigEndian(nonce[4..], sequence);
    }

    private byte[] Associated(Guid sender, uint sequence)
    {
        var data = new byte[36];
        _callId.TryWriteBytes(data.AsSpan(0, 16), bigEndian: true, out _);
        sender.TryWriteBytes(data.AsSpan(16, 16), bigEndian: true, out _);
        BinaryPrimitives.WriteUInt32BigEndian(data.AsSpan(32), sequence);
        return data;
    }

    private sealed class Track
    {
        private readonly List<uint> _old = [];
        private ulong _mask;
        private uint _highest;
        private bool _started;
        public uint Epoch;

        public bool Accept(uint epoch, uint sequence)
        {
            if (epoch != Epoch)
            {
                // A pessoa saiu e voltou (época nova): vale uma vez só; uma época que já passou é repetição.
                if (_old.Contains(epoch)) return false;
                _old.Add(Epoch);
                if (_old.Count > OldEpochs) _old.RemoveAt(0);
                Epoch = epoch;
                _started = false;
            }
            if (!_started)
            {
                _started = true;
                _highest = sequence;
                _mask = 1;
                return true;
            }
            if (sequence > _highest)
            {
                var shift = sequence - _highest;
                _mask = shift >= Window ? 1 : (_mask << (int)shift) | 1;
                _highest = sequence;
                return true;
            }
            var back = _highest - sequence;
            if (back >= Window) return false;
            var bit = 1UL << (int)back;
            if ((_mask & bit) != 0) return false;
            _mask |= bit;
            return true;
        }
    }
}
