using Android.Content;
using Android.Hardware.Camera2;
using Android.Media;
using Android.Opengl;
using Android.OS;
using Android.Runtime;
using Android.Views;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Infrastructure.Media;
using Handler = Android.OS.Handler;

namespace ScreenFlow.Phone;

/// <summary>Onde o vídeo é desenhado: as Surfaces do player (uma por faixa: a tela e a câmera).</summary>
public static class VideoSurfaces
{
    private static readonly System.Collections.Concurrent.ConcurrentDictionary<int, Surface> Surfaces = new();
    public static Surface? Get(int track) => Surfaces.GetValueOrDefault(track);
    public static void Set(int track, Surface? surface)
    {
        if (surface is null) Surfaces.TryRemove(track, out _); else Surfaces[track] = surface;
    }
}

/// <summary>
/// Decoder do Android (MediaCodec, normalmente no chip de vídeo). O vídeo vem em Annex B com SPS/PPS (e VPS no HEVC) em cada
/// quadro-chave: o decoder só é configurado num quadro-chave e desenha direto na Surface.
/// </summary>
public sealed class AndroidVideoDecoder : IVideoDecoder
{
    private readonly DecoderRequest _request;
    private readonly Surface _surface;
    private readonly MediaCodec.BufferInfo _info = new();
    private MediaCodec? _codec;
    private int _width, _height;

    private AndroidVideoDecoder(DecoderRequest request, Surface surface)
    {
        _request = request;
        _surface = surface;
        _width = Math.Clamp(request.Width & ~1, 16, 7680);
        _height = Math.Clamp(request.Height & ~1, 16, 4320);
    }

    public static IVideoDecoder? Open(DecoderRequest request)
        => request.Codec != VideoCodec.Av1 && VideoSurfaces.Get(request.Track) is { IsValid: true } surface ? new AndroidVideoDecoder(request, surface) : null;

    public string Description => $"{Quality.CodecLabel(_request.Codec)} · MediaCodec";
    public (int Width, int Height) Size => (_width, _height);

    /// <summary>Os codecs que este celular decodifica (o host escolhe um deles).</summary>
    public static VideoCodec[] Supported()
    {
        var list = new List<VideoCodec>();
        try
        {
            var infos = new MediaCodecList(MediaCodecListKind.RegularCodecs).GetCodecInfos() ?? [];
            if (infos.Any(i => !i.IsEncoder && i.GetSupportedTypes().Any(t => string.Equals(t, MediaFormat.MimetypeVideoHevc, StringComparison.OrdinalIgnoreCase)))) list.Add(VideoCodec.Hevc);
        }
        catch (Java.Lang.Exception) { }
        list.Add(VideoCodec.H264);
        return [.. list];
    }

    public bool Decode(byte[] data, int length, long timestampUs)
    {
        if (!_surface.IsValid) return false;
        if (_codec is null && !Configure(data, length)) return false;
        var codec = _codec!;
        // Espera no máximo 1 ms por um buffer: melhor descartar um quadro atrasado que acumular atraso.
        var input = codec.DequeueInputBuffer(1_000);
        if (input < 0) return false;
        var buffer = codec.GetInputBuffer(input)!;
        buffer.Clear();
        if (length > buffer.Capacity()) { codec.QueueInputBuffer(input, 0, 0, timestampUs, 0); return false; }
        buffer.Put(data, 0, length);
        codec.QueueInputBuffer(input, 0, length, timestampUs, 0);
        var shown = false;
        var waitUs = 2_000L;
        while (true)
        {
            var output = codec.DequeueOutputBuffer(_info, waitUs);
            waitUs = 0;
            if (output >= 0) { codec.ReleaseOutputBuffer(output, true); shown = true; }
            else if (output == (int)MediaCodecInfoState.OutputFormatChanged)
            {
                var format = codec.OutputFormat;
                var cropped = format.ContainsKey("crop-right");
                _width = cropped ? format.GetInteger("crop-right") - format.GetInteger("crop-left") + 1 : format.GetInteger(MediaFormat.KeyWidth);
                _height = cropped ? format.GetInteger("crop-bottom") - format.GetInteger("crop-top") + 1 : format.GetInteger(MediaFormat.KeyHeight);
            }
            else break;
        }
        return shown;
    }

    private bool Configure(byte[] data, int length)
    {
        var nals = AnnexB.Split(data, length);
        var hevc = _request.Codec == VideoCodec.Hevc;
        var mime = hevc ? MediaFormat.MimetypeVideoHevc! : MediaFormat.MimetypeVideoAvc!;
        var format = MediaFormat.CreateVideoFormat(mime, _width, _height)!;
        if (!hevc)
        {
            var sps = nals.FirstOrDefault(n => n.Type264 == 7);
            var pps = nals.FirstOrDefault(n => n.Type264 == 8);
            if (sps is null || pps is null) return false;
            format.SetByteBuffer("csd-0", Java.Nio.ByteBuffer.Wrap(sps.WithStartCode()));
            format.SetByteBuffer("csd-1", Java.Nio.ByteBuffer.Wrap(pps.WithStartCode()));
        }
        else
        {
            var headers = nals.Where(n => n.Type265 is 32 or 33 or 34).ToList();
            if (headers.Count < 3) return false;
            format.SetByteBuffer("csd-0", Java.Nio.ByteBuffer.Wrap([.. headers.SelectMany(h => h.WithStartCode())]));
        }
        format.SetInteger(MediaFormat.KeyFrameRate, Math.Clamp(_request.Fps, 1, 240));
        format.SetInteger(MediaFormat.KeyMaxInputSize, (int)Math.Clamp((long)_width * _height * 2, 1_048_576, 32L * 1024 * 1024));
        format.SetInteger("priority", 0);
        format.SetInteger("low-latency", 1);
        var codec = MediaCodec.CreateDecoderByType(mime)!;
        try { codec.Configure(format, _surface, null, MediaCodecConfigFlags.None); }
        catch (Java.Lang.Exception)
        {
            format.RemoveKey("low-latency");
            codec.Reset();
            codec.Configure(format, _surface, null, MediaCodecConfigFlags.None);
        }
        codec.Start();
        _codec = codec;
        return true;
    }

    public void Dispose()
    {
        try { _codec?.Stop(); } catch (Java.Lang.Exception) { }
        try { _codec?.Release(); } catch (Java.Lang.Exception) { }
        _codec = null;
    }
}

/// <summary>Separa as unidades NAL de um quadro Annex B (00 00 01 / 00 00 00 01).</summary>
public static class AnnexB
{
    public sealed record Nal(byte[] Bytes)
    {
        public int Type264 => Bytes.Length > 0 ? Bytes[0] & 0x1F : -1;
        public int Type265 => Bytes.Length > 0 ? (Bytes[0] >> 1) & 0x3F : -1;
        public byte[] WithStartCode() => [0, 0, 0, 1, .. Bytes];
    }

    public static List<Nal> Split(byte[] data, int length)
    {
        var result = new List<Nal>();
        var start = -1;
        for (var i = 0; i + 2 < length; i++)
        {
            if (data[i] != 0 || data[i + 1] != 0 || data[i + 2] != 1) continue;
            if (start >= 0)
            {
                var end = i;
                while (end > start && data[end - 1] == 0) end--;
                result.Add(new Nal(data[start..end]));
            }
            start = i + 3;
            i += 2;
        }
        if (start >= 0 && start < length) result.Add(new Nal(data[start..length]));
        return result;
    }
}

/// <summary>Os encoders do aparelho e a ligação de um deles a uma Surface de entrada.</summary>
public sealed class SurfaceEncoder : IVideoEncoding
{
    private readonly MediaCodec _codec;
    private readonly Action<EncodedPacket> _onPacket;
    private readonly Action<SurfaceEncoder> _detach;
    private readonly Thread _thread;
    private volatile bool _stop;

    public static IReadOnlyList<EncoderInfo> List()
    {
        var list = new List<EncoderInfo>();
        foreach (var info in new MediaCodecList(MediaCodecListKind.RegularCodecs).GetCodecInfos() ?? [])
        {
            if (!info.IsEncoder) continue;
            foreach (var type in info.GetSupportedTypes())
            {
                VideoCodec? codec = type.Equals(MediaFormat.MimetypeVideoAvc, StringComparison.OrdinalIgnoreCase) ? VideoCodec.H264
                    : type.Equals(MediaFormat.MimetypeVideoHevc, StringComparison.OrdinalIgnoreCase) ? VideoCodec.Hevc : null;
                if (codec is null) continue;
                var video = info.GetCapabilitiesForType(type)?.VideoCapabilities;
                if (video is null) continue;
                var hardware = OperatingSystem.IsAndroidVersionAtLeast(29) ? info.IsHardwareAccelerated : !info.Name.StartsWith("OMX.google", StringComparison.OrdinalIgnoreCase);
                list.Add(new EncoderInfo(info.Name, codec.Value, hardware, video.SupportedWidths!.Upper!.JavaCast<Java.Lang.Integer>()!.IntValue(), video.SupportedHeights!.Upper!.JavaCast<Java.Lang.Integer>()!.IntValue()));
            }
        }
        return list;
    }

    public Surface Input { get; }

    public SurfaceEncoder(EncoderSettings settings, Action<EncodedPacket> onPacket, Action<SurfaceEncoder> detach)
    {
        _onPacket = onPacket;
        _detach = detach;
        var mime = settings.Codec == VideoCodec.Hevc ? MediaFormat.MimetypeVideoHevc! : MediaFormat.MimetypeVideoAvc!;
        _codec = MediaCodec.CreateByCodecName(settings.EncoderName)!;
        try
        {
            // Taxa constante: os picos da taxa variável se perdem pela internet. Nem todo codificador aceita.
            try { _codec.Configure(Format(mime, settings, constantRate: true), null, null, MediaCodecConfigFlags.Encode); }
            catch (Java.Lang.Exception exception)
            {
                Log.Info($"O codificador não aceitou taxa constante: {exception.Message}");
                _codec.Reset();
                _codec.Configure(Format(mime, settings, constantRate: false), null, null, MediaCodecConfigFlags.Encode);
            }
            Input = _codec.CreateInputSurface()!;
            _codec.Start();
        }
        catch { _codec.Release(); throw; }
        _thread = new Thread(Drain) { IsBackground = true, Name = "ScreenFlow encoder" };
        _thread.Start();
    }

    private static MediaFormat Format(string mime, EncoderSettings settings, bool constantRate)
    {
        var format = MediaFormat.CreateVideoFormat(mime, settings.Width, settings.Height)!;
        format.SetInteger(MediaFormat.KeyColorFormat, 0x7F000789); // COLOR_FormatSurface
        format.SetInteger(MediaFormat.KeyBitRate, settings.BitrateKbps * 1000);
        format.SetInteger(MediaFormat.KeyFrameRate, settings.Fps);
        // A tela entrega quadros no ritmo do visor (60 a 120 Hz) e o KeyFrameRate é só uma dica. Sem este limite, "15 FPS"
        // saía com 60 ou mais, e a taxa de bits várias vezes maior que a escolhida.
        format.SetFloat("max-fps-to-encoder", settings.Fps);
        if (constantRate) format.SetInteger("bitrate-mode", 2); // CBR
        format.SetInteger(MediaFormat.KeyIFrameInterval, 3);
        // Tela parada não gera quadros: repete o último para quem entra agora receber imagem.
        format.SetLong("repeat-previous-frame-after", 100_000);
        format.SetInteger("priority", 0);
        // Sem quadros B: cada quadro sai na ordem em que entrou (ao vivo, reordenar só atrapalha quem assiste).
        format.SetInteger("max-bframes", 0);
        return format;
    }

    public string? Failure { get; private set; }

    private void Drain()
    {
        var info = new MediaCodec.BufferInfo();
        var frames = new EncodedFrameAssembler();
        try
        {
            while (!_stop)
            {
                var index = _codec.DequeueOutputBuffer(info, 20_000);
                if (index < 0) continue;
                var buffer = _codec.GetOutputBuffer(index)!;
                var keyframe = (info.Flags & MediaCodecBufferFlags.KeyFrame) != 0;
                var data = new byte[Math.Max(0, info.Size)];
                if (data.Length > 0)
                {
                    buffer.Position(info.Offset);
                    buffer.Get(data, 0, data.Length);
                }
                var config = (info.Flags & MediaCodecBufferFlags.CodecConfig) != 0;
                var partial = (info.Flags & (MediaCodecBufferFlags)8 /* BUFFER_FLAG_PARTIAL_FRAME */) != 0;
                _codec.ReleaseOutputBuffer(index, false);
                if (frames.Add(data, keyframe, config, partial) is { } frame) _onPacket(new EncodedPacket(frame.Data, frame.Keyframe, MediaClock.NowUs));
            }
        }
        catch (Exception exception)
        {
            if (!_stop) { Failure = "O encoder de vídeo parou: " + exception.Message; Log.Warn(Failure); }
        }
    }

    public bool TryUpdateBitrate(int kbps) => Set("video-bitrate", kbps * 1000);
    public void RequestKeyframe() => Set("request-sync", 0);

    private bool Set(string key, int value)
    {
        if (_stop) return false;
        try
        {
            using var bundle = new Bundle();
            bundle.PutInt(key, value);
            _codec.SetParameters(bundle);
            return true;
        }
        catch (Java.Lang.Exception) { return false; }
    }

    public void Dispose()
    {
        if (_stop) return;
        _stop = true;
        _thread.Join(1000);
        _detach(this);
        try { _codec.Stop(); } catch (Java.Lang.Exception) { }
        _codec.Release();
        Input.Release();
    }
}
