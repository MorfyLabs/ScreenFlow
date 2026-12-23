using ScreenFlow.Core.Protocol;
using ScreenFlow.Mobile;

namespace ScreenFlow.Mobile.Tests;

/// <summary>O que o player do celular tem que ter igual ao do PC: qualidade (tela e câmera), com a atual marcada.</summary>
public class PlayerParityTests
{
    private static RemoteStateMessage Screen(bool adaptive = false) =>
        new(true, true, true, ["720p", "1080p"], [30, 60], [], "1080p", 60, adaptive);

    [Fact]
    public void Screen_quality_lists_resolutions_and_frame_rates_and_marks_the_current_ones()
    {
        var choices = QualityMenu.Choices(Screen());
        Assert.Equal(["720p", "1080p", "30 FPS", "60 FPS", "Automática"], choices.Select(c => c.Label));
        Assert.Equal(["1080p", "60 FPS"], choices.Where(c => c.Current).Select(c => c.Label));
        var fps = choices.Single(c => c.Label == "30 FPS");
        Assert.Equal(("1080p", 30, false), (fps.Resolution, fps.Fps, fps.Adaptive));
    }

    [Fact]
    public void Automatic_is_the_current_choice_when_the_host_adapts()
    {
        var choices = QualityMenu.Choices(Screen(adaptive: true));
        Assert.Equal(["Automática"], choices.Where(c => c.Current).Select(c => c.Label));
        Assert.True(choices[^1].Adaptive);
    }

    [Fact]
    public void Camera_mode_offers_the_combined_formats_like_the_pc()
    {
        var camera = new RemoteStateMessage(true, false, false, [], [], [new("720p", 30), new("1080p", 30), new("1080p", 60)], "1080p", 30, false);
        var choices = QualityMenu.Choices(camera);
        Assert.Equal(["720p · 30 FPS", "1080p · 30 FPS", "1080p · 60 FPS", "Automática"], choices.Select(c => c.Label));
        Assert.Equal(["1080p · 30 FPS"], choices.Where(c => c.Current).Select(c => c.Label));
    }

    [Fact]
    public void Nothing_is_offered_when_the_host_does_not_allow_it()
    {
        Assert.Empty(QualityMenu.Choices(RemoteStateMessage.Disabled));
        Assert.Empty(QualityMenu.Choices(Screen() with { CanChangeQuality = false }));
    }

    [Fact]
    public void Current_quality_text_matches_the_pc_bar()
    {
        Assert.Equal("1080p · 60 FPS fixa", QualityMenu.Describe(Screen()));
        Assert.Equal("1080p · 60 FPS", QualityMenu.Describe(Screen(adaptive: true)));
        Assert.Equal("Qualidade", QualityMenu.Describe(RemoteStateMessage.Disabled));
    }
}
