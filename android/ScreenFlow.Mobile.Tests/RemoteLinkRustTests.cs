using System.Diagnostics;
using System.Text;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Mobile.Tests;

/// <summary>
/// O canal do controle contra o código do PC. Precisa de SCREENFLOW_REMOTE_LINK apontando para o exemplo
/// <c>remote_link_stdio</c> do crate screenflow-security (<c>cargo build --release --example remote_link_stdio</c>).
/// </summary>
public sealed class RustLinkFactAttribute : TheoryAttribute
{
    public static string? Path => Environment.GetEnvironmentVariable("SCREENFLOW_REMOTE_LINK");
    public RustLinkFactAttribute() { if (!File.Exists(Path)) Skip = "Defina SCREENFLOW_REMOTE_LINK."; }
}

public class RemoteLinkRustTests
{
    [RustLinkFact]
    [InlineData("host")]
    [InlineData("viewer")]
    public async Task Talks_with_the_pc_code(string rustRole)
    {
        using var process = Process.Start(new ProcessStartInfo(RustLinkFactAttribute.Path!, [rustRole, "0a1b2c"]) { RedirectStandardInput = true, RedirectStandardOutput = true })!;
        async Task<string> Read() => await process.StandardOutput.ReadLineAsync().WaitAsync(TimeSpan.FromSeconds(10)) ?? throw new EndOfStreamException();
        async Task Write(string text) { await process.StandardInput.WriteLineAsync(text); await process.StandardInput.FlushAsync(); }
        using var me = SpaceSigner.Create();
        RemoteChannel channel;
        if (rustRole == "host")
        {
            var offer = new RemoteOffer("0a1b2c", me);
            await Write(offer.Open.Encode());
            var host = SpaceSigner.DecodePublicKey(await Read())!;
            var (opened, confirm) = offer.Finish(RemoteFrame.Decode(await Read())!, host, me, "Celular")!.Value;
            await Write(confirm.Encode());
            channel = opened;
        }
        else
        {
            var (pending, accept) = RemotePending.Answer(RemoteFrame.Decode(await Read())!, "0a1b2c", me)!.Value;
            await Write(me.PublicKeyText);
            await Write(accept.Encode());
            channel = pending.Confirm(RemoteFrame.Decode(await Read())!)!.Value.Channel;
        }
        foreach (var text in new[] { "um", "dois", "três" })
        {
            await Write(channel.Seal(Encoding.UTF8.GetBytes(text))!.Encode());
            Assert.Equal("eco:" + text, Encoding.UTF8.GetString(channel.Open(RemoteFrame.Decode(await Read())!)!));
        }
    }
}
