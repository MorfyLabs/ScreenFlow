using ScreenFlow.Core.Control;
using ScreenFlow.Core.Media;
using ScreenFlow.Infrastructure.Room;

namespace ScreenFlow.Infrastructure.Media;

/// <summary>Preenche <c>count</c> amostras float (48 kHz, estéreo intercalado) a partir de <c>offset</c> e devolve quantas.</summary>
public delegate int AudioRead(float[] buffer, int offset, int count);

/// <summary>
/// As peças de som do aparelho. O app Android registra AudioRecord e AudioTrack aqui ao abrir; nos testes (Linux) ficam
/// vazias e a voz é decodificada sem tocar.
/// </summary>
public static class AudioDevices
{
    /// <summary>Abre o microfone. Lança se não houver permissão ou microfone.</summary>
    public static Func<IVoiceInput>? OpenMicrophone { get; set; }

    /// <summary>Abre a saída da voz, que puxa o som de <see cref="AudioRead"/> até ser descartada.</summary>
    public static Func<AudioRead, IDisposable>? OpenVoiceOutput { get; set; }

    /// <summary>Abre a saída do som da transmissão que está sendo assistida.</summary>
    public static Func<AudioRead, IDisposable>? OpenStreamOutput { get; set; }
}

public readonly record struct AudioPacket(byte[] Data, long TimestampUs);

/// <summary>De onde vem o som transmitido (o som do aparelho, o microfone, ou os dois).</summary>
/// <summary>Toques neste aparelho a pedido de quem assiste.</summary>
public interface IRemoteTouch
{
    /// <summary>Executa entrada já liberada. A posição vem de 0 a 65535 sobre o vídeo de <paramref name="videoWidth"/> x <paramref name="videoHeight"/>.</summary>
    void Apply(IReadOnlyList<RemoteInputEvent> events, int videoWidth, int videoHeight);

    /// <summary>Esquece o que estava no meio (o dedo ainda encostado, o Shift apertado).</summary>
    void Reset();
}

/// <summary>Uma captura em que dá para calar o microfone e o som dos apps separadamente, sem parar a transmissão.</summary>
public interface ILiveMix
{
    bool HasMicrophone { get; }
    bool HasAppSound { get; }
    bool MicrophoneMuted { get; set; }
    bool AppSoundMuted { get; set; }
}

public interface IAudioSource : IDisposable
{
    AudioProfile Profile { get; }

    /// <summary>Nível e espectro do que está sendo capturado.</summary>
    AudioMeter Meter { get; }

    /// <summary>Pausado: continua medindo, mas não codifica nem envia (ninguém assistindo).</summary>
    bool Paused { get; set; }

    string Description { get; }

    event Action<AudioPacket>? PacketReady;

    void Start();
}

public readonly record struct EncodedPacket(byte[] Data, bool Keyframe, long TimestampUs);

public sealed record EncoderSettings(string EncoderName, VideoCodec Codec, int Width, int Height, int Fps, int BitrateKbps);

/// <summary>Um encoder de vídeo do aparelho.</summary>
public sealed record EncoderInfo(string Name, VideoCodec Codec, bool Hardware, int MaxWidth, int MaxHeight);

/// <summary>
/// O que é filmado: a tela do celular ou a câmera. No Android a imagem vai direto da fonte para a Surface do encoder,
/// então a fonte abre o próprio encoder e entrega os quadros prontos.
/// </summary>
public interface IVideoSource : IDisposable
{
    /// <summary>"Tela do celular" ou "Câmera traseira".</summary>
    string Description { get; }

    /// <summary>Tamanho da origem agora (muda quando o celular gira).</summary>
    (int Width, int Height) Size { get; }

    /// <summary>O sistema ou a pessoa encerrou a captura (parou pelo Android, por exemplo): não volta sozinha.</summary>
    bool Lost { get; }

    /// <summary>Liga a captura com este encoder. Lança se o encoder recusar o formato.</summary>
    IVideoEncoding Open(EncoderSettings settings, Action<EncodedPacket> onPacket);
}

/// <summary>Uma captura ligada. Descartar para o encoder e solta a Surface.</summary>
public interface IVideoEncoding : IDisposable
{
    /// <summary>O encoder parou com erro (o motivo).</summary>
    string? Failure { get; }

    bool TryUpdateBitrate(int kbps);
    void RequestKeyframe();
}

/// <summary>O decoder que a sessão precisa abrir. O tamanho e o FPS são os anunciados pelo host.</summary>
public sealed record DecoderRequest(int Track, VideoCodec Codec, int Width, int Height, int Fps);

/// <summary>Decodifica uma faixa de vídeo e desenha direto na tela, sem passar os pixels pelo C#.</summary>
public interface IVideoDecoder : IDisposable
{
    string Description { get; }

    /// <summary>Tamanho da imagem que está saindo.</summary>
    (int Width, int Height) Size { get; }

    /// <summary>Decodifica um quadro Annex B. true se algum quadro foi desenhado.</summary>
    bool Decode(byte[] data, int length, long timestampUs);
}
