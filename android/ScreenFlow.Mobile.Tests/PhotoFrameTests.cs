using ScreenFlow.Mobile;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class PhotoFrameTests
{
    [Fact]
    public void Starts_with_the_centre_square()
    {
        var frame = new PhotoFrame(400, 200);
        Assert.Equal((100.0, 0.0, 200.0), (frame.Left, frame.Top, frame.Side));
    }

    [Fact]
    public void Dragging_moves_the_image_and_stops_at_the_edges()
    {
        var frame = new PhotoFrame(400, 200);
        frame.Drag(50, 0, 100);   // dedo para a direita: aparece mais da esquerda (50 de 100 = 100 pontos)
        Assert.Equal(0, frame.Left, 6);
        frame.Drag(-1000, 300, 100);
        Assert.Equal((200.0, 0.0), (frame.Left, frame.Top));
    }

    [Fact]
    public void Pinch_keeps_the_point_between_the_fingers()
    {
        var frame = new PhotoFrame(1000, 1000);
        frame.Pinch(2, 25, 75, 100);
        Assert.Equal(2, frame.Zoom);
        Assert.Equal(250, frame.Left + 25 * frame.Side / 100, 6);
        Assert.Equal(750, frame.Top + 75 * frame.Side / 100, 6);
        frame.Pinch(100, 50, 50, 100);
        Assert.Equal(PhotoFrame.MaxZoom, frame.Zoom);
        frame.Pinch(0.001, 50, 50, 100);
        Assert.Equal((1.0, 0.0, 0.0), (frame.Zoom, frame.Left, frame.Top));
    }

    [Fact]
    public void Rotating_keeps_what_was_in_the_middle_and_four_turns_come_back()
    {
        var frame = new PhotoFrame(400, 200);
        frame.Drag(-25, 0, 100);
        var (x, y) = (frame.CenterX, frame.CenterY);
        frame.Rotate();
        Assert.Equal((200, 400), (frame.Width, frame.Height));
        Assert.Equal((200 - y, x), (frame.CenterX, frame.CenterY));
        frame.Rotate(); frame.Rotate(); frame.Rotate();
        Assert.Equal((0, x, y), (frame.Turns, frame.CenterX, frame.CenterY));
    }

    [Fact]
    public void A_saved_framing_opens_the_same_way_and_bad_values_are_ignored()
    {
        var frame = new PhotoFrame(800, 600);
        frame.Rotate();
        frame.Pinch(3, 10, 20, 100);
        var again = new PhotoFrame(800, 600, frame.Save());
        Assert.Equal((frame.Turns, frame.Zoom), (again.Turns, again.Zoom));
        Assert.Equal(frame.Left, again.Left, 6);
        Assert.Equal(frame.Top, again.Top, 6);
        Assert.Equal(1, new PhotoFrame(800, 600, [double.NaN, 0, 0, 1]).Zoom);
        Assert.Equal(1, new PhotoFrame(800, 600, [1, 2]).Zoom);
    }
}
