using System.Buffers.Binary;
using System.Text;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.6.0) A mensagem a que uma mensagem responde: quem escreveu, o id e um trecho curto (para mostrar a citação mesmo
/// quando a mensagem original já saiu do histórico). Vai no campo 5 dos extras do chat: quem tem uma versão antiga ignora.
/// </summary>
public sealed record ChatReply(Guid AuthorId, ulong MessageId, string AuthorName, string Snippet)
{
    public const int MaxSnippetLength = 80;

    public bool IsValid => AuthorId != Guid.Empty && MessageId != 0 && AuthorName.Length > 0;
}

public static class ChatReplies
{
    /// <summary>O tipo do campo nos extras do chat (2 é o arquivo, 3 a voz e 4 a figurinha).</summary>
    public const byte ReplyField = 5;

    private const int MaxNameBytes = 80;
    // O comprimento no protocolo ocupa um byte; o limite real é 255 bytes, não 320.
    private const int MaxSnippetBytes = byte.MaxValue;

    /// <summary>A citação de <paramref name="original"/>: o início do texto, ou o que a mensagem tem de anexo quando não tem texto.</summary>
    public static ChatReply For(RoomChatMessage original)
    {
        var text = original.Caption;
        if (text.Length == 0)
        {
            text = original.Sticker is not null ? "🖼️ Figurinha"
                : original.Voice is not null ? "🎤 Mensagem de voz"
                : original.File is { } file ? "📎 " + file.Name
                : original.Image is not null ? "📷 Imagem"
                : string.Empty;
        }
        return new ChatReply(original.AuthorId, original.MessageId, RoomPacket.CleanName(original.AuthorName), Snippet(text));
    }

    /// <summary>O texto numa linha só, com no máximo <see cref="ChatReply.MaxSnippetLength"/> letras.</summary>
    public static string Snippet(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return string.Empty;
        var builder = new StringBuilder(text.Length);
        foreach (var c in text)
        {
            if (char.IsWhiteSpace(c)) builder.Append(' ');
            else if (!char.IsControl(c) && char.GetUnicodeCategory(c) != System.Globalization.UnicodeCategory.Format) builder.Append(c);
        }
        var line = string.Join(' ', builder.ToString().Split(' ', StringSplitOptions.RemoveEmptyEntries));
        if (line.Length <= ChatReply.MaxSnippetLength) return line;
        var cut = ChatReply.MaxSnippetLength - 1;
        if (char.IsHighSurrogate(line[cut - 1])) cut--;
        return line[..cut].TrimEnd() + "…";
    }

    /// <summary>[autor (16)][id (8)][nome (1 + UTF-8)][trecho (1 + UTF-8)].</summary>
    public static byte[] Encode(ChatReply reply)
    {
        var name = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(RoomPacket.CleanName(reply.AuthorName), MaxNameBytes));
        var snippet = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(Snippet(reply.Snippet), MaxSnippetBytes));
        var value = new byte[16 + 8 + 1 + name.Length + 1 + snippet.Length];
        reply.AuthorId.TryWriteBytes(value.AsSpan(0, 16), bigEndian: true, out _);
        BinaryPrimitives.WriteUInt64BigEndian(value.AsSpan(16), reply.MessageId);
        var offset = 24;
        value[offset++] = (byte)name.Length;
        name.CopyTo(value, offset); offset += name.Length;
        value[offset++] = (byte)snippet.Length;
        snippet.CopyTo(value, offset);
        return value;
    }

    public static bool TryDecode(ReadOnlySpan<byte> value, out ChatReply reply)
    {
        reply = null!;
        if (value.Length < 26) return false;
        var author = new Guid(value[..16], bigEndian: true);
        var id = BinaryPrimitives.ReadUInt64BigEndian(value[16..]);
        var offset = 24;
        var nameLength = value[offset++];
        if (nameLength > MaxNameBytes || offset + nameLength + 1 > value.Length) return false;
        var name = Encoding.UTF8.GetString(value.Slice(offset, nameLength));
        offset += nameLength;
        var snippetLength = value[offset++];
        if (offset + snippetLength != value.Length) return false;
        var snippet = Encoding.UTF8.GetString(value.Slice(offset, snippetLength));
        reply = new ChatReply(author, id, RoomPacket.CleanName(name), Snippet(snippet));
        return reply.IsValid;
    }
}
