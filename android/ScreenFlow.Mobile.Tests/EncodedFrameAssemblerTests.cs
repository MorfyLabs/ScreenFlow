using ScreenFlow.Infrastructure.Media;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class EncodedFrameAssemblerTests
{
    [Fact]
    public void Joins_the_pieces_of_a_frame_and_prepends_the_config_to_keyframes()
    {
        var frames = new EncodedFrameAssembler();
        Assert.Null(frames.Add([9, 9], keyframe: false, config: true, partial: false));
        Assert.Null(frames.Add([1, 2], keyframe: true, config: false, partial: true));
        var key = frames.Add([3], keyframe: false, config: false, partial: false)!.Value;
        Assert.True(key.Keyframe);
        Assert.Equal([9, 9, 1, 2, 3], key.Data);
        var delta = frames.Add([4, 5], keyframe: false, config: false, partial: false)!.Value;
        Assert.False(delta.Keyframe);
        Assert.Equal([4, 5], delta.Data);
    }

    [Fact]
    public void Does_not_repeat_a_config_the_encoder_already_included()
    {
        var frames = new EncodedFrameAssembler();
        frames.Add([9, 9], false, true, false);
        Assert.Equal([9, 9, 1], frames.Add([9, 9, 1], true, false, false)!.Value.Data);
        Assert.Null(frames.Add([], false, false, false));
    }

    [Theory]
    [InlineData(1280, 720, 1080, 2400)]
    [InlineData(1920, 1080, 1080, 2400)]
    [InlineData(854, 480, 1220, 2712)]
    public void Encoder_sizes_are_multiples_of_16(int width, int height, int sourceWidth, int sourceHeight)
    {
        var size = ScreenFlow.Infrastructure.Session.HostSession.FitOutput(new ScreenFlow.Core.Media.Resolution("t", width, height), sourceWidth, sourceHeight);
        Assert.Equal(0, size.Width % 16);
        Assert.Equal(0, size.Height % 16);
        Assert.True(size.Width * size.Height <= width * height);
    }
}
