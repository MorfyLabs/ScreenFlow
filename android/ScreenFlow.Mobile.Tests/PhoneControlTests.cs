using System.Collections.Concurrent;
using System.Diagnostics;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Room;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Session;

namespace ScreenFlow.Mobile.Tests;

internal sealed class FakeTouch : IRemoteTouch
{
    public readonly ConcurrentQueue<RemoteInputEvent> Events = new();
    public int Resets;
    public void Apply(IReadOnlyList<RemoteInputEvent> events, int videoWidth, int videoHeight)
    {
        Assert.True(videoWidth > 0 && videoHeight > 0);
        foreach (var e in events) Events.Enqueue(e);
    }
    public void Reset() => Interlocked.Increment(ref Resets);
}

public class PhoneControlTests
{
    [Fact]
    public async Task The_phone_is_only_touched_after_its_owner_allows()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a; await using var __ = b;
        var touch = new FakeTouch();
        var requests = new ConcurrentQueue<RemoteControlRequest>();
        a.Core.Live.Touch = touch;
        a.Core.Live.ApprovalRequested += p => a.Core.Live.Answer(p.Id, true);
        a.Core.Live.ControlRequested += requests.Enqueue;
        Assert.Null(await a.DoAsync(() => a.Core.Live.StartAsync(new LiveSetup(StreamMode.Screen, new FakeVideo(), null, [new EncoderInfo("teste", VideoCodec.H264, true, 4096, 4096)]))));
        await b.Until(c => c.Computers.Now().Any(x => x.Target.Person == a.Core.Self), "a transmissão aparecer na lista");
        var target = b.Do(() => b.Core.Computers.Now().First(x => x.Target.Person == a.Core.Self).Target);
        var player = await b.DoAsync(() => b.Core.WatchAsync(target));
        b.Do(() => player.Start(r => new FakeDecoder(r), [VideoCodec.H264], 1920, 1080, 60, new AppTests.Prompts()));
        await b.Until(_ => player.HasPicture && player.CanControl, "poder pedir o controle");

        Assert.Null(await b.DoAsync(() => player.RequestControlAsync()));
        await a.Until(_ => !requests.IsEmpty, "o pedido chegar");
        b.Do(() => player.Touch.Button(RemoteInputEvent.MouseButtonLeft, true));
        Assert.Empty(touch.Events);

        a.Do(() => a.Core.Live.AnswerControl(requests.First().ViewerId, true));
        await b.Until(_ => player.Controlling, "o controle ser liberado");
        Assert.Equal(b.Core.Settings.DeviceName, a.Do(() => a.Core.Live.ControllerName));
        b.Do(() => { player.Touch.Button(RemoteInputEvent.MouseButtonLeft, false); player.Touch.MoveTo(0.5, 0.5); player.Touch.Button(RemoteInputEvent.MouseButtonLeft, true); player.Touch.Button(RemoteInputEvent.MouseButtonLeft, false); });
        await a.Until(_ => touch.Events.Count(e => e.Kind == RemoteInputKind.MouseButton) >= 2, "o toque chegar");

        a.Do(a.Core.Live.CutControl);
        await b.Until(_ => !player.Controlling, "o corte chegar");
        Assert.Null(a.Do(() => a.Core.Live.ControllerName));
        Assert.True(touch.Resets > 0);

        // Quem assiste solta: o celular deixa de ser controlado e não aparece um pedido novo.
        Assert.Null(await b.DoAsync(() => player.RequestControlAsync()));
        await a.Until(_ => requests.Count == 2, "o segundo pedido");
        a.Do(() => a.Core.Live.AnswerControl(requests.Last().ViewerId, true));
        await b.Until(_ => player.Controlling, "o controle voltar");
        await b.DoAsync(player.ReleaseControlAsync);
        await a.Until(c => c.Live.ControllerName is null, "o controle ser solto");
        await b.Until(_ => !player.Controlling, "quem assiste saber");
        Assert.Equal(2, requests.Count);
    }

    [ServerFact]
    public async Task Control_also_works_through_the_vps_server()
    {
        var port = Net.FreePort();
        var data = Directory.CreateTempSubdirectory("sf-servidor-").FullName;
        using var server = Process.Start(new ProcessStartInfo(ServerFactAttribute.Path!, ["--nome", "Casa", "--senha", "segredo123", "--endereco", "127.0.0.1", "--porta", port.ToString(), "--pasta", data]) { RedirectStandardOutput = true, RedirectStandardError = true })!;
        try
        {
            await using var a = new Phone("Ana"); await using var b = new Phone("Beto");
            foreach (var phone in new[] { a, b }) phone.Do(phone.Core.Start);
            await Task.Delay(500);
            foreach (var phone in new[] { a, b }) await phone.DoAsync(() => phone.Core.SetServerAsync($"127.0.0.1:{port}", "segredo123"));
            await a.Until(c => c.Local.Peer(b.Core.Self) is not null, "os dois no servidor");
            var touch = new FakeTouch();
            var requests = new ConcurrentQueue<RemoteControlRequest>();
            a.Core.Live.Touch = touch;
            a.Core.Live.ControlRequested += requests.Enqueue;
            a.Do(() => { a.Core.Settings.ApproveEachViewer = false; a.Core.Settings.TransmitViaServer = true; });
            Assert.Null(await a.DoAsync(() => a.Core.Live.StartAsync(new LiveSetup(StreamMode.Screen, new FakeVideo(), null, [new EncoderInfo("teste", VideoCodec.H264, true, 4096, 4096)]))));
            await b.Until(c => c.Computers.Now().Any(x => x.Target.ViaServer), "a transmissão pelo servidor aparecer");
            var target = b.Do(() => b.Core.Computers.Now().First(x => x.Target.ViaServer).Target);
            var player = await b.DoAsync(() => b.Core.WatchAsync(target));
            b.Do(() => player.Start(r => new FakeDecoder(r), [VideoCodec.H264], 1920, 1080, 60, new AppTests.Prompts()));
            await b.Until(_ => player.HasPicture && player.CanControl, "poder pedir o controle pelo servidor");

            Assert.Null(await b.DoAsync(() => player.RequestControlAsync()));
            await a.Until(_ => !requests.IsEmpty, "o pedido chegar pelo servidor");
            Assert.Contains("código", requests.First().Name);
            a.Do(() => a.Core.Live.AnswerControl(requests.First().ViewerId, true));
            await b.Until(_ => player.Controlling, "o controle ser liberado");
            b.Do(() => { player.Touch.MoveTo(0.5, 0.5); player.Touch.Button(RemoteInputEvent.MouseButtonLeft, true); player.Touch.Button(RemoteInputEvent.MouseButtonLeft, false); });
            await a.Until(_ => touch.Events.Count(e => e.Kind == RemoteInputKind.MouseButton) >= 2, "o toque chegar pelo servidor");

            // Mais que o limite de silêncio: os sinais mantêm o canal.
            await Task.Delay(5000);
            Assert.True(b.Do(() => player.Controlling));
            Assert.NotNull(a.Do(() => a.Core.Live.ControllerName));

            await b.DoAsync(player.ReleaseControlAsync);
            await a.Until(c => c.Live.ControllerName is null, "o controle ser solto pelo servidor");
            await b.Until(_ => !player.Controlling, "quem assiste saber");
            Assert.Single(requests);

            Assert.Null(await b.DoAsync(() => player.RequestControlAsync()));
            await a.Until(_ => requests.Count == 2, "o segundo pedido pelo servidor");
            a.Do(() => a.Core.Live.AnswerControl(requests.Last().ViewerId, true));
            await b.Until(_ => player.Controlling, "o controle voltar");
            a.Do(a.Core.Live.CutControl);
            await b.Until(_ => !player.Controlling, "o corte chegar pelo servidor");
        }
        finally { server.Kill(); await server.WaitForExitAsync(); }
    }

    [Fact]
    public void The_mouse_becomes_fingers_and_android_buttons()
    {
        var now = 0L;
        var translator = new TouchTranslator(() => now);
        var video = (Width: 720, Height: 1600);
        var screen = (Width: 1080, Height: 2400);
        List<TouchAction> Send(params RemoteInputEvent[] events) => translator.Translate(events, video.Width, video.Height, screen.Width, screen.Height);

        Assert.Empty(Send(RemoteInputEvent.Move(32768, 16384), RemoteInputEvent.MouseButtonEvent(0, true)));
        now = 300;
        var stroke = Assert.IsType<TouchAction.Stroke>(Assert.Single(Send(RemoteInputEvent.Move(32768, 49151), RemoteInputEvent.MouseButtonEvent(0, false))));
        Assert.Equal(300, stroke.DurationMs);
        Assert.Equal(540, stroke.Points[0].X, 1.0);
        Assert.Equal(600, stroke.Points[0].Y, 1.0);
        Assert.Equal(1800, stroke.Points[^1].Y, 1.0);

        Assert.IsType<TouchAction.Back>(Assert.Single(Send(RemoteInputEvent.MouseButtonEvent(1, true), RemoteInputEvent.MouseButtonEvent(1, false))));
        Assert.IsType<TouchAction.Home>(Assert.Single(Send(RemoteInputEvent.MouseButtonEvent(2, true))));

        // Rodinha para baixo: o dedo sobe.
        var scroll = Assert.IsType<TouchAction.Stroke>(Assert.Single(Send(RemoteInputEvent.WheelEvent(-120, false))));
        Assert.True(scroll.Points[^1].Y < scroll.Points[0].Y);

        var typed = Send(RemoteInputEvent.KeyEvent(0x10, 0, true, false), RemoteInputEvent.KeyEvent(0x41, 0, true, false), RemoteInputEvent.KeyEvent(0x41, 0, false, false),
            RemoteInputEvent.KeyEvent(0x10, 0, false, false), RemoteInputEvent.KeyEvent(0xBA, 0, true, false), RemoteInputEvent.KeyEvent(0x08, 0, true, false));
        Assert.Equal(["A", "ç"], typed.OfType<TouchAction.Type>().Select(t => t.Text));
        Assert.IsType<TouchAction.Erase>(typed[^1]);

        // Dedo encostado quando o controle é cortado: não vira toque.
        Send(RemoteInputEvent.MouseButtonEvent(0, true));
        translator.Reset();
        Assert.Empty(Send(RemoteInputEvent.MouseButtonEvent(0, false)));
    }

    [Fact]
    public void The_control_channel_only_opens_with_the_right_keys()
    {
        using var host = SpaceSigner.Create(); using var viewer = SpaceSigner.Create(); using var server = SpaceSigner.Create();
        var offer = new RemoteOffer("abc", viewer);
        var (pending, accept) = RemotePending.Answer(offer.Open, "abc", host)!.Value;
        Assert.Null(offer.Finish(accept, server.PublicKey, viewer, "Beto"));
        var (mine, confirm) = offer.Finish(RemoteFrame.Decode(accept.Encode())!, host.PublicKey, viewer, "Beto")!.Value;
        var (theirs, key) = pending.Confirm(RemoteFrame.Decode(confirm.Encode())!)!.Value;
        Assert.Equal(viewer.PublicKey, key);
        var first = mine.Seal("oi"u8)!;
        Assert.Equal("oi"u8.ToArray(), theirs.Open(first));
        Assert.Null(theirs.Open(first));
        Assert.Null(mine.Open(first));
        Assert.Null(RemotePending.Answer(offer.Open, "outra", host));
        Assert.Null(RemoteFrame.Decode("{\"f\":\"nada\"}"));
    }
}
