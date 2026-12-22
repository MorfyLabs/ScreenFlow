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
        _column.Background = k.Gradient(k.P.WindowGradient, 0);
        _column.Clickable = true;
    }

    public View View => _column;

    public void Update()
    {
        var core = ScreenFlowApp.Instance.Core;
        if (core.Calls.Current is not { } call) return;
        var k = _host.Kit;
        _column.RemoveAllViews();
        LinearLayout Centered(View view)
        {
            var row = k.Column();
            row.SetGravity(GravityFlags.CenterHorizontal);
            row.AddView(view);
            return row;
        }
        _column.AddView(Centered(k.Avatar(call.PeerName, null, 112, k.P.PartyGradient)), Kit.Fill());
        _column.AddView(Centered(k.Title(call.Title ?? call.PeerName)), k.Gap(18));
        _column.AddView(Centered(k.Muted(core.Calls.StateText(call), 15)), k.Gap(6));
        if (core.Calls.IsRinging)
        {
            _column.AddView(k.Even(
                k.Button("Recusar", () => core.Calls.Decline(), ButtonKind.Danger, Resource.Drawable.ic_call_end),
                k.Button("Atender", () => _ = _host.AnswerCallAsync(), ButtonKind.Primary, Resource.Drawable.ic_call)), k.Gap(48));
        }
        else
        {
            _column.AddView(k.Even(
                k.Button(core.Muted ? "Ativar microfone" : "Silenciar", () => { core.SetMuted(!core.Muted); Update(); }, ButtonKind.Secondary, core.Muted ? Resource.Drawable.ic_mic_off : Resource.Drawable.ic_mic),
                k.Button("Alto-falante", ToggleSpeaker, ButtonKind.Secondary, Resource.Drawable.ic_volume)), k.Gap(48));
            _column.AddView(k.Button("Desligar", () => core.Calls.Hangup(), ButtonKind.Danger, Resource.Drawable.ic_call_end), k.Gap(12));
        }
        _column.AddView(k.Button("Voltar ao app", _minimize, ButtonKind.Ghost), k.Gap(10));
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
