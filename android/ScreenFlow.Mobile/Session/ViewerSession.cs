using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Network;

namespace ScreenFlow.Infrastructure.Session;

public enum ConnectionState { Idle, Connecting, WaitingApproval, Connected, Reconnecting, Error, Closed }

/// <param name="StreamId">Pelo servidor ScreenFlow (1.4.1): qual transmissão do servidor assistir (o id de quem transmite).</param>
/// <param name="ViaServer">Está assistindo pelo servidor: <paramref name="Pin"/> é a senha do servidor.</param>
public sealed record ViewerOptions(string Host, int ControlPort, string DeviceName, string? Pin, float Volume, VideoCodec[] Decoders, int MaxWidth, int MaxHeight, int MaxFps,
    bool AudioOutput = true, string? StreamId = null, bool ViaServer = false,
    IReadOnlyList<string>? AlternateHosts = null, string? ServerAccess = null, Func<byte[], Core.Room.StreamMemberProof?>? MemberProof = null,
    string? SelfViewToken = null, IReadOnlyList<string>? ServerKeys = null);

// (1.7.2) SelfViewToken: quem transmite vendo a própria tela (HostSession.SelfViewToken do mesmo processo).

// (1.6.0) AlternateHosts: os outros IPs em que o host atende; o viewer tenta os que alcança e fica com o primeiro que
// conectar (Core.Network.ConnectionCandidates). ServerAccess: o acesso do servidor (StreamAccess.ServerAccess), para as
// transmissões só para membros. MemberProof: assina a transcrição do handshake com a chave de assinatura de quem assiste.

public sealed class ConnectionRejectedException(string code, string message) : Exception(message)
{
    public string Code { get; } = code;
}

/// <summary>
/// (1.5.0) O host se despediu avisando que pode voltar (trocou de modo, ou encerrou e pode começar outra): quem assiste
/// espera e entra sozinho na próxima transmissão, sem sair e entrar de novo.
/// </summary>
public sealed class HostLeftException(ByeMessage farewell) : Exception(farewell.Reason)
{
    public ByeMessage Farewell { get; } = farewell;
}

/// <summary>
/// Conecta num host pelo IP, faz o handshake, recebe vídeo e áudio por UDP, decodifica e reconecta sozinho
/// com backoff se a conexão cair. O vídeo é desenhado pelo decoder que <see cref="OpenDecoder"/> abre.
/// Quando o host manda a câmera junto com a tela, ela chega numa segunda faixa e tem um decoder próprio.
/// </summary>
public sealed partial class ViewerSession : IAsyncDisposable
{
    private readonly ViewerOptions _options;
    private readonly CancellationTokenSource _cancellation = new();
    private readonly Backoff _backoff = new();
    private Task? _runner;
    private string? _pin;
    private IPAddress? _lastWorked;
    private float _volume;
    private volatile bool _playbackPaused;
    private AudioPlayer? _audio;
    private ViewerStatistics? _lastStats;
    private volatile StreamConfigMessage? _config;
    private volatile bool _surfaceChanged;
    private volatile bool _cameraSurfaceChanged;
    private volatile ActiveConnection? _connection;
    private volatile bool _remoteAvailable;
    private volatile RemoteStateMessage _remote = RemoteStateMessage.Disabled;
    private volatile MediaStateMessage _media = MediaStateMessage.None;
    private long _mediaReceivedUs;
    private volatile AudioAppsMessage _apps = new([]);
    private volatile bool _hostMediaSeek;

    public ViewerSession(ViewerOptions options)
    {
        _options = options;
        _pin = options.Pin;
        _volume = options.Volume;
    }

    public ConnectionState State { get; private set; } = ConnectionState.Idle;
    public string HostName { get; private set; } = "";
    public ViewerStatistics? LastStatistics => _lastStats;

    /// <summary>Configuração atual do host (modo, codec, resolução). Null antes de conectar.</summary>
    public StreamConfigMessage? Config => _config;

    /// <summary>Nível e espectro do áudio que está tocando (para o visualizador da festa de música).</summary>
    public AudioMeter? AudioMeter => _audio?.Meter;

    /// <summary>
    /// Abre o decoder de uma faixa (a tela ou a câmera junto). No celular é o MediaCodec desenhando na Surface do player; null
    /// (ou devolver null) descarta o vídeo, como numa sessão que só ouve.
    /// </summary>
    public Func<DecoderRequest, IVideoDecoder?>? OpenDecoder { get; set; }

    /// <summary>A Surface do player foi criada, trocada ou destruída: o decoder da faixa é aberto de novo no próximo quadro.</summary>
    public void SurfaceChanged(int track = VideoTrack.Main)
    {
        if (track == VideoTrack.Camera) _cameraSurfaceChanged = true;
        else _surfaceChanged = true;
        if (_connection is { } connection) _ = connection.TrySendAsync(new KeyframeRequestMessage("player novo", track));
    }

    public event Action<ConnectionState, string>? StateChanged;

    /// <summary>O primeiro quadro de uma faixa apareceu nesta conexão. Chamado fora da thread da interface.</summary>
    public event Action<int>? FirstFrame;

    /// <summary>O vídeo parou numa etapa (ou, com null, voltou).</summary>
    public event Action<VideoStall?>? StallChanged;

    public VideoStall? Stall { get; private set; }

    private void SetStall(VideoStall? stall)
    {
        if (Stall == stall) return;
        Stall = stall;
        if (stall is { } found) Log.Warn($"Sem vídeo ({found}).");
        else Log.Info("O vídeo voltou a chegar.");
        StallChanged?.Invoke(stall);
    }
    public event Action<ViewerStatistics>? StatisticsUpdated;
    public event Action<StreamConfigMessage>? ConfigChanged;

    /// <summary>Chamado quando o host exige PIN e nenhum foi informado (ou o informado estava errado).</summary>
    public Func<bool, Task<string?>>? PinProvider { get; set; }

    /// <summary>Chamado quando a imagem chega cifrada com a senha de quem transmite (true: a anterior não abriu).</summary>
    public Func<bool, Task<string?>>? PasswordProvider { get; set; }

    /// <summary>A chave da senha que já deu certo: vale nas reconexões.</summary>
    private volatile FrameSeal? _unlocked;

    // ───────────────────────── Identidade do host (segurança, "host-auth-v1") ─────────────────────────

    /// <summary>
    /// (Segurança) Chamado pela mesma via do PIN quando a identidade do host precisa de quem assiste: chave nova
    /// (<see cref="HostTrustDecision.New"/>, só informa; a resposta é ignorada), chave trocada
    /// (<see cref="HostTrustDecision.Changed"/>: true aceita a chave nova) ou host antigo sem assinatura
    /// (<see cref="HostTrustDecision.Legacy"/>: true segue mesmo assim). Sem ele, chave trocada e host antigo são recusados.
    /// </summary>
    public Func<HostIdentityCheck, Task<bool>>? HostIdentityProvider { get; set; }

    /// <summary>(Segurança) As chaves de host fixadas na primeira conexão (TOFU). Sem ele, nada é lembrado.</summary>
    public IHostKeyStore? HostKeys { get; set; }

    /// <summary>
    /// (Segurança) A chave que o host deve mostrar: a de assinatura que a presença da pessoa anuncia, quando a conexão veio
    /// de uma pessoa conhecida. Null: vale a fixada para o endereço.
    /// </summary>
    public byte[]? ExpectedHostKey { get; set; }

    /// <summary>A impressão digital da chave do host conferida nesta conexão (null: host antigo, sem assinatura).</summary>
    public string? HostFingerprint { get; private set; }

    /// <summary>O host não provou quem é (versão antiga) e quem assiste aceitou seguir assim nesta sessão.</summary>
    private bool _legacyAccepted;

    /// <summary>Recusa de identidade do host: a conexão para antes do PIN e não tenta de novo sozinha.</summary>
    public const string HostIdentityRejected = "host-identity";

    /// <summary>
    /// Confere quem é o host antes de pedir o PIN ou mandar a prova (<see cref="HostAuth"/>, <see cref="HostTrust"/>). Pelo
    /// servidor ScreenFlow não vale (quem responde é o servidor, que ainda não assina: docs/SEGURANCA.md), nem vendo a própria tela.
    /// </summary>
    private async Task VerifyHostAsync(ChallengeMessage challenge, string viewerPublicKey, string host, int port)
    {
        if (_options.ViaServer || IsSelfView) return;
        var where = port == AppInfo.DefaultControlPort ? host : $"{host}:{port}";
        var transcript = SessionCrypto.Transcript(viewerPublicKey, challenge.PublicKey, challenge.Nonce);
        byte[]? presented = null;
        if (challenge.HostKey is not null || challenge.HostSignature is not null)
        {
            if (!HostAuth.Verify(challenge.HostKey, challenge.HostSignature, transcript, challenge.PinRequired, challenge.MembersOnly, challenge.HostName, out var key))
                throw new ConnectionRejectedException(HostIdentityRejected,
                    $"A assinatura de {where} não confere com esta conexão. Paramos antes do PIN: alguém pode estar no meio do caminho.");
            presented = key;
        }
        var pinKey = HostKeyPins.Key(host, port);
        var pinned = HostKeys?.Find(pinKey);
        var decision = HostTrust.Evaluate(ExpectedHostKey, pinned, presented);
        var fingerprint = presented is null ? null : Core.Room.SpaceSigner.Fingerprint(presented);
        // A chave conhecida que não bate com a mostrada (a fixada tem prioridade: é a que este PC viu de verdade).
        var known = pinned is { Length: > 0 } && (presented is null || !pinned.AsSpan().SequenceEqual(presented)) ? pinned : ExpectedHostKey ?? pinned;
        var previous = known is { Length: > 0 } old ? Core.Room.SpaceSigner.Fingerprint(old) : null;
        var check = new HostIdentityCheck(decision, challenge.HostName, where, fingerprint, previous, challenge.PinRequired);
        switch (decision)
        {
            case HostTrustDecision.Match:
                HostKeys?.Pin(pinKey, presented!);
                break;
            case HostTrustDecision.New:
                HostKeys?.Pin(pinKey, presented!);
                Log.Info($"Viewer: primeira conexão com {challenge.HostName} ({where}); chave do host {fingerprint} fixada.");
                if (HostIdentityProvider is { } notify) await notify(check);
                break;
            case HostTrustDecision.Changed:
                Log.Warn($"Viewer: a chave de {challenge.HostName} ({where}) mudou: era {previous}, agora {fingerprint}.");
                if (HostIdentityProvider is not { } askChanged || !await askChanged(check))
                    throw new ConnectionRejectedException(HostIdentityRejected,
                        $"A chave de {challenge.HostName} ({where}) mudou (era {previous}, agora {fingerprint}). Paramos antes do PIN: confirme com a pessoa antes de aceitar a chave nova.");
                HostKeys?.Pin(pinKey, presented!);
                // Aceita nesta sessão: as reconexões seguem com a chave nova (a da presença pode demorar a mudar).
                ExpectedHostKey = presented;
                break;
            case HostTrustDecision.Downgrade:
                Log.Warn($"Viewer: {challenge.HostName} ({where}) não assinou, mas este PC já tem a chave dele ({previous}).");
                throw new ConnectionRejectedException(HostIdentityRejected,
                    $"{challenge.HostName} ({where}) não provou quem é, mas da outra vez provou (chave {previous}). Paramos antes do PIN: alguém pode estar no meio do caminho, ou a pessoa voltou para uma versão antiga do ScreenFlow.");
            case HostTrustDecision.Legacy:
                if (_legacyAccepted) break;
                Log.Warn($"Viewer: {challenge.HostName} ({where}) usa uma versão sem a assinatura do host.");
                if (HostIdentityProvider is not { } askLegacy || !await askLegacy(check))
                    throw new ConnectionRejectedException(HostIdentityRejected,
                        $"{challenge.HostName} ({where}) usa uma versão antiga do ScreenFlow, que não prova quem é. Peça para atualizar.");
                _legacyAccepted = true;
                break;
        }
        HostFingerprint = fingerprint;
    }

    // ───────────────────────── Controles de quem assiste (1.2.0) ─────────────────────────

    /// <summary>Conectado a um host que aceita os pedidos de quem assiste (1.2.0 ou mais nova). Hosts antigos não têm os controles.</summary>
    public bool RemoteAvailable => _remoteAvailable && _connection is not null;

    /// <summary>O que o host deixa fazer e as qualidades que oferece.</summary>
    public RemoteStateMessage RemoteState => _remote;

    /// <summary>O que está tocando no host, como chegou (veja <see cref="MediaPosition"/> para a posição de agora).</summary>
    public MediaStateMessage Media => _media;

    /// <summary>A posição da música agora, contando o tempo desde que o estado chegou.</summary>
    public double MediaPosition => RemoteControl.PositionAt(_media, (MediaClock.NowUs - Interlocked.Read(ref _mediaReceivedUs)) / 1_000_000.0);

    /// <summary>Os apps com som no host e quais estão fora da transmissão.</summary>
    public AudioAppsMessage AudioApps => _apps;

    /// <summary>Mudou o que o host deixa fazer, a música ou a lista de apps (ou a conexão caiu). Chamado fora da thread da interface.</summary>
    public event Action? RemoteChanged;

    /// <summary>Pede outra qualidade ao host. false se não está conectado ou o host não oferece.</summary>
    public Task<bool> RequestQualityAsync(string resolution, int fps, bool adaptive)
        => SendRemoteAsync(new QualityRequestMessage(resolution, fps, adaptive), RemoteState.CanChangeQuality);

    /// <summary>
    /// Pausa, volta, pula ou muda o ponto da música ou do vídeo que está tocando no host. Vai com a chave da sessão de mídia
    /// que está na tela, para o host recusar se o app mudou no meio do caminho.
    /// </summary>
    public Task<bool> SendMediaCommandAsync(string command, double positionSeconds = 0, long requestId = 0, double deltaSeconds = 0)
    {
        if (command == MediaCommandMessage.SkipBy && !_hostMediaSeek) return Task.FromResult(false);
        return SendRemoteAsync(new MediaCommandMessage(command, positionSeconds, _hostMediaSeek ? requestId : 0, _media.SessionKey, deltaSeconds), RemoteState.CanControlMedia);
    }

    /// <summary>O host é da 1.4.0 ou mais nova: avança e volta alguns segundos e responde a cada busca.</summary>
    public bool HostConfirmsSeek => _hostMediaSeek && RemoteAvailable;

    /// <summary>A resposta do host a um comando de mídia (1.4.0). Chamado fora da thread da interface.</summary>
    public event Action<MediaCommandResultMessage>? MediaResult;

    /// <summary>Os apps da lista que devem ficar fora do som da transmissão.</summary>
    public Task<bool> RequestAudioAppsAsync(IEnumerable<string> excluded)
        => SendRemoteAsync(new AudioAppsRequestMessage([.. excluded.Distinct(StringComparer.OrdinalIgnoreCase).Take(RemoteControl.MaxApps)]), RemoteState.CanChooseApps);

    private async Task<bool> SendRemoteAsync(ControlMessage message, bool allowed)
    {
        if (!allowed || !_remoteAvailable || _connection is not { } connection) return false;
        return await connection.TrySendAsync(message).ConfigureAwait(false);
    }

    private void SetRemote(RemoteStateMessage? remote = null, MediaStateMessage? media = null, AudioAppsMessage? apps = null)
    {
        if (remote is not null) _remote = remote;
        if (media is not null)
        {
            Interlocked.Exchange(ref _mediaReceivedUs, MediaClock.NowUs);
            _media = RemoteControl.Trim(media);
        }
        if (apps is not null) _apps = apps.Apps is { Length: <= RemoteControl.MaxApps } ? apps : new AudioAppsMessage([.. (apps.Apps ?? []).Take(RemoteControl.MaxApps)]);
        RemoteChanged?.Invoke();
    }

    private void ResetRemote(bool available)
    {
        _remoteAvailable = available;
        _remote = RemoteStateMessage.Disabled;
        _media = MediaStateMessage.None;
        _apps = new AudioAppsMessage([]);
        RemoteChanged?.Invoke();
    }

    public float Volume
    {
        get => _volume;
        set
        {
            _volume = Math.Clamp(value, 0, 1);
            if (_audio is not null) _audio.Volume = _playbackPaused ? 0f : _volume;
        }
    }

    /// <summary>
    /// Pausa local de reprodução no aparelho. Não pausa nem modifica a transmissão para os demais espectadores.
    /// O receptor continua drenando a rede, mas descarta os frames enquanto pausado para não acumular atraso.
    /// </summary>
    public bool PlaybackPaused
    {
        get => _playbackPaused;
        set
        {
            if (_playbackPaused == value) return;
            _playbackPaused = value;
            if (_audio is not null) _audio.Volume = value ? 0f : _volume;
            if (!value && _connection is { } connection)
            {
                connection.RestartStallWatch(); // sem isso a pausa contava como "vídeo parado" assim que voltava
                _ = connection.TrySendAsync(new KeyframeRequestMessage("retomada da reprodução local"));
            }
        }
    }

    private volatile bool _receiveAudio = true;

    /// <summary>
    /// (1.5.0) false: os pacotes de áudio que chegam são descartados antes de decodificar (uma transmissão em grade sem o
    /// som não gasta CPU com ele). Ao voltar a true o som retoma no próximo pacote.
    /// </summary>
    public bool ReceiveAudio
    {
        get => _receiveAudio;
        set => _receiveAudio = value;
    }

    public void Start() => _runner = Task.Run(RunAsync);

    private void SetConfig(StreamConfigMessage config)
    {
        _config = config;
        ConfigChanged?.Invoke(config);
    }

    private void SetState(ConnectionState state, string message)
    {
        State = state;
        if (state != ConnectionState.Connected) Stall = null; // conexão nova começa sem aviso
        Log.Info($"Viewer: {state} — {message}");
        StateChanged?.Invoke(state, message);
    }

    /// <summary>De quanto em quanto tempo quem assiste tenta de novo enquanto espera o host voltar (1.5.0).</summary>
    private static readonly TimeSpan FollowRetry = TimeSpan.FromMilliseconds(1500);

    /// <summary>(1.5.0) Esperando o host voltar depois de uma despedida com volta prevista: até quando, e por quê.</summary>
    private sealed record Follow(DateTimeOffset Until, ByeMessage Farewell);

    private volatile Follow? _following;

    /// <summary>
    /// (1.5.0) Esperando o host voltar (ele trocou de modo, ou encerrou e pode começar outra transmissão). O player fica
    /// aberto e entra sozinho na próxima.
    /// </summary>
    public bool WaitingForHost => _following is not null;

    private async Task RunAsync()
    {
        var token = _cancellation.Token;
        var wrongPin = false;
        while (!token.IsCancellationRequested)
        {
            try
            {
                if (_following is { } waiting) SetState(ConnectionState.Reconnecting, FollowText(waiting.Farewell, waiting.Until));
                else SetState(_backoff.Attempt == 0 ? ConnectionState.Connecting : ConnectionState.Reconnecting,
                    _backoff.Attempt == 0 ? $"Conectando em {_options.Host}…" : $"Reconectando em {_options.Host} (tentativa {_backoff.Attempt})…");
                await ConnectOnceAsync(token, wrongPin);
                wrongPin = false;
                if (token.IsCancellationRequested) break;
                SetState(ConnectionState.Reconnecting, "A conexão caiu. Reconectando…");
            }
            catch (HostLeftException left)
            {
                // A despedida diz que o host pode voltar: espera por ele em vez de encerrar.
                var until = DateTimeOffset.UtcNow + left.Farewell.ResumeWindow;
                _following = new Follow(until, left.Farewell);
                Log.Info($"Viewer: {left.Farewell.Reason} Esperando o host voltar por até {left.Farewell.ResumeWindow.TotalSeconds:0} s.");
                SetState(ConnectionState.Reconnecting, FollowText(left.Farewell, until));
            }
            catch (ConnectionRejectedException rejected) when (rejected.Code == RejectedMessage.WrongPin && PinProvider is not null)
            {
                _pin = null;
                wrongPin = true;
                continue; // pede o PIN de novo
            }
            catch (ConnectionRejectedException rejected) when (_following is { } waiting && StillComing(rejected))
            {
                // O servidor ainda não tem a transmissão nova (o host está começando): continua esperando.
                SetState(ConnectionState.Reconnecting, FollowText(waiting.Farewell, waiting.Until));
            }
            catch (ConnectionRejectedException rejected)
            {
                _following = null;
                SetState(ConnectionState.Error, rejected.Message);
                return;
            }
            catch (OperationCanceledException) when (token.IsCancellationRequested) { break; }
            catch (Exception exception)
            {
                if (_following is { } waiting) Log.Debug($"Esperando o host voltar: {exception.Message}");
                else Log.Warn($"Falha na conexão: {exception.Message}");
                SetState(ConnectionState.Reconnecting, _following is { } w ? FollowText(w.Farewell, w.Until) : FriendlyError(exception));
            }

            if (_following is { } following)
            {
                if (DateTimeOffset.UtcNow >= following.Until)
                {
                    // O host não voltou a tempo: agora sim acabou.
                    _following = null;
                    SetState(ConnectionState.Error, following.Farewell.Reason);
                    return;
                }
                try { await Task.Delay(FollowRetry, token); }
                catch (OperationCanceledException) { break; }
                continue;
            }
            try { await Task.Delay(_backoff.Next(), token); }
            catch (OperationCanceledException) { break; }
        }
        SetState(ConnectionState.Closed, "Desconectado.");
    }

    /// <summary>Recusas que, esperando o host voltar, só querem dizer "ainda não": a transmissão nova não está no servidor.</summary>
    private bool StillComing(ConnectionRejectedException rejected)
        => rejected.Code == RejectedMessage.NotFound || (_options.ViaServer && rejected.Code == RejectedMessage.Denied);

    /// <summary>O que o player mostra enquanto espera o host voltar.</summary>
    private string FollowText(ByeMessage farewell, DateTimeOffset until)
    {
        var host = HostName.Length > 0 ? HostName : _options.Host;
        if (farewell.Code == ByeMessage.Switching)
        {
            var next = farewell.NextMode switch
            {
                StreamMode.AudioOnly => "a festa de música",
                StreamMode.Camera => "a câmera",
                StreamMode.Screen => "a tela",
                _ => "outra transmissão",
            };
            return $"{host} está trocando para {next}. Você entra sozinho, não precisa sair.";
        }
        var minutes = Math.Max(1, (int)Math.Ceiling((until - DateTimeOffset.UtcNow).TotalMinutes));
        return $"{host} encerrou a transmissão. Se começar outra (tela, câmera ou festa de música) em até {minutes} min, você entra sozinho.";
    }

    private string FriendlyError(Exception exception) => exception switch
    {
        SocketException { SocketErrorCode: SocketError.ConnectionRefused } => _options.ViaServer
            ? $"O servidor {_options.Host} não respondeu (o programa do servidor está aberto?). Tentando de novo…"
            : $"O ScreenFlow não está transmitindo em {_options.Host}. Tentando de novo…",
        SocketException { SocketErrorCode: SocketError.HostNotFound or SocketError.NoData } => $"Não achei {_options.Host}. Confira o endereço. Tentando de novo…",
        SocketException { SocketErrorCode: SocketError.TimedOut or SocketError.HostUnreachable or SocketError.NetworkUnreachable } or TimeoutException
            => $"Não deu para alcançar {_options.Host}. Confira se os dois estão na mesma rede (Tailscale, Radmin VPN ou a rede local). Tentando de novo…",
        _ => $"Conexão perdida ({exception.Message}). Tentando de novo…",
    };

    private async Task ConnectOnceAsync(CancellationToken token, bool askPinAgain)
    {
        // Um IP (26.x do Radmin, 100.x do Tailscale, da rede local) ou, para o servidor, também o nome dele (MagicDNS).
        if (!LocalNetworks.TrySplitHostPort(_options.Host, _options.ControlPort, out var hostText, out var controlPort))
            throw new ConnectionRejectedException("address", "Digite um IP válido, por exemplo 26.12.34.56 ou 100.101.102.103.");
        var mainAddress = await LocalNetworks.ResolveAsync(hostText, token)
                          ?? throw new SocketException((int)SocketError.HostNotFound);
        // (1.6.0) Todos os IPs do host (Radmin, Tailscale, rede local): tenta primeiro os da rede que este PC também tem.
        var candidates = new List<IPAddress> { mainAddress };
        foreach (var alternate in _options.AlternateHosts ?? [])
            if (IPAddress.TryParse(alternate, out var other) && other.AddressFamily == AddressFamily.InterNetwork && !candidates.Contains(other)) candidates.Add(other);
        var ordered = candidates.Count == 1 ? candidates : ConnectionCandidates.Order(candidates, LocalNetworks.List(), _lastWorked);
        var (client, hostAddress) = await ConnectionCandidates.RaceAsync(ordered, async (address, cancel) =>
        {
            var attempt = new TcpClient(AddressFamily.InterNetwork) { NoDelay = true };
            using var connectTimeout = CancellationTokenSource.CreateLinkedTokenSource(cancel);
            connectTimeout.CancelAfter(TimeSpan.FromSeconds(5));
            try
            {
                await attempt.ConnectAsync(address, controlPort, connectTimeout.Token);
                return attempt;
            }
            catch (OperationCanceledException) when (!cancel.IsCancellationRequested)
            {
                attempt.Dispose();
                throw new TimeoutException();
            }
            catch
            {
                attempt.Dispose();
                throw;
            }
        }, ConnectionCandidates.DefaultStagger, token);
        using var _ = client;
        if (!hostAddress.Equals(mainAddress) && !hostAddress.Equals(_lastWorked)) Log.Info($"Viewer: conectado pelo {hostAddress} (o host também atende lá).");
        _lastWorked = hostAddress;
        var stream = client.GetStream();
        var local = (client.Client.LocalEndPoint as IPEndPoint)?.Address ?? IPAddress.Any;
        using var udp = MediaSender.CreateUdp(local, 0);
        var udpPort = ((IPEndPoint)udp.LocalEndPoint!).Port;

        using var exchange = new KeyExchange();
        await ControlFraming.WriteAsync(stream, new HelloMessage(AppInfo.ProtocolVersion, AppInfo.DisplayVersion, _options.DeviceName,
            _options.Decoders, _options.MaxWidth, _options.MaxHeight, _options.MaxFps, udpPort, exchange.PublicKey,
            _options.SelfViewToken is { } self ? [.. StreamModes.ViewerFeatures, HostAuth.Feature, StreamModes.SelfViewPrefix + self]
                : CanRelay ? [.. StreamModes.ViewerFeatures, HostAuth.Feature, StreamModes.FeatureRelayControl] : [.. StreamModes.ViewerFeatures, HostAuth.Feature],
            _options.StreamId), token);

        if (await ControlFraming.ReadAsync(stream, ControlFraming.HandshakeMaximumMessageBytes, token) is var first && first is RejectedMessage early)
            throw new ConnectionRejectedException(early.Code, early.Message);
        if (first is not ChallengeMessage challenge) throw new InvalidDataException("Resposta inesperada do host.");
        HostName = challenge.HostName;
        // (Segurança) Quem é o host, conferido antes de pedir o PIN ou mandar qualquer prova.
        await VerifyHostAsync(challenge, exchange.PublicKey, hostText, controlPort);

        // (1.6.0) Só para membros: o acesso do servidor vai na prova sozinho; o PIN só é pedido se o host recusar.
        var serverAccess = challenge.MembersOnly ? _options.ServerAccess : null;
        if (challenge.MembersOnly && (serverAccess is null || _options.MemberProof is null))
            throw new ConnectionRejectedException(RejectedMessage.Denied, "Esta transmissão é só para quem está no servidor de quem transmite.");
        if (challenge.PinRequired && (serverAccess is null ? string.IsNullOrEmpty(_pin) || askPinAgain : askPinAgain))
        {
            _pin = PinProvider is null ? null : await PinProvider(askPinAgain);
            if (string.IsNullOrEmpty(_pin))
                throw new ConnectionRejectedException(RejectedMessage.WrongPin + "-missing", _options.ViaServer ? "Este servidor pede senha." : "Este host pede PIN.");
        }

        var secret = exchange.DeriveSharedSecret(challenge.PublicKey);
        var transcript = SessionCrypto.Transcript(exchange.PublicKey, challenge.PublicKey, challenge.Nonce);
        var proofSecret = serverAccess is not null ? Core.Room.StreamAccess.ProofSecret(_pin, serverAccess) : challenge.PinRequired ? _pin : null;
        var member = serverAccess is not null ? _options.MemberProof!(transcript) : null;
        if (serverAccess is not null && member is null)
            throw new ConnectionRejectedException(RejectedMessage.Denied, "Sem a chave de assinatura deste PC não dá para entrar numa transmissão só para membros.");
        await ControlFraming.WriteAsync(stream, new AuthMessage(SessionCrypto.CreateProof(secret, proofSecret, transcript),
            member?.Member.ToString("N"), member?.PublicKey, member?.Signature), token);
        var key = SessionCrypto.DeriveMediaKey(secret, transcript);

        WelcomeMessage welcome;
        while (true)
        {
            var message = await ControlFraming.ReadAsync(stream, ControlFraming.HandshakeMaximumMessageBytes, token);
            if (message is PendingApprovalMessage pending) { SetState(ConnectionState.WaitingApproval, $"{challenge.HostName}: {pending.Message}"); continue; }
            if (message is RejectedMessage rejected) throw new ConnectionRejectedException(rejected.Code, rejected.Message);
            if (message is WelcomeMessage w) { welcome = w; break; }
        }

        using var cipher = new PacketCipher(key, Convert.FromBase64String(welcome.SessionSalt));
        using var connection = new ActiveConnection(this, stream, udp, new IPEndPoint(hostAddress, welcome.MediaPort), cipher, welcome.Stream,
            welcome.Supports(StreamModes.HostFeatureFrameNack), new PathProbe(key));
        _backoff.Reset();
        if (_following is not null) Log.Info($"Viewer: o host voltou ({welcome.Stream.Mode}); seguindo para a transmissão nova.");
        _following = null;
        SetConfig(welcome.Stream);
        _connection = connection;
        _hostMediaSeek = welcome.Supports(StreamModes.HostFeatureMediaSeek);
        // Direto, a entrada vai selada no canal de controle; pelo servidor, num canal próprio com quem transmite.
        _inputSealer = !_options.ViaServer && welcome.Supports(StreamModes.HostFeatureRemoteInput) ? new InputSealer(key) : null;
        _relay = CanRelay && welcome.Supports(StreamModes.FeatureRelayControl) ? new Relay() : null;
        SetControlGrant(new ControlGrantMessage(0));
        ResetRemote(welcome.Supports(StreamModes.HostFeatureRemoteControl));
        SetState(ConnectionState.Connected, welcome.Stream.Mode == StreamMode.AudioOnly ? $"Na festa de música de {welcome.HostName}." : $"Conectado a {welcome.HostName}.");
        try { await connection.RunAsync(token); }
        finally
        {
            _connection = null;
            _inputSealer?.Dispose();
            _inputSealer = null;
            _relay = null;
            SetControlGrant(new ControlGrantMessage(0));
            ResetRemote(false);
        }
    }

    // ───────────────────────── Controle remoto do PC (1.6.0) ─────────────────────────

    private volatile InputSealer? _inputSealer;
    private volatile int _controlScope;

    /// <summary>O host deixa (ou não) controlar o PC dele. Só o host liga; aqui só se lê o que ele liberou.</summary>
    public RemoteControlScope ControlScope => (RemoteControlScope)_controlScope;

    /// <summary>O host liberou algo agora, ou cortou. O texto é uma observação do host (ex.: "no-gamepad-driver"). Fora da thread da interface.</summary>
    public event Action<RemoteControlScope, string?>? ControlChanged;

    /// <summary>Conectado a um host que entende o controle remoto do PC.</summary>
    public bool ControlAvailable => (_inputSealer is not null || _relay is not null) && _connection is not null && !IsSelfView;

    /// <summary>(1.7.6) Quem transmite vendo a própria tela: não há o que controlar (o clique cairia no próprio vídeo, que mostra a própria tela).</summary>
    public bool IsSelfView => _options.SelfViewToken is not null;

    private void SetControlGrant(ControlGrantMessage grant)
    {
        var scope = (RemoteControlScope)(grant.Scope & (int)RemoteControlScope.All);
        if (_inputSealer is null && _relay is null) scope = RemoteControlScope.None;
        var changed = Interlocked.Exchange(ref _controlScope, (int)scope) != (int)scope;
        if (changed || grant.Note is not null) ControlChanged?.Invoke(scope, grant.Note is { Length: <= 64 } note ? note : null);
    }

    /// <summary>Pede ao host para controlar o PC dele: mouse e teclado, e o controle de jogo se <paramref name="wantsGamepad"/>.</summary>
    public Task<bool> RequestControlAsync(bool wantsGamepad)
        => RequestControlAsync(RemoteControlScope.Mouse | RemoteControlScope.Keyboard | (wantsGamepad ? RemoteControlScope.Gamepad : RemoteControlScope.None));

    /// <summary>
    /// Pede ao host para controlar o PC dele (o que vai em <paramref name="scope"/>). É só um pedido: o host escolhe se libera
    /// e o quê. Hosts antigos só leem se o controle de jogo foi pedido.
    /// </summary>
    public Task<bool> RequestControlAsync(RemoteControlScope scope)
    {
        if (!ControlAvailable || _connection is not { } connection) return Task.FromResult(false);
        var request = new ControlRequestMessage(scope.HasFlag(RemoteControlScope.Gamepad), (int)(scope & RemoteControlScope.All));
        return _relay is { } relay ? RelayRequestAsync(relay, connection, request) : connection.TrySendAsync(request);
    }

    /// <summary>
    /// Manda entrada (mouse, teclado, controle) para o host. Sem liberação do host não manda nada (e o host também não
    /// executaria). Os eventos vão selados com a chave da sessão.
    /// </summary>
    public async Task<bool> SendControlInputAsync(IReadOnlyList<RemoteInputEvent> events)
    {
        if (ControlScope == RemoteControlScope.None || _connection is not { } connection || events.Count == 0) return false;
        var plain = RemoteInputCodec.Write(events.Count > RemoteInputCodec.MaxEventsPerPacket ? [.. events.Take(RemoteInputCodec.MaxEventsPerPacket)] : events);
        // Pelo servidor o canal já cifra e confere a ordem: os eventos vão sem o selo da sessão.
        if (_relay is { } relay) return await RelaySendAsync(relay, connection, new ControlInputMessage(0, Convert.ToBase64String(plain))).ConfigureAwait(false);
        if (_inputSealer is not { } sealer) return false;
        // (1.6.3) Selar e mandar juntos, um pacote por vez: o host só aceita número maior que o último. Dois envios ao mesmo
        // tempo (o "soltar tudo" ao parar e o laço de envio) podiam sair fora de ordem, e o host descartava o mais velho:
        // se fosse o "soltar tudo", uma tecla ficava presa no PC dele.
        await _inputSend.WaitAsync().ConfigureAwait(false);
        try
        {
            var (sequence, data) = sealer.Seal(plain);
            return await connection.TrySendAsync(new ControlInputMessage((long)sequence, Convert.ToBase64String(data))).ConfigureAwait(false);
        }
        finally { _inputSend.Release(); }
    }

    private readonly SemaphoreSlim _inputSend = new(1, 1);

    public async ValueTask DisposeAsync()
    {
        _cancellation.Cancel();
        if (_runner is not null) try { await _runner.WaitAsync(TimeSpan.FromSeconds(5)); } catch { }
        _audio?.Dispose();
        _audio = null;
        _cancellation.Dispose();
    }

    /// <summary>Uma conexão viva: threads de recepção UDP, remontagem, decodificação e controle.</summary>
    private sealed class ActiveConnection : IDisposable
    {
        private readonly ViewerSession _owner;
        private readonly NetworkStream _stream;
        private readonly Socket _udp;
        private readonly SocketAddress _hostMedia;
        private readonly PacketCipher _cipher;
        // (1.8.0) Frames em buffers alugados: devolvidos depois do decode (ou quando a fila descarta), sem um array no LOH por frame.
        private readonly FrameReassembler _reassembler = new() { PooledFrames = true };
        private readonly object _reassemblyGate = new();
        private readonly BlockingCollection<AssembledFrame> _decodeQueue = new(8);
        private readonly KeyframeGate _gate = new(), _cameraKeyframeGate = new();
        private readonly FrameReassembler _cameraReassembler = new(dataType: MediaPacketType.CameraVideo) { PooledFrames = true };
        private readonly object _cameraGate = new();
        private readonly BlockingCollection<AssembledFrame> _cameraQueue = new(4);
        private readonly RateMeter _cameraDecoded = new();
        private readonly SemaphoreSlim _writeLock = new(1, 1);
        private readonly ClockSync _clock = new();
        private readonly RateMeter _bytes = new();
        private readonly RateMeter _decoded = new();
        private readonly CancellationTokenSource _stop = new();
        private StreamConfigMessage _config;
        private string _decoderLabel = "—";
        private long _lastVideoTimestampViewerUs;
        private long _lastKeyframeRequestUs;
        private long _lastCameraKeyframeRequestUs;
        private volatile bool _cameraSeen;
        private int _cameraWidth;
        private int _cameraHeight;
        private ulong _highestPacket;
        private ulong _windowStartPacket;
        private readonly PathProbe _probe;
        private VideoStallWatch _watch = new(MediaClock.NowUs);

        /// <summary>Recomeça a contagem dos 4 s (depois de uma pausa local, o vídeo precisa de um tempo para voltar).</summary>
        public void RestartStallWatch() => _watch = new VideoStallWatch(MediaClock.NowUs);
        private long _windowReceived;
        private readonly JitterEstimator _jitter = new();
        private long _lastAudioJitterUs;
        private ulong _firstPacket;
        private long _totalReceived;
        private long _decoderLate;
        private double _lossRate;
        private double _latencyMs;
        private volatile bool _codecChanged;

        // Quadros cifrados (FrameSeal): a chave que abre e onde cada faixa é aberta.
        private volatile FrameSeal? _seal;
        private byte[] _videoPlain = [];
        private byte[] _cameraPlain = [];
        private int _askingPassword;

        // Teste de banda
        private long _probeBytes;
        private long _probeCount;

        public ActiveConnection(ViewerSession owner, NetworkStream stream, Socket udp, IPEndPoint hostMedia, PacketCipher cipher, StreamConfigMessage config, bool wholeFrameNack, PathProbe probe)
        {
            _owner = owner;
            _stream = stream;
            _udp = udp;
            _hostMedia = MediaEndpoints.Serialize(hostMedia);
            _probe = probe;
            _cipher = cipher;
            _config = config;
            // O acesso do servidor ou, direto no PC que transmite, a chave do PIN já digitado.
            _seal = owner._unlocked ?? (owner._options.ServerAccess is { } access ? FrameSeal.FromAccess(access)
                : !owner._options.ViaServer && owner._pin is { Length: > 0 } pin ? FrameSeal.FromPassword(pin) : null);
            // Hosts 1.1.1 reenviam um frame que sumiu inteiro: ele é pedido de novo em vez de pulado.
            _reassembler.WholeFrameNack = _cameraReassembler.WholeFrameNack = wholeFrameNack;
        }

        public async Task RunAsync(CancellationToken token)
        {
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, _stop.Token);
            var t = linked.Token;
            var receive = new Thread(() => ReceiveLoop(t)) { IsBackground = true, Name = "ScreenFlow UDP", Priority = ThreadPriority.Highest };
            var decode = new Thread(() => DecodeLoop(t)) { IsBackground = true, Name = "ScreenFlow decoder", Priority = ThreadPriority.AboveNormal };
            var camera = new Thread(() => CameraDecodeLoop(t)) { IsBackground = true, Name = "ScreenFlow decoder da câmera" };
            receive.Start();
            if (_config.VideoEnabled)
            {
                decode.Start();
                camera.Start();
            }
            if (_config.AudioEnabled) StartAudio();

            var tick = Task.Run(() => TickLoopAsync(t));
            var timers = Task.Run(() => TimerLoopAsync(t));
            using var performance = SessionPerformance.Request();
            try
            {
                await SendAsync(new KeyframeRequestMessage("entrada"), t);
                await ControlLoopAsync(t);
            }
            finally
            {
                _stop.Cancel();
                _decodeQueue.CompleteAdding();
                _cameraQueue.CompleteAdding();
                receive.Join(1000);
                if (decode.IsAlive) decode.Join(1000);
                if (camera.IsAlive) camera.Join(1000);
                try { await Task.WhenAll(tick, timers); } catch { }
            }
        }

        private void StartAudio()
        {
            try
            {
                var profile = AudioProfile.ForMode(_config.Mode, AudioProfile.MaxVoiceKbps, AudioProfile.MaxMusicKbps);
                if (_owner._audio is { } current && current.Profile.Music != profile.Music)
                {
                    _owner._audio = null;
                    current.Dispose();
                }
                var effectiveVolume = _owner._playbackPaused ? 0f : _owner._volume;
                if (_owner._audio is { } reused)
                {
                    reused.NewStream();
                    reused.Volume = effectiveVolume;
                }
                else
                {
                    var player = new AudioPlayer(effectiveVolume, profile, _owner._options.AudioOutput);
                    // Sem som depois de trocar de dispositivo de saída: o aviso aparece na linha de estado (o vídeo segue).
                    player.Notice += message => { if (_owner.State == ConnectionState.Connected) _owner.SetState(ConnectionState.Connected, message); };
                    _owner._audio = player;
                }
            }
            catch (Exception exception) { Log.Warn($"Saída de áudio indisponível: {exception.Message}"); }
        }

        private async Task ControlLoopAsync(CancellationToken token)
        {
            while (!token.IsCancellationRequested)
            {
                var message = await ControlFraming.ReadAsync(_stream, token);
                switch (message)
                {
                    case PongMessage pong:
                        _clock.AddSample(pong.ViewerTimeUs, pong.HostTimeUs, MediaClock.NowUs);
                        break;
                    case StreamConfigMessage config:
                        if (config.Codec != _config.Codec || config.Width != _config.Width
                            || config.Height != _config.Height || config.Fps != _config.Fps)
                            _codecChanged = true;
                        var startAudio = config.AudioEnabled && !_config.AudioEnabled;
                        _config = config;
                        if (startAudio) StartAudio();
                        _owner.SetConfig(config);
                        Log.Info($"Novo perfil do host: {config.Width}x{config.Height} {config.Fps} FPS {config.BitrateKbps} kbps ({config.Reason})");
                        break;
                    case BandwidthTestRequestMessage test:
                        _ = RunBandwidthTestAsync(test, token);
                        break;
                    case RemoteStateMessage remote:
                        _owner.SetRemote(remote: remote);
                        break;
                    case MediaStateMessage media:
                        _owner.SetRemote(media: media);
                        break;
                    case AudioAppsMessage apps:
                        _owner.SetRemote(apps: apps);
                        break;
                    case MediaCommandResultMessage result:
                        _owner.MediaResult?.Invoke(result);
                        break;
                    case ControlGrantMessage grant:
                        // Pelo servidor só vale o que vier no canal cifrado de quem transmite.
                        if (_owner._relay is null) _owner.SetControlGrant(grant);
                        break;
                    case TunnelMessage tunnel:
                        await _owner.OnTunnelAsync(this, tunnel);
                        break;
                    case UnknownControlMessage unknown:
                        Log.Debug($"Mensagem do host que esta versão não conhece: {unknown.Type}");
                        break;
                    case ByeMessage bye when bye.CanResume:
                        throw new HostLeftException(bye);
                    case ByeMessage bye:
                        throw new ConnectionRejectedException("bye", bye.Reason);
                }
            }
        }

        private async Task RunBandwidthTestAsync(BandwidthTestRequestMessage test, CancellationToken token)
        {
            Interlocked.Exchange(ref _probeBytes, 0);
            Interlocked.Exchange(ref _probeCount, 0);
            await Task.Delay(TimeSpan.FromSeconds(test.Seconds + 0.5), token);
            var bytes = Interlocked.Read(ref _probeBytes);
            var count = Interlocked.Read(ref _probeCount);
            var mbps = bytes * 8 / 1_000_000.0 / test.Seconds;
            var expected = test.TargetMbps * 1_000_000.0 / 8 * test.Seconds / (Packetizer.DefaultPayloadSize + MediaHeader.Size);
            var loss = expected <= 0 ? 0 : Math.Max(0, 1 - count / expected);
            await SendAsync(new BandwidthTestResultMessage(mbps, loss, test.Seconds), token);
        }

        private void ReceiveLoop(CancellationToken token)
        {
            var buffer = new byte[16 * 1024];
            var plain = new byte[16 * 1024];
            var from = MediaEndpoints.ReceiveBuffer(_udp); // reaproveitado: nenhuma alocação por pacote
            var readyFrames = new List<AssembledFrame>(4);  // idem: o remontador acrescenta aqui os frames prontos
            var soundPlain = new byte[plain.Length];
            _udp.ReceiveTimeout = 250;
            while (!token.IsCancellationRequested)
            {
                int length;
                try { length = _udp.ReceiveFrom(buffer, SocketFlags.None, from); }
                catch (SocketException) { continue; }
                catch (ObjectDisposedException) { break; }
                if (!MediaHeader.TryRead(buffer.AsSpan(0, length), out var header)) continue;
                var body = length - MediaHeader.Size;
                if (body < PacketCipher.TagSize || body - PacketCipher.TagSize != header.PayloadLength) continue;
                if (!_cipher.TryDecrypt(header.PacketNumber, buffer.AsSpan(0, MediaHeader.Size), buffer.AsSpan(MediaHeader.Size, body), plain)) continue;

                var now = MediaClock.NowUs;
                _bytes.Add(length, now);
                CountPacket(header.PacketNumber);
                _watch.NotePacket(now);
                if (header.Type is MediaPacketType.Video or MediaPacketType.VideoFec) _watch.NoteVideoPacket(now);
                var payload = plain.AsSpan(0, header.PayloadLength);
                MeasureJitter(header, now);
                switch (header.Type)
                {
                    case MediaPacketType.Video:
                    case MediaPacketType.VideoFec:
                        readyFrames.Clear();
                        lock (_reassemblyGate) _reassembler.Add(header, payload, MediaClock.Now, readyFrames);
                        Enqueue(readyFrames);
                        break;
                    case MediaPacketType.CameraVideo:
                    case MediaPacketType.CameraFec:
                        readyFrames.Clear();
                        lock (_cameraGate) _cameraReassembler.Add(header, payload, MediaClock.Now, readyFrames);
                        _cameraSeen = true;
                        EnqueueCamera(readyFrames);
                        break;
                    case MediaPacketType.Audio:
                        var audio = _owner._receiveAudio ? _owner._audio : null;
                        if (audio is not null && TryOpenSound(payload, soundPlain, out var sound))
                        {
                            var audioViewerUs = _clock.HostToViewerUs(header.TimestampUs);
                            var lagMs = _lastVideoTimestampViewerUs == 0 ? 0 : (_lastVideoTimestampViewerUs - audioViewerUs) / 1000.0;
                            audio.Play(sound, lagMs);
                        }
                        break;
                    case MediaPacketType.AudioPair:
                        if (_owner._receiveAudio && TryOpenSound(payload, soundPlain, out var pair)) _owner._audio?.PlayPair(header.FrameId, pair);
                        break;
                    case MediaPacketType.Probe:
                        Interlocked.Add(ref _probeBytes, length);
                        Interlocked.Increment(ref _probeCount);
                        break;
                }
            }
        }

        /// <summary>Abre um quadro selado. Sem a chave certa, pergunta a senha (uma vez por conexão) e devolve falso.</summary>
        private bool TryUnseal(ReadOnlySpan<byte> data, Span<byte> plain, out int length)
        {
            if (_seal is { } current && current.TryOpen(data, plain, out length)) return true;
            // Quem transmite pode estar num servidor meu mesmo sem a presença ter dito.
            foreach (var key in _owner._options.ServerKeys ?? [])
            {
                var seal = FrameSeal.FromAccess(key);
                if (!seal.TryOpen(data, plain, out length)) continue;
                _seal = seal;
                return true;
            }
            length = 0;
            AskPassword(data);
            return false;
        }

        /// <summary>Troca o quadro selado pelo aberto; o que veio sem selo fica como está.</summary>
        private bool Unseal(ref byte[] data, ref int length, ref byte[] buffer)
        {
            if (!FrameSeal.IsSealed(data.AsSpan(0, length))) return true;
            if (buffer.Length < length) buffer = new byte[length + length / 2];
            if (!TryUnseal(data.AsSpan(0, length), buffer, out var opened)) return false;
            (data, length) = (buffer, opened);
            return true;
        }

        private bool TryOpenSound(ReadOnlySpan<byte> payload, byte[] buffer, out ReadOnlySpan<byte> sound)
        {
            sound = payload;
            if (!FrameSeal.IsSealed(payload)) return true;
            if (!TryUnseal(payload, buffer, out var length)) return false;
            sound = buffer.AsSpan(0, length);
            return true;
        }

        private void AskPassword(ReadOnlySpan<byte> frame)
        {
            if (_owner.PasswordProvider is not { } ask || Interlocked.Exchange(ref _askingPassword, 1) != 0) return;
            var sample = frame.ToArray();
            _ = Task.Run(async () =>
            {
                try
                {
                    var plain = new byte[sample.Length];
                    for (var wrong = false; !_stop.IsCancellationRequested; wrong = true)
                    {
                        // Desistiu: não pergunta de novo nesta conexão.
                        if (await ask(wrong) is not { Length: > 0 } password) return;
                        var seal = FrameSeal.FromPassword(password);
                        if (!seal.TryOpen(sample, plain, out _)) continue;
                        _owner._unlocked = seal;
                        _seal = seal;
                        RequestKeyframe("senha certa");
                        return;
                    }
                }
                catch (Exception exception) { Log.Warn($"Senha da transmissão: {exception.Message}"); }
            });
        }

        /// <summary>
        /// Jitter de chegada (RFC 3550). O áudio sai do host sem ritmo próprio, então é a medida limpa; sem áudio (festa
        /// sem som, vídeo mudo) usa o primeiro pacote de cada frame, que sai logo que o frame é codificado. Retransmissão
        /// chega atrasada por definição e fica de fora.
        /// </summary>
        private void MeasureJitter(in MediaHeader header, long nowUs)
        {
            if ((header.Flags & MediaPacketFlags.Retransmit) != 0) return;
            if (header.Type is MediaPacketType.Audio or MediaPacketType.AudioPair)
            {
                _lastAudioJitterUs = nowUs;
                _jitter.Add(nowUs, header.TimestampUs);
            }
            else if (header.Type == MediaPacketType.Video && header.Index == 0 && nowUs - _lastAudioJitterUs > 1_000_000)
            {
                _jitter.Add(nowUs, header.TimestampUs);
            }
        }

        private void CountPacket(ulong number)
        {
            Interlocked.Increment(ref _windowReceived);
            Interlocked.Increment(ref _totalReceived);
            if (number > _highestPacket) _highestPacket = number;
            if (_windowStartPacket == 0) _windowStartPacket = number;
            if (_firstPacket == 0) _firstPacket = number;
        }

        private void Enqueue(List<AssembledFrame> frames)
        {
            if (frames.Count > 0) _watch.NoteFrame(MediaClock.NowUs);
            foreach (var frame in frames)
            {
                if (_owner._playbackPaused)
                {
                    lock (_gate) _gate.Break(MediaClock.NowUs);
                    frame.Return();
                    continue;
                }
                Offer(frame, _decodeQueue, _gate, VideoTrack.Main);
            }
        }

        /// <summary>Frames da câmera: fila curta, porque no quadrinho vale mais o frame novo que todos os frames.</summary>
        private void EnqueueCamera(List<AssembledFrame> frames)
        {
            foreach (var frame in frames) Offer(frame, _cameraQueue, _cameraKeyframeGate, VideoTrack.Camera);
        }

        /// <summary>Põe o frame na fila do decoder, a não ser que dependa de um que se perdeu (ver <see cref="KeyframeGate"/>).</summary>
        private void Offer(AssembledFrame frame, BlockingCollection<AssembledFrame> queue, KeyframeGate gate, int track)
        {
            var camera = track == VideoTrack.Camera;
            var now = MediaClock.NowUs;
            bool admitted;
            lock (gate) admitted = gate.Admit(frame.Keyframe, frame.AfterGap, now);
            if (!admitted)
            {
                frame.Return();
                RequestKeyframe(camera ? "perda de frame da câmera" : "perda de frame", track);
                return;
            }
            if (queue.TryAdd(frame)) return;
            // Decoder atrasado: esvazia a fila para não acumular latência (sem o mais antigo os outros sairiam estragados).
            while (queue.TryTake(out var oldest)) oldest.Return();
            if (frame.Keyframe)
            {
                if (!queue.TryAdd(frame)) frame.Return();
            }
            else
            {
                lock (gate) gate.Break(now);
                frame.Return();
            }
            if (!camera) Interlocked.Increment(ref _decoderLate);
            RequestKeyframe(camera ? "decoder da câmera atrasado" : "decoder atrasado", track);
        }

        private void RequestKeyframe(string reason, int track = VideoTrack.Main)
        {
            var now = MediaClock.NowUs;
            ref var last = ref track == VideoTrack.Camera ? ref _lastCameraKeyframeRequestUs : ref _lastKeyframeRequestUs;
            if (now - Interlocked.Read(ref last) < 300_000) return;
            Interlocked.Exchange(ref last, now);
            _ = SendAsync(new KeyframeRequestMessage(reason, track), CancellationToken.None);
        }

        private void DecodeLoop(CancellationToken token)
        {
            IVideoDecoder? decoder = null;
            var shownAny = false;
            long retryAfterUs = 0;
            var failures = 0;
            try
            {
                foreach (var frame in _decodeQueue.GetConsumingEnumerable(token))
                {
                    if (_owner._playbackPaused || MediaClock.NowUs < retryAfterUs)
                    {
                        frame.Return();
                        continue;
                    }
                    try
                    {
                        bool shown;
                        try
                        {
                            if (decoder is null || _codecChanged || _owner._surfaceChanged)
                            {
                                // Codec novo ou Surface nova: o decoder abre de novo e espera um quadro-chave.
                                _codecChanged = _owner._surfaceChanged = false;
                                decoder?.Dispose();
                                decoder = _owner.OpenDecoder?.Invoke(new DecoderRequest(VideoTrack.Main, _config.Codec, _config.Width, _config.Height, _config.Fps));
                                _decoderLabel = decoder?.Description ?? "—";
                                if (!frame.Keyframe) RequestKeyframe("decoder novo");
                            }
                            var (data, size) = (frame.Data, frame.Length);
                            shown = Unseal(ref data, ref size, ref _videoPlain) && decoder?.Decode(data, size, frame.TimestampUs) == true;
                        }
                        finally { frame.Return(); }
                        if (!shown) continue;
                        failures = 0;
                        if (!shownAny) { shownAny = true; _owner.FirstFrame?.Invoke(VideoTrack.Main); }
                        var now = MediaClock.NowUs;
                        _watch.NoteImage(now);
                        _decoded.Add(1, now);
                        var viewerTs = _clock.HostToViewerUs(frame.TimestampUs);
                        _lastVideoTimestampViewerUs = viewerTs;
                        if (_clock.HasEstimate) _latencyMs = _latencyMs * 0.9 + (now - viewerTs) / 1000.0 * 0.1;
                    }
                    catch (Exception exception) when (exception is not OperationCanceledException)
                    {
                        // O MediaCodec pode cair ao girar a tela ou quando outro app toma o decoder: abre de novo antes de desistir.
                        Log.Warn($"Decoder: {exception.Message}");
                        decoder?.Dispose();
                        decoder = null;
                        if (++failures >= 5) throw;
                        retryAfterUs = MediaClock.NowUs + 200_000 * failures;
                        RequestKeyframe("decoder reaberto");
                    }
                }
            }
            catch (OperationCanceledException) { }
            catch (Exception exception)
            {
                Log.Error("Falha no decoder", exception);
                _owner.SetState(ConnectionState.Error, $"Falha ao decodificar o vídeo: {exception.Message}");
                _stop.Cancel();
            }
            finally
            {
                decoder?.Dispose();
            }
        }

        /// <summary>Decodifica a câmera que vai junto com a tela. Um problema aqui não derruba a tela: tenta de novo em 3 segundos.</summary>
        private void CameraDecodeLoop(CancellationToken token)
        {
            IVideoDecoder? decoder = null;
            VideoCodec? opened = null;
            var shownAny = false;
            long retryAfterUs = 0;
            try
            {
                foreach (var frame in _cameraQueue.GetConsumingEnumerable(token))
                {
                    if (_owner._playbackPaused || MediaClock.NowUs < retryAfterUs) { frame.Return(); continue; }
                    try
                    {
                        bool shown;
                        try
                        {
                            if (decoder is null || opened != _config.Codec || _owner._cameraSurfaceChanged)
                            {
                                _owner._cameraSurfaceChanged = false;
                                decoder?.Dispose();
                                opened = _config.Codec;
                                // O tamanho da câmera não vem na configuração: o decoder lê do próprio vídeo (até 720p).
                                decoder = _owner.OpenDecoder?.Invoke(new DecoderRequest(VideoTrack.Camera, _config.Codec, 1280, 720, 30));
                                if (!frame.Keyframe) RequestKeyframe("decoder da câmera novo", VideoTrack.Camera);
                            }
                            var (data, size) = (frame.Data, frame.Length);
                            shown = Unseal(ref data, ref size, ref _cameraPlain) && decoder?.Decode(data, size, frame.TimestampUs) == true;
                        }
                        finally { frame.Return(); }
                        if (!shown) continue;
                        _cameraDecoded.Add(1, MediaClock.NowUs);
                        (_cameraWidth, _cameraHeight) = decoder!.Size;
                        if (!shownAny) { shownAny = true; _owner.FirstFrame?.Invoke(VideoTrack.Camera); }
                    }
                    catch (Exception exception) when (exception is not OperationCanceledException)
                    {
                        Log.Warn($"Câmera junto com a tela: {exception.Message}. Tentando de novo em 3 segundos.");
                        decoder?.Dispose();
                        decoder = null;
                        retryAfterUs = MediaClock.NowUs + 3_000_000;
                    }
                }
            }
            catch (OperationCanceledException) { }
            finally
            {
                decoder?.Dispose();
            }
        }

        private async Task TickLoopAsync(CancellationToken token)
        {
            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(4));
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                List<NackRequest> nacks;
                List<AssembledFrame> ready;
                int dropped;
                // Pacotes ainda esperando no socket (o PC ficou ocupado): os que faltam podem estar ali, o prazo dobra.
                var pending = InputPending();
                lock (_reassemblyGate) (nacks, ready, dropped) = _reassembler.Tick(MediaClock.Now, pending);
                Enqueue(ready);
                if (dropped > 0) RequestKeyframe("frames perdidos");
                foreach (var nack in nacks) await SendAsync(new NackMessage(nack.FrameId, nack.Missing), token);

                if (!_cameraSeen) continue;
                lock (_cameraGate) (nacks, ready, dropped) = _cameraReassembler.Tick(MediaClock.Now, pending);
                EnqueueCamera(ready);
                if (dropped > 0) RequestKeyframe("frames da câmera perdidos", VideoTrack.Camera);
                foreach (var nack in nacks) await SendAsync(new NackMessage(nack.FrameId, nack.Missing, VideoTrack.Camera), token);
            }
        }

        private bool InputPending()
        {
            try { return _udp.Available > 0; }
            catch (Exception exception) when (exception is SocketException or ObjectDisposedException) { return false; }
        }

        /// <summary>
        /// Prazo e espera entre NACKs pelo RTT: com o Radmin passando por um relay o RTT chega a 150 ms, e 120 ms de prazo
        /// não davam nem para uma retransmissão.
        /// </summary>
        private void TuneReassembly(double rttMs)
        {
            if (rttMs <= 0) return;
            var deadline = TimeSpan.FromMilliseconds(Math.Clamp(rttMs * 3 + 50, 120, 500));
            var retry = TimeSpan.FromMilliseconds(Math.Clamp(rttMs * 1.25 + 5, 10, 150));
            lock (_reassemblyGate)
            {
                _reassembler.Deadline = deadline;
                _reassembler.NackRetryInterval = retry;
            }
            lock (_cameraGate)
            {
                _cameraReassembler.Deadline = deadline;
                _cameraReassembler.NackRetryInterval = retry;
            }
        }

        private void SendProbe()
        {
            try { _udp.SendTo(_probe.Next(), SocketFlags.None, _hostMedia); } catch (Exception exception) when (exception is SocketException or ObjectDisposedException) { }
        }

        private async Task TimerLoopAsync(CancellationToken token)
        {
            var punch = new byte[MediaHeader.Size];
            new MediaHeader { Type = MediaPacketType.Probe }.Write(punch);
            // (Segurança) O primeiro pacote sai logo depois do Welcome, não 1 s depois: é ele que abre o firewall/NAT deste PC
            // para a mídia do host, sem precisar de regra de entrada numa porta efêmera (docs/SEGURANCA.md).
            try { _udp.SendTo(punch, SocketFlags.None, _hostMedia); } catch (Exception exception) when (exception is SocketException or ObjectDisposedException) { }
            SendProbe();
            var ticks = 0;
            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(250));
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                ticks++;
                await SendAsync(new PingMessage(MediaClock.NowUs), token);
                if (_owner._relay is { Channel: not null } relayed) await _owner.RelaySendAsync(relayed, this, new PingMessage(MediaClock.NowUs));
                // Até o primeiro pacote chegar o sinal de caminho vai a cada 250 ms (um datagrama pode se perder).
                if (ticks % 4 != 0 && Interlocked.Read(ref _totalReceived) == 0) SendProbe();
                if (ticks % 4 != 0) continue;

                // Mantém o firewall/NAT aberto para o tráfego UDP do host.
                try { _udp.SendTo(punch, SocketFlags.None, _hostMedia); } catch { }
                SendProbe();

                var now = MediaClock.NowUs;
                var stall = _owner._playbackPaused ? null : _watch.Evaluate(now, _config.VideoEnabled); // pausado no celular: sem imagem é de propósito
                if (stall is not null) RequestKeyframe("sem imagem");
                _owner.SetStall(stall);
                var received = Interlocked.Exchange(ref _windowReceived, 0);
                var expected = (double)(_highestPacket - _windowStartPacket);
                _windowStartPacket = _highestPacket;
                _lossRate = expected <= 0 ? 0 : Math.Clamp(1 - received / expected, 0, 1);
                var totalExpected = _firstPacket == 0 ? 0 : (double)(_highestPacket - _firstPacket + 1);
                var totalLoss = totalExpected <= 0 ? 0 : Math.Clamp(1 - Interlocked.Read(ref _totalReceived) / totalExpected, 0, 1);
                var kbps = _bytes.PerSecond(now) * 8 / 1000.0;
                var fps = _decoded.PerSecond(now);
                TuneReassembly(_clock.RoundTripMs);
                await SendAsync(new StatsMessage(_lossRate, _clock.RoundTripMs, kbps, fps, _latencyMs, _jitter.JitterMs), token);

                var audio = _owner._audio;
                long expired, missing, superseded, fec, nack;
                lock (_reassemblyGate)
                    (expired, missing, superseded, fec, nack) = (_reassembler.FramesExpired, _reassembler.FramesMissing, _reassembler.FramesSuperseded,
                        _reassembler.PacketsRecoveredByFec, _reassembler.PacketsRecoveredByNack);
                var stats = new ViewerStatistics(fps, kbps / 1000, _latencyMs, _clock.RoundTripMs, _lossRate,
                    _config.VideoEnabled ? Quality.CodecLabel(_config.Codec) : "Opus", _config.Width, _config.Height,
                    _config.VideoEnabled ? _decoderLabel : "Opus · só áudio", expired + missing + superseded, fec, _config.Reason,
                    _config.Mode, audio?.Buffered.TotalMilliseconds ?? 0, audio?.PacketsRecovered ?? 0,
                    _config.VideoEnabled ? 0 : kbps, _config.VideoEnabled,
                    _cameraSeen ? _cameraDecoded.PerSecond(now) : 0, _cameraWidth, _cameraHeight)
                {
                    TotalLossRate = totalLoss,
                    FramesExpired = expired,
                    FramesMissing = missing,
                    FramesSuperseded = superseded,
                    NackRecovered = nack,
                    DecoderLate = Interlocked.Read(ref _decoderLate),
                };
                _owner._lastStats = stats;
                _owner.StatisticsUpdated?.Invoke(stats);
            }
        }

        private async Task SendAsync(ControlMessage message, CancellationToken token)
        {
            await _writeLock.WaitAsync(token).ConfigureAwait(false);
            try { await ControlFraming.WriteAsync(_stream, message, token).ConfigureAwait(false); }
            catch (Exception exception) when (exception is IOException or ObjectDisposedException) { _stop.Cancel(); }
            finally { _writeLock.Release(); }
        }

        /// <summary>Manda um pedido de quem assiste fora dos laços da conexão. false se a conexão já caiu.</summary>
        public async Task<bool> TrySendAsync(ControlMessage message)
        {
            try
            {
                var token = _stop.Token;
                await SendAsync(message, token).ConfigureAwait(false);
                return !token.IsCancellationRequested;
            }
            catch (Exception exception) when (exception is OperationCanceledException or ObjectDisposedException) { return false; }
        }

        public void Dispose()
        {
            _stop.Cancel();
            _decodeQueue.Dispose();
            _cameraQueue.Dispose();
            _stop.Dispose();
        }
    }
}
