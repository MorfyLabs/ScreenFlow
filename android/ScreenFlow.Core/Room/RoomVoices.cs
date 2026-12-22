using System.Buffers.Binary;
using System.Text.Json.Serialization;
using ScreenFlow.Core.Media;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.5.0) Uma mensagem de voz anexada: o arquivo (o contêiner de <see cref="VoiceNote"/>, que vai pela sala como as
/// imagens do chat e fica guardado neste PC), a duração e a forma da onda (para desenhar antes de baixar). Numa conversa
/// privada o arquivo vai cifrado e <see cref="Key"/> (só dentro da mensagem cifrada) abre.
/// </summary>
public sealed record ChatVoice(string Id, int Size, int DurationMs, byte[] Waveform, byte[]? Key = null)
{
    [JsonIgnore]
    public RoomBlobRef Blob => new(Id, Size);

    [JsonIgnore]
    public bool IsValid => RoomBlob.IsValidId(Id) && Size is > 0 and <= RoomBlob.MaxImageBytes
        && DurationMs is >= VoiceNote.FrameMs and <= VoiceNote.MaxDurationMs && Waveform is { Length: <= VoiceNote.WaveformBars }
        && Key is null or { Length: 32 };

    /// <summary>O que as versões antigas mostram no lugar da mensagem de voz.</summary>
    [JsonIgnore]
    public string Placeholder => ChatVoices.Placeholder(DurationMs);

    [JsonIgnore]
    public string DurationText => VoiceNote.Clock(DurationMs);
}

/// <summary>O campo da mensagem de voz, nos campos novos do chat e no conteúdo da mensagem privada.</summary>
public static class ChatVoices
{
    /// <summary>O tipo do campo (2 é o do arquivo, <see cref="ChatFiles.FileField"/>).</summary>
    public const byte VoiceField = 3;

    private const int FixedBytes = RoomBlob.IdBytes + 4 + 4 + 1;

    public static string Placeholder(int durationMs) => $"🎤 Mensagem de voz ({VoiceNote.Clock(durationMs)}) · atualize o ScreenFlow para ouvir";

    /// <summary>[id (16)][tamanho (4)][duração em ms (4)][barras (1)][barras...] e, com <paramref name="withKey"/>, [chave (32)].</summary>
    public static byte[] Encode(ChatVoice voice, bool withKey)
    {
        if (!voice.IsValid || !RoomBlob.TryParseId(voice.Id, out var hash)) throw new ArgumentException("Mensagem de voz inválida.", nameof(voice));
        if (withKey && voice.Key is not { Length: 32 }) throw new ArgumentException("Falta a chave da mensagem de voz.", nameof(voice));
        var value = new byte[FixedBytes + voice.Waveform.Length + (withKey ? 32 : 0)];
        hash.CopyTo(value, 0);
        BinaryPrimitives.WriteInt32BigEndian(value.AsSpan(RoomBlob.IdBytes), voice.Size);
        BinaryPrimitives.WriteInt32BigEndian(value.AsSpan(RoomBlob.IdBytes + 4), voice.DurationMs);
        value[RoomBlob.IdBytes + 8] = (byte)voice.Waveform.Length;
        voice.Waveform.CopyTo(value, FixedBytes);
        if (withKey) voice.Key!.CopyTo(value, FixedBytes + voice.Waveform.Length);
        return value;
    }

    public static bool TryDecode(ReadOnlySpan<byte> value, bool withKey, out ChatVoice voice)
    {
        voice = null!;
        if (value.Length < FixedBytes) return false;
        var bars = value[RoomBlob.IdBytes + 8];
        if (value.Length != FixedBytes + bars + (withKey ? 32 : 0)) return false;
        var candidate = new ChatVoice(RoomBlob.IdText(value[..RoomBlob.IdBytes]),
            BinaryPrimitives.ReadInt32BigEndian(value[RoomBlob.IdBytes..]),
            BinaryPrimitives.ReadInt32BigEndian(value[(RoomBlob.IdBytes + 4)..]),
            value.Slice(FixedBytes, bars).ToArray(),
            withKey ? value.Slice(FixedBytes + bars, 32).ToArray() : null);
        if (!candidate.IsValid) return false;
        voice = candidate;
        return true;
    }
}

/// <summary>
/// (1.5.0) As mensagens de voz que você já ouviu (a bolinha de "não ouvida" some), guardadas cifradas neste PC. Guarda as
/// mais recentes (até <see cref="MaxEntries"/>).
/// </summary>
public sealed class PlayedVoiceNotes
{
    public const int MaxEntries = 5000;
    private readonly Security.EncryptedLog? _log;
    private readonly LinkedList<string> _order = new();
    private readonly Dictionary<string, LinkedListNode<string>> _played = new(StringComparer.Ordinal);
    private readonly object _gate = new();
    private readonly int _max;

    /// <summary>Sem caminho ou sem chave, fica só na memória.</summary>
    public PlayedVoiceNotes(string? path, byte[]? key, int maxEntries = MaxEntries)
    {
        _max = Math.Clamp(maxEntries, 1, MaxEntries);
        if (path is null || key is not { Length: 32 }) return;
        _log = new Security.EncryptedLog(path, key);
        try
        {
            var records = _log.ReadAll(1);
            if (records.Count == 0) return;
            var ids = System.Text.Json.JsonSerializer.Deserialize<string[]>(records[0]) ?? [];
            foreach (var id in ids.Where(RoomBlob.IsValidId).TakeLast(_max)) Remember(id);
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
        {
            Diagnostics.Log.Warn($"A lista de mensagens de voz ouvidas não abriu: {exception.Message}");
        }
    }

    public bool Contains(string id)
    {
        lock (_gate) return _played.ContainsKey(id);
    }

    /// <summary>Marca como ouvida. false se já estava.</summary>
    public bool Add(string id)
    {
        if (!RoomBlob.IsValidId(id)) return false;
        lock (_gate)
        {
            if (_played.ContainsKey(id)) return false;
            Remember(id);
        }
        Save();
        return true;
    }

    private void Remember(string id)
    {
        if (_played.ContainsKey(id)) return;
        _played[id] = _order.AddLast(id);
        while (_order.Count > _max)
        {
            var oldest = _order.First!;
            _order.RemoveFirst();
            _played.Remove(oldest.Value);
        }
    }

    private void Save()
    {
        if (_log is null) return;
        string[] ids;
        lock (_gate) ids = [.. _order];
        try { _log.Rewrite([System.Text.Json.JsonSerializer.SerializeToUtf8Bytes(ids)]); }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            Diagnostics.Log.Warn($"A lista de mensagens de voz ouvidas não foi gravada: {exception.Message}");
        }
    }
}
