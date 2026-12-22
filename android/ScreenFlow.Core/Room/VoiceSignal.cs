namespace ScreenFlow.Core.Room;


/// <summary>(1.7.2) Quantas barras e que cor o sinal da voz mostra para um ping.</summary>
public static class SignalLevel
{
    public const double Good = 80;
    public const double Fair = 160;

    /// <summary>Barras acesas (0 a 3), o recurso da cor e a palavra do tooltip.</summary>
    public static (int Bars, string Brush, string Label) Of(double? ping) => ping switch
    {
        null => (0, "TextSubtle", "sem medida"),
        <= Good => (3, "Success", "bom"),
        <= Fair => (2, "Amber", "médio"),
        _ => (1, "Danger", "ruim"),
    };
}
