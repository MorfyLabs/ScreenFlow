namespace ScreenFlow.Core.Presence;

/// <summary>(1.7.0) Como um canal de texto avisa neste PC. O valor vai nas configurações: não mudar os números.</summary>
public enum ChannelNotifyMode : byte
{
    /// <summary>Toda mensagem nova conta (bolinha, som e aviso).</summary>
    All = 0,
    /// <summary>Só as mensagens que chamam você (@seu nome ou @todos) contam.</summary>
    MentionsOnly = 1,
    /// <summary>Nenhuma mensagem conta: sem bolinha, som nem aviso. A conversa continua chegando e dá para ler abrindo o canal.</summary>
    Muted = 2,
}

/// <summary>(1.7.0) As escolhas de aviso por canal (só deste PC): a chave, as regras e os textos.</summary>
public static class ChannelNotifications
{
    public const int MaxEntries = 512;
    public const int MaxKeyLength = 96;

    /// <summary>A chave de um canal: o servidor por rede (ou "rede" na sala da rede) e o nome do canal nos pacotes.</summary>
    public static string Key(Guid? serverId, string? channel)
        => $"{(serverId is { } id && id != Guid.Empty ? id.ToString("N") : "rede")}|{(channel ?? string.Empty).Trim().ToLowerInvariant()}";

    /// <summary>A mensagem conta (bolinha de não lida, som e aviso) neste modo.</summary>
    public static bool Counts(ChannelNotifyMode mode, bool mentionsMe) => mode switch
    {
        ChannelNotifyMode.Muted => false,
        ChannelNotifyMode.MentionsOnly => mentionsMe,
        _ => true,
    };

    public static ChannelNotifyMode Get(IReadOnlyDictionary<string, byte>? choices, string key)
        => choices is not null && choices.TryGetValue(key, out var value) && Enum.IsDefined((ChannelNotifyMode)value) ? (ChannelNotifyMode)value : ChannelNotifyMode.All;

    /// <summary>Guarda só as chaves que fazem sentido e os modos que existem (e não guarda "Tudo", que é o normal).</summary>
    public static Dictionary<string, byte> Normalize(IReadOnlyDictionary<string, byte>? choices)
    {
        var clean = new Dictionary<string, byte>(StringComparer.Ordinal);
        if (choices is null) return clean;
        foreach (var (key, value) in choices)
        {
            if (clean.Count >= MaxEntries) break;
            if (key is null || key.Length is 0 or > MaxKeyLength || !key.Contains('|') || value == (byte)ChannelNotifyMode.All || !Enum.IsDefined((ChannelNotifyMode)value)) continue;
            clean[key] = value;
        }
        return clean;
    }

    public static string Label(ChannelNotifyMode mode) => mode switch
    {
        ChannelNotifyMode.MentionsOnly => "Só menções",
        ChannelNotifyMode.Muted => "Silenciado",
        _ => "Todas as mensagens",
    };

    public static string Description(ChannelNotifyMode mode) => mode switch
    {
        ChannelNotifyMode.MentionsOnly => "Só avisa quando chamam você (@seu nome ou @todos).",
        ChannelNotifyMode.Muted => "Sem bolinha, som nem aviso deste canal.",
        _ => "Bolinha, som e aviso a cada mensagem nova.",
    };
}
