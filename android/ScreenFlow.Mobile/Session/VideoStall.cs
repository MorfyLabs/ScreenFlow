namespace ScreenFlow.Infrastructure.Session;

/// <summary>Em que etapa o vídeo da tela parou (conectado, mas sem imagem). Igual ao do player do PC.</summary>
public enum VideoStall
{
    /// <summary>Nenhum pacote chega: a rede não entrega (NAT, firewall ou UDP bloqueado).</summary>
    NoPackets,
    /// <summary>Outras coisas chegam (o som), mas o vídeo não: quem transmite parou de mandar a imagem, ou ela se perde toda.</summary>
    NoVideo,
    /// <summary>Chegam pacotes de vídeo, mas nenhum quadro fecha: perda demais.</summary>
    Incomplete,
    /// <summary>Os quadros fecham, mas o decoder não mostra nada.</summary>
    NoImage,
}

/// <summary>
/// Vigia a chegada do vídeo e diz em que etapa ele parou (o mesmo critério do player do PC): 4 s sem imagem e a etapa
/// é a primeira que está calada, na ordem pacote → pacote de vídeo → quadro montado → imagem na tela. Quem transmite
/// reenvia a tela parada a cada 100 ms, então silêncio por segundos é sempre um problema.
/// </summary>
public sealed class VideoStallWatch(long startedUs)
{
    public const long PatienceUs = 4_000_000;
    private long _packet, _videoPacket, _frame, _image;

    public void NotePacket(long nowUs) => Volatile.Write(ref _packet, nowUs);
    public void NoteVideoPacket(long nowUs) => Volatile.Write(ref _videoPacket, nowUs);
    public void NoteFrame(long nowUs) => Volatile.Write(ref _frame, nowUs);
    public void NoteImage(long nowUs) => Volatile.Write(ref _image, nowUs);

    /// <summary>A etapa em que parou, ou null se a imagem está chegando (ou a transmissão não tem vídeo).</summary>
    public VideoStall? Evaluate(long nowUs, bool videoEnabled)
    {
        bool Quiet(long at) { var value = Volatile.Read(ref at); return nowUs - (value == 0 ? startedUs : value) >= PatienceUs; }
        if (!videoEnabled || !Quiet(Volatile.Read(ref _image))) return null;
        if (Quiet(Volatile.Read(ref _packet))) return VideoStall.NoPackets;
        if (Quiet(Volatile.Read(ref _videoPacket))) return VideoStall.NoVideo;
        if (Quiet(Volatile.Read(ref _frame))) return VideoStall.Incomplete;
        return VideoStall.NoImage;
    }

    /// <summary>O texto de cada etapa, para a tela (o mesmo do player do PC).</summary>
    public static string Title(VideoStall stall) => "O vídeo não está chegando";

    public static string Explanation(VideoStall stall) => stall switch
    {
        VideoStall.NoPackets => "Nada chega deste computador: a rede não está entregando (firewall, NAT ou UDP bloqueado). Na VPN, confira se os dois estão conectados.",
        VideoStall.NoVideo => "A conexão funciona, mas a imagem não está vindo. Peça para quem transmite parar e começar de novo.",
        VideoStall.Incomplete => "Chegam pedaços do vídeo, mas nenhum quadro fecha: a rede está perdendo pacotes demais. Tente uma qualidade menor.",
        _ => "O vídeo chega, mas este celular não consegue mostrar. Peça para quem transmite usar H.264.",
    };
}
