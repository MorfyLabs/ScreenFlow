using Android.Content;
using Android.Graphics;
using Android.Graphics.Drawables;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Settings;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

public enum Ticks { None, Waiting, Sent, Delivered }

/// <summary>O balão da mensagem, com o rabinho no canto de cima da primeira de cada sequência.</summary>
public sealed class BubbleDrawable(uint[] fill, uint[] edge, bool mine, bool tail, float radius, float side, float stroke) : Drawable
{
    private readonly Android.Graphics.Paint _fill = new(PaintFlags.AntiAlias | PaintFlags.Dither), _edge = new(PaintFlags.AntiAlias);
    private readonly Android.Graphics.Path _shape = new();

    protected override void OnBoundsChange(Rect bounds)
    {
        base.OnBoundsChange(bounds);
        if (bounds.IsEmpty) return;
        float left = bounds.Left + (mine ? 0 : side) + stroke / 2, right = bounds.Right - (mine ? side : 0) - stroke / 2, top = bounds.Top + stroke / 2, bottom = bounds.Bottom - stroke / 2;
        var body = new Android.Graphics.Path();
        body.AddRoundRect(new RectF(left, top, right, bottom), radius, radius, Android.Graphics.Path.Direction.Cw!);
        if (tail)
        {
            var beak = new Android.Graphics.Path();
            var x = mine ? right : left;
            var way = mine ? 1 : -1;
            beak.MoveTo(x - way * radius * 1.2f, top);
            beak.LineTo(x + way * side * 0.45f, top);
            beak.QuadTo(x + way * side * 0.85f, top + side * 0.05f, x + way * side * 0.6f, top + side * 0.45f);
            beak.QuadTo(x + way * side * 0.15f, top + side * 0.85f, x, top + side * 1.4f);
            beak.LineTo(x - way * radius * 1.2f, top + side * 1.4f);
            beak.Close();
            body.InvokeOp(beak, Android.Graphics.Path.Op.Union!);
        }
        _shape.Set(body);
        if (fill.Length == 1) _fill.Color = Kit.C(fill[0]);
        else _fill.SetShader(new LinearGradient(left, top, right, bottom, AuroraDrawable.Ints(fill), null, Shader.TileMode.Clamp!));
        _edge.SetStyle(Android.Graphics.Paint.Style.Stroke);
        _edge.StrokeWidth = stroke;
        _edge.SetShader(new LinearGradient(left, top, right, bottom, AuroraDrawable.Ints(edge), null, Shader.TileMode.Clamp!));
    }

    public override void Draw(Canvas canvas)
    {
        canvas.DrawPath(_shape, _fill);
        if (stroke > 0) canvas.DrawPath(_shape, _edge);
    }

    public override void SetAlpha(int alpha) { }
    public override void SetColorFilter(ColorFilter? colorFilter) { }
    public override int Opacity => (int)Format.Translucent;
}

/// <summary>O reloginho (esperando), um risco (saiu) ou dois (chegou no aparelho da pessoa).</summary>
public sealed class TicksDrawable(Ticks state, uint color, float unit) : Drawable
{
    private readonly Android.Graphics.Paint _paint = new(PaintFlags.AntiAlias);
    public override int IntrinsicWidth => (int)Math.Round((state == Ticks.Delivered ? 17 : 12) * unit);
    public override int IntrinsicHeight => (int)Math.Round(11 * unit);

    public override void Draw(Canvas canvas)
    {
        _paint.SetStyle(Android.Graphics.Paint.Style.Stroke);
        _paint.StrokeWidth = 1.5f * unit;
        _paint.StrokeCap = Android.Graphics.Paint.Cap.Round;
        _paint.StrokeJoin = Android.Graphics.Paint.Join.Round;
        _paint.Color = Kit.C(color);
        float x = Bounds.Left, y = Bounds.Top;
        void Line(params float[] p)
        {
            var path = new Android.Graphics.Path();
            path.MoveTo(x + p[0] * unit, y + p[1] * unit);
            for (var i = 2; i < p.Length; i += 2) path.LineTo(x + p[i] * unit, y + p[i + 1] * unit);
            canvas.DrawPath(path, _paint);
        }
        if (state == Ticks.Waiting)
        {
            _paint.StrokeWidth = 1.2f * unit;
            canvas.DrawCircle(x + 6 * unit, y + 5.5f * unit, 4.4f * unit, _paint);
            Line(6, 3.2f, 6, 5.7f, 7.8f, 6.6f);
            return;
        }
        Line(1, 6, 4, 9, 10.5f, 2);
        if (state == Ticks.Delivered) Line(8, 8.4f, 8.8f, 9, 15.5f, 2);
    }

    public override void SetAlpha(int alpha) { }
    public override void SetColorFilter(ColorFilter? colorFilter) { }
    public override int Opacity => (int)Format.Translucent;
}

/// <summary>O papel de parede da conversa: desenhos do ScreenFlow bem fraquinhos, na cor do tema.</summary>
public sealed class WallpaperDrawable : Drawable
{
    private static readonly int[] Icons =
    [
        Resource.Drawable.ic_chat, Resource.Drawable.ic_music, Resource.Drawable.ic_star, Resource.Drawable.ic_headset, Resource.Drawable.ic_screen, Resource.Drawable.ic_mic,
        Resource.Drawable.ic_mouse, Resource.Drawable.ic_send, Resource.Drawable.ic_moon, Resource.Drawable.ic_photo, Resource.Drawable.ic_link, Resource.Drawable.ic_emoji,
        Resource.Drawable.ic_play, Resource.Drawable.ic_network, Resource.Drawable.ic_file, Resource.Drawable.ic_computer,
    ];
    private readonly Android.Graphics.Paint _paint = new(PaintFlags.FilterBitmap);

    public WallpaperDrawable(Kit kit)
    {
        int cell = kit.Dp(58), size = cell * 4;
        var tile = Bitmap.CreateBitmap(size, size, Bitmap.Config.Argb8888!)!;
        using var canvas = new Canvas(tile);
        for (var i = 0; i < 16; i++)
        {
            var icon = kit.Context.GetDrawable(Icons[i])!.Mutate()!;
            icon.SetTint(Kit.C(ColorThemes.WithAlpha(kit.P.AccentText, kit.P.Dark ? (byte)0x10 : (byte)0x16)));
            var half = kit.Dp(10 + i * 7 % 4);
            canvas.Save();
            canvas.Translate((i % 4 + 0.5f) * cell + kit.Dp(i * 5 % 11 - 5), (i / 4 + 0.5f) * cell + kit.Dp(i * 3 % 13 - 6));
            canvas.Rotate(i * 47 % 60 - 30);
            icon.SetBounds(-half, -half, half, half);
            icon.Draw(canvas);
            canvas.Restore();
        }
        _paint.SetShader(new BitmapShader(tile, Shader.TileMode.Repeat!, Shader.TileMode.Repeat!));
    }

    public override void Draw(Canvas canvas) => canvas.DrawRect(Bounds, _paint);
    public override void SetAlpha(int alpha) { }
    public override void SetColorFilter(ColorFilter? colorFilter) { }
    public override int Opacity => (int)Format.Translucent;
}

/// <summary>A linha de uma mensagem: arrastar para a direita responde, segurar seleciona, tocar marca (com a seleção aberta).</summary>
public sealed class SwipeRow : FrameLayout
{
    private readonly int _slop, _limit;
    private readonly Action? _reply;
    private readonly Action _hold;
    private readonly Func<bool> _tap;
    private readonly ImageView _arrow;
    private readonly GestureDetector _gestures;
    private float _x, _y;
    private bool _dragging, _armed, _held;

    public SwipeRow(Kit kit, Action? reply, Action hold, Func<bool> tap) : base(kit.Context)
    {
        _slop = ViewConfiguration.Get(kit.Context)!.ScaledTouchSlop;
        _limit = kit.Dp(64);
        (_reply, _hold, _tap) = (reply, hold, tap);
        _arrow = kit.Icon(Resource.Drawable.ic_reply, kit.P.OnAccent, 18);
        _arrow.SetPadding(kit.Dp(7), kit.Dp(7), kit.Dp(7), kit.Dp(7));
        _arrow.Background = kit.Gradient(kit.P.AccentGradient, 16);
        _arrow.Alpha = 0;
        AddView(_arrow, new LayoutParams(kit.Dp(32), kit.Dp(32), GravityFlags.CenterVertical | GravityFlags.Start) { LeftMargin = kit.Dp(10) });
        _gestures = new GestureDetector(kit.Context, new Holding(this));
    }

    public View? Body { get; set; }
    /// <summary>Com mensagens selecionadas, qualquer toque marca ou desmarca.</summary>
    public Func<bool> Selecting { get; set; } = () => false;

    // Segurar vale em qualquer parte do balão, mesmo em cima de um botão ou de uma foto.
    public override bool DispatchTouchEvent(MotionEvent? e)
    {
        if (e is null) return false;
        if (e.ActionMasked == MotionEventActions.Down) _held = false;
        _gestures.OnTouchEvent(e);
        if (!_held) return base.DispatchTouchEvent(e);
        if (e.ActionMasked is MotionEventActions.Up or MotionEventActions.Cancel) _held = false;
        return true;
    }

    public override bool OnInterceptTouchEvent(MotionEvent? e)
    {
        if (e is null) return false;
        switch (e.ActionMasked)
        {
            case MotionEventActions.Down: (_x, _y, _dragging, _armed) = (e.GetX(), e.GetY(), false, false); return Selecting();
            case MotionEventActions.Move: return Drag(e);
            default: return false;
        }
    }

    public override bool OnTouchEvent(MotionEvent? e)
    {
        if (e is null) return false;
        switch (e.ActionMasked)
        {
            case MotionEventActions.Down: return true;
            case MotionEventActions.Move:
                if (!Drag(e) || Body is null) return true;
                var x = Math.Clamp(e.GetX() - _x - _slop, 0, _limit * 1.25f);
                Body.TranslationX = x;
                _arrow.Alpha = Math.Min(1, x / _limit);
                _arrow.ScaleX = _arrow.ScaleY = 0.6f + 0.4f * Math.Min(1, x / _limit);
                if (x >= _limit != _armed) { _armed = !_armed; if (_armed) PerformHapticFeedback(FeedbackConstants.KeyboardTap); }
                return true;
            case MotionEventActions.Up:
                if (!_dragging) _tap();
                else if (_armed) _reply?.Invoke();
                Settle();
                return true;
            case MotionEventActions.Cancel: Settle(); return true;
            default: return true;
        }
    }

    private bool Drag(MotionEvent e)
    {
        if (_dragging) return true;
        var (dx, dy) = (e.GetX() - _x, Math.Abs(e.GetY() - _y));
        if (_reply is null || dx < _slop || dx < dy * 1.6f) return false;
        _dragging = true;
        Parent?.RequestDisallowInterceptTouchEvent(true);
        return true;
    }

    private void Settle()
    {
        _dragging = _armed = false;
        Body?.Animate()!.TranslationX(0)!.SetDuration(160)!.Start();
        _arrow.Animate()!.Alpha(0)!.SetDuration(120)!.Start();
    }

    private void Hold()
    {
        if (_dragging) return;
        _held = true;
        // O que estava sendo apertado por baixo não dispara ao soltar.
        var cancel = MotionEvent.Obtain(0, 0, MotionEventActions.Cancel, 0, 0, 0)!;
        base.DispatchTouchEvent(cancel);
        cancel.Recycle();
        PerformHapticFeedback(FeedbackConstants.LongPress);
        _hold();
    }

    private sealed class Holding(SwipeRow row) : GestureDetector.SimpleOnGestureListener
    {
        public override void OnLongPress(MotionEvent e) => row.Hold();
    }
}

/// <summary>Os emojis do PC, por grupo.</summary>
public static class Emojis
{
    private static List<(string Name, string[] Items)>? _groups;

    public static List<(string Name, string[] Items)> Groups(Context context)
    {
        if (_groups is not null) return _groups;
        var groups = new List<(string, string[])>();
        var name = "";
        var items = new List<string>();
        void Close() { if (items.Count > 0) groups.Add((name, items.ToArray())); items = []; }
        using var reader = new StreamReader(context.Assets!.Open("emoji.txt"));
        var paint = new Android.Graphics.Paint();
        while (reader.ReadLine() is { } line)
        {
            var tab = line.IndexOf('\t');
            if (tab > 0) { if (paint.HasGlyph(line[..tab])) items.Add(line[..tab]); }
            else if (line.StartsWith('#') && !line.StartsWith("# ")) { Close(); name = line[1..]; }
        }
        Close();
        return _groups = groups;
    }

    /// <summary>A grade: só cria o que aparece na tela.</summary>
    public sealed class Grid(Kit kit, string[] items) : BaseAdapter
    {
        public override int Count => items.Length;
        public override Java.Lang.Object GetItem(int position) => items[position]!;
        public override long GetItemId(int position) => position;
        public override View GetView(int position, View? convertView, ViewGroup? parent)
        {
            var text = convertView as TextView ?? kit.Text("", 26);
            text.Gravity = GravityFlags.Center;
            text.LayoutParameters = new AbsListView.LayoutParams(-1, kit.Dp(46));
            text.Text = items[position];
            return text;
        }
    }
}
