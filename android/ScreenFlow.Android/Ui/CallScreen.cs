using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Phone.Ui;

/// <summary>A tela de chamada, por cima do resto.</summary>
public sealed class CallScreen
{
    private readonly MainActivity _host;
    private readonly Action _minimize;
    private readonly LinearLayout _column;
    private readonly Android.OS.Handler _clock = new(Android.OS.Looper.MainLooper!);
    private bool _ticking;

    public CallScreen(MainActivity host, Action minimize)
    {
        _host = host;
        _minimize = minimize;
        var k = host.Kit;
        _column = k.Column(28);
        _column.SetGravity(GravityFlags.Center);
        _column.Background = new AuroraDrawable(k.P);
        _column.Clickable = true;
    }

    public View View => _column;

    public void Update()
    {
        var core = ScreenFlowApp.Instance.Core;
        if (core.Calls.Current is not { } call) return;
        var k = _host.Kit;
        _column.RemoveAllViews();
        var avatar = core.Direct.Contacts.FirstOrDefault(c => c.Id == call.Peer)?.Avatar is { } id ? core.Blobs.Get(id) : null;
        LinearLayout Centered(View view)
        {
            var row = k.Column();
            row.SetGravity(GravityFlags.CenterHorizontal);
            if (view is TextView text) text.Gravity = GravityFlags.Center;
            row.AddView(view);
            return row;
        }
        _column.AddView(Centered(k.Avatar(call.PeerName, avatar, 136)), Kit.Fill());
        _column.AddView(Centered(k.Title(call.Title ?? call.PeerName)), k.Gap(18));
        _column.AddView(Centered(k.Muted(core.Calls.StateText(call), 15)), k.Gap(6));
        View Round(int icon, string text, Action action, uint color, Android.Graphics.Drawables.Drawable back)
        {
            var item = k.Column();
            item.SetGravity(GravityFlags.CenterHorizontal);
            var button = k.IconButton(icon, text, action, color, size: 68);
            button.SetPadding(k.Dp(21), k.Dp(21), k.Dp(21), k.Dp(21));
            button.Background = back;
            k.Press(button);
            item.AddView(button);
            var label = k.Muted(text, 12.5);
            label.Gravity = GravityFlags.Center;
            item.AddView(label, k.Gap(9));
            return item;
        }
        var red = k.Gradient([0xFFE23B5B, 0xFFC2264A], 34);
        if (core.Calls.IsRinging)
            _column.AddView(k.Even(Round(Resource.Drawable.ic_call_end, "Recusar", () => core.Calls.Decline(), 0xFFFFFFFF, red),
                Round(Resource.Drawable.ic_call, "Atender", () => _ = _host.AnswerCallAsync(), 0xFFFFFFFF, k.Gradient([0xFF17A673, 0xFF0E8A63], 34))), k.Gap(64));
        else
            _column.AddView(k.Even(
                Round(core.Muted ? Resource.Drawable.ic_mic_off : Resource.Drawable.ic_mic, core.Muted ? "Ativar microfone" : "Silenciar", () => { core.SetMuted(!core.Muted); Update(); },
                    core.Muted ? k.P.OnAccent : k.P.Text, core.Muted ? k.Gradient(k.P.AccentGradient, 34) : k.Glass(34)),
                Round(Resource.Drawable.ic_call_end, "Desligar", () => core.Calls.Hangup(), 0xFFFFFFFF, red),
                Round(Resource.Drawable.ic_volume, "Alto-falante", ToggleSpeaker, k.P.Text, k.Glass(34))), k.Gap(64));
        _column.AddView(k.Button("Voltar ao app", _minimize, ButtonKind.Ghost), k.Gap(28));
        if (_ticking) return;
        _ticking = true;
        _clock.PostDelayed(() => { _ticking = false; if (_column.IsAttachedToWindow) Update(); }, 1000);
    }

    private void ToggleSpeaker()
    {
        var audio = (Android.Media.AudioManager)_host.GetSystemService(Android.Content.Context.AudioService)!;
#pragma warning disable CA1422
        var on = !audio.SpeakerphoneOn;
        audio.Mode = Android.Media.Mode.InCommunication;
        audio.SpeakerphoneOn = on;
#pragma warning restore CA1422
        _host.Toast(on ? "Alto-falante ligado" : "Alto-falante desligado");
    }
}
