using ScreenFlow.Core.Security;
using System.Buffers.Binary;
using System.Security.Cryptography;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Versão do protocolo da rede privada (separada da versão do aplicativo) e constantes do túnel.</summary>
public static class NetProtocol
{
    /// <summary>A versão que este aplicativo fala.</summary>
    public const int Version = 1;

    /// <summary>A mais antiga que este aplicativo ainda aceita.</summary>
    public const int MinVersion = 1;

    public const string Label = "SF-NET-v1";

    /// <summary>Maior datagrama aceito (o resto é descartado sem olhar).</summary>
    public const int MaxDatagram = 2048;

    /// <summary>Bytes que o túnel soma a cada pacote interno: tipo (1) + índice (4) + contador (8) + tipo interno (1) + tag GCM (16).</summary>
    public const int DataOverhead = 1 + 4 + 8 + 1 + 16;

    /// <summary>
    /// MTU padrão do adaptador virtual. O maior pacote de mídia do ScreenFlow (1150 de dados + 32 de cabeçalho + 16 de tag, + 8 UDP
    /// + 20 IP = 1226) cabe sem fragmentar, e o pacote externo (1300 + 30 + 8 UDP + 40 IPv6 = 1378) cabe em um PPPoE de 1492.
    /// </summary>
    public const int DefaultMtu = 1300;

    /// <summary>A versão combinada, ou null se as faixas das duas pontas não se cruzam.</summary>
    public static int? Negotiate(int peerVersion, int peerMinimum)
    {
        var agreed = Math.Min(Version, peerVersion);
        return agreed >= Math.Max(MinVersion, peerMinimum) && agreed >= 1 ? agreed : null;
    }

    /// <summary>O maior pacote interno (IP) que cabe em um datagrama externo de <paramref name="outerMtu"/>.</summary>
    public static int MaxInnerPacket(int outerMtu, bool outerIpv6) => outerMtu - (outerIpv6 ? 40 : 20) - 8 - DataOverhead;

    /// <summary>true se um pacote interno de <paramref name="innerPacket"/> bytes passa por um caminho de <paramref name="outerMtu"/> sem fragmentar.</summary>
    public static bool Fits(int innerPacket, int outerMtu, bool outerIpv6) => innerPacket <= MaxInnerPacket(outerMtu, outerIpv6);
}

/// <summary>O que vai dentro de um datagrama de dados (o primeiro byte do texto cifrado).</summary>
public enum InnerKind : byte
{
    /// <summary>Um pacote IPv4 da rede virtual.</summary>
    IpPacket = 0,
    /// <summary>Uma mensagem de controle (lista de membros, avisos).</summary>
    Control = 1,
    /// <summary>Mantém o caminho aberto (sem conteúdo).</summary>
    Keepalive = 2,
    /// <summary>Pergunta de latência (8 bytes de identificação).</summary>
    Ping = 3,
    /// <summary>Resposta da pergunta de latência (os mesmos 8 bytes).</summary>
    Pong = 4,
}

/// <summary>Janela deslizante contra pacotes repetidos (2048 contadores), como a do IPsec/WireGuard.</summary>
public sealed class ReplayWindow
{
    private const int Size = 2048;
    private readonly ulong[] _bits = new ulong[Size / 64];
    private ulong _highest;
    private bool _any;

    /// <summary>Só consulta: o contador já foi visto ou ficou velho demais?</summary>
    public bool WouldReject(ulong counter)
    {
        if (!_any) return false;
        if (counter > _highest) return false;
        var back = _highest - counter;
        if (back >= Size) return true;
        return (_bits[(int)((counter / 64) % (Size / 64))] & (1UL << (int)(counter % 64))) != 0;
    }

    /// <summary>Marca o contador como visto (só depois de o pacote passar na autenticação).</summary>
    public void Accept(ulong counter)
    {
        if (!_any)
        {
            _any = true;
            _highest = counter;
            Array.Clear(_bits);
            Set(counter);
            return;
        }
        if (counter > _highest)
        {
            var jump = counter - _highest;
            if (jump >= Size) Array.Clear(_bits);
            else for (var c = _highest + 1; c <= counter; c++) Clear(c);
            _highest = counter;
        }
        Set(counter);
    }

    private void Set(ulong counter) => _bits[(int)((counter / 64) % (Size / 64))] |= 1UL << (int)(counter % 64);

    private void Clear(ulong counter) => _bits[(int)((counter / 64) % (Size / 64))] &= ~(1UL << (int)(counter % 64));
}

/// <summary>
/// Uma sessão do túnel entre dois aparelhos depois do handshake: uma chave por direção (AES-256-GCM), contador crescente
/// como nonce e janela contra repetição. Cada datagrama: <c>[5][índice de quem recebe (4)][contador (8)][tipo interno + conteúdo + tag]</c>.
/// </summary>
public sealed class TunnelSession : IDisposable
{
    public const byte DataType = 5;
    public const int HeaderSize = 13;
    public const int TagSize = 16;

    /// <summary>Depois disto o lado que iniciou (convidado) refaz o handshake e as chaves mudam.</summary>
    public const ulong RekeyAfterMessages = 1UL << 28;
    public static readonly TimeSpan RekeyAfter = TimeSpan.FromMinutes(5);

    /// <summary>Passado isto a sessão não aceita nem manda mais nada.</summary>
    public const ulong RejectAfterMessages = 1UL << 40;
    public static readonly TimeSpan RejectAfter = TimeSpan.FromMinutes(10);

    private readonly AesGcm _send;
    private readonly AesGcm _receive;
    private bool _sendDisposed;
    private bool _receiveDisposed;
    private readonly object _sendGate = new();
    private readonly object _receiveGate = new();
    private readonly ReplayWindow _window = new();
    private readonly TimeProvider _time;
    private ulong _sendCounter;

    public TunnelSession(uint localIndex, uint remoteIndex, byte[] sendKey, byte[] receiveKey, bool initiator, TimeProvider time)
    {
        LocalIndex = localIndex;
        RemoteIndex = remoteIndex;
        Initiator = initiator;
        _send = new AesGcm(sendKey, TagSize);
        _receive = new AesGcm(receiveKey, TagSize);
        _time = time;
        Created = time.GetUtcNow();
    }

    public uint LocalIndex { get; }
    public uint RemoteIndex { get; }
    public bool Initiator { get; }
    public DateTimeOffset Created { get; }

    public ulong Sent => Interlocked.Read(ref _sendCounter);

    /// <summary>true quando é hora de trocar as chaves (só quem iniciou o handshake as troca).</summary>
    public bool NeedsRekey => Initiator && (Sent >= RekeyAfterMessages || _time.GetUtcNow() - Created >= RekeyAfter);

    public bool Expired => Sent >= RejectAfterMessages || _time.GetUtcNow() - Created >= RejectAfter;

    /// <summary>O tamanho do datagrama para um conteúdo de <paramref name="payloadLength"/> bytes.</summary>
    public static int DatagramSize(int payloadLength) => HeaderSize + 1 + payloadLength + TagSize;

    /// <summary>Cifra e escreve o datagrama em <paramref name="destination"/>. Devolve o tamanho, ou 0 se a sessão acabou.</summary>
    public int Seal(InnerKind kind, ReadOnlySpan<byte> payload, Span<byte> destination)
    {
        var size = DatagramSize(payload.Length);
        if (destination.Length < size || Expired) return 0;
        Span<byte> plain = payload.Length < 2000 ? stackalloc byte[1 + payload.Length] : new byte[1 + payload.Length];
        plain[0] = (byte)kind;
        payload.CopyTo(plain[1..]);
        Span<byte> nonce = stackalloc byte[12];
        lock (_sendGate)
        {
            // Sessão já descartada (a rede acabou ou o host revogou durante este envio): nada a mandar, e nunca usar a chave depois de apagada.
            if (_sendDisposed) return 0;
            var counter = _sendCounter++;
            destination[0] = DataType;
            BinaryPrimitives.WriteUInt32BigEndian(destination[1..], RemoteIndex);
            BinaryPrimitives.WriteUInt64BigEndian(destination[5..], counter);
            BinaryPrimitives.WriteUInt64BigEndian(nonce[4..], counter);
            _send.Seal(nonce, plain, destination.Slice(HeaderSize, plain.Length), destination.Slice(HeaderSize + plain.Length, TagSize), destination[..HeaderSize]);
        }
        return size;
    }

    /// <summary>
    /// Abre um datagrama de dados. false para qualquer problema (tamanho, índice, repetição, adulteração); nesse caso nada
    /// muda no estado da sessão. <paramref name="payload"/> precisa ter pelo menos <c>datagram.Length - 30</c> bytes.
    /// </summary>
    public bool TryOpen(ReadOnlySpan<byte> datagram, Span<byte> payload, out InnerKind kind, out int length)
    {
        kind = default;
        length = 0;
        if (datagram.Length < HeaderSize + 1 + TagSize || datagram.Length > NetProtocol.MaxDatagram || datagram[0] != DataType) return false;
        if (BinaryPrimitives.ReadUInt32BigEndian(datagram[1..]) != LocalIndex) return false;
        var counter = BinaryPrimitives.ReadUInt64BigEndian(datagram[5..]);
        if (counter >= RejectAfterMessages || Expired) return false;
        var cipherLength = datagram.Length - HeaderSize - TagSize;
        if (payload.Length < cipherLength - 1) return false;
        Span<byte> nonce = stackalloc byte[12];
        BinaryPrimitives.WriteUInt64BigEndian(nonce[4..], counter);
        Span<byte> plain = cipherLength < 2000 ? stackalloc byte[cipherLength] : new byte[cipherLength];
        lock (_receiveGate)
        {
            if (_receiveDisposed || _window.WouldReject(counter)) return false;
            try
            {
                _receive.Open(nonce, datagram.Slice(HeaderSize, cipherLength), datagram.Slice(HeaderSize + cipherLength, TagSize), plain, datagram[..HeaderSize]);
            }
            catch (CryptographicException)
            {
                return false;
            }
            _window.Accept(counter);
        }
        if (plain[0] > (byte)InnerKind.Pong) return false;
        kind = (InnerKind)plain[0];
        plain[1..].CopyTo(payload);
        length = plain.Length - 1;
        return true;
    }

    /// <summary>Apaga as chaves. Espera um envio ou uma abertura em andamento terminar (as travas) e, depois disso, a sessão só devolve "nada" (nunca lança).</summary>
    public void Dispose()
    {
        lock (_sendGate)
        {
            _sendDisposed = true;
            _send.Dispose();
        }
        lock (_receiveGate)
        {
            _receiveDisposed = true;
            _receive.Dispose();
        }
    }
}
