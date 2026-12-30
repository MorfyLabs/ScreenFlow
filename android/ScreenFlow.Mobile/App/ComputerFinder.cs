using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Network;

namespace ScreenFlow.Mobile;

/// <summary>O que assistir: direto num endereço, ou pelo servidor ScreenFlow.</summary>
public sealed record WatchTarget(string Host, int Port, string Name, Guid? Person = null, ChatRoom? Room = null, bool MembersOnly = false,
    IReadOnlyList<string>? Alternates = null, string? StreamId = null, bool ViaServer = false, StreamMode? Mode = null)
{
    public string Key => StreamId is null ? HostKeyPins.Key(Host, Port) : "servidor:" + StreamId;
}

/// <summary>Uma transmissão que dá para assistir agora: anunciada na rede, na presença de alguém, ou só pela porta aberta.</summary>
public sealed record LiveComputer(WatchTarget Target, string Detail, bool PinRequired, int Viewers, string Network, bool Confirmed);

/// <summary>
/// Os computadores que estão transmitindo. Junta os anúncios da rede, a presença das salas, o servidor ScreenFlow e, quando o
/// roteador bloqueia broadcast, um teste da porta de controle na sub-rede. Nada aparece sem ter respondido agora.
/// </summary>
public sealed class ComputerFinder : IDisposable
{
    private readonly AppCore _app;
    private readonly ConcurrentDictionary<string, (IPAddress Address, int Port, DateTimeOffset Seen)> _open = new();
    private readonly CancellationTokenSource _stop = new();
    private int _scanning;
    private string _last = "";

    internal ComputerFinder(AppCore app) => _app = app;

    public bool Scanning => _scanning != 0;
    public DateTimeOffset? LastScan { get; private set; }

    public IReadOnlyList<LiveComputer> Now()
    {
        var list = new Dictionary<string, LiveComputer>();
        foreach (var room in _app.Rooms)
            foreach (var host in room.Room?.Hosts ?? [])
            {
                var a = host.Announcement;
                if (host.Person == _app.Self) continue;
                // O endereço de onde o anúncio veio é o que o celular alcança; os outros ficam de reserva.
                var address = host.Source.ToString();
                var others = a.WatchAddresses.Select(x => x.ToString()).Where(x => x != address).ToList();
                var target = new WatchTarget(address, a.ControlPort, a.HostName, host.Person, room.IsSpace ? room : null, a.MembersOnly, others, Mode: a.Mode);
                list[target.Key] = new(target, StreamModes.Summary(a.Mode, true, a.CameraOverlay), a.PinRequired, a.Viewers, LocalNetworks.Label(LocalNetworks.Classify(null, null, host.Source)), true);
            }
        if (_app.Local is { ViaServer: true, Room: { } server } && _app.ServerControl is { } control)
            foreach (var peer in server.Peers.Where(p => p.Presence is { Live: true, LiveViaServer: true }))
            {
                var target = new WatchTarget(control.Address.ToString(), control.Port, peer.Presence.Name, peer.Id, StreamId: peer.Id.ToString("N"), ViaServer: true, Mode: peer.Presence.LiveMode);
                list[target.Key] = new(target, peer.Presence.LiveSummary, false, peer.Presence.Viewers, "servidor " + _app.Local.Title, true);
            }
        // Dentro dos meus servidores, quem transmite pelo servidor ScreenFlow é assistido por ele, como no PC.
        if (_app.ServerControl is not null)
            foreach (var room in _app.Rooms.Where(r => r.IsSpace))
                foreach (var peer in room.Room?.Peers.Where(p => p.Id != _app.Self && p.Presence is { Live: true, LiveViaServer: true }) ?? [])
                {
                    var target = TargetFor(peer, room, peer.Presence.Name);
                    foreach (var key in list.Where(c => c.Value.Target.Person == peer.Id && !c.Value.Target.ViaServer).Select(c => c.Key).ToList()) list.Remove(key);
                    list[target.Key] = new(target, peer.Presence.LiveSummary, false, peer.Presence.Viewers, "servidor " + room.Title, true);
                }
        var known = list.Values.SelectMany(c => (c.Target.Alternates ?? []).Append(c.Target.Host)).ToHashSet();
        var cutoff = DateTimeOffset.UtcNow.AddSeconds(-30);
        foreach (var (address, port, seen) in _open.Values.Where(o => o.Seen > cutoff))
        {
            var host = address.ToString();
            if (known.Contains(host)) continue;
            var saved = _app.Settings.Computers.FirstOrDefault(c => c.Host == host && c.Port == port);
            var target = new WatchTarget(host, port, saved?.Title ?? host);
            list[target.Key] = new(target, "Responde na porta do ScreenFlow", false, 0, LocalNetworks.Label(LocalNetworks.Classify(null, null, address)), false);
        }
        return list.Values.OrderByDescending(c => IsFavorite(c.Target)).ThenByDescending(c => c.Confirmed).ThenBy(c => c.Target.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
    }

    /// <summary>Para onde conectar para assistir uma pessoa desta sala: pelo servidor ScreenFlow ou direto.</summary>
    public WatchTarget TargetFor(RoomPeer peer, ChatRoom room, string name)
    {
        var presence = peer.Presence;
        var members = room.IsSpace && presence.MembersOnly;
        return presence.LiveViaServer && _app.ServerControl is { } control
            ? new WatchTarget(control.Address.ToString(), control.Port, name, peer.Id, room, members, StreamId: peer.Id.ToString("N"), ViaServer: true, Mode: presence.LiveMode)
            : new WatchTarget(peer.WatchAddress.ToString(), presence.ControlPort, name, peer.Id, room, members, Mode: presence.LiveMode);
    }

    private bool IsFavorite(WatchTarget target) => _app.Settings.Computers.Any(c => c.Favorite && c.Key == target.Key);

    internal void Tick()
    {
        // O anúncio vence sozinho: avisa quando a lista mudou.
        var now = string.Join('|', Now().Select(c => c.Target.Key + c.Detail + c.Viewers));
        if (now == _last) return;
        _last = now;
        _app.Raise(Topic.Computers);
    }

    /// <summary>Testa a porta de controle em cada endereço da sub-rede do Wi‑Fi e nos computadores guardados.</summary>
    public void Rescan()
    {
        if (Interlocked.Exchange(ref _scanning, 1) != 0) return;
        _app.Raise(Topic.Computers);
        var saved = _app.Settings.Computers.Select(c => (c.Host, c.Port)).ToList();
        var port = AppInfo.DefaultControlPort;
        _ = Task.Run(async () =>
        {
            try
            {
                var targets = new HashSet<IPEndPoint>();
                foreach (var local in LocalNetworks.List().Where(l => l.IsUp && l.Kind == NetworkKind.Local && !IsMobileData(l.Adapter)).Take(2))
                {
                    var b = local.Address.GetAddressBytes();
                    for (var i = 1; i < 255; i++) if (i != b[3]) targets.Add(new IPEndPoint(new IPAddress([b[0], b[1], b[2], (byte)i]), port));
                }
                foreach (var (host, p) in saved) if (IPAddress.TryParse(host, out var address)) targets.Add(new IPEndPoint(address, p));
                await Parallel.ForEachAsync(targets, new ParallelOptions { MaxDegreeOfParallelism = 48, CancellationToken = _stop.Token }, async (target, token) =>
                {
                    if (!await AnswersAsync(target, token)) return;
                    _open[target.ToString()] = (target.Address, target.Port, DateTimeOffset.UtcNow);
                    _app.Raise(Topic.Computers);
                });
                LastScan = DateTimeOffset.UtcNow;
            }
            catch (OperationCanceledException) { }
            finally { _scanning = 0; _app.Raise(Topic.Computers); }
        });
    }

    /// <summary>Dados móveis: não varre a rede da operadora nem manda presença nela.</summary>
    internal static bool IsMobileData(string adapter) => adapter.StartsWith("rmnet", StringComparison.OrdinalIgnoreCase) || adapter.StartsWith("ccmni", StringComparison.OrdinalIgnoreCase)
        || adapter.StartsWith("pdp", StringComparison.OrdinalIgnoreCase) || adapter.StartsWith("v4-rmnet", StringComparison.OrdinalIgnoreCase) || adapter.StartsWith("clat", StringComparison.OrdinalIgnoreCase);

    private static async Task<bool> AnswersAsync(IPEndPoint target, CancellationToken token)
    {
        using var client = new TcpClient();
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(700);
        try { await client.ConnectAsync(target, timeout.Token); return true; }
        catch (Exception) when (!token.IsCancellationRequested) { return false; }
    }

    // ───────────────────────── Guardados ─────────────────────────

    /// <summary>Entende "192.168.0.10", "192.168.0.10:47801" ou um nome.</summary>
    public static WatchTarget? Parse(string text) => LocalNetworks.TrySplitHostPort(text.Trim(), AppInfo.DefaultControlPort, out var host, out var port) ? new WatchTarget(host, port, host) : null;

    public SavedComputer Remember(string host, int port, string name, bool used = true)
    {
        var key = HostKeyPins.Key(host, port);
        var saved = _app.Settings.Computers.FirstOrDefault(c => c.Key == key);
        if (saved is null) _app.Settings.Computers.Add(saved = new SavedComputer { Host = host, Port = port });
        if (name.Length > 0 && name != host) saved.Name = name;
        if (used) saved.LastUsed = DateTimeOffset.UtcNow;
        _app.Save();
        _app.Raise(Topic.Computers);
        return saved;
    }

    public void Edit(SavedComputer computer, Action<SavedComputer> change) { change(computer); _app.Save(); _app.Raise(Topic.Computers); }
    public void Remove(SavedComputer computer) { _app.Settings.Computers.Remove(computer); _app.Save(); _app.Raise(Topic.Computers); }
    public void Dispose() => _stop.Cancel();
}
