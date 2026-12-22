using System.Buffers.Binary;
using System.Text;

namespace ScreenFlow.Core.Room;

/// <summary>(1.6.0) O que alguém está fazendo no chat, para os outros verem "fulano está digitando…".</summary>
public enum ChatActivity : byte
{
    None = 0,
    Typing = 1,
    Recording = 2,
}

/// <summary>
/// (1.6.0) Avisos do chat que não são mensagens (pacote <see cref="RoomPacketType.ChatControl"/>): digitando ou gravando,
/// mensagem excluída e enquete para expulsar. Quem tem uma versão antiga ignora o pacote inteiro.
/// </summary>
public abstract record ChatControlMessage;

/// <summary>Está digitando ou gravando áudio (None: parou) no canal de texto <see cref="Channel"/> (null: o "geral").</summary>
public sealed record TypingNotice(ChatActivity Activity, string? Channel) : ChatControlMessage;

/// <summary>Quem mandou o pacote excluiu (ou cancelou o envio de) a mensagem <see cref="MessageId"/> de <see cref="Author"/>.</summary>
public sealed record DeleteNotice(Guid Author, ulong MessageId, byte[] Signature) : ChatControlMessage;

/// <summary>Quem mandou o pacote abriu uma enquete para expulsar <see cref="Target"/> (<see cref="Eligible"/> pessoas podem votar).</summary>
public sealed record PollStartNotice(Guid PollId, Guid Target, long Started, int Eligible, byte[] Signature) : ChatControlMessage;

/// <summary>O voto de quem mandou o pacote (assinado com a chave dele, como os cargos).</summary>
public sealed record PollVoteNotice(Guid PollId, Guid Target, long Started, bool Yes, byte[] Key, byte[] Signature) : ChatControlMessage;

/// <summary>(1.8.3) Quem mandou o pacote abriu uma enquete de administração (<see cref="Spec"/>); já traz o voto "sim" dele.</summary>
public sealed record AdminPollStartNotice(Guid PollId, AdminActionSpec Spec, long Started, int Eligible, byte[] StartSignature, byte[] VoteSignature, string Text = "") : ChatControlMessage;

/// <summary>(1.8.3) O voto de quem mandou o pacote numa enquete de administração (a chave é a registrada nos cargos).</summary>
public sealed record AdminPollVoteNotice(Guid PollId, long Started, bool Yes, byte[] Signature) : ChatControlMessage;

/// <summary>
/// (1.7.0) Quem mandou o pacote reagiu (ou tirou a reação) com o emoji de número <see cref="Emoji"/> à mensagem. Vai
/// assinado com a chave de quem reagiu (como a exclusão) e com a hora (<see cref="Time"/>, em ms), para ninguém reagir em
/// nome de outro nem repetir um pacote antigo.
/// </summary>
public sealed record ReactionNotice(Guid Author, ulong MessageId, byte Emoji, bool Add, long Time, byte[] Signature) : ChatControlMessage
{
    public bool Equals(ReactionNotice? other)
        => other is not null && Author == other.Author && MessageId == other.MessageId && Emoji == other.Emoji && Add == other.Add
           && Time == other.Time && Signature.AsSpan().SequenceEqual(other.Signature);

    public override int GetHashCode() => HashCode.Combine(Author, MessageId, Emoji, Add, Time);
}

/// <summary>
/// (1.7.0) Quem mandou o pacote levantou (ou baixou) a mão para falar no Palco do canal de voz <see cref="Channel"/>.
/// Assinado por quem pede e com a hora (<see cref="Time"/>, ms), que só cresce.
/// </summary>
public sealed record StageHandNotice(string Channel, bool Raised, long Time, byte[] Signature) : ChatControlMessage;

/// <summary>
/// (1.7.0) Quem mandou o pacote (dono ou cargo que pode expulsar) deu (ou tirou) a palavra de <see cref="Speaker"/> no Palco.
/// O PC de quem deu repete o aviso enquanto a pessoa fica; quem recebe confere a assinatura e o cargo de quem deu.
/// </summary>
public sealed record StageGrantNotice(Guid Speaker, string Channel, bool Allowed, long Time, byte[] Signature) : ChatControlMessage;

/// <summary>
/// (1.7.2) Medir o ping da voz: quem pergunta manda <see cref="Reply"/> = false com uma marca de tempo dele; quem recebe
/// devolve a mesma marca com <see cref="Reply"/> = true. Versões antigas ignoram (o ping delas fica sem número).
/// </summary>
public sealed record PingNotice(bool Reply, long Stamp) : ChatControlMessage;

public static partial class RoomPacket
{
    private const byte ControlPing = 8;
    private const byte ControlAdminPollStart = 9;
    private const byte ControlAdminPollVote = 10;
    private const byte ControlStageHand = 6;
    private const byte ControlStageGrant = 7;
    private const byte ControlReaction = 5;
    private const byte ControlTyping = 1;
    private const byte ControlDelete = 2;
    private const byte ControlPollStart = 3;
    private const byte ControlPollVote = 4;

    public static byte[] ChatControl(Guid sender, ChatControlMessage message)
    {
        var buffer = new byte[MaximumSize];
        var offset = WriteHeader(buffer, RoomPacketType.ChatControl, sender);
        switch (message)
        {
            case TypingNotice typing:
            {
                buffer[offset++] = ControlTyping;
                buffer[offset++] = (byte)typing.Activity;
                var channel = RoomChannels.IsDefaultText(typing.Channel) ? string.Empty : RoomChannels.CleanName(RoomChannelKind.Text, typing.Channel);
                offset += WriteShortString(buffer.AsSpan(offset), channel, MaxChannelBytes);
                break;
            }
            case DeleteNotice delete when delete.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlDelete;
                delete.Author.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                BinaryPrimitives.WriteUInt64BigEndian(buffer.AsSpan(offset), delete.MessageId); offset += 8;
                delete.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                break;
            case PollStartNotice start when start.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlPollStart;
                start.PollId.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                start.Target.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), start.Started); offset += 8;
                buffer[offset++] = (byte)Math.Clamp(start.Eligible, 0, byte.MaxValue);
                start.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                break;
            case PollVoteNotice vote when SpaceSigner.IsValidPublicKey(vote.Key) && vote.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlPollVote;
                vote.PollId.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                vote.Target.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), vote.Started); offset += 8;
                buffer[offset++] = (byte)(vote.Yes ? 1 : 0);
                vote.Key.CopyTo(buffer, offset); offset += SpaceSigner.PublicKeyBytes;
                vote.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                break;
            case AdminPollStartNotice adminStart when adminStart.StartSignature.Length == SpaceSigner.SignatureBytes && adminStart.VoteSignature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlAdminPollStart;
                adminStart.PollId.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                adminStart.Spec.Write(buffer.AsSpan(offset)); offset += AdminActionSpec.WireBytes;
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), adminStart.Started); offset += 8;
                buffer[offset++] = (byte)Math.Clamp(adminStart.Eligible, 0, byte.MaxValue);
                adminStart.StartSignature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                adminStart.VoteSignature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                var text = Encoding.UTF8.GetBytes(TrimToBytes(adminStart.Text ?? string.Empty, GovernancePayload.MaxDecreeTextBytes));
                buffer[offset++] = (byte)text.Length;
                text.CopyTo(buffer, offset); offset += text.Length;
                break;
            case AdminPollVoteNotice adminVote when adminVote.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlAdminPollVote;
                adminVote.PollId.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), adminVote.Started); offset += 8;
                buffer[offset++] = (byte)(adminVote.Yes ? 1 : 0);
                adminVote.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                break;
            case ReactionNotice reaction when ChatReactionSet.IsValid(reaction.Emoji) && reaction.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlReaction;
                reaction.Author.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                BinaryPrimitives.WriteUInt64BigEndian(buffer.AsSpan(offset), reaction.MessageId); offset += 8;
                buffer[offset++] = reaction.Emoji;
                buffer[offset++] = (byte)(reaction.Add ? 1 : 0);
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), reaction.Time); offset += 8;
                reaction.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                break;
            case StageHandNotice hand when hand.Channel.Length > 0 && hand.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlStageHand;
                buffer[offset++] = (byte)(hand.Raised ? 1 : 0);
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), hand.Time); offset += 8;
                hand.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                offset += WriteShortString(buffer.AsSpan(offset), hand.Channel, MaxChannelBytes);
                break;
            case StageGrantNotice grant when grant.Channel.Length > 0 && grant.Speaker != Guid.Empty && grant.Signature.Length == SpaceSigner.SignatureBytes:
                buffer[offset++] = ControlStageGrant;
                grant.Speaker.TryWriteBytes(buffer.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
                buffer[offset++] = (byte)(grant.Allowed ? 1 : 0);
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), grant.Time); offset += 8;
                grant.Signature.CopyTo(buffer, offset); offset += SpaceSigner.SignatureBytes;
                offset += WriteShortString(buffer.AsSpan(offset), grant.Channel, MaxChannelBytes);
                break;
            case PingNotice ping:
                buffer[offset++] = ControlPing;
                buffer[offset++] = (byte)(ping.Reply ? 1 : 0);
                BinaryPrimitives.WriteInt64BigEndian(buffer.AsSpan(offset), ping.Stamp); offset += 8;
                break;
            default:
                throw new ArgumentException("Aviso do chat inválido.", nameof(message));
        }
        return buffer[..offset];
    }

    public static bool TryReadChatControl(ReadOnlySpan<byte> body, out ChatControlMessage message)
    {
        message = null!;
        if (body.Length < 1) return false;
        var rest = body[1..];
        switch (body[0])
        {
            case ControlTyping:
            {
                if (rest.Length < 2 || rest[0] > (byte)ChatActivity.Recording) return false;
                var offset = 1;
                if (!TryReadShortString(rest, ref offset, out var raw)) return false;
                string? channel = null;
                if (raw.Length > 0)
                {
                    channel = RoomChannels.CleanName(RoomChannelKind.Text, raw);
                    if (channel.Length == 0) return false;
                    if (RoomChannels.IsDefaultText(channel)) channel = null;
                }
                message = new TypingNotice((ChatActivity)rest[0], channel);
                return true;
            }
            case ControlDelete:
            {
                if (rest.Length != 24 + SpaceSigner.SignatureBytes) return false;
                var author = new Guid(rest[..16], bigEndian: true);
                var id = BinaryPrimitives.ReadUInt64BigEndian(rest[16..]);
                if (author == Guid.Empty) return false;
                message = new DeleteNotice(author, id, rest[24..].ToArray());
                return true;
            }
            case ControlPollStart:
            {
                if (rest.Length != 16 + 16 + 8 + 1 + SpaceSigner.SignatureBytes) return false;
                var poll = new Guid(rest[..16], bigEndian: true);
                var target = new Guid(rest.Slice(16, 16), bigEndian: true);
                if (poll == Guid.Empty || target == Guid.Empty) return false;
                message = new PollStartNotice(poll, target, BinaryPrimitives.ReadInt64BigEndian(rest[32..]), rest[40], rest[41..].ToArray());
                return true;
            }
            case ControlPollVote:
            {
                if (rest.Length != 16 + 16 + 8 + 1 + SpaceSigner.PublicKeyBytes + SpaceSigner.SignatureBytes) return false;
                var poll = new Guid(rest[..16], bigEndian: true);
                var target = new Guid(rest.Slice(16, 16), bigEndian: true);
                var key = rest.Slice(41, SpaceSigner.PublicKeyBytes).ToArray();
                if (poll == Guid.Empty || target == Guid.Empty || rest[40] > 1 || !SpaceSigner.IsValidPublicKey(key)) return false;
                message = new PollVoteNotice(poll, target, BinaryPrimitives.ReadInt64BigEndian(rest[32..]), rest[40] == 1, key,
                    rest.Slice(41 + SpaceSigner.PublicKeyBytes, SpaceSigner.SignatureBytes).ToArray());
                return true;
            }
            case ControlAdminPollStart:
            {
                var fixedLength = 16 + AdminActionSpec.WireBytes + 8 + 1 + 2 * SpaceSigner.SignatureBytes;
                if (rest.Length < fixedLength + 1 || rest.Length != fixedLength + 1 + rest[fixedLength] || rest[fixedLength] > GovernancePayload.MaxDecreeTextBytes) return false;
                var poll = new Guid(rest[..16], bigEndian: true);
                if (poll == Guid.Empty || AdminActionSpec.Read(rest.Slice(16, AdminActionSpec.WireBytes)) is not { } spec) return false;
                var at = 16 + AdminActionSpec.WireBytes;
                message = new AdminPollStartNotice(poll, spec, BinaryPrimitives.ReadInt64BigEndian(rest[at..]), rest[at + 8],
                    rest.Slice(at + 9, SpaceSigner.SignatureBytes).ToArray(), rest.Slice(at + 9 + SpaceSigner.SignatureBytes, SpaceSigner.SignatureBytes).ToArray(),
                    Encoding.UTF8.GetString(rest.Slice(fixedLength + 1, rest[fixedLength])));
                return true;
            }
            case ControlAdminPollVote:
            {
                if (rest.Length != 16 + 8 + 1 + SpaceSigner.SignatureBytes || rest[24] > 1) return false;
                var poll = new Guid(rest[..16], bigEndian: true);
                if (poll == Guid.Empty) return false;
                message = new AdminPollVoteNotice(poll, BinaryPrimitives.ReadInt64BigEndian(rest[16..]), rest[24] == 1, rest.Slice(25, SpaceSigner.SignatureBytes).ToArray());
                return true;
            }
            case ControlReaction:
            {
                if (rest.Length != 34 + SpaceSigner.SignatureBytes) return false;
                var author = new Guid(rest[..16], bigEndian: true);
                if (author == Guid.Empty || !ChatReactionSet.IsValid(rest[24]) || rest[25] > 1) return false;
                message = new ReactionNotice(author, BinaryPrimitives.ReadUInt64BigEndian(rest[16..]), rest[24], rest[25] == 1,
                    BinaryPrimitives.ReadInt64BigEndian(rest[26..]), rest.Slice(34, SpaceSigner.SignatureBytes).ToArray());
                return true;
            }
            case ControlStageHand:
            {
                const int fixedPart = 1 + 8 + SpaceSigner.SignatureBytes;
                if (rest.Length < fixedPart + 2 || rest[0] > 1) return false;
                var offset = fixedPart;
                if (!TryReadShortString(rest, ref offset, out var channel) || channel.Length == 0 || offset != rest.Length) return false;
                message = new StageHandNotice(channel, rest[0] == 1, BinaryPrimitives.ReadInt64BigEndian(rest[1..]), rest.Slice(9, SpaceSigner.SignatureBytes).ToArray());
                return true;
            }
            case ControlStageGrant:
            {
                const int fixedPart = 16 + 1 + 8 + SpaceSigner.SignatureBytes;
                if (rest.Length < fixedPart + 2 || rest[16] > 1) return false;
                var speaker = new Guid(rest[..16], bigEndian: true);
                var offset = fixedPart;
                if (speaker == Guid.Empty || !TryReadShortString(rest, ref offset, out var channel) || channel.Length == 0 || offset != rest.Length) return false;
                message = new StageGrantNotice(speaker, channel, rest[16] == 1, BinaryPrimitives.ReadInt64BigEndian(rest[17..]), rest.Slice(25, SpaceSigner.SignatureBytes).ToArray());
                return true;
            }
            case ControlPing:
            {
                if (rest.Length != 9 || rest[0] > 1) return false;
                message = new PingNotice(rest[0] == 1, BinaryPrimitives.ReadInt64BigEndian(rest[1..]));
                return true;
            }
            default:
                return false;
        }
    }
}


/// <summary>Bytes assinados dos comandos administrativos do chat, para impedir alteração ou falsificação do emissor.</summary>
public static class ChatControlSigning
{
    /// <summary>A assinatura da exclusão prende o ator, o autor original e o id da mensagem.</summary>
    public static byte[] DeleteStatement(Guid actor, Guid author, ulong messageId)
    {
        var data = new byte[9 + 16 + 16 + 8];
        "SFDELETE1"u8.CopyTo(data);
        actor.TryWriteBytes(data.AsSpan(9, 16), bigEndian: true, out _);
        author.TryWriteBytes(data.AsSpan(25, 16), bigEndian: true, out _);
        BinaryPrimitives.WriteUInt64BigEndian(data.AsSpan(41), messageId);
        return data;
    }

    private static byte[] Statement(string tag, Guid actor, Guid? other, string channel, bool flag, long time)
    {
        var channelBytes = System.Text.Encoding.UTF8.GetBytes(channel);
        var data = new byte[tag.Length + 16 + 16 + 1 + 8 + channelBytes.Length];
        System.Text.Encoding.ASCII.GetBytes(tag, data);
        var offset = tag.Length;
        actor.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        (other ?? Guid.Empty).TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        data[offset++] = (byte)(flag ? 1 : 0);
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(offset), time); offset += 8;
        channelBytes.CopyTo(data, offset);
        return data;
    }

    /// <summary>(1.7.0) A assinatura da mão levantada prende quem pede, o canal, se levantou ou baixou e a hora.</summary>
    public static byte[] StageHandStatement(Guid actor, string channel, bool raised, long time)
        => Statement("SFSTAGEHAND1", actor, null, channel, raised, time);

    /// <summary>(1.7.0) A assinatura da palavra prende quem deu, quem recebeu, o canal, se deu ou tirou e a hora.</summary>
    public static byte[] StageGrantStatement(Guid actor, Guid speaker, string channel, bool allowed, long time)
        => Statement("SFSTAGEGRANT1", actor, speaker, channel, allowed, time);

    /// <summary>(1.7.0) A assinatura da reação prende quem reagiu, a mensagem, o emoji, se é colocar ou tirar e a hora.</summary>
    public static byte[] ReactionStatement(Guid actor, Guid author, ulong messageId, byte emoji, bool add, long time)
    {
        var data = new byte[8 + 16 + 16 + 8 + 1 + 1 + 8];
        "SFREACT1"u8.CopyTo(data);
        actor.TryWriteBytes(data.AsSpan(8, 16), bigEndian: true, out _);
        author.TryWriteBytes(data.AsSpan(24, 16), bigEndian: true, out _);
        BinaryPrimitives.WriteUInt64BigEndian(data.AsSpan(40), messageId);
        data[48] = emoji;
        data[49] = (byte)(add ? 1 : 0);
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(50), time);
        return data;
    }
}
