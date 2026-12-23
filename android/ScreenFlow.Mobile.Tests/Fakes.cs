using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Media;
using ScreenFlow.Infrastructure.Media;

// As sessões abrem portas e threads de verdade: um teste de cada vez para o relógio não atrapalhar.
[assembly: CollectionBehavior(DisableTestParallelization = true)]

namespace ScreenFlow.Mobile.Tests;

internal static class Net
{
    public static int FreePort()
    {
        while (true)
        {
            using var tcp = new TcpListener(IPAddress.Loopback, 0);
            tcp.Start();
            var port = ((IPEndPoint)tcp.LocalEndpoint).Port;
            try { using var udp = new UdpClient(new IPEndPoint(IPAddress.Loopback, port)); return port; }
            catch (SocketException) { }
        }
    }

    public static async Task Until(Func<bool> condition, string what, int seconds = 15)
    {
        var limit = DateTime.UtcNow.AddSeconds(seconds);
        while (!condition())
        {
            Assert.True(DateTime.UtcNow < limit, $"Não aconteceu em {seconds} s: {what}");
            await Task.Delay(20);
        }
    }
}

/// <summary>Uma "tela" que gera quadros numerados, com keyframe quando pedem.</summary>
internal sealed class FakeVideo(int width = 1080, int height = 2400) : IVideoSource
{
    public readonly List<EncoderSettings> Opened = [];
    public int KeyframesAsked;
    public string Description => "Tela de teste";
    public (int Width, int Height) Size { get; set; } = (width, height);
    public bool Lost { get; set; }
    public bool FailOpen { get; set; }
    public int Active;

    public IVideoEncoding Open(EncoderSettings settings, Action<EncodedPacket> onPacket)
    {
        if (FailOpen) throw new InvalidOperationException("encoder ocupado");
        lock (Opened) Opened.Add(settings);
        return new Encoding(this, settings, onPacket);
    }

    public void Dispose() { }

    private sealed class Encoding : IVideoEncoding
    {
        private readonly FakeVideo _owner;
        private readonly Timer _timer;
        private int _frame;
        private volatile bool _key = true;

        public Encoding(FakeVideo owner, EncoderSettings settings, Action<EncodedPacket> onPacket)
        {
            _owner = owner;
            Interlocked.Increment(ref owner.Active);
            _timer = new Timer(_ =>
            {
                lock (this)
                {
                    var key = _key; _key = false;
                    var data = new byte[key ? 9000 : 2500];
                    new byte[] { 0, 0, 0, 1, (byte)(key ? 0x65 : 0x41) }.CopyTo(data, 0);
                    BitConverter.TryWriteBytes(data.AsSpan(5), ++_frame);
                    for (var i = 9; i < data.Length; i++) data[i] = (byte)(i * 7 + _frame | 1);
                    onPacket(new EncodedPacket(data, key, MediaClock.NowUs));
                }
            }, null, 0, 1000 / settings.Fps);
        }

        public string? Failure => null;
        public bool TryUpdateBitrate(int kbps) => true;
        public void RequestKeyframe() { Interlocked.Increment(ref _owner.KeyframesAsked); _key = true; }
        public void Dispose() { _timer.Dispose(); Interlocked.Decrement(ref _owner.Active); }
    }
}

/// <summary>Confere que cada quadro chegou inteiro.</summary>
internal sealed class FakeDecoder(DecoderRequest request) : IVideoDecoder
{
    public static int Alive;
    public DecoderRequest Request => request;
    public int Frames, Corrupt;
    public bool StartedOnKeyframe;
    private bool _disposed;
    public string Description => "decoder de teste";
    public (int Width, int Height) Size => (request.Width, request.Height);

    public bool Decode(byte[] data, int length, long timestampUs)
    {
        if (Frames == 0) StartedOnKeyframe = data[4] == 0x65;
        var number = BitConverter.ToInt32(data, 5);
        for (var i = 9; i < length; i++) if (data[i] != (byte)(i * 7 + number | 1)) { Corrupt++; break; }
        Frames++;
        return true;
    }

    public void Dispose() { if (!_disposed) { _disposed = true; } }
}

/// <summary>Um tom de 440 Hz codificado em Opus de verdade.</summary>
internal sealed class FakeAudio(AudioProfile profile) : IAudioSource
{
    private Timer? _timer;
    private double _phase;
    private long _start;
    private OpusFramer? _framer;
    public AudioProfile Profile => profile;
    public AudioMeter Meter { get; } = new();
    public bool Paused { get; set; }
    public string Description => "Tom de teste";
    public event Action<AudioPacket>? PacketReady;

    public void Start()
    {
        _framer = new OpusFramer(profile, Meter); _framer.PacketReady += p => PacketReady?.Invoke(p);
        _start = MediaClock.NowUs;
        _timer = new Timer(_ =>
        {
            lock (this)
            {
                var pcm = new float[AudioProfile.SampleRate / 50 * 2];
                for (var i = 0; i < pcm.Length; i += 2) { pcm[i] = pcm[i + 1] = (float)Math.Sin(_phase) * 0.4f; _phase += Math.Tau * 440 / AudioProfile.SampleRate; }
                if (!Paused) _framer.Push(pcm, _start);
                _start += 20_000;
            }
        }, null, 0, 20);
    }

    public void Dispose() => _timer?.Dispose();
}
