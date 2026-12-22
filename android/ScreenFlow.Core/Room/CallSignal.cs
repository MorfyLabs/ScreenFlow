using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.8.0) O que um sinal de chamada diz. Os sinais vão dentro de uma mensagem privada (cifrada por par), mas são
/// efêmeros: não entram na conversa, não contam como não lidos e não são reenviados.
/// </summary>
public enum CallAction : byte
{
    /// <summary>Chamada 1:1: alguém está ligando (leva o segredo de mídia, o servidor/sala e a quem se destina).</summary>
    Invite = 1,
    /// <summary>O telefone de quem recebe está tocando.</summary>
    Ringing = 2,
    /// <summary>Quem foi chamado atendeu (ou o convidado de uma sala privada entrou).</summary>
    Accept = 3,
    Decline = 4,
    /// <summary>Quem foi chamado já está em outra chamada.</summary>
    Busy = 5,
    /// <summary>Quem chamou desistiu antes de atenderem.</summary>
    Cancel = 6,
    /// <summary>Encerra a chamada (nos dois sentidos) ou, numa sala privada, o criador a encerra para todos.</summary>
    End = 7,
    /// <summary>Convite para uma sala privada de voz (segredo, onde fica, id único do convite e a quem se destina).</summary>
    InviteRoom = 8,
    /// <summary>Um participante saiu da sala privada.</summary>
    Leave = 9,
    /// <summary>O criador tirou este participante da sala privada.</summary>
    Remove = 10,
    /// <summary>O criador trocou o segredo da sala privada (só vai aos que ficam).</summary>
    Rekey = 11,
}

/// <summary>Um sinal de chamada (1.8.0).</summary>
/// <param name="CallId">Identifica a chamada (16 bytes aleatórios).</param>
/// <param name="Sequence">Cresce a cada sinal que quem manda emite nesta chamada (anti-repetição).</param>
/// <param name="Issued">Quando foi emitido; vale <see cref="CallSignal.Validity"/> a partir daí.</param>
/// <param name="Space">O servidor (por rede) onde a voz acontece; null é a sala da rede. Só nos convites.</param>
/// <param name="Secret">O segredo de mídia (32 bytes). Só em Invite, InviteRoom e Rekey.</param>
/// <param name="InviteId">Id único do convite; quem aceita devolve o mesmo.</param>
/// <param name="Audience">A quem o convite se destina (id da pessoa).</param>
/// <param name="AudienceKey">Resumo (16 bytes) da chave de chat privado de quem se destina o convite.</param>
/// <param name="Title">Nome da sala privada (opcional).</param>
public sealed record CallSignal(
    CallAction Action,
    Guid CallId,
    uint Sequence,
    DateTimeOffset Issued,
    Guid? Space = null,
    byte[]? Secret = null,
    Guid InviteId = default,
    Guid Audience = default,
    byte[]? AudienceKey = null,
    string? Title = null)
{
    public const byte Version = 1;
    public const int SecretBytes = 32;
    public const int AudienceKeyBytes = 16;
    public const int MaxTitleBytes = 32;
    /// <summary>Por quanto tempo um sinal vale depois de emitido.</summary>
    public static readonly TimeSpan Validity = TimeSpan.FromSeconds(45);
    /// <summary>Quanto o relógio do outro PC pode estar adiantado.</summary>
    public static readonly TimeSpan MaxFuture = TimeSpan.FromSeconds(60);

    private const byte HasSpace = 1, HasSecret = 2, HasInvite = 4, HasTitle = 8;

    /// <summary>O canal de voz efêmero desta chamada.</summary>
    public string Channel => CallChannels.For(CallId);

    /// <summary>Convite (1:1 ou de sala privada): traz o segredo e a quem se destina.</summary>
    public bool IsInvite => Action is CallAction.Invite or CallAction.InviteRoom;

    /// <summary>Id novo para uma chamada: 16 bytes aleatórios.</summary>
    public static Guid NewCallId() => new(RandomNumberGenerator.GetBytes(16));

    /// <summary>Um segredo de mídia novo.</summary>
    public static byte[] NewSecret() => RandomNumberGenerator.GetBytes(SecretBytes);

    /// <summary>O resumo (16 bytes) de uma chave de chat privado, para endereçar um convite.</summary>
    public static byte[] KeyHash(string identityKey) => SHA256.HashData(Encoding.ASCII.GetBytes("ScreenFlow chamada v1|" + identityKey))[..AudienceKeyBytes];

    /// <summary>true se este sinal é para esta pessoa (id e chave de chat privado) e não para outra.</summary>
    public bool IsFor(Guid self, string selfIdentityKey)
        => Audience == self && AudienceKey is { Length: AudienceKeyBytes } hash && CryptographicOperations.FixedTimeEquals(hash, KeyHash(selfIdentityKey));

    /// <summary>Os campos obrigatórios de cada ação estão presentes e nos limites.</summary>
    public bool IsWellFormed
    {
        get
        {
            if (!Enum.IsDefined(Action) || CallId == Guid.Empty) return false;
            var needsSecret = Action is CallAction.Invite or CallAction.InviteRoom or CallAction.Rekey;
            if (needsSecret != (Secret is not null) || (Secret is not null && Secret.Length != SecretBytes)) return false;
            if (IsInvite && (Audience == Guid.Empty || AudienceKey is not { Length: AudienceKeyBytes })) return false;
            if (Action == CallAction.InviteRoom && InviteId == Guid.Empty) return false;
            if (Title is not null && Encoding.UTF8.GetByteCount(Title) > MaxTitleBytes) return false;
            return true;
        }
    }

    /// <summary>O sinal em bytes (o valor do campo de chamada da mensagem privada).</summary>
    public byte[] Encode()
    {
        if (!IsWellFormed) throw new InvalidOperationException("Sinal de chamada incompleto.");
        var flags = (byte)((Space is not null ? HasSpace : 0) | (Secret is not null ? HasSecret : 0)
            | (IsInvite || InviteId != Guid.Empty ? HasInvite : 0) | (Title is { Length: > 0 } ? HasTitle : 0));
        using var stream = new MemoryStream(128);
        stream.WriteByte(Version);
        stream.WriteByte((byte)Action);
        WriteGuid(stream, CallId);
        Span<byte> number = stackalloc byte[8];
        BinaryPrimitives.WriteUInt32BigEndian(number, Sequence);
        stream.Write(number[..4]);
        BinaryPrimitives.WriteInt64BigEndian(number, Issued.ToUnixTimeMilliseconds());
        stream.Write(number);
        stream.WriteByte(flags);
        if (Space is { } space) WriteGuid(stream, space);
        if (Secret is not null) stream.Write(Secret);
        if ((flags & HasInvite) != 0)
        {
            WriteGuid(stream, InviteId);
            WriteGuid(stream, Audience);
            stream.Write(AudienceKey ?? new byte[AudienceKeyBytes]);
        }
        if ((flags & HasTitle) != 0)
        {
            var title = Encoding.UTF8.GetBytes(Title!);
            stream.WriteByte((byte)title.Length);
            stream.Write(title);
        }
        return stream.ToArray();
    }

    /// <summary>Lê um sinal. false para versão desconhecida, campo truncado, bytes sobrando ou campos fora do limite.</summary>
    public static bool TryDecode(ReadOnlySpan<byte> data, out CallSignal signal)
    {
        signal = null!;
        if (data.Length < 1 + 1 + 16 + 4 + 8 + 1 || data[0] != Version) return false;
        var action = (CallAction)data[1];
        if (!Enum.IsDefined(action)) return false;
        var callId = new Guid(data.Slice(2, 16), bigEndian: true);
        var sequence = BinaryPrimitives.ReadUInt32BigEndian(data[18..]);
        var unix = BinaryPrimitives.ReadInt64BigEndian(data[22..]);
        if (unix is < 0 or > 253402300799999L) return false;
        var flags = data[30];
        if ((flags & ~(HasSpace | HasSecret | HasInvite | HasTitle)) != 0) return false;
        var offset = 31;
        Guid? space = null;
        byte[]? secret = null, audienceKey = null;
        Guid invite = default, audience = default;
        string? title = null;
        if ((flags & HasSpace) != 0)
        {
            if (offset + 16 > data.Length) return false;
            space = new Guid(data.Slice(offset, 16), bigEndian: true);
            offset += 16;
        }
        if ((flags & HasSecret) != 0)
        {
            if (offset + SecretBytes > data.Length) return false;
            secret = data.Slice(offset, SecretBytes).ToArray();
            offset += SecretBytes;
        }
        if ((flags & HasInvite) != 0)
        {
            if (offset + 32 + AudienceKeyBytes > data.Length) return false;
            invite = new Guid(data.Slice(offset, 16), bigEndian: true);
            audience = new Guid(data.Slice(offset + 16, 16), bigEndian: true);
            audienceKey = data.Slice(offset + 32, AudienceKeyBytes).ToArray();
            offset += 32 + AudienceKeyBytes;
        }
        if ((flags & HasTitle) != 0)
        {
            if (offset >= data.Length) return false;
            var length = data[offset++];
            if (length > MaxTitleBytes || offset + length > data.Length) return false;
            title = RoomPacket.CleanName(Encoding.UTF8.GetString(data.Slice(offset, length)));
            offset += length;
        }
        if (offset != data.Length) return false;
        var decoded = new CallSignal(action, callId, sequence, DateTimeOffset.FromUnixTimeMilliseconds(unix), space, secret, invite, audience, audienceKey, title);
        if (!decoded.IsWellFormed) return false;
        signal = decoded;
        return true;
    }

    private static void WriteGuid(Stream stream, Guid id)
    {
        Span<byte> bytes = stackalloc byte[16];
        id.TryWriteBytes(bytes, bigEndian: true, out _);
        stream.Write(bytes);
    }
}

/// <summary>O canal de voz efêmero de uma chamada: "call-" e 8 caracteres hexadecimais do id (cabe no limite de nome de canal).</summary>
public static class CallChannels
{
    public const string Prefix = "call-";

    public static string For(Guid callId)
    {
        Span<byte> bytes = stackalloc byte[16];
        callId.TryWriteBytes(bytes, bigEndian: true, out _);
        return Prefix + Convert.ToHexString(bytes[..4]).ToLowerInvariant();
    }

    /// <summary>true se o canal é de uma chamada (não aparece na lista de canais nem entre os membros de voz).</summary>
    public static bool IsCall(string? channel)
        => channel is not null && channel.Length == Prefix.Length + 8 && channel.StartsWith(Prefix, StringComparison.OrdinalIgnoreCase) && IsHex(channel.AsSpan(Prefix.Length));

    private static bool IsHex(ReadOnlySpan<char> text)
    {
        foreach (var c in text)
            if (!Uri.IsHexDigit(c)) return false;
        return true;
    }
}

/// <summary>O que fazer com um sinal que chegou.</summary>
public enum CallSignalVerdict
{
    Accepted,
    /// <summary>Passou de <see cref="CallSignal.Validity"/> (ou o relógio do outro PC está muito adiantado).</summary>
    Expired,
    /// <summary>Já tinha chegado, ou é mais velho do que a janela aceita.</summary>
    Replay,
}

/// <summary>
/// Anti-repetição dos sinais: por quem mandou e chamada, aceita cada número de sequência uma vez só (janela de 32, para
/// tolerar pacotes fora de ordem) e rejeita o que expirou. Guarda só as chamadas recentes.
/// </summary>
public sealed class CallReplayGuard
{
    public const int Window = 32;
    private const int MaxTracked = 256;
    private const int MaxPerPeer = 16;
    private static readonly TimeSpan Keep = TimeSpan.FromMinutes(10);
    private readonly Dictionary<(Guid Peer, Guid Call), Track> _tracks = [];

    public CallSignalVerdict Check(Guid peer, CallSignal signal, DateTimeOffset now)
    {
        if (now - signal.Issued > CallSignal.Validity || signal.Issued - now > CallSignal.MaxFuture) return CallSignalVerdict.Expired;
        Prune(now);
        var key = (peer, signal.CallId);
        if (!_tracks.TryGetValue(key, out var track))
        {
            // Um amigo que gera ids de chamada sem parar não pode encher a memória nem bloquear as chamadas dos outros:
            // cada pessoa guarda poucas chamadas (a mais antiga sai) e, no total, também sai a mais antiga.
            var mine = _tracks.Where(t => t.Key.Peer == peer).OrderBy(t => t.Value.Seen).ToList();
            if (mine.Count >= MaxPerPeer) _tracks.Remove(mine[0].Key);
            if (_tracks.Count >= MaxTracked) _tracks.Remove(_tracks.MinBy(t => t.Value.Seen).Key);
            _tracks[key] = new Track { Highest = signal.Sequence, Mask = 1, Seen = now };
            return CallSignalVerdict.Accepted;
        }
        track.Seen = now;
        if (signal.Sequence > track.Highest)
        {
            var shift = signal.Sequence - track.Highest;
            track.Mask = shift >= Window ? 1 : (track.Mask << (int)shift) | 1;
            track.Highest = signal.Sequence;
            return CallSignalVerdict.Accepted;
        }
        var back = track.Highest - signal.Sequence;
        if (back >= Window) return CallSignalVerdict.Replay;
        var bit = 1u << (int)back;
        if ((track.Mask & bit) != 0) return CallSignalVerdict.Replay;
        track.Mask |= bit;
        return CallSignalVerdict.Accepted;
    }

    private void Prune(DateTimeOffset now)
    {
        if (_tracks.Count < MaxTracked / 2) return;
        foreach (var key in _tracks.Where(t => now - t.Value.Seen > Keep).Select(t => t.Key).ToList()) _tracks.Remove(key);
    }

    private sealed class Track
    {
        public uint Highest;
        public uint Mask;
        public DateTimeOffset Seen;
    }
}
