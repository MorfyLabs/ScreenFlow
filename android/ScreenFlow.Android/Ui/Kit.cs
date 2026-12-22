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
    public TextView Title(string text) => Text(text, 28, P.Text, "InterDisplay-Bold");

    public TextView Eyebrow(string text)
    {
        var view = Text(text.ToUpperInvariant(), 11, P.AccentText, "Inter-Bold");
        view.LetterSpacing = 0.12f;
        return view;
    }

    public void Heading(LinearLayout parent, string eyebrow, string title, string? description = null)
    {
        parent.AddView(Eyebrow(eyebrow), Gap(6));
        parent.AddView(Title(title), Gap(4));
        if (description is not null) parent.AddView(Muted(description, 13), Gap(4));
    }

    public TextView Section(LinearLayout parent, string text)
    {
        var view = Bold(text, 15);
        parent.AddView(view, Gap(22));
        return view;
    }

    // ───────────────────────── Peças ─────────────────────────

    public LinearLayout Card(LinearLayout? parent = null, Action? click = null, int top = 10)
    {
        var card = Column(14);
        card.Background = Box(P.Surface, 18, P.Border);
        if (click is not null) Clickable(card, click, 18);
        parent?.AddView(card, Gap(top));
        return card;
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

    public TextView Button(string text, Action action, ButtonKind kind = ButtonKind.Primary, int? icon = null)
    {
        var (color, background) = kind switch
        {
            ButtonKind.Primary => (P.OnAccent, (Drawable)Gradient(P.AccentGradient, 14, GradientDrawable.Orientation.LeftRight)),
            ButtonKind.Danger => (0xFFFFFFFF, Box(0xFFC92644, 14)),
            ButtonKind.Ghost => (P.AccentText, Box(0, 14)),
            _ => (P.Text, Box(P.SurfaceRaised, 14, P.BorderStrong)),
        };
        var button = Bold(text, 14, color);
        button.Gravity = GravityFlags.Center;
        button.SetMinHeight(Dp(48));
        button.SetPadding(Dp(14), Dp(8), Dp(14), Dp(8));
        button.Background = Ripple(background, 14);
        button.Clickable = true;
        button.Focusable = true;
        button.Click += (_, _) => action();
        if (icon is { } resource)
        {
            var drawable = Context.GetDrawable(resource)!.Mutate()!;
            drawable.SetTint(unchecked((int)color));
            drawable.SetBounds(0, 0, Dp(18), Dp(18));
            button.SetCompoundDrawables(drawable, null, null, null);
            button.CompoundDrawablePadding = Dp(8);
        }
        return button;
    }

    public TextView Chip(string text, bool selected, Action action)
    {
        var chip = Bold(text, 12, selected ? P.OnAccent : P.TextMuted);
        chip.Gravity = GravityFlags.Center;
        chip.SetMinHeight(Dp(36));
        chip.SetPadding(Dp(14), Dp(6), Dp(14), Dp(6));
        chip.Background = Ripple(selected ? Box(P.Accent, 100) : Box(P.Surface, 100, P.Border), 100);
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

    public TextView Badge(string text, uint color)
    {
        var badge = Bold(text, 10, color);
        badge.SetPadding(Dp(8), Dp(3), Dp(8), Dp(3));
        badge.Background = Box((color & 0x00FFFFFF) | 0x24000000, 100);
        return badge;
    }

    /// <summary>Uma bolinha com a foto ou as iniciais.</summary>
    public View Avatar(string name, byte[]? image = null, double size = 40, uint[]? gradient = null)
    {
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
        view.Background = Gradient(gradient ?? (name.Length % 2 == 0 ? P.PartyGradient : P.CameraGradient), size / 2);
        view.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
        return view;
    }

    public View IconTile(int resource, uint[] gradient, double size = 40)
    {
        var frame = new FrameLayout(Context) { Background = Gradient(gradient, size / 3.2) };
        var icon = Icon(resource, 0xFFFFFFFF, size / 2);
        frame.AddView(icon, new FrameLayout.LayoutParams(Dp(size / 2), Dp(size / 2), GravityFlags.Center));
        frame.LayoutParameters = new LinearLayout.LayoutParams(Dp(size), Dp(size));
        return frame;
    }

    /// <summary>Uma linha de lista: o que vem antes, título e detalhe, e o que vem depois.</summary>
    public LinearLayout Item(LinearLayout parent, View? leading, string title, string? detail = null, View? trailing = null, Action? click = null, Action? longClick = null, int top = 8)
    {
        var row = Row();
        row.SetPadding(Dp(12), Dp(10), Dp(12), Dp(10));
        row.SetMinimumHeight(Dp(60));
        row.Background = Box(P.Surface, 16, P.Border);
        if (leading is not null)
        {
            var p = (LinearLayout.LayoutParams?)leading.LayoutParameters ?? Wrap();
            p.RightMargin = Dp(12);
            row.AddView(leading, p);
        }
        var texts = Column();
        texts.AddView(Bold(title, 14));
        if (!string.IsNullOrEmpty(detail)) texts.AddView(Muted(detail), Gap(2));
        row.AddView(texts, Weight());
        if (trailing is not null)
        {
            var p = (LinearLayout.LayoutParams?)trailing.LayoutParameters ?? Wrap();
            p.LeftMargin = Dp(8);
            row.AddView(trailing, p);
        }
        if (click is not null) Clickable(row, click);
        if (longClick is not null) row.LongClick += (_, _) => longClick();
        parent.AddView(row, Gap(top));
        return row;
    }

    public void Empty(LinearLayout parent, string title, string detail)
    {
        var card = Card(parent);
        card.AddView(Bold(title, 14));
        card.AddView(Muted(detail), Gap(4));
    }

    public LinearLayout Toggle(LinearLayout parent, string title, string? detail, bool value, Action<bool> change)
    {
        var toggle = new Switch(Context) { Checked = value, ContentDescription = title };
        toggle.ThumbTintList = ColorStateList.ValueOf(C(value ? P.Accent : P.TextSubtle));
        toggle.TrackTintList = ColorStateList.ValueOf(C(value ? (P.Accent & 0x00FFFFFF) | 0x80000000 : P.BorderStrong));
        toggle.CheckedChange += (_, e) =>
        {
            toggle.ThumbTintList = ColorStateList.ValueOf(C(e.IsChecked ? P.Accent : P.TextSubtle));
            change(e.IsChecked);
        };
        return Item(parent, null, title, detail, toggle, () => toggle.Checked = !toggle.Checked);
    }

    public void Slider(LinearLayout parent, string title, double min, double max, double value, Func<double, string> label, Action<double> change)
    {
        var card = Card(parent, top: 8);
        var head = Row();
        head.AddView(Bold(title, 14), Weight());
        var shown = Muted(label(value));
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

    // ───────────────────────── Caixas de diálogo ─────────────────────────

    private AlertDialog.Builder Dialog(string title) => new AlertDialog.Builder(Context, P.Dark ? Android.Resource.Style.ThemeMaterialDialogAlert : Android.Resource.Style.ThemeMaterialLightDialogAlert).SetTitle(title)!;

    public void Say(string title, string text) => Dialog(title).SetMessage(text)!.SetPositiveButton("OK", (_, _) => { })!.Show();

    public Task<bool> Confirm(string title, string text, string yes = "Confirmar", string no = "Cancelar")
    {
        var answer = new TaskCompletionSource<bool>();
        var dialog = Dialog(title).SetMessage(text)!.SetPositiveButton(yes, (_, _) => answer.TrySetResult(true))!.SetNegativeButton(no, (_, _) => answer.TrySetResult(false))!.Create()!;
        dialog.DismissEvent += (_, _) => answer.TrySetResult(false);
        dialog.Show();
        return answer.Task;
    }

    public Task<string?[]?> Form(string title, string? message, string ok, params (string Hint, string Value, InputTypes Type)[] fields)
    {
        var answer = new TaskCompletionSource<string?[]?>();
        var column = Column();
        column.SetPadding(Dp(22), Dp(4), Dp(22), 0);
        if (message is not null) column.AddView(Muted(message, 13), Gap(0));
        var inputs = fields.Select(f =>
        {
            var input = new EditText(Context) { Hint = f.Hint, Text = f.Value, InputType = f.Type, ContentDescription = f.Hint };
            input.SetTextColor(C(P.Text));
            input.SetHintTextColor(C(P.TextSubtle));
            column.AddView(input, Gap(8));
            return input;
        }).ToArray();
        var dialog = Dialog(title).SetView(column)!.SetPositiveButton(ok, (_, _) => answer.TrySetResult(inputs.Select(i => (string?)i.Text).ToArray()))!
            .SetNegativeButton("Cancelar", (_, _) => answer.TrySetResult(null))!.Create()!;
        dialog.DismissEvent += (_, _) => answer.TrySetResult(null);
        dialog.Show();
        return answer.Task;
    }

    public async Task<string?> Prompt(string title, string hint, string value = "", InputTypes type = InputTypes.ClassText, string? message = null, string ok = "OK")
        => (await Form(title, message, ok, (hint, value, type)))?[0]?.Trim();

    public void Menu(string title, params (string Text, Action Action)[] items)
        => Dialog(title).SetItems(items.Select(i => i.Text).ToArray(), (_, e) => items[e.Which].Action())!.Show();
}
