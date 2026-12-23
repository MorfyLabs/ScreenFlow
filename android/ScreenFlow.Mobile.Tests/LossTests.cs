using ScreenFlow.Core.Media;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class LossTests
{
    [Fact]
    public void Picture_is_held_until_a_keyframe_even_after_two_close_losses()
    {
        var gate = new KeyframeGate();
        Assert.True(gate.Admit(false, false, 0));
        Assert.False(gate.Admit(false, true, 10_000));
        Assert.False(gate.Admit(false, false, 43_000));
        Assert.False(gate.Admit(false, true, 200_000));
        Assert.True(gate.Admit(true, false, 250_000));
        Assert.True(gate.Admit(false, false, 283_000));
    }

    [Fact]
    public void Picture_does_not_stay_frozen_when_no_keyframe_comes()
    {
        var gate = new KeyframeGate();
        gate.Break(0);
        Assert.False(gate.Admit(false, false, KeyframeGate.LimitUs - 1));
        Assert.True(gate.Admit(false, false, KeyframeGate.LimitUs));
        Assert.True(gate.Admit(false, false, KeyframeGate.LimitUs + 1));
    }

    [Fact]
    public void Weak_network_steps_down_to_480p_and_15_fps_and_comes_back()
    {
        var profile = new StreamTarget(5_000, 30, Resolution.P720);
        var controller = new AdaptiveBitrateController(profile, VideoCodec.H264);
        for (var i = 0; i < 40; i++) controller.Update(new NetworkSample(0.2, 50, 1_000, 15));
        Assert.Equal("480p", controller.Current.Resolution.Label);
        Assert.Equal(15, controller.Current.Fps);
        Assert.InRange(controller.Current.BitrateKbps, 1, 1_100);
        for (var i = 0; i < 2_000; i++) controller.Update(new NetworkSample(0, 50, 0, 0));
        Assert.Equal(profile, controller.Current);
    }
}
