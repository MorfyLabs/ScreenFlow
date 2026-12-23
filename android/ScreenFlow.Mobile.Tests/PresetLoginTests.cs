using System.Text;
using ScreenFlow.Mobile;
using Xunit;

namespace ScreenFlow.Mobile.Tests;

public class PresetLoginTests
{
    [Fact]
    public void Seals_and_opens_without_leaving_the_text_in_the_file()
    {
        var data = PresetLogin.Seal("192.0.2.10:47810", "senha com espaço_9");
        Assert.Equal(("192.0.2.10:47810", "senha com espaço_9"), PresetLogin.Open(data));
        var raw = Encoding.Latin1.GetString(data);
        Assert.DoesNotContain("192.0.2.10", raw);
        Assert.DoesNotContain("senha", raw);
        Assert.NotEqual(Convert.ToHexString(data), Convert.ToHexString(PresetLogin.Seal("192.0.2.10:47810", "senha com espaço_9")));
    }

    [Fact]
    public void A_broken_file_is_ignored()
    {
        var data = PresetLogin.Seal("a", "b");
        data[^1] ^= 1;
        Assert.Null(PresetLogin.Open(data));
        Assert.Null(PresetLogin.Open([1, 2, 3]));
    }

    [Theory]
    [InlineData("192.0.2.10:47810 segredo", "192.0.2.10:47810", "segredo")]
    [InlineData("  servidor.exemplo \n a b c \n", "servidor.exemplo", "a b c")]
    public void Parses_address_and_password(string text, string server, string password)
        => Assert.Equal((server, password), PresetLogin.Parse(text));

    [Theory]
    [InlineData(null), InlineData(""), InlineData("so-o-endereco"), InlineData("endereco    ")]
    public void Refuses_text_without_both(string? text) => Assert.Null(PresetLogin.Parse(text));
}
