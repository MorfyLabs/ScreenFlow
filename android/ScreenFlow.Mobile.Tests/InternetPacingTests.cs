using ScreenFlow.Core.Protocol;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class InternetPacingTests
{
    [Fact]
    public void A_keyframe_goes_out_more_slowly_over_the_internet()
    {
        double Rate(TimeSpan delay, double bytesPerSecond)
        {
            var queue = new PacedQueue<int>(bytesPerSecond, TimeSpan.Zero) { QueueDelay = delay };
            queue.EnqueueBurst(Enumerable.Range(0, 200).Select(i => (i, 1_250)), TimeSpan.Zero); // 250 KB
            return queue.RequiredRate(TimeSpan.Zero) * 8 / 1_000_000;
        }
        var home = Rate(SendPacing.MaxQueueDelay, SendPacing.RateBytesPerSecond(7.5));
        var internet = Rate(SendPacing.InternetQueueDelay, SendPacing.InternetRateBytesPerSecond(7.5));
        Assert.Equal(40, home, 1);
        Assert.Equal(20, internet, 1);
    }
}
