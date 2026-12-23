using ScreenFlow.Core.Protocol;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class InternetPacingTests
{
    // Mb/s necessários logo depois de um quadro entrar na fila, num ritmo base de 30 Mb/s.
    private static double Rate(TimeSpan spread, int packets)
    {
        var queue = new PacedQueue<int>(SendPacing.RateBytesPerSecond(7.5), TimeSpan.Zero) { Spread = spread };
        queue.EnqueueBurst(Enumerable.Range(0, packets).Select(i => (i, 1_250)), TimeSpan.Zero);
        return queue.RequiredRate(TimeSpan.Zero) * 8 / 1_000_000;
    }

    [Fact]
    public void Only_the_keyframe_is_spread_out_over_the_internet()
    {
        Assert.Equal(40, Rate(TimeSpan.Zero, 200), 1);            // na rede de casa: 250 KB em 50 ms
        Assert.Equal(20, Rate(SendPacing.LargeFrameDelay, 200), 1); // pela internet: em 100 ms
        Assert.Equal(Rate(TimeSpan.Zero, 24), Rate(SendPacing.LargeFrameDelay, 24), 3); // quadro comum: igual, sem atraso
    }
}
