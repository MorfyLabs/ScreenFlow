using System.Text;

namespace ScreenFlow.Core.Notifications;

/// <summary>(1.8.0) Textos da central: prévia curta, privacidade e hora relativa.</summary>
public static class NotificationText
{
    /// <summary>O que aparece no lugar da prévia quando a pessoa desliga "mostrar prévia do texto".</summary>
    public const string HiddenPreview = "Toque para abrir.";

    /// <summary>Uma linha só, sem quebras nem caracteres de controle, cortada sem partir um emoji.</summary>
    public static string Preview(string? text, int max)
    {
        if (string.IsNullOrWhiteSpace(text)) return string.Empty;
        var builder = new StringBuilder(Math.Min(text.Length, max + 2));
        var space = false;
        foreach (var c in text)
        {
            if (char.IsWhiteSpace(c) || c is '‮' or '‭' or '​') { space = builder.Length > 0; continue; }
            if (char.IsControl(c)) continue;
            if (space) { builder.Append(' '); space = false; }
            builder.Append(c);
        }
        var clean = builder.ToString();
        if (clean.Length <= max) return clean;
        var length = char.IsHighSurrogate(clean[max - 1]) ? max - 1 : max;
        return clean[..length].TrimEnd() + "…";
    }

    /// <summary>A prévia que vai para o aviso (e para o disco): sem a opção ligada, nunca leva o texto da mensagem.</summary>
    public static string Body(string? text, bool showPreview, int max = 110) => showPreview ? Preview(text, max) : HiddenPreview;

    /// <summary>"agora", "há 5 min", "há 3 h", "ontem" ou a data (dia/mês hora) no fuso do computador.</summary>
    public static string Relative(DateTime utc, DateTime nowUtc)
    {
        var age = nowUtc - utc;
        if (age < TimeSpan.FromMinutes(1)) return "agora";
        if (age < TimeSpan.FromHours(1)) return $"há {(int)age.TotalMinutes} min";
        if (age < TimeSpan.FromDays(1)) return $"há {(int)age.TotalHours} h";
        var local = utc.ToLocalTime();
        return local.Date == nowUtc.ToLocalTime().Date.AddDays(-1) ? $"ontem {local:HH:mm}" : local.ToString("dd/MM HH:mm");
    }
}

/// <summary>Os três tipos de resposta do limite: som, aviso na janela e notificação do Windows.</summary>
public enum PopupChannel { Sound, InApp, Native }

/// <summary>
/// (1.8.0) Limite de som e de pop-up, para uma sequência de mensagens não virar uma chuva de avisos. Só decide se o som
/// toca ou o pop-up aparece agora: o aviso sempre entra na central. Pedidos críticos (controle remoto, chamada) nunca
/// são limitados.
/// </summary>
public sealed class PopupLimiter
{
    private readonly object _gate = new();
    private readonly Dictionary<PopupChannel, DateTimeOffset> _last = [];
    private readonly Dictionary<PopupChannel, TimeSpan> _gap;

    public PopupLimiter(TimeSpan? sound = null, TimeSpan? inApp = null, TimeSpan? native = null)
    {
        _gap = new()
        {
            [PopupChannel.Sound] = sound ?? TimeSpan.FromSeconds(2),
            [PopupChannel.InApp] = inApp ?? TimeSpan.FromSeconds(3),
            [PopupChannel.Native] = native ?? TimeSpan.FromSeconds(10),
        };
    }

    /// <summary>Pode aparecer agora? Se sim, conta como aparecido (o próximo espera o intervalo).</summary>
    public bool Allow(PopupChannel channel, bool critical, DateTimeOffset now)
    {
        if (critical) return true;
        lock (_gate)
        {
            if (_last.TryGetValue(channel, out var last) && now - last < _gap[channel] && now >= last) return false;
            _last[channel] = now;
            return true;
        }
    }
}
