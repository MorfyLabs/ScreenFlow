using System.Buffers;
using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Threading.Channels;
using ScreenFlow.Core.Diagnostics;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

/// <summary>Quem sabe dizer o caminho real até um endereço (direto ou por relay), para a tela nunca chamar relay de "direto".</summary>
public interface IPathClassifier
{
    PathKind Classify(IPEndPoint remote);
}

/// <summary>Quem atende pedidos Binding do ICE que chegam ao socket (um agente por sessão, achado pelo ufrag local).</summary>
internal interface IStunRequestHandler
{
    void OnBindingRequest(StunMessage request, IPEndPoint from, TurnAllocation? via);
}

/// <summary>
/// O socket UDP do túnel dividido entre o túnel SF-NET, o STUN, as verificações do ICE e o TURN (RFC 8445 §5.1.1.1 e RFC 7983:
/// tudo na mesma porta). Assim o endereço que o STUN vê e o que o ICE testa são os da porta que leva os dados, e não os de um
/// socket separado. O que não é STUN nem dado de relay sobe para quem usa a rede (<see cref="ReceiveAsync"/>) do mesmo jeito que
/// um <see cref="UdpDatagramTransport"/> entregaria.
/// </summary>
/// <remarks>
/// Envio: se o ICE escolheu um relay para um endereço (<see cref="SetRoute"/>), os dados vão embrulhados para o servidor TURN
/// (ChannelData ou Send indication), cifrados de ponta a ponta como antes: o relay só vê bytes do SF-NET. Senão saem direto.
/// </remarks>
public sealed class IceTransport : IDatagramTransport, IPathClassifier
{
    private sealed class Pending
    {
        public required IPEndPoint To { get; init; }
        public required TurnAllocation? Via { get; init; }
        public TaskCompletionSource<(StunMessage, IPEndPoint)?> Done { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
    }

    private readonly record struct Route(TurnAllocation? Relay, bool RemoteIsRelay);

    private readonly IDatagramTransport _inner;
    private readonly Channel<(byte[] Data, int Length, IPEndPoint From)> _upward =
        Channel.CreateBounded<(byte[], int, IPEndPoint)>(new BoundedChannelOptions(4096) { FullMode = BoundedChannelFullMode.DropWrite, SingleReader = true });
    private readonly ConcurrentDictionary<string, Pending> _pending = new();
    private readonly ConcurrentDictionary<string, IStunRequestHandler> _handlers = new();
    private readonly ConcurrentDictionary<IPEndPoint, Route> _routes = new();
    private readonly ConcurrentDictionary<IPEndPoint, TurnAllocation> _relays = new();
    private readonly CancellationTokenSource _stop = new();
    private readonly Task _pump;
    private long _stunIn;
    private long _relayedIn;

    public IceTransport(IDatagramTransport inner)
    {
        _inner = inner;
        _pump = Task.Run(() => Pump(_stop.Token));
    }

    public IPEndPoint LocalEndPoint => _inner.LocalEndPoint;

    /// <summary>Quantas mensagens STUN e quantos datagramas vindos de relay chegaram (diagnóstico).</summary>
    public long StunReceived => Interlocked.Read(ref _stunIn);
    public long RelayedReceived => Interlocked.Read(ref _relayedIn);

    public IReadOnlyCollection<TurnAllocation> Relays => _relays.Values.Distinct().ToList();

    public void Send(ReadOnlySpan<byte> data, IPEndPoint to)
    {
        to = Normalize(to);
        if (_routes.TryGetValue(to, out var route) && route.Relay is { IsActive: true } relay) relay.SendTo(data, to);
        else _inner.Send(data, to);
    }

    /// <summary>Manda direto pelo socket ou por uma alocação TURN (para as verificações do ICE em cada par).</summary>
    internal void SendVia(ReadOnlySpan<byte> data, IPEndPoint to, TurnAllocation? via)
    {
        if (via is not null) via.SendTo(data, Normalize(to));
        else _inner.Send(data, Normalize(to));
    }

    /// <summary>Manda sem passar pela tabela de rotas (o TURN fala com o próprio servidor por aqui).</summary>
    internal void SendRaw(ReadOnlySpan<byte> data, IPEndPoint to) => _inner.Send(data, Normalize(to));

    public async ValueTask<(int Length, IPEndPoint From)> ReceiveAsync(Memory<byte> buffer, CancellationToken cancellation)
    {
        try
        {
            var (data, length, from) = await _upward.Reader.ReadAsync(cancellation).ConfigureAwait(false);
            var size = Math.Min(length, buffer.Length);
            data.AsSpan(0, size).CopyTo(buffer.Span);
            ArrayPool<byte>.Shared.Return(data);
            return (size, from);
        }
        catch (ChannelClosedException) { throw new OperationCanceledException(); }
    }

    /// <summary>
    /// Uma transação STUN (pedido e resposta), com reenvio: espera <paramref name="firstRto"/>, dobra a cada tentativa (RFC 8489
    /// §6.2.1). A resposta só vale se vier de quem recebeu o pedido (pelo mesmo relay, se foi por relay). null quando acabaram as
    /// tentativas ou cancelaram.
    /// </summary>
    internal async Task<(StunMessage Message, IPEndPoint From)?> TransactAsync(byte[] request, IPEndPoint to, TurnAllocation? via, TimeSpan firstRto, int attempts, CancellationToken cancellation)
    {
        to = Normalize(to);
        var key = Convert.ToHexString(request.AsSpan(8, 12));
        var pending = new Pending { To = to, Via = via };
        if (!_pending.TryAdd(key, pending)) return null;
        try
        {
            var rto = firstRto;
            for (var i = 0; i < attempts && !cancellation.IsCancellationRequested; i++)
            {
                if (via is not null) via.SendTo(request, to);
                else _inner.Send(request, to);
                var delay = Task.Delay(rto, cancellation);
                if (await Task.WhenAny(pending.Done.Task, delay).ConfigureAwait(false) == pending.Done.Task) return await pending.Done.Task.ConfigureAwait(false);
                rto = TimeSpan.FromTicks(Math.Min(rto.Ticks * 2, TimeSpan.FromSeconds(3).Ticks));
            }
            return null;
        }
        catch (OperationCanceledException) { return null; }
        finally { _pending.TryRemove(key, out _); }
    }

    internal IDisposable RegisterHandler(string localUfrag, IStunRequestHandler handler)
    {
        _handlers[localUfrag] = handler;
        return new Unregister(() => _handlers.TryRemove(new KeyValuePair<string, IStunRequestHandler>(localUfrag, handler)));
    }

    internal void AddRelay(TurnAllocation allocation) => _relays[Normalize(allocation.Server)] = allocation;

    internal void RemoveRelay(TurnAllocation allocation)
    {
        _relays.TryRemove(new KeyValuePair<IPEndPoint, TurnAllocation>(Normalize(allocation.Server), allocation));
        foreach (var (remote, route) in _routes.ToArray())
            if (route.Relay == allocation) _routes.TryRemove(remote, out _);
    }

    /// <summary>
    /// Por onde falar com <paramref name="remote"/>: direto (<paramref name="relay"/> null) ou pelo relay deste PC.
    /// <paramref name="remoteIsRelay"/>: o endereço do outro lado é um relay dele (candidato "relay" que ele anunciou).
    /// </summary>
    public void SetRoute(IPEndPoint remote, TurnAllocation? relay, bool remoteIsRelay)
        => _routes[Normalize(remote)] = new Route(relay, remoteIsRelay);

    public void ClearRoute(IPEndPoint remote) => _routes.TryRemove(Normalize(remote), out _);

    /// <summary>O ICE já escolheu este endereço (ou dado autenticado do relay chegou dele): é um par negociado, não um estranho.</summary>
    public bool HasRoute(IPEndPoint remote) => _routes.ContainsKey(Normalize(remote));

    /// <summary>O caminho real até o endereço: relay quando o ICE escolheu um relay (deste PC ou do outro), direto senão.</summary>
    public PathKind Classify(IPEndPoint remote)
    {
        remote = Normalize(remote);
        if (_routes.TryGetValue(remote, out var route))
        {
            // O trecho entre o relay e o outro lado usa a família do endereço remoto (o relay pode ter um endereço de cada família).
            if (route.Relay is not null || route.RemoteIsRelay) return remote.AddressFamily == AddressFamily.InterNetworkV6 ? PathKind.RelayIpv6 : PathKind.RelayIpv4;
        }
        return remote.AddressFamily == AddressFamily.InterNetworkV6 ? PathKind.Ipv6Direct : PathKind.Ipv4Direct;
    }

    private async Task Pump(CancellationToken cancellation)
    {
        var buffer = new byte[65536];
        while (!cancellation.IsCancellationRequested)
        {
            int length;
            IPEndPoint from;
            try { (length, from) = await _inner.ReceiveAsync(buffer, cancellation).ConfigureAwait(false); }
            catch (OperationCanceledException) { break; }
            catch (Exception exception)
            {
                Log.Debug($"Rede privada: leitura do socket falhou ({exception.GetType().Name}).");
                continue;
            }
            try { Dispatch(buffer.AsSpan(0, length), Normalize(from)); }
            catch (Exception exception) { Log.Debug($"Rede privada: datagrama descartado ({exception.GetType().Name})."); }
        }
        _upward.Writer.TryComplete();
    }

    private void Dispatch(ReadOnlySpan<byte> data, IPEndPoint from)
    {
        if (_relays.TryGetValue(from, out var relay))
        {
            // Dados que o servidor TURN repassou: ChannelData (0x40-0x4F) ou Data indication; respostas STUN seguem o caminho normal.
            if (data.Length >= 4 && data[0] is >= 0x40 and <= 0x4F)
            {
                var channel = BinaryPrimitives.ReadUInt16BigEndian(data);
                var size = BinaryPrimitives.ReadUInt16BigEndian(data[2..]);
                if (4 + size > data.Length || relay.PeerOfChannel(channel) is not { } peer) return;
                Interlocked.Increment(ref _relayedIn);
                Deliver(data.Slice(4, size), peer, relay);
                return;
            }
            if (StunMessage.IsStun(data) && StunMessage.TryParse(data) is { } fromServer)
            {
                if (fromServer.Class == StunClass.Indication && fromServer.Method == StunMethod.Data)
                {
                    if (fromServer.GetXorAddress(StunAttribute.XorPeerAddress) is not { } peer || !fromServer.Has(StunAttribute.Data)) return;
                    Interlocked.Increment(ref _relayedIn);
                    Deliver(fromServer.Get(StunAttribute.Data), Normalize(peer), relay);
                    return;
                }
                HandleStun(fromServer, from, null);
                return;
            }
        }
        Deliver(data, from, null);
    }

    private void Deliver(ReadOnlySpan<byte> data, IPEndPoint from, TurnAllocation? via)
    {
        if (StunMessage.IsStun(data) && StunMessage.TryParse(data) is { } message)
        {
            HandleStun(message, from, via);
            return;
        }
        // Chegou pelo nosso relay de um endereço sem rota: a resposta precisa voltar pelo mesmo relay, senão sairia direto e se
        // perderia (o outro lado só é alcançável por ali). Só manda ao relay quem tem permissão nele (os candidatos do ICE).
        if (via is not null && _routes.Count < 1024) _routes.TryAdd(from, new Route(via, false));
        var copy = ArrayPool<byte>.Shared.Rent(data.Length);
        data.CopyTo(copy);
        if (!_upward.Writer.TryWrite((copy, data.Length, from))) ArrayPool<byte>.Shared.Return(copy);
    }

    private void HandleStun(StunMessage message, IPEndPoint from, TurnAllocation? via)
    {
        Interlocked.Increment(ref _stunIn);
        switch (message.Class)
        {
            case StunClass.Success or StunClass.Error:
                if (_pending.TryGetValue(Convert.ToHexString(message.TransactionId), out var pending)
                    && pending.To.Equals(from) && pending.Via == via)
                    pending.Done.TrySetResult((message, from));
                return;
            case StunClass.Request when message.Method == StunMethod.Binding:
                var username = message.GetString(StunAttribute.Username);
                var colon = username?.IndexOf(':') ?? -1;
                // Só pedidos de uma sessão ICE aberta (ufrag conhecido) são atendidos: um socket do túnel não é servidor STUN público.
                if (colon > 0 && _handlers.TryGetValue(username![..colon], out var handler)) handler.OnBindingRequest(message, from, via);
                return;
            default:
                return; // indicações Binding (keepalive) e o resto: nada a fazer
        }
    }

    private static IPEndPoint Normalize(IPEndPoint endpoint)
        => endpoint.Address.IsIPv4MappedToIPv6 ? new IPEndPoint(endpoint.Address.MapToIPv4(), endpoint.Port) : endpoint;

    private int _disposed;

    /// <summary>Libera os relays (LIFETIME 0) e fecha o socket. Pode ser chamado mais de uma vez (o host também fecha o transporte).</summary>
    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _stop.Cancel();
        foreach (var relay in _relays.Values.Distinct().ToList()) relay.Dispose();
        _inner.Dispose();
        try { _pump.Wait(TimeSpan.FromSeconds(2)); } catch (AggregateException) { }
    }

    private sealed class Unregister(Action action) : IDisposable
    {
        private int _done;
        public void Dispose()
        {
            if (Interlocked.Exchange(ref _done, 1) == 0) action();
        }
    }
}
