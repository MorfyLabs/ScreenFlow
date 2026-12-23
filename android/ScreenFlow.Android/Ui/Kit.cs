using Android.App;
using Android.Content;
using Android.Content.Res;
using Android.Graphics;
using Android.Graphics.Drawables;
using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Mobile;
using Orientation = Android.Widget.Orientation;

namespace ScreenFlow.Phone.Ui;

public enum ButtonKind { Primary, Secondary, Danger, Ghost }

/// <summary>Os componentes das telas, com as cores e as fontes do ScreenFlow do PC.</summary>
public sealed class Kit
{
    private static readonly Dictionary<string, Typeface> Fonts = [];
    private readonly float _density;

    public Kit(Context context, MobilePalette palette)
    {
        Context = context;
        P = palette;
        _density = context.Resources!.DisplayMetrics!.Density;
    }

    public Context Context { get; }
    public MobilePalette P { get; }

    public static Color C(uint argb) => new(unchecked((int)argb));
    public int Dp(double value) => (int)Math.Round(value * _density);

    public Typeface Font(string name)
    {
        if (Fonts.TryGetValue(name, out var font)) return font;
        try { font = Typeface.CreateFromAsset(Context.Assets, $"fonts/{name}.otf")!; }
        catch (Java.Lang.Exception) { font = Typeface.Default!; }
        return Fonts[name] = font;
    }

    // ───────────────────────── Fundos ─────────────────────────

    public GradientDrawable Box(uint color, double radius = 16, uint? border = null)
    {
        var shape = new GradientDrawable();
        shape.SetColor(C(color));
        shape.SetCornerRadius(Dp(radius));
        if (border is { } line) shape.SetStroke(Math.Max(1, Dp(1)), C(line));
        return shape;
    }

    public GradientDrawable Gradient(uint[] colors, double radius = 16, GradientDrawable.Orientation? orientation = null)
    {
        var shape = new GradientDrawable(orientation ?? GradientDrawable.Orientation.TlBr, colors.Select(c => unchecked((int)c)).ToArray());
        shape.SetCornerRadius(Dp(radius));
        return shape;
    }

    /// <summary>O cartão de vidro do PC. Uma medida vale para os quatro cantos.</summary>
    public GlassDrawable Glass(params double[] corners)
        => new([P.Glass], P.Edge, (corners.Length == 0 ? [20] : corners).Select(c => (float)Dp(c)).ToArray(), Math.Max(1, Dp(1)));

    /// <summary>A sombra colorida dos botões e dos cartões de destaque.</summary>
    public void Glow(View view, uint color, double height = 8)
    {
        view.Elevation = Dp(height);
        if (!OperatingSystem.IsAndroidVersionAtLeast(28)) return;
        view.SetOutlineAmbientShadowColor(C(color));
        view.SetOutlineSpotShadowColor(C(color));
    }

    /// <summary>Encolhe de leve enquanto o dedo está em cima.</summary>
    public void Press(View view) => view.StateListAnimator = Android.Animation.AnimatorInflater.LoadStateListAnimator(Context, Resource.Animator.press);

    private Drawable Ripple(Drawable content, double radius)
        => new RippleDrawable(ColorStateList.ValueOf(C((P.Text & 0x00FFFFFF) | 0x26000000)), content, Box(0xFFFFFFFF, radius));

    public void Clickable(View view, Action action, double radius = 16)
    {
        view.Clickable = true;
        view.Focusable = true;
        view.Foreground = Ripple(new ColorDrawable(Color.Transparent), radius);
        view.Click += (_, _) => action();
    }

    // ───────────────────────── Layout ─────────────────────────

    public static LinearLayout.LayoutParams Fill(int height = ViewGroup.LayoutParams.WrapContent) => new(ViewGroup.LayoutParams.MatchParent, height);
    public static LinearLayout.LayoutParams Wrap() => new(ViewGroup.LayoutParams.WrapContent, ViewGroup.LayoutParams.WrapContent);
    public static LinearLayout.LayoutParams Weight(float weight = 1, int height = ViewGroup.LayoutParams.WrapContent) => new(0, height, weight);
    public LinearLayout.LayoutParams Gap(int top = 10) { var p = Fill(); p.TopMargin = Dp(top); return p; }

    public LinearLayout Column(double padding = 0)
    {
        var column = new LinearLayout(Context) { Orientation = Orientation.Vertical };
        column.SetPadding(Dp(padding), Dp(padding), Dp(padding), Dp(padding));
        return column;
    }

    public LinearLayout Row(params View[] views)
    {
        var row = new LinearLayout(Context) { Orientation = Orientation.Horizontal };
        row.SetGravity(GravityFlags.CenterVertical);
        foreach (var view in views) row.AddView(view);
        return row;
    }

    /// <summary>Botões lado a lado, do mesmo tamanho.</summary>
    public LinearLayout Even(params View[] views)
    {
        var row = new LinearLayout(Context) { Orientation = Orientation.Horizontal };
        for (var i = 0; i < views.Length; i++)
        {
            var p = Weight(1, ViewGroup.LayoutParams.MatchParent);
            if (i > 0) p.LeftMargin = Dp(10);
            row.AddView(views[i], p);
        }
        return row;
    }

    // ───────────────────────── Texto ─────────────────────────

    public TextView Text(string text, double size = 14, uint? color = null, string font = "Inter-Regular")
    {
        var view = new TextView(Context) { Text = text, Typeface = Font(font) };
        view.SetTextSize(Android.Util.ComplexUnitType.Sp, (float)size);
        view.SetTextColor(C(color ?? P.Text));
        return view;
    }

    public TextView Muted(string text, double size = 12) => Text(text, size, P.TextMuted);
    public TextView Bold(string text, double size = 15, uint? color = null) => Text(text, size, color, "Inter-SemiBold");
    public TextView Title(string text) => Text(text, 30, P.Text, "InterDisplay-Bold");

    public TextView Eyebrow(string text)
    {
        var view = Text(text.ToUpperInvariant(), 11, P.AccentText, "Inter-Bold");
        view.LetterSpacing = 0.14f;
        return view;
    }

    public void Heading(LinearLayout parent, string eyebrow, string title, string? description = null)
    {
        parent.AddView(Eyebrow(eyebrow), Gap(8));
        parent.AddView(Title(title), Gap(4));
        if (description is not null)
        {
            var text = Muted(description, 14);
            text.SetLineSpacing(0, 1.15f);
            parent.AddView(text, Gap(6));
        }
    }

    public TextView Section(LinearLayout parent, string text)
    {
        var view = Text(text, 13, P.TextMuted, "Inter-SemiBold");
        var gap = Gap(26);
        gap.LeftMargin = Dp(4);
        gap.BottomMargin = Dp(2);
        parent.AddView(view, gap);
        return view;
    }

    // ───────────────────────── Peças ─────────────────────────

    public LinearLayout Card(LinearLayout? parent = null, Action? click = null, int top = 10)
    {
        var card = Column(16);
        card.Background = Glass(20);
        if (click is not null) { Clickable(card, click, 20); Press(card); }
        parent?.AddView(card, Gap(top));
        return card;
    }

    /// <summary>Um cartão que junta as linhas seguidas; cada linha entra com um fio separando da anterior.</summary>
    private sealed class Group(Context context) : LinearLayout(context);

    private Group GroupOf(LinearLayout parent, int top)
    {
        if (parent.ChildCount > 0 && parent.GetChildAt(parent.ChildCount - 1) is Group open)
        {
            var line = new View(Context) { Background = new ColorDrawable(C(P.Divider)) };
            open.AddView(line, new LinearLayout.LayoutParams(-1, Math.Max(1, Dp(0.7))) { LeftMargin = Dp(16), RightMargin = Dp(16) });
            return open;
        }
        var group = new Group(Context) { Orientation = Orientation.Vertical, Background = Glass(20), ClipToOutline = true };
        parent.AddView(group, Gap(top));
        return group;
    }

    public ImageView Icon(int resource, uint? color = null, double size = 22)
    {
        var view = new ImageView(Context);
        view.SetImageResource(resource);
        view.SetColorFilter(C(color ?? P.Text));
        view.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
        view.ImportantForAccessibility = ImportantForAccessibility.No;
        return view;
    }

    /// <summary>Um botão só com ícone. O rótulo é o que o TalkBack lê.</summary>
    public ImageButton IconButton(int resource, string label, Action action, uint? color = null, uint? background = null, double size = 44)
    {
        var button = new ImageButton(Context) { ContentDescription = label, TooltipText = label };
        button.SetImageResource(resource);
        button.SetColorFilter(C(color ?? P.Text));
        button.SetScaleType(ImageView.ScaleType.CenterInside);
        button.SetPadding(Dp(size / 4), Dp(size / 4), Dp(size / 4), Dp(size / 4));
        button.Background = Ripple(Box(background ?? 0, size / 3), size / 3);
        button.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
        button.Click += (_, _) => action();
        return button;
    }

    public View Button(string text, Action action, ButtonKind kind = ButtonKind.Primary, int? icon = null)
    {
        var (color, background) = kind switch
        {
            ButtonKind.Primary => (P.OnAccent, (Drawable)Gradient(P.AccentGradient, 16, GradientDrawable.Orientation.LeftRight)),
            ButtonKind.Danger => (0xFFFFFFFF, Gradient([0xFFD92D4F, 0xFFC2264A], 16, GradientDrawable.Orientation.LeftRight)),
            ButtonKind.Ghost => (P.AccentText, Box(0, 16)),
            _ => (P.Text, Box(ScreenFlow.Core.Settings.ColorThemes.WithAlpha(P.SurfaceRaised, 0xE6), 16, P.BorderStrong)),
        };
        // O ícone fica colado no texto, e os dois no meio do botão.
        var button = Row();
        button.SetGravity(GravityFlags.Center);
        button.SetMinimumHeight(Dp(kind == ButtonKind.Ghost ? 44 : 50));
        button.SetPadding(Dp(14), Dp(8), Dp(14), Dp(8));
        if (icon is { } resource)
        {
            var image = Icon(resource, color, 19);
            ((LinearLayout.LayoutParams)image.LayoutParameters!).RightMargin = Dp(9);
            button.AddView(image);
        }
        var label = Bold(text, 14, color);
        label.Gravity = GravityFlags.Center;
        label.SetMaxLines(2);
        button.AddView(label);
        button.Background = Ripple(background, 16);
        button.Clickable = true;
        button.Focusable = true;
        Press(button);
        if (kind is ButtonKind.Primary) Glow(button, P.Accent, 6);
        button.Click += (_, _) => action();
        return button;
    }

    public TextView Chip(string text, bool selected, Action action)
    {
        var chip = Bold(text, 13, selected ? P.AccentText : P.TextMuted);
        chip.Gravity = GravityFlags.Center;
        chip.SetMinHeight(Dp(38));
        chip.SetPadding(Dp(16), Dp(7), Dp(16), Dp(7));
        chip.Background = Ripple(selected ? Box(P.AccentSoft, 100, P.Accent) : Box(P.Glass, 100, P.Border), 100);
        chip.Clickable = true;
        chip.Focusable = true;
        chip.Selected = selected;
        chip.Click += (_, _) => action();
        return chip;
    }

    public View Chips(params TextView[] chips)
    {
        var scroll = new HorizontalScrollView(Context) { HorizontalScrollBarEnabled = false };
        var row = Row();
        foreach (var chip in chips)
        {
            var p = Wrap();
            p.RightMargin = Dp(8);
            row.AddView(chip, p);
        }
        scroll.AddView(row);
        return scroll;
    }

    /// <summary>Uma escolha entre poucas opções, num trilho só.</summary>
    public View Segments(params (string Text, bool Selected, Action Action, int? Icon)[] options)
    {
        var rail = Row();
        rail.Background = Glass(16);
        rail.SetPadding(Dp(4), Dp(4), Dp(4), Dp(4));
        foreach (var (text, selected, action, icon) in options)
        {
            var color = selected ? P.OnAccent : P.TextMuted;
            var item = Row();
            item.SetGravity(GravityFlags.Center);
            item.SetMinimumHeight(Dp(42));
            item.SetPadding(Dp(6), Dp(4), Dp(6), Dp(4));
            if (icon is { } resource)
            {
                var image = Icon(resource, color, 17);
                ((LinearLayout.LayoutParams)image.LayoutParameters!).RightMargin = Dp(7);
                item.AddView(image);
            }
            var label = Bold(text, 13, color);
            label.SetMaxLines(1);
            item.AddView(label);
            item.Background = Ripple(selected ? Gradient(P.AccentGradient, 12, GradientDrawable.Orientation.LeftRight) : Box(0, 12), 12);
            item.Clickable = true;
            item.Focusable = true;
            item.Selected = selected;
            item.Click += (_, _) => action();
            rail.AddView(item, Weight());
        }
        return rail;
    }

    public TextView Badge(string text, uint color)
    {
        var badge = Bold(text, 10, color);
        badge.SetPadding(Dp(8), Dp(3), Dp(8), Dp(3));
        badge.Background = Box((color & 0x00FFFFFF) | 0x24000000, 100);
        return badge;
    }

    private static readonly uint[][] AvatarColors =
        [[0xFF8B6CFF, 0xFFFF4D8D], [0xFF0EA5C6, 0xFF5B7BFF], [0xFFF0497F, 0xFFFF7A59], [0xFF12A97A, 0xFF22B8D3], [0xFF6E4DFF, 0xFF3F8CFF], [0xFFE07A1F, 0xFFE0457B]];

    /// <summary>Uma bolinha com a foto ou as iniciais.</summary>
    public View Avatar(string name, byte[]? image = null, double size = 40, uint[]? gradient = null, bool? online = null)
    {
        if (online is { } here)
        {
            // A bolinha de presença, por cima do canto da foto.
            var frame = new FrameLayout(Context) { LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size)) };
            frame.AddView(Avatar(name, image, size, gradient), new FrameLayout.LayoutParams(-1, -1));
            frame.AddView(new View(Context) { Background = Dot(here ? P.Success : P.TextSubtle) }, new FrameLayout.LayoutParams(Dp(13), Dp(13), GravityFlags.Bottom | GravityFlags.End));
            return frame;
        }
        if (image is not null && Content.Decode(image, Dp(size)) is { } bitmap)
        {
            var photo = new ImageView(Context);
            photo.SetImageBitmap(bitmap);
            photo.SetScaleType(ImageView.ScaleType.CenterCrop);
            photo.Background = Box(P.SurfaceRaised, size / 2);
            photo.ClipToOutline = true;
            photo.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
            return photo;
        }
        var initials = string.Concat(name.Split(' ', StringSplitOptions.RemoveEmptyEntries).Take(2).Select(w => System.Globalization.StringInfo.GetNextTextElement(w))).ToUpperInvariant();
        var view = Bold(initials, size / 2.8, 0xFFFFFFFF);
        view.Gravity = GravityFlags.Center;
        view.SetShadowLayer(3, 0, 1, C(0x80000000));
        view.Background = Gradient(gradient ?? AvatarColors[(int)((uint)name.Aggregate(17, (h, c) => unchecked(h * 31 + c)) % (uint)AvatarColors.Length)], size / 2);
        view.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
        return view;
    }

    private GradientDrawable Dot(uint color)
    {
        var dot = Box(color, 7);
        dot.SetStroke(Dp(2.2), C(P.Surface));
        return dot;
    }

    /// <summary>O ícone num quadrado tingido com a cor dele (cheio: com o degradê inteiro).</summary>
    public View IconTile(int resource, uint[] gradient, double size = 42, bool solid = false)
    {
        var frame = new FrameLayout(Context);
        uint Soft(uint c, byte alpha) => ScreenFlow.Core.Settings.ColorThemes.WithAlpha(c, alpha);
        frame.Background = solid ? Gradient(gradient, size / 3.2) : new GlassDrawable([Soft(gradient[0], 0x3A), Soft(gradient[^1], 0x20)], [Soft(gradient[0], 0x66), Soft(gradient[^1], 0x22)], [Dp(size / 3.2)], Dp(1));
        var color = solid ? (ScreenFlow.Core.Settings.ColorThemes.Contrast(0xFFFFFFFF, gradient[0]) >= 2.2 ? 0xFFFFFFFF : P.OnAccent)
            : ScreenFlow.Core.Settings.ColorThemes.EnsureContrast(gradient[0], P.Surface, 4.5, P.Dark);
        frame.AddView(Icon(resource, color, size / 2), new FrameLayout.LayoutParams(Dp(size / 2), Dp(size / 2), GravityFlags.Center));
        frame.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
        return frame;
    }

    /// <summary>Uma linha de lista: o que vem antes, título e detalhe, e o que vem depois. Linhas seguidas viram um cartão só.</summary>
    public LinearLayout Item(LinearLayout parent, View? leading, string title, string? detail = null, View? trailing = null, Action? click = null, Action? longClick = null, int top = 8)
    {
        var row = Row();
        row.SetPadding(Dp(14), Dp(11), Dp(14), Dp(11));
        row.SetMinimumHeight(Dp(64));
        if (leading is not null)
        {
            var p = (LinearLayout.LayoutParams?)leading.LayoutParameters ?? Wrap();
            p.RightMargin = Dp(14);
            row.AddView(leading, p);
        }
        var texts = Column();
        texts.AddView(Bold(title, 15));
        if (!string.IsNullOrEmpty(detail))
        {
            var more = Muted(detail, 12.5);
            more.SetLineSpacing(0, 1.12f);
            texts.AddView(more, Gap(3));
        }
        row.AddView(texts, Weight());
        // Quem abre alguma coisa mostra a setinha.
        trailing ??= click is null ? null : Icon(Resource.Drawable.ic_chevron, P.TextSubtle, 18);
        if (trailing is not null)
        {
            var p = (LinearLayout.LayoutParams?)trailing.LayoutParameters ?? Wrap();
            p.LeftMargin = Dp(10);
            row.AddView(trailing, p);
        }
        if (click is not null) Clickable(row, click, 0);
        if (longClick is not null) row.LongClick += (_, _) => longClick();
        GroupOf(parent, top).AddView(row, Fill());
        return row;
    }

    public void Empty(LinearLayout parent, string title, string detail, int? icon = null)
    {
        var card = Card(parent);
        card.SetGravity(GravityFlags.CenterHorizontal);
        card.SetPadding(Dp(22), Dp(24), Dp(22), Dp(24));
        card.AddView(IconTile(icon ?? Resource.Drawable.ic_info, P.AccentGradient, 52));
        var name = Bold(title, 16);
        name.Gravity = GravityFlags.Center;
        card.AddView(name, Gap(14));
        var text = Muted(detail, 13);
        text.Gravity = GravityFlags.Center;
        text.SetLineSpacing(0, 1.15f);
        card.AddView(text, Gap(5));
    }

    public LinearLayout Toggle(LinearLayout parent, string title, string? detail, bool value, Action<bool> change)
    {
        var toggle = new Switch(Context) { Checked = value, ContentDescription = title, ShowText = false };
        GradientDrawable Pill(Action<GradientDrawable> paint, int width, int height)
        {
            var pill = new GradientDrawable();
            paint(pill);
            pill.SetSize(Dp(width), Dp(height));
            pill.SetCornerRadius(Dp(height / 2.0));
            return pill;
        }
        // A bolinha tem uma margem transparente para não encostar na borda do trilho.
        toggle.ThumbDrawable = new ThumbDrawable(Pill(d => d.SetColor(new ColorStateList([[Android.Resource.Attribute.StateChecked], []], [unchecked((int)0xFFFFFFFF), unchecked((int)P.TextMuted)])), 20, 20), Dp(4));
        var track = new StateListDrawable();
        track.AddState([Android.Resource.Attribute.StateChecked], Pill(d => { d.SetOrientation(GradientDrawable.Orientation.LeftRight); d.SetColors(P.AccentGradient.Select(c => unchecked((int)c)).ToArray()); }, 50, 28));
        track.AddState([], Pill(d => { d.SetColor(C(P.SurfaceSunken)); d.SetStroke(Math.Max(1, Dp(1)), C(P.BorderStrong)); }, 50, 28));
        toggle.TrackDrawable = track;
        toggle.SwitchMinWidth = Dp(50);
        toggle.CheckedChange += (_, e) => change(e.IsChecked);
        return Item(parent, null, title, detail, toggle, () => toggle.Checked = !toggle.Checked);
    }

    public void Slider(LinearLayout parent, string title, double min, double max, double value, Func<double, string> label, Action<double> change)
    {
        var card = Column();
        card.SetPadding(Dp(14), Dp(14), Dp(14), Dp(10));
        GroupOf(parent, 8).AddView(card, Fill());
        var head = Row();
        head.AddView(Bold(title, 15), Weight());
        var shown = Bold(label(value), 13, P.AccentText);
        head.AddView(shown);
        card.AddView(head);
        var bar = new SeekBar(Context) { Max = 1000, Progress = (int)Math.Round((Math.Clamp(value, min, max) - min) / (max - min) * 1000), ContentDescription = title };
        bar.ProgressTintList = ColorStateList.ValueOf(C(P.Accent));
        bar.ThumbTintList = ColorStateList.ValueOf(C(P.Accent));
        double Current() => min + bar.Progress / 1000.0 * (max - min);
        bar.ProgressChanged += (_, e) => { if (e.FromUser) shown.Text = label(Current()); };
        bar.StopTrackingTouch += (_, _) => change(Current());
        card.AddView(bar, Gap(6));
    }

    /// <summary>O cursor na cor do tema (o Android deixa trocar a partir do 10).</summary>
    public void Cursor(EditText input)
    {
        if (!OperatingSystem.IsAndroidVersionAtLeast(29)) return;
        var line = Box(P.Accent, 1);
        line.SetSize(Dp(2), Dp(20));
        input.TextCursorDrawable = line;
    }

    /// <summary>Um campo de texto.</summary>
    public EditText Input(string hint, string value, InputTypes type)
    {
        var input = new EditText(Context) { Hint = hint, Text = value, InputType = type, ContentDescription = hint, Typeface = Font("Inter-Regular") };
        input.SetTextSize(Android.Util.ComplexUnitType.Sp, 15);
        input.SetTextColor(C(P.Text));
        input.SetHintTextColor(C(P.TextSubtle));
        input.SetMinHeight(Dp(52));
        input.SetPadding(Dp(16), Dp(10), Dp(16), Dp(10));
        var states = new StateListDrawable();
        states.AddState([Android.Resource.Attribute.StateFocused], Box(P.SurfaceSunken, 16, P.Accent));
        states.AddState([], Box(P.SurfaceSunken, 16, P.BorderStrong));
        input.Background = states;
        Cursor(input);
        return input;
    }

    // ───────────────────────── Janelas que sobem de baixo ─────────────────────────

    /// <summary>Uma folha com o título e o que <paramref name="build"/> colocar nela. Tocar fora fecha.</summary>
    public Dialog Sheet(string? title, string? message, Action<LinearLayout, Dialog> build)
    {
        var dialog = new Dialog(Context);
        dialog.RequestWindowFeature((int)WindowFeatures.NoTitle);
        var panel = Column();
        panel.Background = new GlassDrawable([P.SurfaceRaised, P.Surface], P.Edge, [Dp(28)], Math.Max(1, Dp(1)));
        panel.SetPadding(Dp(20), Dp(10), Dp(20), Dp(20));
        var handle = new View(Context) { Background = Box(P.BorderStrong, 3) };
        panel.AddView(handle, new LinearLayout.LayoutParams(Dp(38), Dp(4)) { Gravity = GravityFlags.CenterHorizontal, BottomMargin = Dp(12) });
        if (title is not null) panel.AddView(Text(title, 20, P.Text, "InterDisplay-Bold"), Fill());
        if (message is not null)
        {
            var text = Muted(message, 14);
            text.SetLineSpacing(0, 1.18f);
            panel.AddView(text, Gap(8));
        }
        build(panel, dialog);
        var scroll = new ScrollView(Context) { VerticalScrollBarEnabled = false, OverScrollMode = OverScrollMode.Never };
        scroll.SetPadding(Dp(10), Dp(10), Dp(10), Dp(12));
        scroll.SetClipToPadding(false);
        scroll.AddView(panel);
        dialog.SetContentView(scroll);
        var window = dialog.Window!;
        window.SetBackgroundDrawable(new ColorDrawable(Color.Transparent));
        window.SetGravity(GravityFlags.Bottom);
        var width = Context.Resources!.DisplayMetrics!.WidthPixels;
        window.SetLayout(Math.Min(width, Dp(560)), ViewGroup.LayoutParams.WrapContent);
        window.SetWindowAnimations(Android.Resource.Style.AnimationInputMethod);
        window.SetSoftInputMode(SoftInput.AdjustResize);
        window.SetDimAmount(0.62f);
        return dialog;
    }

    public void Say(string title, string text) => Sheet(title, text, (panel, dialog) => panel.AddView(Button("Entendi", dialog.Dismiss), Gap(20))).Show();

    private static readonly string[] Destructive = ["Apagar", "Sair", "Remover", "Bloquear", "Limpar", "Esquecer", "Desligar", "Reiniciar", "Encerrar", "Confiar mesmo"];

    public Task<bool> Confirm(string title, string text, string yes = "Confirmar", string no = "Cancelar")
    {
        var answer = new TaskCompletionSource<bool>();
        var kind = Destructive.Any(d => yes.StartsWith(d, StringComparison.Ordinal)) ? ButtonKind.Danger : ButtonKind.Primary;
        var dialog = Sheet(title, text, (panel, sheet) => panel.AddView(Even(
            Button(no, sheet.Dismiss, ButtonKind.Secondary),
            Button(yes, () => { answer.TrySetResult(true); sheet.Dismiss(); }, kind)), Gap(20)));
        dialog.DismissEvent += (_, _) => answer.TrySetResult(false);
        dialog.Show();
        return answer.Task;
    }

    public Task<string?[]?> Form(string title, string? message, string ok, params (string Hint, string Value, InputTypes Type)[] fields)
    {
        var answer = new TaskCompletionSource<string?[]?>();
        var inputs = fields.Select(f => Input(f.Hint, f.Value, f.Type)).ToArray();
        var dialog = Sheet(title, message, (panel, sheet) =>
        {
            void Accept() { answer.TrySetResult(inputs.Select(i => (string?)i.Text).ToArray()); sheet.Dismiss(); }
            foreach (var input in inputs) panel.AddView(input, Gap(input == inputs[0] ? 16 : 10));
            inputs[^1].ImeOptions = Android.Views.InputMethods.ImeAction.Done;
            inputs[^1].EditorAction += (_, e) => { if (e.ActionId == Android.Views.InputMethods.ImeAction.Done) Accept(); else e.Handled = false; };
            panel.AddView(Even(Button("Cancelar", sheet.Dismiss, ButtonKind.Secondary), Button(ok, Accept)), Gap(18));
        });
        dialog.DismissEvent += (_, _) => answer.TrySetResult(null);
        dialog.Show();
        return answer.Task;
    }

    public async Task<string?> Prompt(string title, string hint, string value = "", InputTypes type = InputTypes.ClassText, string? message = null, string ok = "OK")
        => (await Form(title, message, ok, (hint, value, type)))?[0]?.Trim();

    /// <summary>Uma lista de ações. O texto que começa com "● " é a opção em uso.</summary>
    public void Menu(string title, params (string Text, Action Action)[] items) => Sheet(title, null, (panel, dialog) =>
    {
        var first = true;
        foreach (var (text, action) in items)
        {
            var chosen = text.StartsWith("● ", StringComparison.Ordinal);
            var name = chosen ? text[2..] : text;
            var row = Row();
            row.SetMinimumHeight(Dp(52));
            row.SetPadding(Dp(14), Dp(8), Dp(14), Dp(8));
            var danger = Destructive.Any(d => name.StartsWith(d, StringComparison.Ordinal));
            row.AddView(Text(name, 15, danger ? P.Danger : chosen ? P.AccentText : P.Text, chosen ? "Inter-SemiBold" : "Inter-Regular"), Weight());
            if (chosen) { row.Background = Box(P.AccentSoft, 14); row.AddView(Icon(Resource.Drawable.ic_check, P.AccentText, 20)); }
            Clickable(row, () => { dialog.Dismiss(); action(); }, 14);
            panel.AddView(row, Gap(first ? 12 : 2));
            first = false;
        }
    }).Show();
}

/// <summary>A bolinha do liga/desliga com folga em volta. O Switch desconta a margem de um InsetDrawable comum; esta não é informada a ele.</summary>
internal sealed class ThumbDrawable(Drawable drawable, int inset) : InsetDrawable(drawable, inset)
{
    public override bool GetPadding(Android.Graphics.Rect padding)
    {
        padding.Set(0, 0, 0, 0);
        return false;
    }

    [System.Runtime.Versioning.SupportedOSPlatform("android29.0")]
    public override Android.Graphics.Insets OpticalInsets => Android.Graphics.Insets.None!;
}
