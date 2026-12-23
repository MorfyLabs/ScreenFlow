using ScreenFlow.Infrastructure.Media;

namespace ScreenFlow.Mobile.Tests;

/// <summary>
/// O áudio gravado no celular tocava no PC em câmera lenta e distorcido. Aqui o aparelho é simulado: ele diz "48 kHz mono"
/// mas entrega, em tempo real, outra taxa; o que sai tem que ser 48 kHz com o tom e a duração certos.
/// </summary>
public class MicCaptureTests
{
    /// <summary>Grava <paramref name="seconds"/> de um tom de <paramref name="tone"/> Hz como o aparelho entregaria.</summary>
    private static (List<float> Samples, MicCapture Capture) Record(int reported, int channels, int actualRate, double tone, double seconds, int reportedChannels = -1, int holdMs = 0)
    {
        var capture0 = reportedChannels < 0 ? channels : reportedChannels;
        var samples = new List<float>();
        var capture = new MicCapture(reported, capture0, frame => samples.AddRange(frame), holdMs);
        const int block = 480;
        var blocks = (int)(seconds * actualRate / block);
        var block_ = new float[block * channels];
        long position = 0;
        for (var b = 0; b < blocks; b++)
        {
            for (var i = 0; i < block; i++)
            {
                var value = (float)Math.Sin(2 * Math.PI * tone * (position + i) / actualRate);
                for (var c = 0; c < channels; c++) block_[i * channels + c] = value;
            }
            position += block;
            capture.Push(block_, position * 1_000_000L / actualRate); // a leitura bloqueante termina quando o som chegou
        }
        return (samples, capture);
    }

    /// <summary>Frequência pelo número de cruzamentos de zero (positivos) por segundo de saída.</summary>
    private static double Frequency(List<float> samples)
    {
        var crossings = 0;
        for (var i = 1; i < samples.Count; i++) if (samples[i - 1] < 0 && samples[i] >= 0) crossings++;
        return crossings / (samples.Count / (double)MicCapture.OutputRate);
    }

    [Fact]
    public void A_good_device_passes_through_untouched()
    {
        var (samples, capture) = Record(48_000, 1, 48_000, 440, 3);
        Assert.Equal(48_000, capture.InputRate);
        Assert.InRange(samples.Count / 48_000.0, 2.95, 3.0);
        Assert.InRange(Frequency(samples), 438, 442);
        Assert.Equal(samples.Count / MicCapture.FrameSamples, capture.FramesDelivered);
    }

    [Theory]
    [InlineData(24_000)] // o aparelho entrega outra taxa (toca mais rápido/agudo se não for corrigido)
    [InlineData(16_000)]
    [InlineData(44_100)]
    [InlineData(32_000)]
    public void A_device_that_delivers_another_rate_still_plays_at_the_right_speed_and_pitch(int actual)
    {
        var (samples, capture) = Record(48_000, 1, actual, 440, 5, holdMs: 3000);
        Assert.Equal(actual, capture.InputRate);
        Assert.InRange(capture.MeasuredRate / actual, 0.98, 1.02);
        // duração gravada x real: 5 s de gravação continuam 5 s, e o tom certo desde o começo
        Assert.InRange(samples.Count / 48_000.0, 4.95, 5.05);
        Assert.InRange(Frequency(samples), 430, 450);
    }

    [Fact]
    public void Stereo_delivered_as_mono_was_the_slow_motion_and_is_now_detected()
    {
        // O sintoma: o aparelho entrega estéreo intercalado e o app lê como mono. Lido assim, o tom de 440 Hz toca a
        // 220 Hz (uma oitava abaixo) e a mensagem dura o dobro: câmera lenta e voz grossa/distorcida.
        var raw = new List<float>();
        for (var i = 0; i < 48_000; i++) { var v = (float)Math.Sin(2 * Math.PI * 440 * i / 48_000); raw.Add(v); raw.Add(v); }
        Assert.InRange(Frequency(raw), 215, 225);
        Assert.InRange(raw.Count / 48_000.0, 1.99, 2.01);

        // Com a correção: o app disse "mono", chegou o dobro de amostras por segundo, e a saída sai certa.
        var (samples, capture) = Record(48_000, 2, 48_000, 440, 4, reportedChannels: 1, holdMs: 3000);
        Assert.Equal(2, capture.InputChannels);
        Assert.Equal(48_000, capture.InputRate);
        Assert.InRange(samples.Count / 48_000.0, 3.95, 4.05);                    // 4 s gravados = 4 s, desde o 1º quadro
        Assert.InRange(Frequency(samples), 430, 450);                              // tom de volta aos 440 Hz
    }

    [Fact]
    public void A_startup_burst_on_a_good_device_does_not_change_anything()
    {
        // O áudio do Android costuma chegar em rajada nos primeiros 300 ms (buffer enchendo) e depois no ritmo certo.
        var samples = new List<float>();
        var capture = new MicCapture(48_000, 1, f => samples.AddRange(f), holdFirstMs: 3000);
        var block = new float[480];
        long delivered = 0, clock = 0;
        for (var i = 0; i < 700; i++)            // 7 s de som
        {
            delivered += 480;
            clock = i < 30 ? delivered * 1_000_000L / 48_000 / 3     // 3× mais rápido que o tempo real no começo (rajada)
                            : Math.Max(clock, delivered * 1_000_000L / 48_000);
            capture.Push(block, clock);
        }
        Assert.Equal(48_000, capture.InputRate);
        Assert.Equal(1, capture.InputChannels);
        Assert.InRange(samples.Count / 48_000.0, 6.9, 7.0);
    }

    [Fact]
    public void One_late_read_at_the_check_does_not_switch_the_rate()
    {
        var capture = new MicCapture(48_000, 1, _ => { });
        var block = new float[480];
        long clock = 0;
        for (var i = 0; i < 300; i++)
        {
            clock += 10_000;
            if (i == 100) clock += 15_000;        // uma leitura atrasada 15 ms, justo na hora da primeira medição
            capture.Push(block, clock);
        }
        Assert.Equal(48_000, capture.InputRate);
        Assert.Equal(1, capture.InputChannels);
    }

    [Fact]
    public void A_wrong_decision_can_be_undone_by_two_agreeing_checks()
    {
        var capture = new MicCapture(48_000, 1, _ => { });
        var block = new float[480];
        long clock = 0;
        // 4 s no ritmo de 24 kHz (muda) e depois 5 s no ritmo certo (volta).
        for (var i = 0; i < 400; i++) { clock += 20_000; capture.Push(block, clock); }
        Assert.Equal(24_000, capture.InputRate);
        for (var i = 0; i < 1500; i++) { clock += 10_000; capture.Push(block, clock); }
        Assert.Equal(48_000, capture.InputRate);
    }

    [Fact]
    public void Interleaved_channels_are_mixed_down_to_mono()
    {
        var (samples, capture) = Record(48_000, 2, 48_000, 440, 2);
        Assert.Equal(48_000, capture.InputRate);
        Assert.InRange(Frequency(samples), 438, 442);
        Assert.InRange(samples.Max(), 0.95, 1.0);   // dois canais iguais não somam acima de 1
    }

    [Fact]
    public void Frames_are_always_960_samples_even_with_odd_block_sizes()
    {
        var sizes = new List<int>();
        var capture = new MicCapture(48_000, 1, f => sizes.Add(f.Length));
        var rng = new Random(3);
        long total = 0;
        for (var i = 0; i < 200; i++)
        {
            var n = rng.Next(1, 1500);
            total += n;
            capture.Push(new float[n], total * 1_000_000L / 48_000);
        }
        Assert.All(sizes, s => Assert.Equal(960, s));
        Assert.Equal(total / 960, sizes.Count);
    }

    [Theory]
    [InlineData(24_100, 48_000, 24_000)]
    [InlineData(47_000, 48_000, 48_000)]
    [InlineData(44_000, 48_000, 44_100)]
    [InlineData(38_000, 16_000, 16_000)] // longe de qualquer taxa padrão: confia na informada
    public void Snap_picks_the_nearest_standard_rate(double measured, int reported, int expected)
        => Assert.Equal(expected, MicCapture.Snap(measured, reported));
}

/// <summary>Da captura ao arquivo SFV1: o que o PC vai abrir tem que durar o que a pessoa falou e soar no tom certo.</summary>
public class VoiceNoteEndToEndTests
{
    private sealed class FakeMic(int actualRate, int channels, int reportedChannels, double tone, double seconds) : ScreenFlow.Infrastructure.Room.IVoiceInput
    {
        public string Description => "microfone de teste";
        public event Action<float[]>? FrameReady;
        public void Start()
        {
            var capture = new MicCapture(48_000, reportedChannels, f => FrameReady?.Invoke(f), holdMs);
            var block = new float[480 * channels];
            long position = 0;
            for (var b = 0; b < (int)(seconds * actualRate / 480); b++)
            {
                for (var i = 0; i < 480; i++)
                    for (var c = 0; c < channels; c++) block[i * channels + c] = (float)(0.5 * Math.Sin(2 * Math.PI * tone * (position + i) / actualRate));
                position += 480;
                capture.Push(block, position * 1_000_000L / actualRate);
            }
        }
        private readonly int holdMs = 3000;
        public void Dispose() { }
    }

    private static (double Seconds, double Hz, int FrameMs, int Rate) Record(int actualRate, int channels, int reportedChannels)
    {
        var recorder = new ScreenFlow.Infrastructure.Room.VoiceNoteRecorder(new FakeMic(actualRate, channels, reportedChannels, 440, 3), autoGain: false);
        recorder.Start();
        var note = recorder.Finish() ?? throw new InvalidOperationException("gravação curta demais");
        var parsed = ScreenFlow.Core.Media.VoiceNote.TryDecode(note.Data) ?? throw new InvalidOperationException("SFV1 inválido");
        var pcm = ScreenFlow.Infrastructure.Room.VoiceNoteAudio.Decode(parsed);
        var crossings = 0;
        for (var i = 1; i < pcm.Length; i++) if (pcm[i - 1] < 0 && pcm[i] >= 0) crossings++;
        return (pcm.Length / 48_000.0, crossings / (pcm.Length / 48_000.0), ScreenFlow.Core.Media.VoiceNote.FrameMs, ScreenFlow.Core.Media.VoiceNote.SampleRate);
    }

    [Theory]
    [InlineData(48_000, 1, 1)] // aparelho certo
    [InlineData(24_000, 1, 1)] // entrega a metade da taxa
    [InlineData(44_100, 1, 1)] // entrega 44,1 kHz
    [InlineData(48_000, 2, 1)] // entrega estéreo dizendo que é mono
    public void The_sfv1_note_lasts_as_long_as_the_speech_and_keeps_the_pitch(int actualRate, int channels, int reportedChannels)
    {
        var (seconds, hz, frameMs, rate) = Record(actualRate, channels, reportedChannels);
        Assert.Equal((20, 48_000), (frameMs, rate));          // o formato que o PC espera: Opus 48 kHz mono, quadros de 20 ms
        Assert.InRange(seconds, 2.9, 3.1);                    // 3 s falados = 3 s no arquivo (antes: 6 s em câmera lenta)
        Assert.InRange(hz, 425, 455);                         // o tom de 440 Hz volta como 440 Hz (antes: 220 Hz, voz grossa)
    }
}
