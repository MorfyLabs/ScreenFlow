using System.Buffers.Binary;
using System.Text;
using System.Text.Json.Serialization;
using ScreenFlow.Core.Media;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.5.0) Uma figurinha mandada no chat: o arquivo (o contêiner de <see cref="Sticker"/>, que vai pela sala como as
/// imagens e fica guardado neste PC), o tamanho dela, se é animada, quanto dura o som e o nome. Numa conversa privada o
/// arquivo vai cifrado e <see cref="Key"/> (só dentro da mensagem cifrada) abre.
/// </summary>
public sealed record ChatSticker(string Id, int Size, int Width, int Height, bool Animated, int AudioMs, string Name, byte[]? Key = null)
{
    public const int MaxNameLength = 40;

    [JsonIgnore]
    public RoomBlobRef Blob => new(Id, Size);

    [JsonIgnore]
    public bool HasAudio => AudioMs > 0;

    [JsonIgnore]
    public bool IsValid => RoomBlob.IsValidId(Id) && Size is > 0 and <= RoomBlob.MaxImageBytes
        && Width is >= Sticker.MinSide and <= Sticker.MaxSide && Height is >= Sticker.MinSide and <= Sticker.MaxSide
        && AudioMs is >= 0 and <= Sticker.MaxAudioMs && Name is not null && Name.Length <= MaxNameLength && Key is null or { Length: 32 };

    /// <summary>O que as versões antigas mostram no lugar da figurinha.</summary>
    [JsonIgnore]
    public string Placeholder => ChatStickers.Placeholder(Name);

    /// <summary>"Animada · com som (0:04)".</summary>
    [JsonIgnore]
    public string Description => Sticker.Describe(Animated, AudioMs);
}

/// <summary>O campo da figurinha, nos campos novos do chat e no conteúdo da mensagem privada.</summary>
public static class ChatStickers
{
    /// <summary>O tipo do campo (2 é o do arquivo e 3 o da mensagem de voz).</summary>
    public const byte StickerField = 4;

    private const int FixedBytes = RoomBlob.IdBytes + 4 + 2 + 2 + 1 + 2 + 1;
    private const int MaxNameBytes = ChatSticker.MaxNameLength * 4;
    private const byte AnimatedMark = 1;
    private const byte AudioMark = 2;

    public static string Placeholder(string? name)
        => CleanName(name) is { Length: > 0 } clean ? $"🖼️ Figurinha: {clean} · atualize o ScreenFlow para ver" : "🖼️ Figurinha · atualize o ScreenFlow para ver";

    /// <summary>O nome sem quebras de linha nem caracteres de controle, com até <see cref="ChatSticker.MaxNameLength"/> letras.</summary>
    public static string CleanName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return string.Empty;
        var builder = new StringBuilder(name.Length);
        foreach (var c in name.Trim())
        {
            if (char.IsWhiteSpace(c)) builder.Append(' ');
            // Sem caracteres de controle nem invisíveis (as marcas de direção viram o texto ao contrário), como nos nomes de
            // pessoas; o "juntador" (U+200D) fica, porque monta emojis como 👨‍👩‍👧.
            else if (!char.IsControl(c) && (c == '\u200D' || char.GetUnicodeCategory(c) != System.Globalization.UnicodeCategory.Format)) builder.Append(c);
        }
        var clean = builder.ToString().Trim();
        while (clean.Contains("  ", StringComparison.Ordinal)) clean = clean.Replace("  ", " ", StringComparison.Ordinal);
        if (clean.Length <= ChatSticker.MaxNameLength) return clean;
        var cut = ChatSticker.MaxNameLength;
        if (char.IsHighSurrogate(clean[cut - 1])) cut--;
        return clean[..cut].TrimEnd();
    }

    /// <summary>
    /// [id (16)][tamanho (4)][largura (2)][altura (2)][marcas (1)][som em ms (2)][nome (1 + UTF-8)] e, com
    /// <paramref name="withKey"/>, [chave (32)].
    /// </summary>
    public static byte[] Encode(ChatSticker sticker, bool withKey)
    {
        if (!sticker.IsValid || !RoomBlob.TryParseId(sticker.Id, out var hash)) throw new ArgumentException("Figurinha inválida.", nameof(sticker));
        if (withKey && sticker.Key is not { Length: 32 }) throw new ArgumentException("Falta a chave da figurinha.", nameof(sticker));
        var name = Encoding.UTF8.GetBytes(CleanName(sticker.Name));
        if (name.Length > MaxNameBytes) name = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(CleanName(sticker.Name), MaxNameBytes));
        var value = new byte[FixedBytes + name.Length + (withKey ? 32 : 0)];
        hash.CopyTo(value, 0);
        var offset = RoomBlob.IdBytes;
        BinaryPrimitives.WriteInt32BigEndian(value.AsSpan(offset), sticker.Size); offset += 4;
        BinaryPrimitives.WriteUInt16BigEndian(value.AsSpan(offset), (ushort)sticker.Width); offset += 2;
        BinaryPrimitives.WriteUInt16BigEndian(value.AsSpan(offset), (ushort)sticker.Height); offset += 2;
        value[offset++] = (byte)((sticker.Animated ? AnimatedMark : 0) | (sticker.HasAudio ? AudioMark : 0));
        BinaryPrimitives.WriteUInt16BigEndian(value.AsSpan(offset), (ushort)sticker.AudioMs); offset += 2;
        value[offset++] = (byte)name.Length;
        name.CopyTo(value, offset); offset += name.Length;
        if (withKey) sticker.Key!.CopyTo(value, offset);
        return value;
    }

    public static bool TryDecode(ReadOnlySpan<byte> value, bool withKey, out ChatSticker sticker)
    {
        sticker = null!;
        if (value.Length < FixedBytes) return false;
        var offset = RoomBlob.IdBytes;
        var size = BinaryPrimitives.ReadInt32BigEndian(value[offset..]); offset += 4;
        var width = BinaryPrimitives.ReadUInt16BigEndian(value[offset..]); offset += 2;
        var height = BinaryPrimitives.ReadUInt16BigEndian(value[offset..]); offset += 2;
        var marks = value[offset++];
        var audioMs = BinaryPrimitives.ReadUInt16BigEndian(value[offset..]); offset += 2;
        var nameLength = value[offset++];
        if ((marks & ~(AnimatedMark | AudioMark)) != 0 || ((marks & AudioMark) != 0) != audioMs > 0) return false;
        if (nameLength > MaxNameBytes || value.Length != FixedBytes + nameLength + (withKey ? 32 : 0)) return false;
        string name;
        try { name = new UTF8Encoding(false, true).GetString(value.Slice(offset, nameLength)); }
        catch (DecoderFallbackException) { return false; }
        offset += nameLength;
        var candidate = new ChatSticker(RoomBlob.IdText(value[..RoomBlob.IdBytes]), size, width, height, (marks & AnimatedMark) != 0, audioMs,
            CleanName(name), withKey ? value.Slice(offset, 32).ToArray() : null);
        if (!candidate.IsValid) return false;
        sticker = candidate;
        return true;
    }

    /// <summary>A figurinha que descreve um arquivo já conferido (<paramref name="data"/> é o contêiner aberto em <paramref name="sticker"/>).</summary>
    public static ChatSticker Describe(string id, int size, Sticker sticker, string? name, byte[]? key = null)
        => new(id, size, sticker.Width, sticker.Height, sticker.IsAnimated, sticker.AudioMs, CleanName(name), key);
}
