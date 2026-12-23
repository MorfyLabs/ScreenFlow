using System.Text.Json;
using ScreenFlow.Core;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;

namespace ScreenFlow.Infrastructure.Session;

/// <summary>
/// O PC controla o celular. Uma pessoa por vez, e só depois de o dono do celular permitir. Quem assiste direto manda a
/// entrada no canal de controle; quem assiste pela VPS abre um canal cifrado próprio (<see cref="RemoteChannel"/>), que o
/// servidor só repassa. Sem sinal, sem conexão ou cortado, o que estava apertado é solto.
/// </summary>
public sealed partial class HostSession
{
    private const int MaxRemotePeers = 16, MaxRemoteOpensPerSecond = 4;
    private static readonly TimeSpan RemoteSilence = TimeSpan.FromSeconds(4), RemoteOpening = TimeSpan.FromSeconds(10);

    private sealed class RemotePeer(Guid id, RemoteViewer server)
    {
        public Guid Id => id;
        public RemoteViewer Server => server;
        public RemotePending? Pending;
        public RemoteChannel? Channel;
        public string Name = "";
        public long Heard = Environment.TickCount64;
        /// <summary>Selar e escrever juntos: os números precisam chegar em ordem.</summary>
        public SemaphoreSlim Order { get; } = new(1, 1);
    }

    private sealed record Controller(Guid Id, string Name, RemoteInputGate Gate);

    private readonly object _controlGate = new();
    private readonly RemoteControlRequests _controlRequests = new();
    private readonly Dictionary<string, RemotePeer> _remotePeers = new(StringComparer.Ordinal);
    private Controller? _controller;
    private Timer? _controlWatch;
    private (long Since, int Count) _remoteOpens;

    /// <summary>Quem executa os toques neste aparelho. Sem ele, ninguém controla.</summary>
    public IRemoteTouch? Touch { get; init; }

    /// <summary>Alguém pediu o controle: responda com <see cref="AnswerControl"/>.</summary>
    public event Action<RemoteControlRequest>? ControlRequested;

    /// <summary>Mudou quem controla ou quem está esperando.</summary>
    public event Action? ControlChanged;

    public string? ControllerName { get { lock (_controlGate) return _controller?.Name; } }

    public IReadOnlyList<RemoteControlRequest> ControlRequests { get { lock (_controlGate) return _controlRequests.Pending; } }

    private bool ControlOffered => Touch is not null && _options.Mode == StreamMode.Screen;

    /// <summary>Um pedido de controle (direto ou pelo canal do servidor).</summary>
    private void RequestControl(Guid id, string name, RemoteControlScope asked, string? address, bool verified)
    {
        if (asked == RemoteControlScope.None)
        {
            // "Soltar o controle" de quem assiste: nada de pedido novo.
            ForgetControl(id);
            SendControl(id, Grant(RemoteControlScope.None));
            return;
        }
        if ((asked & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard)) == 0)
        {
            SendControl(id, new ControlGrantMessage(0, ControlGrantMessage.NoteNotAllowed));
            return;
        }
        RemoteControlRequest? announce = null;
        lock (_controlGate)
        {
            if (_controller?.Id == id)
            {
                SendControl(id, Grant(_controller.Gate.Scope));
                return;
            }
            // Controle de jogo não existe num celular: só toque e teclado.
            var request = new RemoteControlRequest(id, name, asked & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard), DateTimeOffset.UtcNow, address, verified);
            var outcome = _controlRequests.Submit(request);
            if (outcome == RequestOutcome.Blocked) SendControl(id, new ControlGrantMessage(0, ControlGrantMessage.NoteDenied));
            else if (outcome == RequestOutcome.New) announce = request;
            WatchControl();
        }
        if (announce is null) return;
        Log.Info($"{name} pediu para controlar o celular.");
        ControlRequested?.Invoke(announce);
        ControlChanged?.Invoke();
    }

    public void AnswerControl(Guid id, bool allow)
    {
        lock (_controlGate)
        {
            if (_controlRequests.Find(id) is not { } request) return;
            if (allow)
            {
                DropController(tell: true);
                _controlRequests.Approve(id, request.Name, request.Scopes, DateTimeOffset.UtcNow);
                _controller = new Controller(id, request.Name, new RemoteInputGate(RemoteControlScope.Mouse | RemoteControlScope.Keyboard));
                SendControl(id, Grant(_controller.Gate.Scope));
                Log.Info($"{request.Name} está controlando o celular.");
            }
            else
            {
                _controlRequests.Deny(id, request.Name, DateTimeOffset.UtcNow);
                SendControl(id, new ControlGrantMessage(0, ControlGrantMessage.NoteDenied));
            }
        }
        ControlChanged?.Invoke();
    }

    /// <summary>"Cortar controle": solta tudo na hora.</summary>
    public void CutControl()
    {
        lock (_controlGate)
        {
            if (_controller is null) return;
            DropController(tell: true);
        }
        ControlChanged?.Invoke();
    }

    private static ControlGrantMessage Grant(RemoteControlScope scope) => new((int)scope);

    /// <summary>Com <see cref="_controlGate"/>.</summary>
    private void DropController(bool tell)
    {
        if (_controller is not { } controller) return;
        _controller = null;
        controller.Gate.ReleaseAll();
        Touch?.Reset();
        if (tell) SendControl(controller.Id, Grant(RemoteControlScope.None));
        Log.Info($"{controller.Name} deixou de controlar o celular.");
    }

    /// <summary>A pessoa saiu: o pedido e o controle dela acabam.</summary>
    private void ForgetControl(Guid id)
    {
        bool changed;
        lock (_controlGate)
        {
            changed = _controlRequests.Forget(id);
            if (_controller?.Id == id)
            {
                DropController(tell: false);
                changed = true;
            }
        }
        if (changed) ControlChanged?.Invoke();
    }

    private void ApplyInput(Guid id, IReadOnlyList<RemoteInputEvent> events)
    {
        // Com a transmissão pausada ninguém vê a tela: nada é tocado.
        if (Paused || Touch is not { } touch) return;
        var (width, height) = VideoSize();
        lock (_controlGate)
        {
            if (_controller is not { } controller || controller.Id != id) return;
            var accepted = controller.Gate.Filter(events, Environment.TickCount64);
            if (accepted.Count > 0) touch.Apply(accepted, width, height);
        }
    }

    private (int Width, int Height) VideoSize()
    {
        var config = CurrentConfig("controle");
        return (config.Width, config.Height);
    }

    /// <summary>Manda uma mensagem a quem tem este número (direto ou pelo canal cifrado do servidor).</summary>
    private void SendControl(Guid id, ControlMessage message)
    {
        if (_viewers.TryGetValue(id, out var viewer)) SendQuietly(viewer, message);
        else if (_remotePeers.FirstOrDefault(p => p.Value.Id == id) is { Value: { Channel: not null } peer } entry) _ = SealedAsync(entry.Key, peer, message);
    }

    private async Task SealedAsync(string number, RemotePeer peer, ControlMessage message)
    {
        try
        {
            await peer.Order.WaitAsync(_cancellation.Token);
            try
            {
                if (peer.Channel?.Seal(ControlFraming.SerializeBody(message)) is { } frame)
                    await peer.Server.SendAsync(new TunnelMessage(number, frame.Encode()), _cancellation.Token);
            }
            finally { peer.Order.Release(); }
        }
        catch (Exception exception) when (exception is OperationCanceledException or ObjectDisposedException) { }
    }

    private void SendFrame(RemoteViewer server, string number, RemoteFrame frame) => SendQuietly(server, new TunnelMessage(number, frame.Encode()));

    /// <summary>Um quadro que o servidor repassou.</summary>
    private void OnTunnel(RemoteViewer server, TunnelMessage tunnel)
    {
        if (RemoteFrame.Decode(tunnel.Data) is not { } frame || tunnel.Peer is not { Length: > 0 and <= 64 } number) return;
        switch (frame.Kind)
        {
            case RemoteFrame.Open:
                OpenRemote(server, number, frame);
                return;
            case RemoteFrame.Confirm:
                lock (_controlGate)
                {
                    if (!_remotePeers.TryGetValue(number, out var opening) || opening.Pending is not { } pending) return;
                    opening.Pending = null;
                    if (pending.Confirm(frame) is not { } opened) { _remotePeers.Remove(number); return; }
                    opening.Channel = opened.Channel;
                    opening.Heard = Environment.TickCount64;
                    var claimed = Core.Room.RoomPacket.CleanName(frame.Name ?? "") is { Length: > 0 } clean ? clean : "Alguém";
                    opening.Name = $"{claimed} (código {SpaceSigner.Fingerprint(opened.Viewer)})";
                }
                return;
            case RemoteFrame.Close:
                RemovePeer(number, tell: false);
                return;
            case RemoteFrame.Sealed:
                OnSealed(number, frame);
                return;
        }
    }

    private void OpenRemote(RemoteViewer server, string number, RemoteFrame open)
    {
        if (!ControlOffered || Identity is not { } me || _options.Server is not { } target) return;
        Guid? old = null;
        lock (_controlGate)
        {
            var now = Environment.TickCount64;
            if (now - _remoteOpens.Since >= 1000) _remoteOpens = (now, 0);
            if (++_remoteOpens.Count > MaxRemoteOpensPerSecond || (_remotePeers.Count >= MaxRemotePeers && !_remotePeers.ContainsKey(number))) return;
            if (RemotePending.Answer(open, target.StreamId.ToString("N"), me) is not { } answer) return;
            // Abrir de novo solta o canal antigo da mesma pessoa.
            if (_remotePeers.TryGetValue(number, out var previous)) old = previous.Id;
            _remotePeers[number] = new RemotePeer(Guid.NewGuid(), server) { Pending = answer.Pending };
            SendFrame(server, number, answer.Accept);
            WatchControl();
        }
        if (old is { } id) ForgetControl(id);
    }

    private void OnSealed(string number, RemoteFrame frame)
    {
        RemotePeer? peer;
        ControlMessage? message = null;
        lock (_controlGate)
        {
            if (!_remotePeers.TryGetValue(number, out peer) || peer.Channel is not { } channel) return;
            if (channel.Open(frame) is { } plain)
            {
                try { message = ControlFraming.Deserialize(plain); }
                catch (Exception exception) when (exception is JsonException or InvalidDataException or NotSupportedException) { }
            }
            peer.Heard = Environment.TickCount64;
        }
        switch (message)
        {
            case null:
                Log.Warn($"Controle remoto de {peer.Name} encerrado: quadro recusado.");
                RemovePeer(number, tell: true);
                return;
            case PingMessage ping:
                _ = SealedAsync(number, peer, new PongMessage(ping.ViewerTimeUs, 0));
                return;
            case ControlRequestMessage ask:
                RequestControl(peer.Id, peer.Name, (RemoteControlScope)ask.RequestedScope, "pelo servidor", verified: false);
                return;
            case ControlInputMessage input:
                // O canal já garantiu quem mandou e a ordem: aqui vêm só os eventos.
                try
                {
                    if (RemoteInputCodec.TryRead(Convert.FromBase64String(input.Data), out var events)) ApplyInput(peer.Id, events);
                }
                catch (FormatException) { }
                return;
        }
    }

    private void RemovePeer(string number, bool tell)
    {
        RemotePeer? peer;
        lock (_controlGate)
        {
            if (!_remotePeers.Remove(number, out peer)) return;
        }
        if (tell) SendFrame(peer.Server, number, new RemoteFrame(RemoteFrame.Close));
        ForgetControl(peer.Id);
    }

    /// <summary>A conexão com o servidor caiu: ninguém de lá continua controlando.</summary>
    private void ForgetServerPeers(RemoteViewer server)
    {
        List<Guid> gone;
        lock (_controlGate)
        {
            var numbers = _remotePeers.Where(p => p.Value.Server == server).Select(p => p.Key).ToList();
            gone = numbers.Select(n => _remotePeers[n].Id).ToList();
            foreach (var number in numbers) _remotePeers.Remove(number);
        }
        foreach (var id in gone) ForgetControl(id);
    }

    /// <summary>Com <see cref="_controlGate"/>.</summary>
    private void WatchControl() => _controlWatch ??= new Timer(_ => CheckControl(), null, 500, 500);

    /// <summary>Derruba quem parou de dar sinal pelo servidor e os pedidos sem resposta.</summary>
    private void CheckControl()
    {
        List<string> silent;
        bool expired;
        lock (_controlGate)
        {
            var now = Environment.TickCount64;
            silent = _remotePeers.Where(p => now - p.Value.Heard > (p.Value.Channel is null ? RemoteOpening : RemoteSilence).TotalMilliseconds).Select(p => p.Key).ToList();
            var late = _controlRequests.Tick(DateTimeOffset.UtcNow);
            foreach (var request in late) SendControl(request.ViewerId, new ControlGrantMessage(0, ControlGrantMessage.NoteDenied));
            expired = late.Count > 0;
        }
        foreach (var number in silent) RemovePeer(number, tell: true);
        if (expired) ControlChanged?.Invoke();
    }

    private void CloseControl()
    {
        lock (_controlGate)
        {
            DropController(tell: true);
            _controlRequests.ClearPending();
            _remotePeers.Clear();
            _controlWatch?.Dispose();
            _controlWatch = null;
        }
    }
}
