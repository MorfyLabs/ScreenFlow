using Android.Content;
using Android.Graphics;
using Android.Views;
using Android.Widget;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Ajustar a foto de perfil: arrastar, aproximar com dois dedos e girar antes de usar.</summary>
public sealed class PhotoEditorPage(Bitmap image, double[]? framing, Action<PreparedImage, double[]> done) : Page
{
    private const int OutputSide = 256;
    private readonly PhotoFrame _frame = new(image.Width, image.Height, framing);

    public override string Title => "Ajustar foto";
    protected override Topic Watches => 0;

    public override View Create()
    {
        var column = K.Column();
        column.SetPadding(K.Dp(18), K.Dp(4), K.Dp(18), K.Dp(16));
        var crop = new CropView(Host, image, _frame, K.P.Accent);
        column.AddView(crop, new LinearLayout.LayoutParams(-1, 0, 1));
        var hint = K.Muted("Arraste para posicionar. Use dois dedos para aproximar.", 13);
        hint.Gravity = GravityFlags.Center;
        column.AddView(hint, K.Gap(10));
        column.AddView(K.Button("Girar", () => { _frame.Rotate(); crop.Invalidate(); }, ButtonKind.Secondary), K.Gap(10));
        column.AddView(K.Button("Usar foto", Use, ButtonKind.Primary), K.Gap(10));
        return column;
    }

    private void Use()
    {
        // Desenha com o dobro do tamanho e reduz pela metade: de uma vez só, a redução grande serrilha.
        using var big = Bitmap.CreateBitmap(OutputSide * 2, OutputSide * 2, Bitmap.Config.Argb8888!)!;
        using (var canvas = new Canvas(big))
        using (var paint = new Paint(PaintFlags.FilterBitmap | PaintFlags.AntiAlias))
        {
            canvas.DrawColor(Color.Black);
            canvas.DrawBitmap(image, Place(image, _frame, (float)(OutputSide * 2 / _frame.Side), 0, 0), paint);
        }
        using var small = Bitmap.CreateScaledBitmap(big, OutputSide, OutputSide, true)!;
        if (Content.Encode(small) is { } ready) done(ready, _frame.Save());
        else Host.Toast("Não deu para preparar a foto.");
    }

    /// <summary>A imagem girada, com o quadrado escolhido começando em (x, y) e ampliado por scale.</summary>
    private static Matrix Place(Bitmap image, PhotoFrame frame, float scale, float x, float y)
    {
        var matrix = new Matrix();
        matrix.SetRotate(90 * frame.Turns);
        if (frame.Turns == 1) matrix.PostTranslate(image.Height, 0);
        else if (frame.Turns == 2) matrix.PostTranslate(image.Width, image.Height);
        else if (frame.Turns == 3) matrix.PostTranslate(0, image.Width);
        matrix.PostTranslate((float)-frame.Left, (float)-frame.Top);
        matrix.PostScale(scale, scale);
        matrix.PostTranslate(x, y);
        return matrix;
    }

    /// <summary>A moldura redonda (como a foto aparece), com o resto escurecido.</summary>
    private sealed class CropView : View
    {
        private readonly Bitmap _image;
        private readonly PhotoFrame _frame;
        private readonly Paint _picture = new(PaintFlags.FilterBitmap | PaintFlags.AntiAlias);
        private readonly Paint _shade = new(PaintFlags.AntiAlias) { Color = new Color(0, 0, 0, 170) };
        private readonly Paint _ring = new(PaintFlags.AntiAlias);
        private readonly ScaleGestureDetector _scale;
        private float _x, _y;

        public CropView(Context context, Bitmap image, PhotoFrame frame, uint accent) : base(context)
        {
            _image = image;
            _frame = frame;
            _ring.SetStyle(Paint.Style.Stroke);
            _ring.StrokeWidth = 3 * context.Resources!.DisplayMetrics!.Density;
            _ring.Color = Kit.C(accent);
            _scale = new ScaleGestureDetector(context, new Zoomer(this)) { QuickScaleEnabled = false };
            ContentDescription = "Recorte da foto";
        }

        private float Side => Math.Max(1, Math.Min(Width, Height) - _ring.StrokeWidth * 4);
        private float Left0 => (Width - Side) / 2;
        private float Top0 => (Height - Side) / 2;

        protected override void OnDraw(Canvas canvas)
        {
            base.OnDraw(canvas);
            canvas.Save();
            canvas.ClipRect(0, 0, Width, Height);
            canvas.DrawBitmap(_image, Place(_image, _frame, (float)(Side / _frame.Side), Left0, Top0), _picture);
            using var outside = new Android.Graphics.Path();
            outside.SetFillType(Android.Graphics.Path.FillType.EvenOdd!);
            outside.AddRect(0, 0, Width, Height, Android.Graphics.Path.Direction.Cw!);
            outside.AddCircle(Width / 2f, Height / 2f, Side / 2, Android.Graphics.Path.Direction.Cw!);
            canvas.DrawPath(outside, _shade);
            canvas.DrawCircle(Width / 2f, Height / 2f, Side / 2, _ring);
            canvas.Restore();
        }

        public override bool OnTouchEvent(MotionEvent? e)
        {
            if (e is null) return false;
            _scale.OnTouchEvent(e);
            // Arrasta pelo meio dos dedos: com um ou dois, sem pulo quando um dedo entra ou sai.
            var leaving = e.ActionMasked == MotionEventActions.PointerUp ? e.ActionIndex : -1;
            float x = 0, y = 0;
            var count = 0;
            for (var i = 0; i < e.PointerCount; i++)
            {
                if (i == leaving) continue;
                x += e.GetX(i);
                y += e.GetY(i);
                count++;
            }
            x /= Math.Max(1, count);
            y /= Math.Max(1, count);
            if (e.ActionMasked == MotionEventActions.Move)
            {
                _frame.Drag(x - _x, y - _y, Side);
                Invalidate();
            }
            else if (e.ActionMasked == MotionEventActions.Down) Parent?.RequestDisallowInterceptTouchEvent(true);
            (_x, _y) = (x, y);
            return true;
        }

        private sealed class Zoomer(CropView view) : ScaleGestureDetector.SimpleOnScaleGestureListener
        {
            public override bool OnScale(ScaleGestureDetector detector)
            {
                view._frame.Pinch(detector.ScaleFactor, detector.FocusX - view.Left0, detector.FocusY - view.Top0, view.Side);
                view.Invalidate();
                return true;
            }
        }
    }
}
