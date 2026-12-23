using ScreenFlow.Core.Settings;

namespace ScreenFlow.Mobile;

public sealed record ThemeChoice(string Id, string Name, string Description);

/// <summary>Um tema pronto para escolher: o modo guardado, a cor (null quando a paleta é própria) e o nome.</summary>
public sealed record ThemeOption(string Mode, string? Color, string Name);

/// <summary>As cores de uma tela, em ARGB. São as mesmas do app do PC (rust/crates/screenflow-app/src/theme).</summary>
public sealed record MobilePalette(
    string Id, bool Dark,
    uint Background, uint Sidebar, uint Surface, uint SurfaceRaised, uint SurfaceHover, uint SurfaceSunken,
    uint Border, uint BorderStrong, uint Divider,
    uint Text, uint TextMuted, uint TextSubtle,
    uint Accent, uint AccentText, uint OnAccent, uint AccentSoft,
    uint Cyan, uint Violet, uint Pink, uint Amber, uint Blue,
    uint Success, uint Warning, uint Danger, uint Live,
    uint[] AccentGradient, uint[] BrandGradient, uint[] PartyGradient, uint[] CameraGradient, uint[] LiveGradient, uint[] WindowGradient)
{
    /// <summary>O cartão de vidro do PC (`CardGlass`): deixa passar o brilho do fundo.</summary>
    public uint Glass => ColorThemes.WithAlpha(Surface, Dark ? (byte)0xA6 : (byte)0xD9);

    /// <summary>O contorno do cartão (`CardEdge`): a cor do tema de um canto ao outro, bem fraca.</summary>
    public uint[] Edge => [ColorThemes.WithAlpha(AccentGradient[0], 0x55), ColorThemes.WithAlpha(AccentGradient[^1], Dark ? (byte)0x1C : (byte)0x38)];

    /// <summary>A bolha de quem usa o celular: a superfície tingida com o destaque.</summary>
    public uint[] Mine => [MobileThemes.Mix(Surface, AccentGradient[0], Dark ? 0.34 : 0.30), MobileThemes.Mix(Surface, AccentGradient[^1], Dark ? 0.22 : 0.20)];
}

public static class MobileThemes
{
    public const string System = "system", Dark = "dark", Light = "light", Ocean = "ocean", Violet = "violet";

    public static readonly IReadOnlyList<ThemeChoice> Choices =
    [
        new(System, "Sistema", "Segue o claro ou escuro do Android"),
        new(Dark, "Escuro", "O mesmo do ScreenFlow no PC"),
        new(Light, "Claro", "Fundo claro, alto contraste"),
        new(Ocean, "Ocean", "Azul profundo com turquesa"),
        new(Violet, "Violet", "Escuro com violeta"),
    ];

    /// <summary>Os modos em que as 10 cores do PC valem.</summary>
    public static bool TakesColor(string? id) => id is not (Ocean or Violet);

    /// <summary>Os temas da tela de escolha: as 10 cores do PC no modo pedido e os dois só do celular.</summary>
    public static IReadOnlyList<ThemeOption> Options(string mode)
    {
        var chosen = TakesColor(mode) ? mode : Dark;
        return [.. ColorThemes.All.Select(c => new ThemeOption(chosen, c.Id, c.Name)), new(Ocean, null, "Ocean"), new(Violet, null, "Violet")];
    }

    /// <summary>Esta opção é a que está em uso? (sem cor guardada vale a menta, como no PC)</summary>
    public static bool IsActive(ThemeOption option, string? theme, string? accent)
        => TakesColor(theme) ? TakesColor(option.Mode) && option.Color == ColorThemes.Resolve(accent).Id : option.Mode == theme;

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
        0xFFE8EDF5, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFF0F3F9, 0xFFE3E9F4, 0xFFE6EBF4,
        0xFFCDD6E5, 0xFFAFBBD2, 0xFFDCE2ED,
        0xFF0D1426, 0xFF435069, 0xFF5F6B86,
        0xFF1FD99A, 0xFF087A54, 0xFF03231A, 0x241FD99A,
        0xFF0B7F98, 0xFF6E4DFF, 0xFFD02363, 0xFF9A5E00, 0xFF2F6FEB,
        0xFF087A54, 0xFF9A5E00, 0xFFC92644, 0xFFD02363,
        [0xFF2EE6A6, 0xFF22D3EE], [0xFF12C98A, 0xFF0BB4D4, 0xFF6E4DFF], [0xFF6E4DFF, 0xFFF0337A], [0xFF0BB4D4, 0xFF2F6FEB], [0xFFF0337A, 0xFFFF6A3D],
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
        var effective = Effective(id, systemDark);
        if (effective == Ocean) return OceanPalette;
        if (effective == Violet) return VioletPalette;
        var palette = effective == Light ? LightPalette : DarkPalette;
        var color = ColorThemes.Resolve(accent);
        // A menta é o tema dos arquivos; as outras cores trocam o fundo, as superfícies, o texto e o destaque, como no PC.
        if (color == ColorThemes.Default) return palette;
        var c = ColorThemes.Palette(color, palette.Dark);
        var raised = c["SurfaceRaised"];
        return palette with
        {
            Background = c["Background"], Sidebar = c["Sidebar"], Surface = c["Surface"], SurfaceRaised = raised, SurfaceHover = c["SurfaceHover"], SurfaceSunken = c["SurfaceSunken"],
            Border = c["Border"], BorderStrong = c["BorderStrong"], Divider = c["Divider"],
            // Na tela pequena o texto fraco precisa de mais contraste que no monitor.
            Text = c["Text"], TextMuted = c["TextMuted"], TextSubtle = ColorThemes.EnsureContrast(c["TextSubtle"], palette.Dark ? raised : c["Background"], 4.5, palette.Dark),
            Accent = c["Accent"], AccentText = ColorThemes.EnsureContrast(c["AccentText"], palette.Dark ? raised : c["Background"], 4.5, palette.Dark),
            OnAccent = c["OnAccent"], AccentSoft = c["AccentSoft"],
            AccentGradient = c.Gradients["AccentGradient"], BrandGradient = c.Gradients["BrandGradient"], WindowGradient = c.Gradients["WindowGradient"],
        };
    }

    public static uint Mix(uint a, uint b, double t)
    {
        uint Channel(int shift) => (uint)Math.Clamp(Math.Round(((a >> shift) & 0xFF) * (1 - t) + ((b >> shift) & 0xFF) * t), 0, 255) << shift;
        return Channel(24) | Channel(16) | Channel(8) | Channel(0);
    }

    /// <summary>O nome do atalho (activity-alias) do ícone de cada tema: um por cor, com fundo claro ou escuro na menta.</summary>
    public static string IconAlias(string effective, string? accent = null) => effective switch
    {
        Ocean => "IconOcean",
        Violet => "IconViolet",
        _ when ColorThemes.Resolve(accent) is var color && color != ColorThemes.Default => "Icon" + char.ToUpperInvariant(color.Id[0]) + color.Id[1..],
        Light => "IconLight",
        _ => "IconDark",
    };

    public static readonly IReadOnlyList<string> IconAliases =
        ["IconDark", "IconLight", "IconOcean", "IconViolet", .. ColorThemes.All.Where(c => c != ColorThemes.Default).Select(c => IconAlias(Dark, c.Id))];
}
