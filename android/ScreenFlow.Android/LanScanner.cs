using System.Collections.Concurrent;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using ScreenFlow.Core;
using ScreenFlow.Core.Protocol;

namespace ScreenFlow.Android;

public sealed record LanHost(string Address, int Port, string Name, string Detail, bool PinRequired, string? Stream, bool Announced, string NetworkName = "Rede");

/// <summary>
/// Descobre hosts ScreenFlow em todas as interfaces IPv4 ativas, inclusive LAN e interfaces VPN visíveis ao Android.
/// Anúncios UDP são ouvidos em todas as interfaces; a varredura TCP usa /24 por interface e rotas específicas
/// fornecidas pelo ConnectivityManager. Prefixos enormes (como 100.64.0.0/10) nunca são varridos inteiros.
/// </summary>
public sealed class LanScanner : IDisposable
{
    private sealed record ScanSegment(IPAddress Network, int PrefixLength, IPAddress LocalAddress, string NetworkName, bool SingleHost = false)
    {
        public string Key => $"{Network}/{PrefixLength}/{SingleHost}";
    }

    private readonly ConcurrentDictionary<string, (LanHost Host, DateTime Seen)> _hosts = new(StringComparer.OrdinalIgnoreCase);
    private readonly ConcurrentDictionary<string, ScanSegment> _androidRoutes = new(StringComparer.OrdinalIgnoreCase);
    private readonly CancellationTokenSource _stop = new();
    private readonly SemaphoreSlim _scanGate = new(1, 1);
    private volatile string _networkSummary = "Detectando redes…";

    public event Action? Changed;

    public IReadOnlyList<LanHost> Hosts
    {
        get
        {
            var cutoff = DateTime.UtcNow.AddSeconds(-90);
            return [.. _hosts.Values.Where(h => h.Seen > cutoff)
                .Select(h => h.Host)
                .GroupBy(h => h.Address, StringComparer.OrdinalIgnoreCase)
                .Select(g => g.OrderByDescending(h => h.Announced).ThenBy(h => h.NetworkName == "Tailscale" ? 0 : 1).First())
                .OrderByDescending(h => h.Announced).ThenBy(h => h.Name)];
        }
    }

    public string? LocalAddress => _networkSummary;

    public void Start()
    {
        _ = Task.Run(ListenAsync);
        _ = Task.Run(ScanAsync);
    }

    public void Rescan() => _ = Task.Run(ScanAsync);

    public void ClearAndroidRoutes() => _androidRoutes.Clear();

    /// <summary>Recebe rotas específicas do ConnectivityManager: /32 é testado como host, /24 a /30 como sub-rede.</summary>
    public void AddAndroidRoute(string addressText, int prefixLength, string networkName)
    {
        if (!IPAddress.TryParse(addressText, out var address)
            || address.AddressFamily != AddressFamily.InterNetwork
            || !IsDiscoverableAddress(address)) return;

        if (prefixLength == 32)
        {
            var hostRoute = new ScanSegment(address, 32, IPAddress.None, networkName, SingleHost: true);
            _androidRoutes[hostRoute.Key] = hostRoute;
            return;
        }

        // Rotas amplas (ex. 100.64.0.0/10) não são enumeráveis com segurança por varredura.
        if (prefixLength is < 24 or > 30) return;
        var networkBytes = address.GetAddressBytes();
        var maskBytes = PrefixMask(prefixLength);
        for (var i = 0; i < 4; i++) networkBytes[i] &= maskBytes[i];
        var segment = new ScanSegment(new IPAddress(networkBytes), prefixLength, IPAddress.None, networkName);
        _androidRoutes[segment.Key] = segment;
    }

    private async Task ListenAsync()
    {
        try
        {
            using var socket = new UdpClient { ExclusiveAddressUse = false, EnableBroadcast = true };
            socket.Client.SetSocketOption(SocketOptionLevel.Socket, SocketOptionName.ReuseAddress, true);
            socket.Client.Bind(new IPEndPoint(IPAddress.Any, AppInfo.DefaultDiscoveryPort));
            while (!_stop.IsCancellationRequested)
            {
                var received = await socket.ReceiveAsync(_stop.Token);
                if (!DiscoveryAnnouncement.TryParse(received.Buffer, out var a) || a is null || a.MembersOnly) continue;
                var address = received.RemoteEndPoint.Address.ToString();
                var mode = a.Mode switch { Core.Media.StreamMode.Camera => "Câmera", Core.Media.StreamMode.AudioOnly => "Só áudio", _ => "Tela" };
                var detail = $"{mode} · {a.Viewers} assistindo" + (a.Via is { Length: > 0 } via ? $" · servidor {via}" : "");
                Put(new LanHost(address, a.ControlPort, a.HostName, detail, a.PinRequired, a.Stream, true, GetNetworkName(received.RemoteEndPoint.Address)));
            }
        }
        catch (OperationCanceledException) { }
        catch (ObjectDisposedException) { }
        catch { /* a varredura TCP continua mesmo quando broadcasts são bloqueados */ }
    }

    private async Task ScanAsync()
    {
        if (_stop.IsCancellationRequested) return;
        try { await _scanGate.WaitAsync(_stop.Token); }
        catch (OperationCanceledException) { return; }

        try
        {
            var segments = GetScanSegments();
            _networkSummary = segments.Count == 0
                ? "Nenhuma rede IPv4 privada/VPN detectada"
                : string.Join("  •  ", segments.Select(s => $"{s.NetworkName}: {s.LocalAddress}"));
            Changed?.Invoke();
            if (segments.Count == 0) return;

            using var gate = new SemaphoreSlim(80);
            var targets = segments.SelectMany(GetTargets)
                .GroupBy(t => t.Address.ToString(), StringComparer.OrdinalIgnoreCase)
                .Select(g => g.First())
                .ToArray();

            var tasks = targets.Select(async target =>
            {
                var acquired = false;
                try
                {
                    await gate.WaitAsync(_stop.Token);
                    acquired = true;
                    using var client = new TcpClient(target.Address.AddressFamily);
                    using var timeout = CancellationTokenSource.CreateLinkedTokenSource(_stop.Token);
                    timeout.CancelAfter(500);
                    await client.ConnectAsync(target.Address, AppInfo.DefaultControlPort, timeout.Token);
                    var key = target.Address.ToString();
                    if (!_hosts.TryGetValue(key, out var known) || !known.Host.Announced)
                        Put(new LanHost(key, AppInfo.DefaultControlPort, $"PC {key}", "ScreenFlow ativo · porta 47801", false, null, false, target.NetworkName));
                }
                catch (OperationCanceledException) { }
                catch (SocketException) { }
                catch (ObjectDisposedException) { }
                catch { }
                finally { if (acquired) gate.Release(); }
            });

            try { await Task.WhenAll(tasks); }
            catch (OperationCanceledException) { }

            var staleBefore = DateTime.UtcNow.AddMinutes(-3);
            foreach (var pair in _hosts)
                if (pair.Value.Seen < staleBefore) _hosts.TryRemove(pair.Key, out _);
            Changed?.Invoke();
        }
        catch (OperationCanceledException) { }
        finally { _scanGate.Release(); }
    }

    private List<ScanSegment> GetScanSegments()
    {
        var results = new Dictionary<string, ScanSegment>(StringComparer.OrdinalIgnoreCase);
        foreach (var adapter in NetworkInterface.GetAllNetworkInterfaces())
        {
            if (adapter.OperationalStatus != OperationalStatus.Up || adapter.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
            IPInterfaceProperties properties;
            try { properties = adapter.GetIPProperties(); } catch { continue; }

            foreach (var unicast in properties.UnicastAddresses)
            {
                var address = unicast.Address;
                if (address.AddressFamily != AddressFamily.InterNetwork || !IsDiscoverableAddress(address)) continue;
                var prefix = unicast.IPv4Mask is null ? 32 : PrefixLength(unicast.IPv4Mask);
                if (prefix < 1) continue;

                // Não varre o /10 inteiro do Tailscale; no endereço local de uma VPN /32 usa /24 como fallback.
                var scanPrefix = prefix < 24 || prefix > 30 ? 24 : prefix;
                var bytes = address.GetAddressBytes();
                var mask = PrefixMask(scanPrefix);
                for (var i = 0; i < 4; i++) bytes[i] &= mask[i];
                var network = new IPAddress(bytes);
                var segment = new ScanSegment(network, scanPrefix, address, GetNetworkName(adapter, address));
                results.TryAdd(segment.Key, segment);
            }
        }

        foreach (var route in _androidRoutes.Values) results.TryAdd(route.Key, route);
        return results.Values.OrderBy(s => s.NetworkName == "Tailscale" ? 0 : 1).ToList();
    }

    private static IEnumerable<(IPAddress Address, string NetworkName)> GetTargets(ScanSegment segment)
    {
        if (segment.SingleHost)
        {
            yield return (segment.Network, segment.NetworkName);
            yield break;
        }

        var start = ToUInt32(segment.Network);
        var count = 1u << (32 - segment.PrefixLength);
        if (count <= 2) yield break;
        var end = start + count - 1;
        for (var value = start + 1; value < end; value++)
        {
            var address = FromUInt32(value);
            if (address.Equals(segment.LocalAddress)) continue;
            yield return (address, segment.NetworkName);
        }
    }

    private void Put(LanHost host)
    {
        var isNew = !_hosts.TryGetValue(host.Address, out var old) || old.Host != host;
        _hosts[host.Address] = (host, DateTime.UtcNow);
        if (isNew) Changed?.Invoke();
    }

    private static string GetNetworkName(IPAddress address) => IsTailscaleAddress(address) ? "Tailscale" : "VPN/LAN";

    private static string GetNetworkName(NetworkInterface adapter, IPAddress address)
    {
        if (IsTailscaleAddress(address)
            || adapter.Name.Contains("tailscale", StringComparison.OrdinalIgnoreCase)
            || adapter.Description.Contains("tailscale", StringComparison.OrdinalIgnoreCase)) return "Tailscale";
        if (adapter.NetworkInterfaceType == NetworkInterfaceType.Wireless80211) return "Wi-Fi";
        if (adapter.NetworkInterfaceType == NetworkInterfaceType.Ethernet) return "Ethernet";
        return "VPN/rede virtual";
    }

    private static bool IsDiscoverableAddress(IPAddress address)
    {
        var b = address.GetAddressBytes();
        if (b.Length != 4 || b[0] is 0 or 127 or 169 or 224 or 239 or 255) return false;
        return IsPrivate(address) || IsTailscaleAddress(address);
    }

    private static bool IsPrivate(IPAddress address)
    {
        var b = address.GetAddressBytes();
        return b[0] == 10 || (b[0] == 172 && b[1] >= 16 && b[1] <= 31) || (b[0] == 192 && b[1] == 168);
    }

    private static bool IsTailscaleAddress(IPAddress address)
    {
        var b = address.GetAddressBytes();
        return b.Length == 4 && b[0] == 100 && b[1] >= 64 && b[1] <= 127;
    }

    private static int PrefixLength(IPAddress mask)
    {
        var bits = 0;
        var zeroSeen = false;
        foreach (var value in mask.GetAddressBytes())
        for (var bit = 7; bit >= 0; bit--)
        {
            var set = (value & (1 << bit)) != 0;
            if (set && zeroSeen) return 32;
            if (set) bits++;
            else zeroSeen = true;
        }
        return bits;
    }

    private static byte[] PrefixMask(int prefix)
    {
        var bytes = new byte[4];
        for (var bit = 0; bit < prefix; bit++) bytes[bit / 8] |= (byte)(1 << (7 - bit % 8));
        return bytes;
    }

    private static uint ToUInt32(IPAddress address)
    {
        var b = address.GetAddressBytes();
        return ((uint)b[0] << 24) | ((uint)b[1] << 16) | ((uint)b[2] << 8) | b[3];
    }

    private static IPAddress FromUInt32(uint value)
        => new([(byte)(value >> 24), (byte)(value >> 16), (byte)(value >> 8), (byte)value]);

    public void Dispose() => _stop.Cancel();
}
