using Android.Content;
using Android.Media;
using Android.Media.Audiofx;
using Android.Media.Projection;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Room;
using AudioProfile = ScreenFlow.Core.Media.AudioProfile;
using Encoding = Android.Media.Encoding;

namespace ScreenFlow.Phone;

internal static class Records
{
    public static AudioRecord Microphone(ChannelIn channels, AudioSource source)
    {
        var format = new AudioFormat.Builder().SetSampleRate(48_000)!.SetChannelMask((ChannelOut)(int)channels)!.SetEncoding(Encoding.PcmFloat)!.Build()!;
        var minimum = AudioRecord.GetMinBufferSize(48_000, channels, Encoding.PcmFloat);
        var record = new AudioRecord.Builder().SetAudioSource(source)!.SetAudioFormat(format)!.SetBufferSizeInBytes(Math.Max(minimum * 2, 48_000 / 10 * 8))!.Build()!;
        return Check(record);
    }

    public static AudioRecord Check(AudioRecord record)
    {
        if (record.State == State.Initialized) return record;
        record.Release();
        throw new InvalidOperationException("O microfone não abriu. Confira a permissão e se outro app está usando.");
    }

    /// <summary>Lê o bloco inteiro; false quando a captura parou.</summary>
    public static bool Fill(AudioRecord record, float[] buffer)
    {
        var filled = 0;
        while (filled < buffer.Length)
        {
            var read = record.Read(buffer, filled, buffer.Length - filled, 0 /* bloqueante */);
            if (read <= 0) return false;
            filled += read;
        }
        return true;
    }
}

/// <summary>
/// A voz da sala, das chamadas e das mensagens de voz (mono, 20 ms), com o cancelamento de eco e de ruído do aparelho.
/// O que o AudioRecord entrega nem sempre é o que se pediu (taxa ou canais diferentes tocam em câmera lenta e distorcidos
/// no PC): <see cref="MicCapture"/> mede o ritmo real pelo relógio e entrega sempre 48 kHz mono em quadros de 960 amostras.
/// </summary>
public sealed class MicrophoneInput(int holdFirstMs = 0) : IVoiceInput
{
    private readonly AudioRecord _record = Records.Microphone(ChannelIn.Mono, AudioSource.VoiceCommunication);
    private readonly List<AudioEffect> _effects = [];
    private Thread? _thread;
    private volatile bool _stop;

    public string Description => "Microfone do celular";
    public event Action<float[]>? FrameReady;

    public void Start()
    {
        if (AcousticEchoCanceler.IsAvailable && AcousticEchoCanceler.Create(_record.AudioSessionId) is { } echo) { echo.SetEnabled(true); _effects.Add(echo); }
        if (NoiseSuppressor.IsAvailable && NoiseSuppressor.Create(_record.AudioSessionId) is { } noise) { noise.SetEnabled(true); _effects.Add(noise); }
        // O que o aparelho diz que entrega (vale só como ponto de partida; o ritmo real é medido).
        var rate = _record.SampleRate;
        var channels = Math.Max(1, _record.ChannelCount);
        _record.StartRecording();
        _thread = new Thread(() =>
        {
            var capture = new MicCapture(rate, channels, frame =>
            {
                try { FrameReady?.Invoke(frame); }
                catch (Exception exception) { Log.Debug($"Voz: {exception.Message}"); }
            }, holdFirstMs);
            var block = new float[rate / 100 * channels]; // 10 ms
            var logged = false;
            while (!_stop && Records.Fill(_record, block))
            {
                capture.Push(block, MediaClock.NowUs);
                if (!logged && capture.MeasuredRate > 0)
                {
                    logged = true;
                    Log.Debug($"Microfone: informado {rate} Hz x {channels} canal(is); medido {capture.MeasuredRate:0} Hz, {capture.InputChannels} canal(is) intercalados; usando {capture.InputRate} Hz.");
                }
            }
        }) { IsBackground = true, Name = "ScreenFlow microfone" };
        _thread.Start();
    }

    public void Dispose()
    {
        _stop = true;
        try { _record.Stop(); } catch (Java.Lang.Exception) { }
        _thread?.Join(500);
        foreach (var effect in _effects) effect.Release();
        _record.Release();
    }
}

/// <summary>Uma saída de som (48 kHz, estéreo) que puxa as amostras de quem decodifica.</summary>
public sealed class TrackOutput : IDisposable
{
    private readonly AudioTrack _track;
    private readonly Thread _thread;
    private readonly AudioManager _manager;
    private readonly AudioFocusRequestClass _focus;
    private volatile bool _stop;

    public TrackOutput(AudioRead read, bool voice)
    {
        var attributes = new AudioAttributes.Builder().SetUsage(voice ? AudioUsageKind.VoiceCommunication : AudioUsageKind.Media)!
            .SetContentType(voice ? AudioContentType.Speech : AudioContentType.Movie)!.Build()!;
        var format = new AudioFormat.Builder().SetSampleRate(48_000)!.SetChannelMask(ChannelOut.Stereo)!.SetEncoding(Encoding.PcmFloat)!.Build()!;
        var minimum = AudioTrack.GetMinBufferSize(48_000, ChannelOut.Stereo, Encoding.PcmFloat);
        _track = new AudioTrack.Builder().SetAudioAttributes(attributes)!.SetAudioFormat(format)!.SetTransferMode(AudioTrackMode.Stream)!
            .SetBufferSizeInBytes(Math.Max(minimum, 960 * 8))!.Build()!;
        // Foco de áudio: os outros apps baixam ou pausam enquanto o ScreenFlow toca.
        _manager = (AudioManager)Android.App.Application.Context.GetSystemService(Context.AudioService)!;
        _focus = new AudioFocusRequestClass.Builder(voice ? AudioFocus.GainTransientMayDuck : AudioFocus.Gain).SetAudioAttributes(attributes)!.Build()!;
        _manager.RequestAudioFocus(_focus);
        _track.Play();
        _thread = new Thread(() =>
        {
            var buffer = new float[960];
            while (!_stop)
            {
                var read_ = 0;
                try { read_ = read(buffer, 0, buffer.Length); }
                catch (Exception exception) { Log.Debug($"Som: {exception.Message}"); }
                if (read_ < buffer.Length) Array.Clear(buffer, read_, buffer.Length - read_);
                if (_track.Write(buffer, 0, buffer.Length, WriteMode.Blocking) < 0) break;
            }
        }) { IsBackground = true, Name = "ScreenFlow som" };
        _thread.Start();
    }

    public void Dispose()
    {
        _stop = true;
        _thread.Join(500);
        try { _track.Stop(); } catch (Java.Lang.Exception) { }
        _track.Release();
        _manager.AbandonAudioFocusRequest(_focus);
    }
}

/// <summary>
/// O som transmitido: o dos apps (AudioPlaybackCapture, Android 10+, só dos apps que deixam) e, se pedido, o microfone
/// junto. 48 kHz estéreo.
/// </summary>
public sealed class PhoneAudioSource : IAudioSource, ILiveMix
{
    private const int Block = 480; // 10 ms
    private readonly List<AudioRecord> _records = [];
    private AudioRecord? _microphone, _apps;
    private volatile bool _microphoneMuted, _appsMuted;
    private readonly OpusFramer _framer;
    private Thread? _thread;
    private volatile bool _stop;

    public PhoneAudioSource(AudioProfile profile, MediaProjection? projection, bool microphone)
    {
        Profile = profile;
        _framer = new OpusFramer(profile, Meter);
        var parts = new List<string>();
        if (projection is not null && OperatingSystem.IsAndroidVersionAtLeast(29))
        {
            var capture = new AudioPlaybackCaptureConfiguration.Builder(projection)
                .AddMatchingUsage(AudioUsageKind.Media).AddMatchingUsage(AudioUsageKind.Game).AddMatchingUsage(AudioUsageKind.Unknown).Build();
            var format = new AudioFormat.Builder().SetSampleRate(48_000)!.SetChannelMask(ChannelOut.Stereo)!.SetEncoding(Encoding.PcmFloat)!.Build()!;
            _records.Add(Records.Check(new AudioRecord.Builder().SetAudioPlaybackCaptureConfig(capture)!.SetAudioFormat(format)!.SetBufferSizeInBytes(Block * 8 * 8)!.Build()!));
            _apps = _records[^1];
            parts.Add("som dos apps");
        }
        if (microphone)
        {
            _records.Add(Records.Microphone(ChannelIn.Stereo, AudioSource.Mic));
            _microphone = _records[^1];
            parts.Add("microfone");
        }
        if (_records.Count == 0) throw new InvalidOperationException("Nenhuma fonte de som: o som dos apps precisa do Android 10 ou mais novo.");
        Description = string.Join(" + ", parts);
        _framer.PacketReady += packet => PacketReady?.Invoke(packet);
    }

    public AudioProfile Profile { get; }
    public AudioMeter Meter { get; } = new();
    public bool HasMicrophone => _microphone is not null;
    public bool HasAppSound => _apps is not null;
    public bool MicrophoneMuted { get => _microphoneMuted; set => _microphoneMuted = value; }
    public bool AppSoundMuted { get => _appsMuted; set => _appsMuted = value; }
    public bool Paused { get => _framer.Paused; set => _framer.Paused = value; }
    public string Description { get; }
    public event Action<AudioPacket>? PacketReady;

    public void Start()
    {
        foreach (var record in _records) record.StartRecording();
        _thread = new Thread(() =>
        {
            var mix = new float[Block * 2];
            var part = new float[Block * 2];
            while (!_stop)
            {
                Array.Clear(mix);
                foreach (var record in _records)
                {
                    if (!Records.Fill(record, part)) return;
                    // Mudo: continua lendo (mantém o ritmo), só não mistura.
                    if (record == _microphone ? _microphoneMuted : _appsMuted) continue;
                    for (var i = 0; i < mix.Length; i++) mix[i] += part[i];
                }
                for (var i = 0; i < mix.Length; i++) mix[i] = Math.Clamp(mix[i], -1, 1);
                _framer.Push(mix, MediaClock.NowUs - 10_000);
            }
        }) { IsBackground = true, Name = "ScreenFlow captura de som" };
        _thread.Start();
    }

    public void Dispose()
    {
        _stop = true;
        foreach (var record in _records) try { record.Stop(); } catch (Java.Lang.Exception) { }
        _thread?.Join(500);
        foreach (var record in _records) record.Release();
        _framer.Dispose();
    }
}
