using System.Net.WebSockets;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;
using P = ScreenFlow.Core.PrivateNetwork.Rendezvous.RendezvousProtocol;

namespace ScreenFlow.Core.PrivateNetwork.Rendezvous;

/// <summary>Por que a sinalização falhou, para a tela dizer em que etapa parou.</summary>
public enum RendezvousFailure { None, Unreachable, Rejected, HostOffline, Unauthorized, RateLimited, Incompatible, Closed }

public sealed class RendezvousException(RendezvousFailure failure, string message) : Exception(message)
{
    public RendezvousFailure Failure { get; } = failure;
}

/// <summary>Uma sessão de sinalização já pronta (host na sala dele, ou convidado na sala do convite).</summary>
public interface ISignalingSession : IAsyncDisposable
{
    string Room { get; }
    RvIceServers Ice { get; }
    /// <summary>Sinal recebido (de "host" ou do id de um convidado). Chamado na thread de leitura: não bloquear.</summary>
    event Action<string, byte[]>? Signal;
    /// <summary>O outro lado saiu da sala ("host" ou o id do convidado).</summary>
    event Action<string>? Left;
    Task SendAsync(string to, byte[] data, CancellationToken cancellation);
    /// <summary>Termina quando a conexão cai (normalmente ou por erro).</summary>
    Task Completion { get; }
}

/// <summary>Cliente WebSocket do rendezvous (wss://). Faz o desafio, mantém o ping e entrega os sinais.</summary>
public sealed class RendezvousClient : ISignalingSession
{
    private readonly ClientWebSocket _socket;
    private readonly SemaphoreSlim _send = new(1, 1);
    private readonly CancellationTokenSource _stop = new();
    private readonly TaskCompletionSource _done = new(TaskCreationOptions.RunContinuationsAsynchronously);

    private RendezvousClient(ClientWebSocket socket, string room, RvIceServers ice)
    {
        _socket = socket;
        Room = room;
        Ice = ice;
    }

    public string Room { get; }
    public RvIceServers Ice { get; }
    public Task Completion => _done.Task;
    public event Action<string, byte[]>? Signal;
    public event Action<string>? Left;

    /// <summary>Entra como host: prova a chave assinando o desafio do servidor. A sala é a da chave.</summary>
    public static Task<RendezvousClient> ConnectHostAsync(Uri server, SpaceSigner signer, CancellationToken cancellation, TimeSpan? timeout = null)
        => ConnectAsync(server, challenge =>
        {
            var nonce = Convert.FromBase64String(challenge.Nonce ?? throw new RendezvousException(RendezvousFailure.Incompatible, "O servidor não mandou o desafio."));
            if (nonce.Length is < 16 or > 64) throw new RendezvousException(RendezvousFailure.Incompatible, "Desafio inválido.");
            return new RvMessage { T = P.Types.Host, Key = signer.PublicKeyText, Sig = Convert.ToBase64String(signer.Sign(P.HostProof(nonce))) };
        }, P.RoomOf(signer.PublicKey), cancellation, timeout);

    /// <summary>Entra como convidado na sala do host do convite.</summary>
    public static Task<RendezvousClient> ConnectGuestAsync(Uri server, byte[] hostKey, CancellationToken cancellation, TimeSpan? timeout = null)
    {
        var room = P.RoomOf(hostKey);
        return ConnectAsync(server, _ => new RvMessage { T = P.Types.Guest, Room = room }, room, cancellation, timeout);
    }

    private static async Task<RendezvousClient> ConnectAsync(Uri server, Func<RvMessage, RvMessage> answer, string room, CancellationToken cancellation, TimeSpan? timeout)
    {
        if (!Invite.IsValidRendezvous(server.ToString())) throw new RendezvousException(RendezvousFailure.Unreachable, "Endereço de sinalização inválido (use wss://).");
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        linked.CancelAfter(timeout ?? TimeSpan.FromSeconds(8));
        var socket = new ClientWebSocket();
        socket.Options.KeepAliveInterval = TimeSpan.FromSeconds(20);
        socket.Options.SetRequestHeader("User-Agent", "ScreenFlow-P2P/1");
        try
        {
            try { await socket.ConnectAsync(server, linked.Token).ConfigureAwait(false); }
            catch (Exception exception) when (exception is WebSocketException or HttpRequestException or OperationCanceledException && !cancellation.IsCancellationRequested)
            {
                throw new RendezvousException(RendezvousFailure.Unreachable, $"Servidor de sinalização inalcançável ({Describe(exception)}).");
            }
            var challenge = await ReadAsync(socket, linked.Token).ConfigureAwait(false);
            if (challenge is not { T: P.Types.Challenge }) throw ToException(challenge, "O servidor não começou com o desafio.");
            if (challenge.V != P.Version) throw new RendezvousException(RendezvousFailure.Incompatible, $"O servidor fala a versão {challenge.V} do protocolo; este ScreenFlow fala a {P.Version}.");
            await WriteAsync(socket, answer(challenge), linked.Token).ConfigureAwait(false);
            var ready = await ReadAsync(socket, linked.Token).ConfigureAwait(false);
            if (ready is not { T: P.Types.Ready } || ready.Room != room) throw ToException(ready, "O servidor não aceitou a entrada na sala.");
            var client = new RendezvousClient(socket, room, ready.Ice ?? new RvIceServers());
            _ = Task.Run(client.Loop);
            return client;
        }
        catch (OperationCanceledException) when (!cancellation.IsCancellationRequested)
        {
            socket.Dispose();
            throw new RendezvousException(RendezvousFailure.Unreachable, "O servidor de sinalização não respondeu a tempo.");
        }
        catch (WebSocketException exception)
        {
            socket.Dispose();
            throw new RendezvousException(RendezvousFailure.Closed, $"O servidor de sinalização fechou a conexão ({Describe(exception)}).");
        }
        catch
        {
            socket.Dispose();
            throw;
        }
    }

    private static string Describe(Exception exception) => exception switch
    {
        WebSocketException { InnerException: HttpRequestException http } => http.Message,
        WebSocketException web => web.WebSocketErrorCode.ToString(),
        OperationCanceledException => "tempo esgotado",
        _ => exception.GetType().Name,
    };

    private static RendezvousException ToException(RvMessage? message, string fallback)
    {
        if (message is not { T: P.Types.Error }) return new RendezvousException(RendezvousFailure.Closed, fallback);
        var failure = message.Code switch
        {
            P.Errors.HostOffline => RendezvousFailure.HostOffline,
            P.Errors.Unauthorized => RendezvousFailure.Unauthorized,
            P.Errors.RateLimited => RendezvousFailure.RateLimited,
            P.Errors.Version => RendezvousFailure.Incompatible,
            _ => RendezvousFailure.Rejected,
        };
        return new RendezvousException(failure, message.Message ?? fallback);
    }

    public async Task SendAsync(string to, byte[] data, CancellationToken cancellation)
    {
        await _send.WaitAsync(cancellation).ConfigureAwait(false);
        try { await WriteAsync(_socket, new RvMessage { T = P.Types.Signal, To = to, Data = Convert.ToBase64String(data) }, cancellation).ConfigureAwait(false); }
        catch (Exception exception) when (exception is WebSocketException or ObjectDisposedException)
        {
            throw new RendezvousException(RendezvousFailure.Closed, "A conexão com o servidor de sinalização caiu.");
        }
        finally { _send.Release(); }
    }

    private async Task Loop()
    {
        // Ping de aplicação a cada 20 s: mantém proxies e NATs com a conexão aberta e o servidor sabe que ainda estamos aqui.
        // (Cancelar uma leitura do WebSocket derruba a conexão, por isso o ping corre à parte.)
        _ = Task.Run(async () =>
        {
            while (!_stop.IsCancellationRequested && _socket.State == WebSocketState.Open)
            {
                try { await Task.Delay(TimeSpan.FromSeconds(20), _stop.Token).ConfigureAwait(false); } catch (OperationCanceledException) { return; }
                await SendRaw(new RvMessage { T = P.Types.Ping }).ConfigureAwait(false);
            }
        });
        try
        {
            while (!_stop.IsCancellationRequested && _socket.State == WebSocketState.Open)
            {
                var message = await ReadAsync(_socket, _stop.Token).ConfigureAwait(false);
                if (message is null) break;
                switch (message.T)
                {
                    case P.Types.Signal when message.From is { } from && message.Data is { } data:
                        byte[] bytes;
                        try { bytes = Convert.FromBase64String(data); } catch (FormatException) { continue; }
                        Signal?.Invoke(from, bytes);
                        break;
                    case P.Types.Left when message.From is { } who:
                        Left?.Invoke(who);
                        break;
                    case P.Types.Ping:
                        await SendRaw(new RvMessage { T = P.Types.Pong }).ConfigureAwait(false);
                        break;
                    case P.Types.Error:
                        Log.Debug($"Rede privada: o servidor de sinalização respondeu {message.Code}.");
                        break;
                }
            }
        }
        catch (Exception exception) when (exception is WebSocketException or OperationCanceledException or ObjectDisposedException) { }
        finally { _done.TrySetResult(); }
    }

    private async Task SendRaw(RvMessage message)
    {
        await _send.WaitAsync().ConfigureAwait(false);
        try { await WriteAsync(_socket, message, _stop.Token).ConfigureAwait(false); }
        catch (Exception exception) when (exception is WebSocketException or OperationCanceledException or ObjectDisposedException) { }
        finally { _send.Release(); }
    }

    private static async Task WriteAsync(WebSocket socket, RvMessage message, CancellationToken cancellation)
        => await socket.SendAsync(P.Serialize(message), WebSocketMessageType.Text, true, cancellation).ConfigureAwait(false);

    private static async Task<RvMessage?> ReadAsync(WebSocket socket, CancellationToken cancellation)
    {
        var buffer = new byte[P.MaxMessageBytes];
        var length = 0;
        ValueWebSocketReceiveResult result;
        do
        {
            if (length >= buffer.Length) return null;
            result = await socket.ReceiveAsync(buffer.AsMemory(length), cancellation).ConfigureAwait(false);
            length += result.Count;
        } while (!result.EndOfMessage && result.MessageType != WebSocketMessageType.Close);
        return result.MessageType == WebSocketMessageType.Text ? P.Parse(buffer.AsSpan(0, length)) : null;
    }

    public async ValueTask DisposeAsync()
    {
        if (_stop.IsCancellationRequested) return;
        _stop.Cancel();
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(1));
            if (_socket.State == WebSocketState.Open) await _socket.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, "tchau", timeout.Token).ConfigureAwait(false);
        }
        catch (Exception) { }
        _socket.Dispose();
        _done.TrySetResult();
    }
}
