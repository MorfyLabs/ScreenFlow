using Android.AccessibilityServices;
using Android.App;
using Android.Content;
using Android.OS;
using Android.Runtime;
using Android.Views;
using Android.Views.Accessibility;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Infrastructure.Media;

namespace ScreenFlow.Phone;

/// <summary>Toques de quem controla: traduz mouse e teclado e entrega ao serviço de acessibilidade.</summary>
public sealed class PhoneTouch : IRemoteTouch
{
    private readonly TouchTranslator _translator = new(() => SystemClock.ElapsedRealtime());

    public void Apply(IReadOnlyList<RemoteInputEvent> events, int videoWidth, int videoHeight)
    {
        if (RemoteTouchService.Instance is not { } service) return;
        var (width, height) = service.ScreenSize();
        List<TouchAction> actions;
        lock (_translator) actions = _translator.Translate(events, videoWidth, videoHeight, width, height);
        if (actions.Count > 0) service.Run(actions);
    }

    public void Reset()
    {
        lock (_translator) _translator.Reset();
        RemoteTouchService.Instance?.Clear();
    }
}

/// <summary>
/// A permissão de Acessibilidade que o Android exige para um app tocar na tela. A pessoa liga nos ajustes do sistema;
/// o serviço só age enquanto ela permitiu o controle a alguém.
/// </summary>
[Service(Name = "com.morfy3d.screenflow.RemoteTouchService", Exported = true, Label = "ScreenFlow: controlar o celular pelo PC",
    Permission = "android.permission.BIND_ACCESSIBILITY_SERVICE")]
[IntentFilter(["android.accessibilityservice.AccessibilityService"])]
[MetaData("android.accessibilityservice", Resource = "@xml/remote_touch")]
public sealed class RemoteTouchService : AccessibilityService
{
    private const int MaxQueued = 32;
    private readonly Handler _main = new(Looper.MainLooper!);
    private readonly Queue<TouchAction> _queue = new();
    private bool _busy;

    public static RemoteTouchService? Instance { get; private set; }

    /// <summary>Os ajustes onde a pessoa liga o serviço.</summary>
    public static void OpenSettings(Context context)
        => context.StartActivity(new Intent(Android.Provider.Settings.ActionAccessibilitySettings).AddFlags(ActivityFlags.NewTask));

    protected override void OnServiceConnected()
    {
        base.OnServiceConnected();
        Instance = this;
    }

    public override bool OnUnbind(Intent? intent)
    {
        Instance = null;
        return base.OnUnbind(intent);
    }

    public override void OnDestroy()
    {
        Instance = null;
        base.OnDestroy();
    }

    public override void OnAccessibilityEvent(AccessibilityEvent? e) { }

    public override void OnInterrupt() { }

    /// <summary>A tela inteira, já virada como está agora.</summary>
    public (int Width, int Height) ScreenSize()
    {
        var manager = GetSystemService(WindowService)!.JavaCast<IWindowManager>()!;
        if (OperatingSystem.IsAndroidVersionAtLeast(30))
        {
            var bounds = manager.MaximumWindowMetrics.Bounds;
            return (bounds.Width(), bounds.Height());
        }
        var metrics = new Android.Util.DisplayMetrics();
#pragma warning disable CA1422
        manager.DefaultDisplay!.GetRealMetrics(metrics);
#pragma warning restore CA1422
        return (metrics.WidthPixels, metrics.HeightPixels);
    }

    public void Run(IReadOnlyList<TouchAction> actions) => _main.Post(() =>
    {
        foreach (var action in actions)
        {
            // Rolagens não se acumulam: uma esperando basta, senão a tela continua rolando depois que a pessoa parou.
            var waitingScroll = action is TouchAction.Stroke { Scroll: true } && _queue.Any(q => q is TouchAction.Stroke { Scroll: true });
            if (!waitingScroll && _queue.Count < MaxQueued) _queue.Enqueue(action);
        }
        Next();
    });

    public void Clear() => _main.Post(_queue.Clear);

    /// <summary>Um de cada vez: um gesto novo cancelaria o que está no meio.</summary>
    private void Next()
    {
        while (!_busy && _queue.TryDequeue(out var action))
        {
            try { Do(action); }
            catch (Exception exception) { _busy = false; Log.Warn($"Controle do celular: {exception.Message}"); }
        }
    }

    private void Do(TouchAction action)
    {
        switch (action)
        {
            case TouchAction.Stroke stroke:
                var path = new Android.Graphics.Path();
                path.MoveTo(stroke.Points[0].X, stroke.Points[0].Y);
                foreach (var (x, y) in stroke.Points.Skip(1)) path.LineTo(x, y);
                if (stroke.Points.Count == 1) path.LineTo(stroke.Points[0].X + 1, stroke.Points[0].Y);
                var gesture = new GestureDescription.Builder().AddStroke(new GestureDescription.StrokeDescription(path, 0, stroke.DurationMs))!.Build()!;
                _busy = DispatchGesture(gesture, new Done(this), null);
                break;
            case TouchAction.Back: PerformGlobalAction(GlobalAction.Back); break;
            case TouchAction.Home: PerformGlobalAction(GlobalAction.Home); break;
            case TouchAction.Recents: PerformGlobalAction(GlobalAction.Recents); break;
            case TouchAction.Type type: Edit((text, start, end) => (text[..start] + type.Text + text[end..], start + type.Text.Length)); break;
            case TouchAction.Erase erase:
                Edit((text, start, end) =>
                {
                    if (start != end) return (text[..start] + text[end..], start);
                    if (erase.Forward) return (start < text.Length ? text.Remove(start, 1) : text, start);
                    return start > 0 ? (text.Remove(start - 1, 1), start - 1) : (text, 0);
                });
                break;
            case TouchAction.Enter: PressEnter(); break;
        }
    }

    private AccessibilityNodeInfo? Field()
    {
        var node = RootInActiveWindow?.FindFocus(NodeFocus.Input);
        if (node is null) return null;
        node.Refresh();
        return node.Editable ? node : null;
    }

    /// <summary>Muda o texto do campo com o cursor. O Android só deixa trocar o texto inteiro.</summary>
    private void Edit(Func<string, int, int, (string Text, int Cursor)> change)
    {
        if (Field() is not { } node) return;
        var text = node.ShowingHintText ? "" : node.Text ?? "";
        var start = node.TextSelectionStart is var s && s >= 0 && s <= text.Length ? s : text.Length;
        var end = node.TextSelectionEnd is var t && t >= start && t <= text.Length ? t : start;
        var (next, cursor) = change(text, start, end);
        var arguments = new Bundle();
        arguments.PutCharSequence(AccessibilityNodeInfo.ActionArgumentSetTextCharsequence, next);
        if (!node.PerformAction(Android.Views.Accessibility.Action.SetText, arguments)) return;
        var selection = new Bundle();
        selection.PutInt(AccessibilityNodeInfo.ActionArgumentSelectionStartInt, cursor);
        selection.PutInt(AccessibilityNodeInfo.ActionArgumentSelectionEndInt, cursor);
        node.PerformAction(Android.Views.Accessibility.Action.SetSelection, selection);
    }

    private void PressEnter()
    {
        if (Field() is not { } node) return;
        if (node.MultiLine || !OperatingSystem.IsAndroidVersionAtLeast(30)) Edit((text, start, end) => (text[..start] + "\n" + text[end..], start + 1));
        else node.PerformAction((Android.Views.Accessibility.Action)AccessibilityNodeInfo.AccessibilityAction.ActionImeEnter.Id);
    }

    private sealed class Done(RemoteTouchService service) : GestureResultCallback
    {
        public override void OnCompleted(GestureDescription? gestureDescription) => Finish();
        public override void OnCancelled(GestureDescription? gestureDescription) => Finish();

        private void Finish()
        {
            service._busy = false;
            service.Next();
        }
    }
}
