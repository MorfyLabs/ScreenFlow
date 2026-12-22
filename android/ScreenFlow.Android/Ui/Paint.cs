using Android.Content;
using Android.Graphics;
using Android.Graphics.Drawables;
using Android.Views;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>O fundo do ScreenFlow: o degradê da janela com o brilho da cor do tema no canto de cima e a vizinha no de baixo.</summary>
public sealed class AuroraDrawable(MobilePalette palette, float radius = 0) : Drawable
{
    private const int Steps = 10;
    private readonly Android.Graphics.Paint _base = new(PaintFlags.AntiAlias | PaintFlags.Dither), _top = new(PaintFlags.AntiAlias | PaintFlags.Dither), _bottom = new(PaintFlags.AntiAlias | PaintFlags.Dither);

    protected override void OnBoundsChange(Rect bounds)
    {
        base.OnBoundsChange(bounds);
        if (bounds.IsEmpty) return;
        float w = bounds.Width(), h = bounds.Height(), x = bounds.Left, y = bounds.Top;
        _base.SetShader(new LinearGradient(x, y, x + w, y + h, Ints(palette.WindowGradient), [0f, 0.55f, 1f], Shader.TileMode.Clamp!));
        _top.SetShader(Glow(palette.AccentGradient[0], palette.Dark ? 0x4A : 0x52, x + w * 0.05f, y, Math.Max(w * 1.05f, h * 0.5f)));
        _bottom.SetShader(Glow(palette.AccentGradient[^1], palette.Dark ? 0x30 : 0x38, x + w, y + h * 1.02f, Math.Max(w * 0.95f, h * 0.42f)));
    }

    /// <summary>Uma mancha que some devagar (a mesma curva do PC), sem degrau visível.</summary>
    private static RadialGradient Glow(uint color, int peak, float x, float y, float radius)
    {
        var colors = new int[Steps + 1];
        var stops = new float[Steps + 1];
        for (var i = 0; i <= Steps; i++)
        {
            var t = i / (float)Steps;
            var smooth = t * t * t * (t * (t * 6 - 15) + 10);
            colors[i] = unchecked((int)(((uint)(peak * (1 - smooth)) << 24) | (color & 0x00FFFFFF)));
            stops[i] = t;
        }
        return new RadialGradient(x, y, Math.Max(1, radius), colors, stops, Shader.TileMode.Clamp!);
    }

    internal static int[] Ints(uint[] colors) => colors.Select(c => unchecked((int)c)).ToArray();

    public override void Draw(Canvas canvas)
    {
        var area = new RectF(Bounds);
        foreach (var paint in new[] { _base, _top, _bottom })
            if (radius > 0) canvas.DrawRoundRect(area, radius, radius, paint); else canvas.DrawRect(area, paint);
    }

    public override void GetOutline(Outline outline) { if (!Bounds.IsEmpty) outline.SetRoundRect(Bounds, radius); }
    public override void SetAlpha(int alpha) { }
    public override void SetColorFilter(ColorFilter? colorFilter) { }
    public override int Opacity => (int)Format.Translucent;
}

/// <summary>Um cartão de vidro: o fundo passa por ele, e o contorno vai da cor do tema até quase nada.</summary>
public sealed class GlassDrawable(uint[] fill, uint[] edge, float[] corners, float stroke) : Drawable
{
    private readonly Android.Graphics.Paint _fill = new(PaintFlags.AntiAlias | PaintFlags.Dither), _edge = new(PaintFlags.AntiAlias);
    private readonly Android.Graphics.Path _shape = new(), _line = new();

    protected override void OnBoundsChange(Rect bounds)
    {
        base.OnBoundsChange(bounds);
        if (bounds.IsEmpty) return;
        var area = new RectF(bounds);
        if (fill.Length == 1) _fill.Color = Kit.C(fill[0]);
        else _fill.SetShader(new LinearGradient(area.Left, area.Top, area.Right, area.Bottom, AuroraDrawable.Ints(fill), null, Shader.TileMode.Clamp!));
        _edge.SetStyle(Android.Graphics.Paint.Style.Stroke);
        _edge.StrokeWidth = stroke;
        _edge.SetShader(new LinearGradient(area.Left, area.Top, area.Right, area.Bottom, AuroraDrawable.Ints(edge), null, Shader.TileMode.Clamp!));
        var radii = corners.Length == 1 ? Enumerable.Repeat(corners[0], 8).ToArray() : corners.SelectMany(c => new[] { c, c }).ToArray();
        _shape.Reset();
        _shape.AddRoundRect(area, radii, Android.Graphics.Path.Direction.Cw!);
        area.Inset(stroke / 2, stroke / 2);
        _line.Reset();
        _line.AddRoundRect(area, radii, Android.Graphics.Path.Direction.Cw!);
    }

    public override void Draw(Canvas canvas)
    {
        canvas.DrawPath(_shape, _fill);
        if (stroke > 0) canvas.DrawPath(_line, _edge);
    }

    public override void GetOutline(Outline outline) { if (!Bounds.IsEmpty) { outline.SetRoundRect(Bounds, corners.Min()); outline.Alpha = 0; } }
    public override void SetAlpha(int alpha) { }
    public override void SetColorFilter(ColorFilter? colorFilter) { }
    public override int Opacity => (int)Format.Translucent;
}

/// <summary>A forma de onda de uma mensagem de voz (as alturas que vieram com ela), com o que já tocou pintado.</summary>
public sealed class WaveView(Context context, byte[] wave, uint played, uint rest) : View(context)
{
    private readonly Android.Graphics.Paint _paint = new(PaintFlags.AntiAlias);
    private float _progress;

    public float Progress { get => _progress; set { _progress = value; Invalidate(); } }

    protected override void OnDraw(Canvas canvas)
    {
        base.OnDraw(canvas);
        if (wave.Length == 0) return;
        float step = Width / (float)wave.Length, thick = Math.Max(2, step * 0.55f);
        _paint.StrokeWidth = thick;
        _paint.StrokeCap = Android.Graphics.Paint.Cap.Round;
        for (var i = 0; i < wave.Length; i++)
        {
            var x = step * (i + 0.5f);
            var half = Math.Max(1, wave[i] / 255f * (Height - thick) / 2);
            _paint.Color = Kit.C(i < _progress * wave.Length ? played : rest);
            canvas.DrawLine(x, Height / 2f - half, x, Height / 2f + half, _paint);
        }
    }
}
