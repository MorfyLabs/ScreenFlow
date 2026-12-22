using ScreenFlow.Core.Settings;

namespace ScreenFlow.Mobile;

public sealed record ThemeChoice(string Id, string Name, string Description);

/// <summary>
/// As cores de uma tela, em ARGB. As do tema escuro e do claro são as mesmas do app do PC
/// (rust/crates/screenflow-app/src/theme/base.rs); Ocean e Violet mudam o fundo e o destaque.
/// </summary>
public sealed record MobilePalette(
    string Id, bool Dark,
    uint Background, uint Sidebar, uint Surface, uint SurfaceRaised, uint SurfaceHover, uint SurfaceSunken,
    uint Border, uint BorderStrong, uint Divider,
    uint Text, uint TextMuted, uint TextSubtle,
    uint Accent, uint AccentText, uint OnAccent, uint AccentSoft,
    uint Cyan, uint Violet, uint Pink, uint Amber, uint Blue,
    uint Success, uint Warning, uint Danger, uint Live,
    uint[] AccentGradient, uint[] BrandGradient, uint[] PartyGradient, uint[] CameraGradient, uint[] LiveGradient, uint[] WindowGradient);

public static class MobileThemes
{
    public const string System = "system", Dark = "dark", Light = "light", Ocean = "ocean", Violet = "violet";

    public static readonly IReadOnlyList<ThemeChoice> Choices =
    [
        new(System, "Sistema", "Segue o claro ou escuro do Android"),
        new(Dark, "ScreenFlow Escuro", "O mesmo do ScreenFlow no PC"),
        new(Light, "ScreenFlow Claro", "Fundo claro, alto contraste"),
        new(Ocean, "Ocean", "Azul profundo com turquesa"),
        new(Violet, "Violet", "Escuro com violeta"),
    ];

    private static readonly MobilePalette DarkPalette = new(Dark, true,
        0xFF090E1C, 0xFF0B1224, 0xFF101932, 0xFF16213F, 0xFF1C2A4E, 0xFF0A1128,
        0xFF1D2948, 0xFF2B3B66, 0xFF17213C,
        0xFFF2F6FF, 0xFFA9B4CF, 0xFF7E8AAB,
        0xFF2EE6A6, 0xFF3DF0B0, 0xFF03231A, 0x1F2EE6A6,
        0xFF22D3EE, 0xFF9D84FF, 0xFFFF5C97, 0xFFFFC266, 0xFF5B9BFF,
        0xFF2EE6A6, 0xFFFFB547, 0xFFFF5C7A, 0xFFFF4D8D,
        [0xFF3DF5B4, 0xFF22D3EE], [0xFF2EE6A6, 0xFF22D3EE, 0xFF8B6CFF], [0xFF8B6CFF, 0xFFFF4D8D], [0xFF22D3EE, 0xFF5B9BFF], [0xFFFF4D8D, 0xFFFF7A59],
        [0xFF112347, 0xFF090E1C, 0xFF0D1B2E]);

    private static readonly MobilePalette LightPalette = new(Light, false,
        0xFFE8EDF5, 0xFFF4F6FB, 0xFFFFFFFF, 0xFFF0F3F9, 0xFFE3E9F4, 0xFFE6EBF4,
        0xFFCDD6E5, 0xFFAFBBD2, 0xFFDCE2ED,
        0xFF0D1426, 0xFF435069, 0xFF5F6B86,
        0xFF1FD99A, 0xFF087A54, 0xFF03231A, 0x241FD99A,
        0xFF0B7F98, 0xFF6E4DFF, 0xFFD02363, 0xFF9A5E00, 0xFF2F6FEB,
        0xFF087A54, 0xFF9A5E00, 0xFFC92644, 0xFFD02363,
        [0xFF3DF5B4, 0xFF22D3EE], [0xFF2EE6A6, 0xFF22D3EE, 0xFF8B6CFF], [0xFF8B6CFF, 0xFFFF4D8D], [0xFF22D3EE, 0xFF5B9BFF], [0xFFFF4D8D, 0xFFFF7A59],
        [0xFFDCE8F7, 0xFFEEF2F9, 0xFFE3EEF2]);

    private static readonly MobilePalette OceanPalette = DarkPalette with
    {
        Id = Ocean,
        Background = 0xFF061A2D, Sidebar = 0xFF082036, Surface = 0xFF0A2639, SurfaceRaised = 0xFF10324A, SurfaceHover = 0xFF173F5B, SurfaceSunken = 0xFF051524,
        Border = 0xFF164057, BorderStrong = 0xFF245A76, Divider = 0xFF0F3146,
        Text = 0xFFEFFBFF, TextMuted = 0xFFA3C2D1, TextSubtle = 0xFF7A9DAF,
        Accent = 0xFF42E6C5, AccentText = 0xFF6CF0D6, OnAccent = 0xFF04241F, AccentSoft = 0x2442E6C5,
        AccentGradient = [0xFF42E6C5, 0xFF2AB7F0], BrandGradient = [0xFF42E6C5, 0xFF2AB7F0, 0xFF3F7BFF], WindowGradient = [0xFF0B3A57, 0xFF061A2D, 0xFF072B35],
    };

    private static readonly MobilePalette VioletPalette = DarkPalette with
    {
        Id = Violet,
        Background = 0xFF111022, Sidebar = 0xFF15132A, Surface = 0xFF1B1930, SurfaceRaised = 0xFF262341, SurfaceHover = 0xFF312D53, SurfaceSunken = 0xFF0D0C1B,
        Border = 0xFF312D50, BorderStrong = 0xFF494273, Divider = 0xFF25223D,
        Text = 0xFFF7F4FF, TextMuted = 0xFFBCB5D6, TextSubtle = 0xFF938BB3,
        Accent = 0xFFB9A2FF, AccentText = 0xFFCBB9FF, OnAccent = 0xFF1B0F3D, AccentSoft = 0x26B9A2FF,
        AccentGradient = [0xFFB9A2FF, 0xFFE18BFF], BrandGradient = [0xFFB9A2FF, 0xFFE18BFF, 0xFFFF8BC2], WindowGradient = [0xFF2A2152, 0xFF111022, 0xFF23153B],
    };

    /// <summary>O tema que vale agora: "Sistema" segue o Android.</summary>
    public static string Effective(string? id, bool systemDark) => id switch
    {
        System => systemDark ? Dark : Light,
        Light or Ocean or Violet => id,
        _ => Dark,
    };

    public static MobilePalette Resolve(string? id, bool systemDark, string? accent = null)
    {
        var palette = Effective(id, systemDark) switch { Light => LightPalette, Ocean => OceanPalette, Violet => VioletPalette, _ => DarkPalette };
        if (ColorThemes.Find(accent) is not { } color) return palette;
        // As mesmas cores de destaque do PC, com a mesma conta de contraste.
        var colors = ColorThemes.Palette(color, palette.Dark);
        return palette with
        {
            Accent = colors["Accent"],
            AccentText = ColorThemes.EnsureContrast(colors["AccentText"], palette.Surface, 4.5, palette.Dark),
            OnAccent = colors["OnAccent"],
            AccentSoft = ColorThemes.WithAlpha(colors["Accent"], 0x26),
            AccentGradient = colors.Gradients["AccentGradient"],
        };
    }

    /// <summary>O nome do atalho (activity-alias) do ícone de cada tema.</summary>
    public static string IconAlias(string effective) => effective switch { Light => "IconLight", Ocean => "IconOcean", Violet => "IconViolet", _ => "IconDark" };
    public static readonly IReadOnlyList<string> IconAliases = ["IconDark", "IconLight", "IconOcean", "IconViolet"];
}
