using System.Buffers.Binary;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Text.Json;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>A ponta de uma sessão: chaves, o endereço de onde chegam os pacotes autenticados, e o que foi medido (latência, bytes).</summary>
internal sealed class PeerLink
{
    private long _lastRx;
    private long _lastTx;
    private long _bytesIn;
    private long _bytesOut;
    private long _pingSent;
    private long _rttTicks = -1;
    private int _confirmed;

    private readonly Ice.IPathClassifier? _paths;

    public PeerLink(TunnelSession session, IPEndPoint endpoint, Ice.IPathClassifier? paths = null)
    {
        Session = session;
        Endpoint = endpoint;
        _paths = paths;
        _lastTx = Stopwatch.GetTimestamp();
    }

    public TunnelSession Session { get; set; }
    public Member? Member { get; set; }
    public TunnelSession? Previous { get; set; }
    public long PreviousSince { get; set; }
    public volatile IPEndPoint Endpoint;
    public DateTimeOffset? LastSeen { get; private set; }

    /// <summary>Só vira true quando chega um pacote autenticado da outra ponta: as chaves batem e o caminho funciona.</summary>
    public bool Confirmed => Volatile.Read(ref _confirmed) == 1;

    /// <summary>O caminho confirmado. Com ICE, quem sabe se o endereço passa por relay é o transporte (relay nunca aparece como direto).</summary>
    public PathKind Path => !Confirmed ? PathKind.None
        : _paths is not null ? _paths.Classify(Endpoint)
        : Endpoint.AddressFamily == AddressFamily.InterNetworkV6 && !Endpoint.Address.IsIPv4MappedToIPv6 ? PathKind.Ipv6Direct : PathKind.Ipv4Direct;

    /// <summary>Par autenticado num caminho direto vindo de um endereço da internet (nem LAN, nem Radmin/Tailscale, nem relay).</summary>
    public bool DirectFromInternet => Path is PathKind.Ipv4Direct or PathKind.Ipv6Direct && Connectivity.IsInternetAddress(Endpoint.Address);

    public double? RttMs => Interlocked.Read(ref _rttTicks) is var t and >= 0 ? t * 1000.0 / Stopwatch.Frequency : null;
    public long BytesIn => Interlocked.Read(ref _bytesIn);
    public long BytesOut => Interlocked.Read(ref _bytesOut);
    public TimeSpan SinceRx => _lastRx == 0 ? TimeSpan.MaxValue : Stopwatch.GetElapsedTime(Interlocked.Read(ref _lastRx));
    public TimeSpan SinceTx => Stopwatch.GetElapsedTime(Interlocked.Read(ref _lastTx));

    public void OnReceived(int bytes, IPEndPoint from, TimeProvider time, out bool firstConfirmation)
    {
        firstConfirmation = Interlocked.Exchange(ref _confirmed, 1) == 0;
        Interlocked.Exchange(ref _lastRx, Stopwatch.GetTimestamp());
        Interlocked.Add(ref _bytesIn, bytes);
        LastSeen = time.GetUtcNow();
        // O endereço só muda depois de um pacote autenticado (como o roaming do WireGuard): nunca por um pacote de fora.
        if (!from.Equals(Endpoint)) Endpoint = from;
    }

    public void OnSent(int bytes)
    {
        Interlocked.Exchange(ref _lastTx, Stopwatch.GetTimestamp());
        Interlocked.Add(ref _bytesOut, bytes);
    }

    private long _lastPing;

    public bool PingDue(TimeSpan interval)
    {
        var last = Interlocked.Read(ref _lastPing);
        return last == 0 || Stopwatch.GetElapsedTime(last) >= interval;
    }

    public ulong NextPing()
    {
        Interlocked.Exchange(ref _lastPing, Stopwatch.GetTimestamp());
        var now = Stopwatch.GetTimestamp();
        Interlocked.Exchange(ref _pingSent, now);
        return (ulong)now;
    }

    public void OnPong(ulong id)
    {
        var sent = Interlocked.Read(ref _pingSent);
        if (sent == 0 || (ulong)sent != id) return;
        var elapsed = Stopwatch.GetTimestamp() - sent;
        var previous = Interlocked.Read(ref _rttTicks);
        // Média móvel (7/8 do antigo + 1/8 do novo), como o RTT do TCP.
        Interlocked.Exchange(ref _rttTicks, previous < 0 ? elapsed : (previous * 7 + elapsed) / 8);
    }

    /// <summary>Manda um datagrama pela sessão atual.</summary>
    public bool Send(IDatagramTransport transport, InnerKind kind, ReadOnlySpan<byte> payload, byte[] scratch)
    {
        var size = Session.Seal(kind, payload, scratch);
        if (size == 0) return false;
        transport.Send(scratch.AsSpan(0, size), Endpoint);
        OnSent(size);
        return true;
    }

    /// <summary>Abre um datagrama de dados com a sessão atual ou com a anterior (durante a troca de chaves).</summary>
    public bool TryOpen(ReadOnlySpan<byte> datagram, Span<byte> payload, out InnerKind kind, out int length)
    {
        if (Session.TryOpen(datagram, payload, out kind, out length)) return true;
        return Previous is { } previous && previous.TryOpen(datagram, payload, out kind, out length);
    }

    public void Swap(TunnelSession next)
    {
        Previous?.Dispose();
        Previous = Session;
        PreviousSince = Stopwatch.GetTimestamp();
        Session = next;
    }

    public void DropPrevious()
    {
        Previous?.Dispose();
        Previous = null;
    }
}

/// <summary>Mensagens de controle (pequenas, em JSON) que vão dentro do túnel.</summary>
internal static class ControlMessages
{
    public const int MaxBytes = 1100;

    public static byte[] Simple(string type) => System.Text.Encoding.UTF8.GetBytes($"{{\"t\":\"{type}\"}}");

    public static string? TypeOf(ReadOnlySpan<byte> payload)
    {
        if (payload.Length is 0 or > MaxBytes) return null;
        try
        {
            using var document = JsonDocument.Parse(payload.ToArray(), new JsonDocumentOptions { MaxDepth = 8 });
            return document.RootElement.ValueKind == JsonValueKind.Object && document.RootElement.TryGetProperty("t", out var t) && t.ValueKind == JsonValueKind.String
                ? t.GetString() : null;
        }
        catch (JsonException) { return null; }
    }

    public static byte[] Peers(IEnumerable<RemotePeer> peers)
    {
        var items = peers.Take(8).Select(p => new Dictionary<string, object> { ["n"] = p.Name, ["o"] = p.Online ? 1 : 0, ["a"] = p.Address });
        return JsonSerializer.SerializeToUtf8Bytes(new Dictionary<string, object> { ["t"] = "peers", ["p"] = items.ToList() });
    }

    public static IReadOnlyList<RemotePeer>? ParsePeers(ReadOnlySpan<byte> payload)
    {
        if (payload.Length is 0 or > MaxBytes) return null;
        try
        {
            using var document = JsonDocument.Parse(payload.ToArray(), new JsonDocumentOptions { MaxDepth = 8 });
            var root = document.RootElement;
            if (root.ValueKind != JsonValueKind.Object || !root.TryGetProperty("p", out var list) || list.ValueKind != JsonValueKind.Array) return null;
            var result = new List<RemotePeer>();
            foreach (var item in list.EnumerateArray())
            {
                if (result.Count >= 16) break;
                if (item.ValueKind != JsonValueKind.Object || !item.TryGetProperty("n", out var name) || name.ValueKind != JsonValueKind.String) continue;
                var text = HandshakeCodec.CleanName(name.GetString());
                if (text.Length > HandshakeCodec.MaxNameBytes) text = text[..HandshakeCodec.MaxNameBytes];
                var online = item.TryGetProperty("o", out var o) && o.ValueKind == JsonValueKind.Number && o.GetInt32() == 1;
                var address = item.TryGetProperty("a", out var a) && a.ValueKind == JsonValueKind.Number && a.TryGetUInt32(out var value) ? value : 0u;
                result.Add(new RemotePeer(text, online, address));
            }
            return result;
        }
        catch (Exception e) when (e is JsonException or InvalidOperationException) { return null; }
    }
}

/// <summary>Limite de tentativas por origem (balde de fichas), para um desconhecido não esgotar o host com handshakes.</summary>
internal sealed class SourceLimiter
{
    private readonly Dictionary<IPAddress, (double Tokens, long Stamp)> _buckets = new();
    private readonly double _capacity;
    private readonly double _perSecond;
    private readonly int _maxSources;
    private readonly object _gate = new();

    public SourceLimiter(double capacity = 8, double perSecond = 1, int maxSources = 4096)
    {
        _capacity = capacity;
        _perSecond = perSecond;
        _maxSources = maxSources;
    }

    public bool Allow(IPAddress source)
    {
        if (source.IsIPv4MappedToIPv6) source = source.MapToIPv4();
        var now = Stopwatch.GetTimestamp();
        lock (_gate)
        {
            if (!_buckets.TryGetValue(source, out var bucket))
            {
                if (_buckets.Count >= _maxSources) return false;
                bucket = (_capacity, now);
            }
            var tokens = Math.Min(_capacity, bucket.Tokens + Stopwatch.GetElapsedTime(bucket.Stamp, now).TotalSeconds * _perSecond);
            var allowed = tokens >= 1;
            _buckets[source] = (allowed ? tokens - 1 : tokens, now);
            return allowed;
        }
    }

    public void Prune()
    {
        var now = Stopwatch.GetTimestamp();
        lock (_gate)
            foreach (var key in _buckets.Where(p => Stopwatch.GetElapsedTime(p.Value.Stamp, now).TotalSeconds * _perSecond + p.Value.Tokens >= _capacity).Select(p => p.Key).ToList())
                _buckets.Remove(key);
    }
}
