using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Diagnostics;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

/// <summary>Um servidor TURN com credencial temporária (as do serviço de sinalização valem por pouco tempo).</summary>
public sealed record TurnServer(IPEndPoint Endpoint, string Username, string Password, string Region = "");

/// <summary>Por que uma alocação TURN não saiu.</summary>
public enum TurnFailure { None, NoResponse, Unauthorized, Rejected, QuotaReached, Malformed }

/// <summary>
/// Cliente TURN (RFC 8656) sobre o socket do túnel (<see cref="IceTransport"/>): aloca um endereço no relay (IPv4 e, quando o
/// servidor aceita ADDITIONAL-ADDRESS-FAMILY, também IPv6: é assim que um PC só IPv4 alcança um só IPv6), renova a alocação, cria
/// permissões para os endereços do outro lado, liga canais e embrulha os dados (ChannelData, ou Send indication antes do canal).
/// Autenticação de longo prazo (401 → REALM/NONCE → MESSAGE-INTEGRITY; 438 renova o nonce). O relay nunca vê o conteúdo: o que
/// passa por ele são pacotes do SF-NET já cifrados.
/// </summary>
public sealed class TurnAllocation : IDisposable
{
    private const ushort FirstChannel = 0x4000;
    private const ushort LastChannel = 0x4FFF;
    private static readonly TimeSpan Rto = TimeSpan.FromMilliseconds(250);

    private readonly IceTransport _mux;
    private readonly TurnServer _server;
    private readonly ConcurrentDictionary<IPEndPoint, ushort> _channels = new();
    private readonly ConcurrentDictionary<ushort, IPEndPoint> _peers = new();
    private readonly ConcurrentDictionary<IPAddress, DateTimeOffset> _permissions = new();
    private readonly CancellationTokenSource _stop = new();
    private readonly object _gate = new();
    private string? _realm;
    private string? _nonce;
    private int _nextChannel = FirstChannel;
    private Task? _refresher;
    private volatile bool _active;

    public TurnAllocation(IceTransport mux, TurnServer server)
    {
        _mux = mux;
        _server = server;
    }

    public IPEndPoint Server => _server.Endpoint;
    public string Region => _server.Region;
    public bool IsActive => _active;
    public IReadOnlyList<IPEndPoint> RelayedEndpoints { get; private set; } = [];
    public IPEndPoint? Mapped { get; private set; }
    public TimeSpan Lifetime { get; private set; }
    public TurnFailure Failure { get; private set; }
    public double? RttMs { get; private set; }
    public AddressFamily RelayedFamily => RelayedEndpoints.Count > 0 ? RelayedEndpoints[0].AddressFamily : AddressFamily.Unspecified;

    /// <summary>Pede a alocação. true com pelo menos um endereço de relay.</summary>
    public async Task<bool> AllocateAsync(CancellationToken cancellation)
    {
        _mux.AddRelay(this);
        // Primeiro pede as duas famílias; se o servidor não aceitar, uma só (a padrão dele).
        foreach (var dual in new[] { true, false })
        {
            var started = System.Diagnostics.Stopwatch.GetTimestamp();
            var response = await RequestAsync(StunMethod.Allocate, b =>
            {
                b.AddUInt32(StunAttribute.RequestedTransport, 17u << 24).AddUInt32(StunAttribute.Lifetime, 600);
                if (dual) b.AddUInt32(StunAttribute.AdditionalAddressFamily, 0x02u << 24);
            }, cancellation).ConfigureAwait(false);
            if (response is null)
            {
                Failure = TurnFailure.NoResponse;
                _mux.RemoveRelay(this);
                return false;
            }
            if (response.Class == StunClass.Error)
            {
                var code = response.GetError()?.Code ?? 0;
                if (dual && code is 400 or 420 or 440) continue;
                Failure = code switch { 401 => TurnFailure.Unauthorized, 486 or 508 => TurnFailure.QuotaReached, _ => TurnFailure.Rejected };
                Log.Debug($"Rede privada: relay recusou a alocação ({code}).");
                _mux.RemoveRelay(this);
                return false;
            }
            var relayed = response.GetXorAddresses(StunAttribute.XorRelayedAddress).Where(e => e.Port != 0).ToList();
            if (relayed.Count == 0)
            {
                Failure = TurnFailure.Malformed;
                _mux.RemoveRelay(this);
                return false;
            }
            RttMs = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds;
            RelayedEndpoints = relayed;
            Mapped = response.GetXorAddress(StunAttribute.XorMappedAddress);
            Lifetime = TimeSpan.FromSeconds(Math.Clamp(response.GetUInt32(StunAttribute.Lifetime) ?? 600, 60, 3600));
            _active = true;
            _refresher = Task.Run(() => RefreshLoop(_stop.Token));
            return true;
        }
        _mux.RemoveRelay(this);
        return false;
    }

    /// <summary>Permite que esses endereços mandem dados ao relay (sem permissão o relay descarta, RFC 8656 §9). Dura 5 min; renovada sozinha.</summary>
    public async Task<bool> PermitAsync(IEnumerable<IPAddress> peers, CancellationToken cancellation)
    {
        var list = peers.Select(p => p.IsIPv4MappedToIPv6 ? p.MapToIPv4() : p)
            .Where(p => RelayedEndpoints.Any(r => r.AddressFamily == p.AddressFamily)).Distinct().Take(16).ToList();
        if (list.Count == 0 || !_active) return false;
        var response = await RequestAsync(StunMethod.CreatePermission, b =>
        {
            foreach (var peer in list) b.AddXorAddress(StunAttribute.XorPeerAddress, new IPEndPoint(peer, 0));
        }, cancellation).ConfigureAwait(false);
        if (response?.Class != StunClass.Success) return false;
        var now = DateTimeOffset.UtcNow;
        foreach (var peer in list) _permissions[peer] = now;
        return true;
    }

    /// <summary>Liga um canal ao endereço do outro lado: os dados passam a ir com 4 bytes de cabeçalho em vez de ~36.</summary>
    public async Task<bool> BindChannelAsync(IPEndPoint peer, CancellationToken cancellation)
    {
        if (!_active) return false;
        peer = Normalize(peer);
        ushort channel;
        lock (_gate)
        {
            if (_channels.TryGetValue(peer, out channel)) { }
            else
            {
                if (_nextChannel > LastChannel) return false;
                channel = (ushort)_nextChannel++;
            }
        }
        // O servidor pode mandar ChannelData logo que aceita o pedido, antes de a resposta chegar aqui: o canal já fica conhecido
        // para a entrada (a saída só passa a usá-lo depois da confirmação).
        var known = _peers.ContainsKey((ushort)channel);
        _peers[channel] = peer;
        var response = await RequestAsync(StunMethod.ChannelBind, b =>
        {
            Span<byte> number = stackalloc byte[4];
            BinaryPrimitives.WriteUInt16BigEndian(number, channel);
            b.Add(StunAttribute.ChannelNumber, number).AddXorAddress(StunAttribute.XorPeerAddress, peer);
        }, cancellation).ConfigureAwait(false);
        if (response?.Class != StunClass.Success)
        {
            if (!known) _peers.TryRemove(channel, out _);
            return false;
        }
        _channels[peer] = channel;
        _permissions[peer.Address] = DateTimeOffset.UtcNow;
        return true;
    }

    internal IPEndPoint? PeerOfChannel(ushort channel) => _peers.TryGetValue(channel, out var peer) ? peer : null;

    /// <summary>Manda dados ao outro lado pelo relay: ChannelData se há canal, senão Send indication.</summary>
    public void SendTo(ReadOnlySpan<byte> data, IPEndPoint peer)
    {
        if (!_active) return;
        peer = Normalize(peer);
        if (_channels.TryGetValue(peer, out var channel))
        {
            var buffer = new byte[4 + data.Length];
            BinaryPrimitives.WriteUInt16BigEndian(buffer, channel);
            BinaryPrimitives.WriteUInt16BigEndian(buffer.AsSpan(2), (ushort)data.Length);
            data.CopyTo(buffer.AsSpan(4));
            _mux.SendRaw(buffer, _server.Endpoint);
            return;
        }
        var indication = new StunBuilder(StunMethod.Send, StunClass.Indication)
            .AddXorAddress(StunAttribute.XorPeerAddress, peer).Add(StunAttribute.Data, data).Build(fingerprint: false);
        _mux.SendRaw(indication, _server.Endpoint);
    }

    private async Task RefreshLoop(CancellationToken cancellation)
    {
        var lastRefresh = DateTimeOffset.UtcNow;
        var lastChannels = DateTimeOffset.UtcNow;
        while (!cancellation.IsCancellationRequested)
        {
            try { await Task.Delay(TimeSpan.FromSeconds(20), cancellation).ConfigureAwait(false); }
            catch (OperationCanceledException) { return; }
            var now = DateTimeOffset.UtcNow;
            if (now - lastRefresh >= Lifetime / 2)
            {
                var response = await RequestAsync(StunMethod.Refresh, b => b.AddUInt32(StunAttribute.Lifetime, (uint)Lifetime.TotalSeconds), cancellation).ConfigureAwait(false);
                if (response?.Class == StunClass.Success) lastRefresh = now;
                else if (now - lastRefresh >= Lifetime)
                {
                    Log.Info("Rede privada: a alocação no relay venceu (o servidor não renovou).");
                    _active = false;
                    _mux.RemoveRelay(this);
                    return;
                }
            }
            // Permissões duram 5 min: renova as usadas aos 4 min. Canais duram 10 min: religa aos 8.
            var stale = _permissions.Where(p => now - p.Value >= TimeSpan.FromMinutes(4)).Select(p => p.Key).ToList();
            if (stale.Count > 0) await PermitAsync(stale, cancellation).ConfigureAwait(false);
            if (now - lastChannels >= TimeSpan.FromMinutes(8))
            {
                foreach (var peer in _channels.Keys.ToList()) await BindChannelAsync(peer, cancellation).ConfigureAwait(false);
                lastChannels = now;
            }
        }
    }

    /// <summary>Um pedido autenticado: sem realm conhecido, vai sem credencial e repete com a que o 401 pedir; 438 troca o nonce.</summary>
    private async Task<StunMessage?> RequestAsync(ushort method, Action<StunBuilder> fill, CancellationToken cancellation)
    {
        for (var attempt = 0; attempt < 3; attempt++)
        {
            var builder = new StunBuilder(method, StunClass.Request);
            fill(builder);
            byte[] request;
            if (_realm is { } realm && _nonce is { } nonce)
            {
                builder.AddString(StunAttribute.Username, _server.Username).AddString(StunAttribute.Realm, realm).AddString(StunAttribute.Nonce, nonce);
                request = builder.Build(StunMessage.LongTermKey(_server.Username, realm, _server.Password));
            }
            else request = builder.Build();
            var answer = await _mux.TransactAsync(request, _server.Endpoint, null, Rto, 5, cancellation).ConfigureAwait(false);
            if (answer is not { } reply) return null;
            var message = reply.Message;
            if (message.Class == StunClass.Error && message.GetError()?.Code is 401 or 438)
            {
                var newRealm = message.GetString(StunAttribute.Realm);
                var newNonce = message.GetString(StunAttribute.Nonce);
                if (newRealm is null || newNonce is null || newNonce.Length > 763 || newRealm.Length > 763) return message;
                // 401 com o mesmo realm e credencial já enviada: a senha está errada, não adianta repetir.
                if (message.GetError()?.Code == 401 && _realm == newRealm && attempt > 0) return message;
                _realm = newRealm;
                _nonce = newNonce;
                continue;
            }
            // Resposta de sucesso precisa vir assinada com a nossa chave (um falsificador não sabe a senha).
            if (message.Class == StunClass.Success && _realm is { } r && !message.VerifyIntegrity(StunMessage.LongTermKey(_server.Username, r, _server.Password)))
                return null;
            if (message.GetString(StunAttribute.Nonce) is { } fresh && fresh.Length <= 763) _nonce = fresh;
            return message;
        }
        return null;
    }

    private static IPEndPoint Normalize(IPEndPoint endpoint)
        => endpoint.Address.IsIPv4MappedToIPv6 ? new IPEndPoint(endpoint.Address.MapToIPv4(), endpoint.Port) : endpoint;

    public void Dispose()
    {
        if (_stop.IsCancellationRequested) return;
        _stop.Cancel();
        if (_active && _realm is { } realm && _nonce is { } nonce)
        {
            // Libera a alocação no servidor (LIFETIME 0), sem esperar resposta.
            var release = new StunBuilder(StunMethod.Refresh, StunClass.Request).AddUInt32(StunAttribute.Lifetime, 0)
                .AddString(StunAttribute.Username, _server.Username).AddString(StunAttribute.Realm, realm).AddString(StunAttribute.Nonce, nonce)
                .Build(StunMessage.LongTermKey(_server.Username, realm, _server.Password));
            _mux.SendRaw(release, _server.Endpoint);
        }
        _active = false;
        _mux.RemoveRelay(this);
    }
}
