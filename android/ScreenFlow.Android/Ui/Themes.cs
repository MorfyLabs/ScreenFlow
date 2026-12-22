using Android.Views;
using Android.Widget;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Escolher o tema vendo cada um: uma miniatura do app nas cores dele.</summary>
public sealed class ThemesPage : ScrollPage
{
    public override string Title => "Temas";
    public override string Subtitle => "Os mesmos do ScreenFlow no PC";
    protected override Topic Watches => Topic.None;

    protected override void Build(LinearLayout column)
    {
        var settings = Core.Settings;
        var night = (Host.Resources!.Configuration!.UiMode & Android.Content.Res.UiMode.NightMask) == Android.Content.Res.UiMode.NightYes;
        var mode = MobileThemes.TakesColor(settings.Theme) ? settings.Theme : MobileThemes.Dark;

        (string, bool, Action, int?) Mode(string id, string text, int icon) => (text, settings.Theme == id, () => Host.SetThemeChoice(id, settings.Accent), icon);
        column.AddView(K.Segments(Mode(MobileThemes.Dark, "Escuro", Resource.Drawable.ic_moon), Mode(MobileThemes.Light, "Claro", Resource.Drawable.ic_sun), Mode(MobileThemes.System, "Sistema", Resource.Drawable.ic_auto)), K.Gap(10));

        var options = MobileThemes.Options(mode);
        K.Section(column, "Cores do ScreenFlow");
        Grid(column, options.Where(o => o.Color is not null).ToList(), night);
        K.Section(column, "Só no celular · sempre escuros");
        Grid(column, options.Where(o => o.Color is null).ToList(), night);
        var note = K.Muted("O ícone do app acompanha o tema quando você sai dele. Alguns celulares demoram um pouco ou tiram o atalho da tela inicial.", 12);
        note.SetLineSpacing(0, 1.15f);
        column.AddView(note, K.Gap(18));
    }

    private void Grid(LinearLayout column, List<ThemeOption> options, bool night)
    {
        var perRow = Host.Resources!.Configuration!.ScreenWidthDp > 640 ? 4 : 2;
        foreach (var line in options.Chunk(perRow))
        {
            var cards = line.Select(o => Preview(o, night)).ToList();
            while (cards.Count < perRow) cards.Add(new View(Host));
            column.AddView(K.Even([.. cards]), K.Gap(10));
        }
    }

    private View Preview(ThemeOption option, bool night)
    {
        var active = MobileThemes.IsActive(option, Core.Settings.Theme, Core.Settings.Accent);
        var p = MobileThemes.Resolve(option.Mode, night, option.Color);
        var k = new Kit(Host, p);

        // A miniatura usa as peças de verdade, com a paleta daquele tema.
        var screen = k.Column(12);
        screen.Background = new AuroraDrawable(p, K.Dp(18));
        screen.ClipToOutline = true;
        View Bar(uint color, double width, double height = 6) => new(Host) { Background = k.Box(color, height / 2), LayoutParameters = new LinearLayout.LayoutParams(k.Dp(width), k.Dp(height)) };
        var logo = new FrameLayout(Host) { Background = k.Box(0xFF0B0B12, 7) };
        logo.AddView(k.Icon(Resource.Drawable.logo_body, p.Accent), new FrameLayout.LayoutParams(k.Dp(15), k.Dp(12), GravityFlags.Center));
        logo.AddView(k.Icon(Resource.Drawable.logo_play, 0xFFFFFFFF), new FrameLayout.LayoutParams(k.Dp(15), k.Dp(12), GravityFlags.Center));
        logo.LayoutParameters = new LinearLayout.LayoutParams(k.Dp(23), k.Dp(23)) { RightMargin = k.Dp(7) };
        screen.AddView(k.Row(logo, Bar(p.Text, 44, 7)));

        var card = k.Column(9);
        card.Background = k.Glass(11);
        card.AddView(Bar(p.Text, 58));
        card.AddView(Bar(p.TextSubtle, 40, 5), new LinearLayout.LayoutParams(k.Dp(40), k.Dp(5)) { TopMargin = k.Dp(5) });
        screen.AddView(card, k.Gap(10));

        var button = new View(Host) { Background = k.Gradient(p.AccentGradient, 9, Android.Graphics.Drawables.GradientDrawable.Orientation.LeftRight) };
        screen.AddView(button, new LinearLayout.LayoutParams(-1, k.Dp(22)) { TopMargin = k.Dp(8) });

        var frame = K.Column(5);
        frame.Background = new Android.Graphics.Drawables.ColorDrawable(Android.Graphics.Color.Transparent);
        if (active) frame.Background = new GlassDrawable([K.P.AccentSoft], [K.P.Accent, K.P.AccentGradient[^1]], [K.Dp(24)], K.Dp(2));
        else frame.Background = K.Glass(24);
        frame.AddView(screen, Kit.Fill());

        var name = K.Row();
        name.SetPadding(K.Dp(9), K.Dp(9), K.Dp(7), K.Dp(8));
        name.SetMinimumHeight(K.Dp(40));
        name.AddView(K.Bold(option.Name, 14), Kit.Weight());
        if (active)
        {
            var check = new FrameLayout(Host) { Background = K.Gradient(K.P.AccentGradient, 11) };
            check.AddView(K.Icon(Resource.Drawable.ic_check, K.P.OnAccent), new FrameLayout.LayoutParams(K.Dp(15), K.Dp(15), GravityFlags.Center));
            name.AddView(check, new LinearLayout.LayoutParams(K.Dp(22), K.Dp(22)));
        }
        else name.AddView(new View(Host) { Background = K.Gradient(p.AccentGradient, 9) }, new LinearLayout.LayoutParams(K.Dp(18), K.Dp(18)) { RightMargin = K.Dp(2) });
        frame.AddView(name);
        frame.ContentDescription = $"Tema {option.Name}" + (active ? ", em uso" : "");
        frame.Selected = active;
        K.Press(frame);
        K.Clickable(frame, () => { if (!active) Host.SetThemeChoice(option.Mode, option.Color ?? Core.Settings.Accent); }, 24);
        return frame;
    }
}
