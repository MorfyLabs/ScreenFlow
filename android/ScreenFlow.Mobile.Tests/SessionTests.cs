using System.Collections.Concurrent;
using System.Net;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Session;
using EncoderInfo = ScreenFlow.Infrastructure.Media.EncoderInfo;

namespace ScreenFlow.Mobile.Tests;

/// <summary>O celular transmitindo (HostSession) e assistindo (ViewerSession) pelo loopback, com cifra e rede de verdade.</summary>
public class SessionTests
{
    private sealed class Pins : IHostKeyStore
    {
        public readonly ConcurrentDictionary<string, byte[]> Keys = new();
        public byte[]? Find(string key) => Keys.GetValueOrDefault(key);
        public void Pin(string key, byte[] publicKey) => Keys[key] = publicKey;
    }

    private static readonly ScreenFlow.Core.Room.SpaceSigner Default = ScreenFlow.Core.Room.SpaceSigner.Create();

    private static HostSession Host(int control, IVideoSource? video, string? pin = null, bool approve = false, StreamMode mode = StreamMode.Screen, ScreenFlow.Core.Room.SpaceSigner? identity = null)
        => new(new HostOptions("Celular", IPAddress.Loopback, IPAddress.Loopback, Net.FreePort(), control, Net.FreePort(), pin, approve, 4, video,
            new Resolution("720p", 1280, 720), 30, 4000, null, null, [new EncoderInfo("teste.avc", VideoCodec.H264, true, 4096, 4096)], true, 128, false, 10, 50, mode,
            AudioSourceFactory: profile => new FakeAudio(profile))) { Identity = identity ?? Default };

    private static ViewerSession Viewer(int control, List<FakeDecoder> decoders, string? pin = null)
        => new(new ViewerOptions("127.0.0.1", control, "Teste", pin, 0.8f, [VideoCodec.H264], 1920, 1080, 60))
        {
            HostKeys = new Pins(),
            HostIdentityProvider = _ => Task.FromResult(true),
            OpenDecoder = request => { var d = new FakeDecoder(request); lock (decoders) decoders.Add(d); return d; },
        };

    [Fact]
    public async Task Video_e_som_chegam_inteiros_e_a_tela_em_pe_continua_em_pe()
    {
        var port = Net.FreePort();
        var video = new FakeVideo();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, video);
        host.Start();
        await using var viewer = Viewer(port, decoders);
        viewer.Start();
        await Net.Until(() => decoders.Count > 0 && decoders[0].Frames > 40, "40 quadros");
        await Net.Until(() => viewer.AudioMeter is { } meter && meter.Updates > 10 && meter.Peak > 0.05f, "som no medidor");
        Assert.Equal(ConnectionState.Connected, viewer.State);
        Assert.Equal("Celular", viewer.HostName);
        Assert.True(decoders[0].StartedOnKeyframe);
        Assert.Equal(0, decoders[0].Corrupt);
        var opened = video.Opened[0];
        Assert.True(opened.Height > opened.Width);
        Assert.Equal(0, opened.Width % 2 + opened.Height % 2);
        Assert.Equal((opened.Width, opened.Height), (viewer.Config!.Width, viewer.Config.Height));
        await Net.Until(() => viewer.LastStatistics is not null, "estatísticas");
        Assert.Single(host.Viewers);
        Assert.False(viewer.ControlAvailable && await viewer.RequestControlAsync(RemoteControlScope.Mouse) && viewer.ControlScope != 0);
    }

    [Fact]
    public async Task Pausar_para_o_video_e_continuar_volta()
    {
        var port = Net.FreePort();
        var video = new FakeVideo();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, video);
        host.Start();
        await using var viewer = Viewer(port, decoders);
        viewer.Start();
        await Net.Until(() => decoders.Count > 0 && decoders[0].Frames > 5, "vídeo");
        host.Paused = true;
        await Task.Delay(700);
        var stopped = decoders.Sum(d => d.Frames);
        await Task.Delay(700);
        Assert.InRange(decoders.Sum(d => d.Frames) - stopped, 0, 1);
        Assert.Equal(ConnectionState.Connected, viewer.State);
        host.Paused = false;
        await Net.Until(() => decoders.Sum(d => d.Frames) > stopped + 10, "vídeo de volta");
    }

    [Fact]
    public async Task Girar_o_celular_reabre_o_encoder_sem_cair()
    {
        var port = Net.FreePort();
        var video = new FakeVideo();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, video);
        host.Start();
        await using var viewer = Viewer(port, decoders);
        viewer.Start();
        await Net.Until(() => decoders.Count > 0 && decoders[0].Frames > 5, "vídeo");
        video.Size = (2400, 1080);
        await Net.Until(() => viewer.Config is { } c && c.Width > c.Height, "configuração deitada");
        var before = decoders.Sum(d => d.Frames);
        await Net.Until(() => decoders.Sum(d => d.Frames) > before + 10, "quadros deitados");
        Assert.Equal(ConnectionState.Connected, viewer.State);
        Assert.Equal(1, video.Active);
    }

    [Fact]
    public async Task Surface_nova_abre_outro_decoder_num_quadro_chave()
    {
        var port = Net.FreePort();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, new FakeVideo());
        host.Start();
        await using var viewer = Viewer(port, decoders);
        viewer.Start();
        await Net.Until(() => decoders.Count > 0 && decoders[0].Frames > 5, "vídeo");
        viewer.SurfaceChanged();
        await Net.Until(() => decoders.Count > 1 && decoders[^1].Frames > 5, "decoder novo");
        Assert.Equal(ConnectionState.Connected, viewer.State);
    }

    [Fact]
    public async Task Pin_errado_nao_entra_e_o_certo_entra()
    {
        var port = Net.FreePort();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, new FakeVideo(), pin: "4821");
        host.Start();
        var asked = 0;
        await using var viewer = Viewer(port, decoders);
        viewer.PinProvider = wrong => Task.FromResult<string?>(++asked == 1 ? "0000" : "4821");
        viewer.Start();
        await Net.Until(() => decoders.Count > 0 && decoders[0].Frames > 0, "vídeo com o PIN certo", 25);
        Assert.Equal(2, asked);
    }

    [Fact]
    public async Task Quem_transmite_recusa_e_nada_e_enviado()
    {
        var port = Net.FreePort();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, new FakeVideo(), approve: true);
        host.ApprovalHandler = (_, _) => Task.FromResult(false);
        host.Start();
        await using var viewer = Viewer(port, decoders);
        viewer.Start();
        await Net.Until(() => viewer.State is ConnectionState.Error or ConnectionState.Closed, "recusa");
        Assert.Empty(decoders);
    }

    [Fact]
    public async Task Identidade_do_host_fica_guardada_e_uma_troca_e_recusada()
    {
        var port = Net.FreePort();
        var pins = new Pins();
        var decoders = new List<FakeDecoder>();
        using var first = ScreenFlow.Core.Room.SpaceSigner.Create();
        using var second = ScreenFlow.Core.Room.SpaceSigner.Create();
        await using (var host = Host(port, new FakeVideo(), pin: "1234", identity: first))
        {
            host.Start();
            await using var viewer = Viewer(port, decoders, "1234");
            viewer.HostKeys = pins;
            viewer.HostIdentityProvider = _ => Task.FromResult(true);
            viewer.Start();
            await Net.Until(() => decoders.Sum(d => d.Frames) > 0, "primeira conexão");
        }
        Assert.Equal(first.PublicKey, Assert.Single(pins.Keys).Value);
        decoders.Clear();
        await using var fake = Host(port, new FakeVideo(), pin: "1234", identity: second);
        fake.Start();
        HostIdentityCheck? seen = null;
        await using var again = Viewer(port, decoders, "1234");
        again.HostKeys = pins;
        again.HostIdentityProvider = check => { seen = check; return Task.FromResult(false); };
        again.Start();
        await Net.Until(() => again.State is ConnectionState.Error or ConnectionState.Closed, "recusa da chave trocada");
        Assert.NotNull(seen);
        Assert.Empty(decoders);
        Assert.Equal(first.PublicKey, pins.Keys.Single().Value);
    }

    [Fact]
    public async Task Host_sem_assinatura_e_recusado()
    {
        var port = Net.FreePort();
        await using var host = new HostSession(new HostOptions("Antigo", IPAddress.Loopback, IPAddress.Loopback, Net.FreePort(), port, Net.FreePort(), null, false, 4, new FakeVideo(),
            new Resolution("720p", 1280, 720), 30, 4000, null, null, [new EncoderInfo("teste.avc", VideoCodec.H264, true, 4096, 4096)], false, 128, false, 10, 50));
        host.Start();
        var decoders = new List<FakeDecoder>();
        await using var viewer = Viewer(port, decoders);
        viewer.HostIdentityProvider = _ => Task.FromResult(false);
        viewer.Start();
        await Net.Until(() => viewer.State == ConnectionState.Error, "a recusa");
        Assert.Empty(decoders);
    }

    [Fact]
    public async Task Festa_de_musica_so_manda_som()
    {
        var port = Net.FreePort();
        var decoders = new List<FakeDecoder>();
        await using var host = Host(port, null, mode: StreamMode.AudioOnly);
        host.Start();
        await using var viewer = Viewer(port, decoders);
        viewer.Start();
        await Net.Until(() => viewer.AudioMeter is { } meter && meter.Updates > 10 && meter.Peak > 0.05f, "som");
        Assert.Empty(decoders);
        Assert.False(viewer.Config!.VideoEnabled);
    }

    [Fact]
    public async Task Som_com_volume_e_mudo_na_saida_do_aparelho()
    {
        AudioRead? read = null;
        AudioDevices.OpenStreamOutput = r => { read = r; return new Nothing(); };
        try
        {
            var port = Net.FreePort();
            await using var host = Host(port, null, mode: StreamMode.AudioOnly);
            host.Start();
            await using var viewer = Viewer(port, []);
            viewer.Start();
            await Net.Until(() => read is not null, "saída aberta");
            float Peak()
            {
                var pcm = new float[960 * 2];
                read!(pcm, 0, pcm.Length);
                return pcm.Max(Math.Abs);
            }
            await Net.Until(() => Peak() > 0.2f, "tom na saída");
            viewer.Volume = 0;
            await Task.Delay(100);
            Peak();
            Assert.True(Peak() < 0.001f);
        }
        finally { AudioDevices.OpenStreamOutput = null; }
    }

    private sealed class Nothing : IDisposable { public void Dispose() { } }
}
