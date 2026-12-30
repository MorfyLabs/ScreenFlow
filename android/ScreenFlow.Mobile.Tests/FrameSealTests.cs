using System.Text;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Mobile.Tests;

public class FrameSealTests
{
    // Quadros "quadro do PC" selados pelo programa do PC (frame_seal.rs), com os mesmos textos no teste de lá.
    private const string WithAccess = "534653454c4f31f75bf082f2a0b7d7dad3089563db93058a14fd3265f3d97bd8a63d8ce7c197745e7e5d02bc8af582c7";
    private const string WithPassword = "534653454c4f31f7e1655583f69fc6a2d5a790a4a47e5192d9b23d9344966f5db60148e3d7a0827183623f447c129167";

    private static string? Open(FrameSeal seal, byte[] data)
    {
        var plain = new byte[data.Length];
        return seal.TryOpen(data, plain, out var length) ? Encoding.UTF8.GetString(plain, 0, length) : null;
    }

    [Fact]
    public void Opens_what_the_PC_sealed_for_a_server()
    {
        var sealedFrame = Convert.FromHexString(WithAccess);
        Assert.True(FrameSeal.IsSealed(sealedFrame));
        Assert.Equal("quadro do PC", Open(FrameSeal.FromAccess("YWNlc3NvIGRvIHNlcnZpZG9y"), sealedFrame));
        Assert.Null(Open(FrameSeal.FromAccess("b3V0cm8gc2Vydmlkb3I="), sealedFrame));
    }

    [Fact]
    public void Opens_what_the_PC_sealed_with_a_password()
    {
        var sealedFrame = Convert.FromHexString(WithPassword);
        Assert.Equal("quadro do PC", Open(FrameSeal.FromPassword("segredo123"), sealedFrame));
        Assert.Null(Open(FrameSeal.FromPassword("outra"), sealedFrame));
    }

    [Fact]
    public void A_frame_without_a_seal_is_not_touched() => Assert.False(FrameSeal.IsSealed([0, 0, 0, 1, 103]));
}
