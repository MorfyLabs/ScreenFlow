using ScreenFlow.Mobile;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class LiveNoticeTests
{
    [Fact]
    public void Shows_a_button_only_for_the_sources_being_captured()
    {
        var notice = LiveNotice.Describe(false, 0, "tela", micMuted: null, appSoundMuted: null);
        Assert.Equal([LiveAction.Pause, LiveAction.Stop], notice.Buttons.Select(b => b.Action));
        var full = LiveNotice.Describe(false, 2, "tela e áudio", micMuted: true, appSoundMuted: false);
        Assert.Equal([LiveAction.Pause, LiveAction.Microphone, LiveAction.AppSound, LiveAction.Stop], full.Buttons.Select(b => b.Action));
        Assert.Equal("2 assistindo · tela e áudio", full.Text);
        Assert.Equal(("Mic mudo", true), (full.Buttons[1].Label, full.Buttons[1].Off));
        Assert.Equal(("Som", false), (full.Buttons[2].Label, full.Buttons[2].Off));
    }

    [Fact]
    public void The_signature_changes_with_what_is_visible()
    {
        var live = LiveNotice.Describe(false, 1, "tela", false, false);
        Assert.Equal(live.Signature, LiveNotice.Describe(false, 1, "tela", false, false).Signature);
        Assert.NotEqual(live.Signature, LiveNotice.Describe(true, 1, "tela", false, false).Signature);
        Assert.NotEqual(live.Signature, LiveNotice.Describe(false, 2, "tela", false, false).Signature);
        Assert.NotEqual(live.Signature, LiveNotice.Describe(false, 1, "tela", true, false).Signature);
    }
}
