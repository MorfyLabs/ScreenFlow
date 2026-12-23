using System.Buffers.Binary;
using System.Text.Json;
using System.Text.Json.Serialization;
using ScreenFlow.Core.Media;

namespace ScreenFlow.Core.Protocol;

/// <summary>
/// Mensagens do canal de controle TCP (porta 47801). Cada mensagem é um JSON precedido de 4 bytes (big-endian) de tamanho.
/// Fluxo: Hello → Challenge → Auth → (aprovação) → Welcome | Rejected. Depois: Ping/Pong, Stats, Nack, KeyframeRequest, StreamConfig, Bye.
/// Desde a 1.2.0, quando os dois lados anunciam "remote-control": o host manda <see cref="RemoteStateMessage"/>,
/// <see cref="MediaStateMessage"/> e <see cref="AudioAppsMessage"/>, e quem assiste pede <see cref="QualityRequestMessage"/>,
/// <see cref="MediaCommandMessage"/> e <see cref="AudioAppsRequestMessage"/>. Um tipo desconhecido vira
/// <see cref="UnknownControlMessage"/> e é ignorado (as versões até a 1.1.1 derrubavam a conexão).
/// </summary>
/// <remarks>
/// Servidor (1.4.1): quem transmite abre a conexão com o servidor e manda <see cref="PublishMessage"/>; o servidor confere a
/// senha (Challenge/Auth) e responde <see cref="PublishAcceptedMessage"/>. Daí os papéis se invertem na mesma conexão: o
/// servidor faz o papel de quem assiste (Hello → Challenge → Auth → Welcome) e conta quem está assistindo por ele com
/// <see cref="AudienceMessage"/>. Quem assiste pelo servidor manda o <see cref="HelloMessage.StreamId"/> da transmissão.
/// </remarks>
[JsonPolymorphic(TypeDiscriminatorPropertyName = "t")]
[JsonDerivedType(typeof(HelloMessage), "hello")]
[JsonDerivedType(typeof(ChallengeMessage), "challenge")]
[JsonDerivedType(typeof(AuthMessage), "auth")]
[JsonDerivedType(typeof(WelcomeMessage), "welcome")]
[JsonDerivedType(typeof(RejectedMessage), "rejected")]
[JsonDerivedType(typeof(PendingApprovalMessage), "pending")]
[JsonDerivedType(typeof(StreamConfigMessage), "config")]
[JsonDerivedType(typeof(PingMessage), "ping")]
[JsonDerivedType(typeof(PongMessage), "pong")]
[JsonDerivedType(typeof(StatsMessage), "stats")]
[JsonDerivedType(typeof(NackMessage), "nack")]
[JsonDerivedType(typeof(KeyframeRequestMessage), "keyframe")]
[JsonDerivedType(typeof(BandwidthTestRequestMessage), "bwtest")]
[JsonDerivedType(typeof(BandwidthTestResultMessage), "bwresult")]
[JsonDerivedType(typeof(ByeMessage), "bye")]
[JsonDerivedType(typeof(RemoteStateMessage), "remote")]
[JsonDerivedType(typeof(MediaStateMessage), "media")]
[JsonDerivedType(typeof(AudioAppsMessage), "apps")]
[JsonDerivedType(typeof(QualityRequestMessage), "setquality")]
[JsonDerivedType(typeof(MediaCommandMessage), "mediacmd")]
[JsonDerivedType(typeof(AudioAppsRequestMessage), "setapps")]
[JsonDerivedType(typeof(MediaCommandResultMessage), "mediaresult")]
[JsonDerivedType(typeof(PublishMessage), "publish")]
[JsonDerivedType(typeof(PublishAcceptedMessage), "published")]
[JsonDerivedType(typeof(AudienceMessage), "audience")]
[JsonDerivedType(typeof(ControlGrantMessage), "ctlgrant")]
[JsonDerivedType(typeof(ControlRequestMessage), "ctlask")]
[JsonDerivedType(typeof(ControlInputMessage), "ctlinput")]
[JsonDerivedType(typeof(TunnelMessage), "tunnel")]
public abstract record ControlMessage;

/// <summary>Uma mensagem de um tipo que esta versão não conhece (de uma versão mais nova). Não é enviada: só lida e ignorada.</summary>
public sealed record UnknownControlMessage(string Type) : ControlMessage;

public sealed record HelloMessage(
    int Protocol,
    string AppVersion,
    string ViewerName,
    VideoCodec[] Decoders,
    int MaxWidth,
    int MaxHeight,
    int MaxFps,
    int UdpPort,
    string PublicKey,
    string[]? Features = null,
    string? StreamId = null) : ControlMessage
{
    public bool Supports(string feature) => Features is not null && Features.Contains(feature, StringComparer.OrdinalIgnoreCase);
}

/// <summary>
/// (1.4.1) Quem transmite se apresenta ao servidor. <paramref name="StreamId"/> é o id da pessoa na sala, então quem vê
/// a pessoa ao vivo na sala sabe qual transmissão pedir ao servidor.
/// </summary>
public sealed record PublishMessage(
    int Protocol,
    string AppVersion,
    string HostName,
    string StreamId,
    string PublicKey,
    StreamMode Mode,
    bool CameraOverlay = false,
    bool AudioEnabled = true,
    string[]? Features = null) : ControlMessage;

/// <summary>(1.4.1) O servidor aceitou a transmissão. A seguir ele manda o Hello, no papel de quem assiste.</summary>
public sealed record PublishAcceptedMessage(string ServerName, string ServerVersion) : ControlMessage;

/// <summary>
/// (1.4.1) Do servidor para quem transmite: quantas pessoas estão assistindo por ele, os nomes, e o que todas conseguem
/// decodificar (o codec e o tamanho do vídeo valem para todo mundo). Com 0 pessoas, quem transmite para de capturar.
/// </summary>
public sealed record AudienceMessage(int Viewers, string[] Names, VideoCodec[] Decoders, int MaxWidth, int MaxHeight, int MaxFps) : ControlMessage;

/// <param name="MembersOnly">
/// (1.6.0) A transmissão é só para quem está no servidor de quem transmite: a prova do <see cref="AuthMessage"/> leva o
/// acesso do servidor (<see cref="ScreenFlow.Core.Room.StreamAccess"/>) e a assinatura de quem assiste. Hosts antigos não mandam.
/// </param>
/// <param name="HostKey">
/// (Segurança, "host-auth-v1") A chave de assinatura persistente do host (base64), só quando quem assiste anunciou o recurso
/// no Hello. Hosts antigos não mandam.
/// </param>
/// <param name="HostSignature">(Segurança) A assinatura do host sobre esta conexão (<see cref="ScreenFlow.Core.Security.HostAuth.Statement"/>).</param>
public sealed record ChallengeMessage(string HostName, string PublicKey, string Nonce, bool PinRequired, bool MembersOnly = false,
    string? HostKey = null, string? HostSignature = null) : ControlMessage;

/// <param name="Member">(1.6.0) Só nas transmissões só para membros: o id de quem assiste na sala ("N").</param>
/// <param name="MemberKey">(1.6.0) A chave de assinatura dos servidores de quem assiste (base64).</param>
/// <param name="MemberSignature">(1.6.0) A assinatura da transcrição (<see cref="ScreenFlow.Core.Room.StreamAccess.MemberStatement"/>).</param>
public sealed record AuthMessage(string Proof, string? Member = null, string? MemberKey = null, string? MemberSignature = null) : ControlMessage;

public sealed record PendingApprovalMessage(string Message) : ControlMessage;

/// <param name="Features">Recursos do host (<see cref="StreamModes.HostFeatures"/>, 1.1.1). Hosts antigos não mandam.</param>
public sealed record WelcomeMessage(string HostName, string SessionSalt, int MediaPort, StreamConfigMessage Stream, string[]? Features = null) : ControlMessage
{
    public bool Supports(string feature) => Features is not null && Features.Contains(feature, StringComparer.OrdinalIgnoreCase);
}

public sealed record RejectedMessage(string Code, string Message) : ControlMessage
{
    public const string VersionMismatch = "version";
    public const string WrongPin = "pin";
    public const string Denied = "denied";
    public const string NoCodec = "codec";
    public const string Busy = "busy";
    public const string Throttled = "throttled";

    /// <summary>(1.5.0) A transmissão pedida não está no servidor (ainda): quem espera o host voltar continua esperando.</summary>
    public const string NotFound = "notfound";
}

public sealed record StreamConfigMessage(
    VideoCodec Codec,
    int Width,
    int Height,
    int Fps,
    int BitrateKbps,
    bool AudioEnabled,
    int AudioSampleRate,
    int AudioChannels,
    string EncoderName,
    string Reason,
    bool VideoEnabled = true,
    StreamMode Mode = StreamMode.Screen,
    bool CameraOverlay = false) : ControlMessage;

public sealed record PingMessage(long ViewerTimeUs) : ControlMessage;

public sealed record PongMessage(long ViewerTimeUs, long HostTimeUs) : ControlMessage;

/// <param name="JitterMs">Jitter de chegada dos pacotes de mídia (RFC 3550), medido por quem assiste. Fica no fim e
/// com padrão 0: versões antigas ignoram o campo novo e uma mensagem antiga sem ele chega como 0 (desconhecido).</param>
public sealed record StatsMessage(
    double LossRate,
    double RoundTripMs,
    double ReceivedKbps,
    double DecodeFps,
    double LatencyMs,
    double JitterMs = 0) : ControlMessage;

/// <param name="Track">Faixa de vídeo (<see cref="VideoTrack"/>): 0 é a tela, 1 é a câmera junto com a tela (1.1.0).</param>
public sealed record NackMessage(uint FrameId, ushort[] Missing, int Track = VideoTrack.Main) : ControlMessage;

/// <param name="Track">Faixa de vídeo (<see cref="VideoTrack"/>): 0 é a tela, 1 é a câmera junto com a tela (1.1.0).</param>
public sealed record KeyframeRequestMessage(string Reason, int Track = VideoTrack.Main) : ControlMessage;

public sealed record BandwidthTestRequestMessage(int Seconds, int TargetMbps) : ControlMessage;

public sealed record BandwidthTestResultMessage(double ReceivedMbps, double LossRate, int Seconds) : ControlMessage;

/// <summary>
/// Despedida: a conexão acaba. Desde a 1.5.0 ela diz se é de vez ou se quem assiste pode esperar: o host está trocando de
/// modo (tela, câmera, festa de música) ou encerrou e pode começar outra transmissão. Quem assiste com a 1.5.0 fica
/// esperando por até <paramref name="ResumeSeconds"/> e entra sozinho na transmissão nova, sem sair e entrar de novo.
/// Versões antigas só leem <paramref name="Reason"/> (os outros campos chegam como propriedades desconhecidas e são
/// ignorados).
/// </summary>
/// <param name="Code">(1.5.0) Por que acabou (<see cref="Ended"/>, <see cref="Switching"/>, <see cref="Removed"/>,
/// <see cref="ServerStopped"/>). Null nas versões antigas: vale como "acabou de vez".</param>
/// <param name="ResumeSeconds">(1.5.0) Por quanto tempo vale esperar o host voltar. 0: acabou de vez.</param>
/// <param name="NextMode">(1.5.0) Na troca de modo, o modo novo (para a mensagem "Trocando para a festa de música…").</param>
public sealed record ByeMessage(string Reason, string? Code = null, int ResumeSeconds = 0, StreamMode? NextMode = null) : ControlMessage
{
    /// <summary>O host encerrou a transmissão (pode começar outra).</summary>
    public const string Ended = "ended";

    /// <summary>O host está trocando de modo: volta em poucos segundos.</summary>
    public const string Switching = "switch";

    /// <summary>O host tirou esta pessoa da transmissão: nunca espera.</summary>
    public const string Removed = "removed";

    /// <summary>O servidor ScreenFlow foi desligado.</summary>
    public const string ServerStopped = "server";

    /// <summary>Quanto tempo, no máximo, quem assiste espera o host voltar (um valor maior que chegue é cortado aqui).</summary>
    public const int MaxResumeSeconds = 600;

    /// <summary>Quanto o host pede para esperar depois de encerrar (dá tempo de escolher outro modo e começar).</summary>
    public const int EndedResumeSeconds = 180;

    /// <summary>Quanto o host pede para esperar numa troca de modo.</summary>
    public const int SwitchResumeSeconds = 45;

    /// <summary>Quem assiste pode esperar o host voltar (e entrar sozinho na próxima transmissão).</summary>
    public bool CanResume => ResumeSeconds > 0 && Code is not Removed and not ServerStopped;

    /// <summary>A espera pedida, limitada a <see cref="MaxResumeSeconds"/>.</summary>
    public TimeSpan ResumeWindow => TimeSpan.FromSeconds(Math.Clamp(ResumeSeconds, 0, MaxResumeSeconds));
}

// ───────────────────────── Controles de quem assiste (1.2.0) ─────────────────────────

/// <summary>
/// O que quem assiste pode fazer agora, e as qualidades que dá para pedir. Cada "Can" já junta a permissão de quem
/// transmite e se faz sentido (na festa de música não há qualidade de vídeo; na festa de um app só não há apps para tirar).
/// </summary>
/// <param name="Resolutions">Resoluções da tela ("720p", "1080p"...). Vazio no modo câmera.</param>
/// <param name="FrameRates">FPS da tela. Vazio no modo câmera.</param>
/// <param name="CameraQualities">Formatos da câmera (resolução e FPS juntos). Vazio no modo tela.</param>
/// <param name="Resolution">A qualidade escolhida agora (o controle adaptativo pode estar mandando menos).</param>
public sealed record RemoteStateMessage(
    bool CanChangeQuality,
    bool CanControlMedia,
    bool CanChooseApps,
    string[] Resolutions,
    int[] FrameRates,
    RemoteQuality[] CameraQualities,
    string Resolution,
    int Fps,
    bool Adaptive) : ControlMessage
{
    public static RemoteStateMessage Disabled { get; } = new(false, false, false, [], [], [], string.Empty, 0, true);
}

public sealed record RemoteQuality(string Resolution, int Fps);

/// <summary>O que está tocando no PC de quem transmite (pelos controles de mídia do Windows). Vazio: nada tocando.</summary>
/// <param name="PositionSeconds">A posição na hora em que a mensagem saiu; quem assiste anda com o relógio dele a partir daí.</param>
/// <param name="Cover">A capa, em JPEG pequeno (base64), ou null.</param>
/// <param name="SessionKey">
/// (1.4.0) Qual sessão de mídia do host é esta: muda quando o host passa a controlar outro app. Um comando com outra chave
/// é recusado, para nunca mexer num app que não é o que está sendo transmitido. Hosts antigos não mandam.
/// </param>
/// <param name="SeekStartSeconds">(1.4.0) Começo do trecho em que dá para buscar (0 para quase tudo).</param>
/// <param name="SeekEndSeconds">(1.4.0) Fim do trecho em que dá para buscar. 0: o trecho é o vídeo inteiro (0 até a duração).</param>
/// <param name="Live">(1.4.0) Conteúdo ao vivo: a duração pode crescer e a busca vale só no trecho informado.</param>
/// <param name="NoSeek">(1.4.0) Por que não dá para buscar (<see cref="MediaSeek"/>), ou null.</param>
/// <param name="Volume">(1.8.3) O volume do app que está tocando no PC de quem transmite (0 a 1), ou null se não dá para mudar.</param>
public sealed record MediaStateMessage(
    string AppName,
    string Title,
    string Artist,
    bool Playing,
    double PositionSeconds,
    double DurationSeconds,
    bool CanPrevious,
    bool CanNext,
    bool CanPlayPause,
    bool CanSeek,
    string? Cover = null,
    string? SessionKey = null,
    double SeekStartSeconds = 0,
    double SeekEndSeconds = 0,
    bool Live = false,
    string? NoSeek = null,
    double? Volume = null) : ControlMessage
{
    public static MediaStateMessage None { get; } = new(string.Empty, string.Empty, string.Empty, false, 0, 0, false, false, false, false);

    [JsonIgnore]
    public bool Available => AppName.Length > 0 || Title.Length > 0;
}

/// <summary>Os apps que estão tocando som no PC de quem transmite, e quais ficam fora da transmissão.</summary>
public sealed record AudioAppsMessage(RemoteAudioApp[] Apps) : ControlMessage;

public sealed record RemoteAudioApp(string Exe, string Name, bool Excluded, bool Playing);

/// <summary>Quem assiste pede outra qualidade. Vale para a transmissão toda (um encoder só para todo mundo).</summary>
/// <param name="From">(1.4.1) Quem pediu, quando o pedido passa pelo servidor (o host vê o nome da pessoa, não o do servidor).</param>
public sealed record QualityRequestMessage(string Resolution, int Fps, bool Adaptive, string? From = null) : ControlMessage;

/// <summary>Quem assiste pede voltar, pausar ou tocar, pular ou ir para um ponto da música ou do vídeo.</summary>
/// <param name="RequestId">(1.4.0) Número do pedido, para a resposta (<see cref="MediaCommandResultMessage"/>) e para o host ignorar repetidos.</param>
/// <param name="SessionKey">(1.4.0) A <see cref="MediaStateMessage.SessionKey"/> que quem assiste estava vendo.</param>
/// <param name="DeltaSeconds">(1.4.0) Só em <see cref="SkipBy"/>: quanto andar (negativo volta).</param>
/// <param name="From">(1.4.1) Quem pediu, quando o pedido passa pelo servidor.</param>
public sealed record MediaCommandMessage(string Command, double PositionSeconds = 0, long RequestId = 0, string? SessionKey = null, double DeltaSeconds = 0,
    string? From = null) : ControlMessage
{
    public const string PlayPause = "playpause";
    public const string Previous = "previous";
    public const string Next = "next";
    public const string Seek = "seek";

    /// <summary>(1.8.3) Muda o volume do app que está tocando: o nível (0 a 1) vai em <see cref="PositionSeconds"/>.</summary>
    public const string SetVolume = "volume";

    /// <summary>(1.4.0) Avança ou volta <see cref="DeltaSeconds"/> a partir da posição de agora no host.</summary>
    public const string SkipBy = "skip";
}

/// <summary>
/// (1.4.0) O host conta a quem pediu como o comando terminou: feito (com a posição conferida depois da busca), recusado
/// pelo app, sem confirmação ou indisponível. Só vai para quem anunciou <see cref="Media.StreamModes.FeatureMediaSeek"/>.
/// </summary>
/// <param name="Outcome">Um dos <see cref="MediaSeek"/>.Outcome*.</param>
/// <param name="PositionSeconds">A posição lida no app depois do comando (0 se não leu).</param>
public sealed record MediaCommandResultMessage(long RequestId, string Command, string Outcome, double PositionSeconds = 0) : ControlMessage;

/// <summary>Quem assiste escolhe os apps (da lista que o host mandou) que ficam fora do som da transmissão.</summary>
/// <param name="From">(1.4.1) Quem pediu, quando o pedido passa pelo servidor.</param>
public sealed record AudioAppsRequestMessage(string[] Excluded, string? From = null) : ControlMessage;

// ───────────────────────── Controle remoto do PC (1.6.0) ─────────────────────────

/// <summary>
/// Do host para uma pessoa: o que ela pode controlar agora (<c>Scope</c> é um <c>RemoteControlScope</c>; 0 = nada, o controle
/// foi desligado). Só quem transmite manda isto; quem assiste nunca liga o controle em si mesma.
/// </summary>
public sealed record ControlGrantMessage(int Scope, string? Note = null) : ControlMessage
{
    /// <summary>Liberou mouse e teclado, mas o PC de quem transmite não tem o driver do controle de jogo.</summary>
    public const string NoteNoGamepadDriver = "no-gamepad-driver";

    /// <summary>(1.6.3) O cargo da pessoa no servidor não deixa pedir controle remoto (resposta ao pedido).</summary>
    public const string NoteNotAllowed = "not-allowed";

    /// <summary>
    /// (Segurança) Quem transmite recusou o pedido (ou ele chegou durante a espera depois de uma recusa). Apps antigos ignoram a
    /// nota e só veem o escopo, que não muda.
    /// </summary>
    public const string NoteDenied = "denied";
}

/// <summary>
/// De quem assiste para o host: pede para controlar. É só um pedido; o host escolhe se libera e o que libera.
/// <paramref name="Scope"/> (segurança): o que a pessoa quer (um <c>RemoteControlScope</c>). Apps antigos não mandam: vale
/// mouse e teclado, e o controle de jogo se <paramref name="WantsGamepad"/>.
/// </summary>
public sealed record ControlRequestMessage(bool WantsGamepad = false, int? Scope = null) : ControlMessage
{
    /// <summary>O que foi pedido, já dentro do que existe (mouse, teclado e controle de jogo).</summary>
    public int RequestedScope => Scope is { } scope ? scope & 7 : 1 | 2 | (WantsGamepad ? 4 : 0);
}

/// <summary>De quem assiste para o host: eventos de entrada selados com a chave da sessão (<c>InputSealer</c>).</summary>
public sealed record ControlInputMessage(long Sequence, string Data) : ControlMessage;

/// <summary>
/// (2.0.3) Um quadro do controle remoto que o servidor só repassa. <paramref name="Peer"/> é a pessoa, do lado de quem
/// transmite (vazio do lado de quem assiste).
/// </summary>
public sealed record TunnelMessage(string Peer, string Data) : ControlMessage;

public static class ControlFraming
{
    public const int MaximumMessageBytes = 256 * 1024;

    /// <summary>
    /// (Segurança) Teto das mensagens antes da autenticação (Hello, Challenge, Auth, Publish, Welcome): todas cabem com folga
    /// em poucos KB, e quem ainda não provou nada não faz o outro lado reservar 256 KB por conexão.
    /// </summary>
    public const int HandshakeMaximumMessageBytes = 16 * 1024;

    /// <summary>A memória do corpo cresce aos pedaços, conforme os bytes chegam (não pelo tamanho anunciado no cabeçalho).</summary>
    private const int ReadChunkBytes = 16 * 1024;

    private static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        Converters = { new JsonStringEnumConverter() },
    };

    /// <summary>Só o JSON, sem o tamanho na frente (vai cifrado dentro do canal do controle remoto).</summary>
    public static byte[] SerializeBody(ControlMessage message) => JsonSerializer.SerializeToUtf8Bytes(message, Options);

    public static byte[] Serialize(ControlMessage message)
    {
        var json = SerializeBody(message);
        var frame = new byte[4 + json.Length];
        BinaryPrimitives.WriteInt32BigEndian(frame, json.Length);
        json.CopyTo(frame, 4);
        return frame;
    }

    /// <summary>Os tipos que esta versão conhece (o "t" de cada <see cref="JsonDerivedTypeAttribute"/>).</summary>
    private static readonly HashSet<string> KnownTypes = typeof(ControlMessage)
        .GetCustomAttributes(typeof(JsonDerivedTypeAttribute), false)
        .OfType<JsonDerivedTypeAttribute>()
        .Select(a => a.TypeDiscriminator as string)
        .OfType<string>()
        .ToHashSet(StringComparer.Ordinal);

    /// <summary>
    /// Lê uma mensagem. Um tipo que esta versão não conhece (de uma versão mais nova) vira <see cref="UnknownControlMessage"/>
    /// em vez de derrubar a conexão; um JSON quebrado continua sendo erro.
    /// </summary>
    public static ControlMessage Deserialize(ReadOnlySpan<byte> json)
    {
        try
        {
            return JsonSerializer.Deserialize<ControlMessage>(json, Options) ?? throw new InvalidDataException("Mensagem de controle vazia.");
        }
        catch (Exception exception) when (exception is JsonException or NotSupportedException && UnknownType(json) is { } type)
        {
            return new UnknownControlMessage(type);
        }
    }

    /// <summary>O "t" do objeto, se ele não for um tipo conhecido. Null se for conhecido ou se o JSON não tiver "t".</summary>
    private static string? UnknownType(ReadOnlySpan<byte> json)
    {
        try
        {
            var reader = new Utf8JsonReader(json);
            if (!reader.Read() || reader.TokenType != JsonTokenType.StartObject) return null;
            while (reader.Read() && reader.TokenType == JsonTokenType.PropertyName)
            {
                var isType = reader.ValueTextEquals("t");
                if (!reader.Read()) return null;
                if (isType)
                    return reader.TokenType == JsonTokenType.String && reader.GetString() is { Length: > 0 and <= 64 } type && !KnownTypes.Contains(type) ? type : null;
                reader.Skip();
            }
        }
        catch (JsonException) { }
        return null;
    }

    public static async Task WriteAsync(Stream stream, ControlMessage message, CancellationToken cancellationToken)
    {
        var frame = Serialize(message);
        await stream.WriteAsync(frame, cancellationToken).ConfigureAwait(false);
        await stream.FlushAsync(cancellationToken).ConfigureAwait(false);
    }

    public static Task<ControlMessage> ReadAsync(Stream stream, CancellationToken cancellationToken)
        => ReadAsync(stream, MaximumMessageBytes, cancellationToken);

    /// <summary>
    /// Lê uma mensagem de no máximo <paramref name="maximumBytes"/> (<see cref="HandshakeMaximumMessageBytes"/> antes de
    /// autenticar). Tamanho fora do teto: <see cref="InvalidDataException"/>, sem ler nem reservar o corpo.
    /// </summary>
    public static async Task<ControlMessage> ReadAsync(Stream stream, int maximumBytes, CancellationToken cancellationToken)
    {
        maximumBytes = Math.Clamp(maximumBytes, 1, MaximumMessageBytes);
        var header = new byte[4];
        await stream.ReadExactlyAsync(header, cancellationToken).ConfigureAwait(false);
        var length = BinaryPrimitives.ReadInt32BigEndian(header);
        if (length <= 0 || length > maximumBytes) throw new InvalidDataException($"Tamanho de mensagem inválido: {length}.");
        var body = new byte[Math.Min(length, ReadChunkBytes)];
        var read = 0;
        while (read < length)
        {
            if (read == body.Length) Array.Resize(ref body, (int)Math.Min(length, (long)body.Length * 2));
            var count = await stream.ReadAsync(body.AsMemory(read, body.Length - read), cancellationToken).ConfigureAwait(false);
            if (count == 0) throw new EndOfStreamException();
            read += count;
        }
        return Deserialize(body);
    }
}
