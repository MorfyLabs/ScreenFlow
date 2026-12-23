using ScreenFlow.Infrastructure.Session;

namespace ScreenFlow.Mobile.Tests;

/// <summary>A tela preta carregando virou um aviso de onde o vídeo parou (as mesmas etapas do player do PC).</summary>
public class VideoStallTests
{
    private const long S = 1_000_000;

    [Fact]
    public void Nothing_is_reported_during_the_first_seconds()
    {
        var watch = new VideoStallWatch(10 * S);
        Assert.Null(watch.Evaluate(13 * S, videoEnabled: true));
        Assert.Equal(VideoStall.NoPackets, watch.Evaluate(14 * S, videoEnabled: true));
    }

    [Fact]
    public void Nothing_arrives_means_the_network_is_not_delivering()
    {
        var watch = new VideoStallWatch(0);
        Assert.Equal(VideoStall.NoPackets, watch.Evaluate(6 * S, true));
    }

    [Fact]
    public void Audio_arrives_but_video_does_not()
    {
        var watch = new VideoStallWatch(0);
        for (var t = S; t <= 6 * S; t += S) watch.NotePacket(t);
        Assert.Equal(VideoStall.NoVideo, watch.Evaluate(6 * S, true));
    }

    [Fact]
    public void Video_packets_arrive_but_no_frame_closes()
    {
        var watch = new VideoStallWatch(0);
        for (var t = S; t <= 6 * S; t += S) { watch.NotePacket(t); watch.NoteVideoPacket(t); }
        Assert.Equal(VideoStall.Incomplete, watch.Evaluate(6 * S, true));
    }

    [Fact]
    public void Frames_close_but_the_decoder_shows_nothing()
    {
        var watch = new VideoStallWatch(0);
        for (var t = S; t <= 6 * S; t += S) { watch.NotePacket(t); watch.NoteVideoPacket(t); watch.NoteFrame(t); }
        Assert.Equal(VideoStall.NoImage, watch.Evaluate(6 * S, true));
    }

    [Fact]
    public void A_picture_on_screen_clears_the_warning_and_audio_only_never_warns()
    {
        var watch = new VideoStallWatch(0);
        Assert.NotNull(watch.Evaluate(6 * S, true));
        watch.NoteImage(6 * S);
        Assert.Null(watch.Evaluate(7 * S, true));
        Assert.Equal(VideoStall.NoPackets, watch.Evaluate(11 * S, true)); // parou de novo
        Assert.Null(new VideoStallWatch(0).Evaluate(60 * S, videoEnabled: false)); // só áudio
    }

    [Fact]
    public void Every_stage_has_an_explanation()
    {
        foreach (var stall in Enum.GetValues<VideoStall>())
            Assert.False(string.IsNullOrWhiteSpace(VideoStallWatch.Explanation(stall)));
    }
}
