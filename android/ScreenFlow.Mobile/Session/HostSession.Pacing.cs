using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;

namespace ScreenFlow.Infrastructure.Session;

public sealed partial class HostSession
{
    /// <summary>
    /// Entrega um frame codificado a todos: divide em pacotes, monta a paridade que cada viewer entende (espalhada para
    /// 1.1.1, seguida para versões antigas) e põe na fila do ritmo de envio.
    /// </summary>
    private void SendFrame(MediaPacketType type, uint id, EncodedPacket packet, RemoteViewer[] audience, RetransmitCache cache)
    {
        var data = Packetizer.Split(type, id, packet.Data, packet.TimestampUs, packet.Keyframe, fecGroupSize: _options.FecGroupSize);
        cache.Store(id, data);
        List<MediaChunk>? spread = null, classic = null;
        var sends = new (RemoteViewer, List<MediaChunk>)[audience.Length];
        for (var i = 0; i < audience.Length; i++)
        {
            var viewer = audience[i];
            var chunks = viewer.SpreadFec
                ? spread ??= Packetizer.WithFec(data, _options.FecGroupSize, spread: true)
                : classic ??= Packetizer.WithFec(data, _options.FecGroupSize, spread: false);
            sends[i] = (viewer, chunks);
        }
        if (_pacer is { } pacer) pacer.EnqueueFrame(sends);
    }

    /// <summary>Ritmo para o que está indo agora: vídeo, câmera e áudio de cada viewer, com folga para FEC e cabeçalhos.</summary>
    private double PacingRate()
    {
        var viewers = _viewers.Values.Where(IsWatching).ToList();
        var watching = Math.Max(1, viewers.Count);
        var perViewerKbps = (HasVideo ? _target.BitrateKbps : 0) + (HasCameraOverlay ? Volatile.Read(ref _cameraKbps) : 0) + _audioProfile.BitrateKbps * 2;
        var average = watching * perViewerKbps * 1.25 / 1000.0;
        // Alguém pela internet (o servidor, a VPN de fora): envio sem rajadas. Só na rede de casa o quadro sai de uma vez.
        var internet = viewers.Any(v => v.IsServer || !LocalNetworks.IsPrivate(v.MediaEndpoint.Address.IsIPv4MappedToIPv6 ? v.MediaEndpoint.Address.MapToIPv4() : v.MediaEndpoint.Address));
        if (_pacer is { } pacer) pacer.Internet = internet;
        return internet ? SendPacing.InternetRateBytesPerSecond(average, _options.UploadMbps) : SendPacing.RateBytesPerSecond(average, _options.UploadMbps);
    }

    /// <summary>
    /// Fila de envio com ritmo (<see cref="PacedQueue{T}"/>). Os pacotes de vídeo e da câmera saem por aqui; a
    /// retransmissão (NACK) passa na frente de tudo. O áudio vai direto: são pacotes pequenos, a cada 10 ou 20 ms, que
    /// não formam rajada.
    /// </summary>
    private sealed class Pacer : IDisposable
    {
        private const int PacketOverhead = MediaHeader.Size + PacketCipher.TagSize + 28; // + IP/UDP
        private const long MaxQueuedBytes = 48L * 1024 * 1024;

        /// <summary>Teto da fila urgente (retransmissões): 4 MB, uns 3 frames 4K inteiros. Passou, apaga as mais antigas.</summary>
        private const long MaxUrgentBytes = 4L * 1024 * 1024;

        private readonly MediaSender _sender;
        private readonly object _gate = new();
        private readonly AutoResetEvent _work = new(false);
        private readonly PacedQueue<Item> _queue;
        private readonly Thread _thread;
        private volatile bool _stopped;
        private long _lastUrgentLogMs;

        public Pacer(MediaSender sender, double bytesPerSecond)
        {
            _sender = sender;
            _queue = new PacedQueue<Item>(bytesPerSecond, MediaClock.Now);
            _thread = new Thread(Run) { IsBackground = true, Name = "ScreenFlow ritmo de envio", Priority = ThreadPriority.Highest };
            _thread.Start();
        }

        public bool Internet
        {
            set
            {
                lock (_gate)
                {
                    _queue.QueueDelay = value ? SendPacing.InternetQueueDelay : SendPacing.MaxQueueDelay;
                    _queue.Boost = value ? 1.5 : PacedQueue<Item>.UrgentBoost;
                }
            }
        }

        public double BytesPerSecond
        {
            get { lock (_gate) return _queue.BytesPerSecond; }
            set { lock (_gate) _queue.BytesPerSecond = value; }
        }

        /// <summary>O pacote i vai para cada viewer antes do pacote i + 1: ninguém espera o frame inteiro dos outros.</summary>
        public void EnqueueFrame(IReadOnlyList<(RemoteViewer Viewer, List<MediaChunk> Chunks)> sends)
        {
            if (sends.Count == 0) return;
            var longest = sends.Max(s => s.Chunks.Count);
            var items = new List<(Item, int)>(longest * sends.Count);
            for (var i = 0; i < longest; i++)
                foreach (var (viewer, chunks) in sends)
                    if (i < chunks.Count) items.Add((new Item(viewer, chunks[i], false), chunks[i].Payload.Length + PacketOverhead));
            int dropped;
            lock (_gate)
            {
                _queue.EnqueueBurst(items, MediaClock.Now);
                dropped = _queue.TrimTo(MaxQueuedBytes);
            }
            if (dropped > 0) Log.Warn($"Ritmo de envio: {dropped} pacotes antigos descartados (o envio travou).");
            _work.Set();
        }

        public void EnqueueRetransmission(RemoteViewer viewer, IEnumerable<MediaChunk> chunks)
        {
            int dropped;
            lock (_gate)
            {
                var now = MediaClock.Now;
                foreach (var chunk in chunks) _queue.EnqueueUrgent(new Item(viewer, chunk, true), chunk.Payload.Length + PacketOverhead, now);
                dropped = _queue.TrimUrgentTo(MaxUrgentBytes);
            }
            if (dropped > 0 && Environment.TickCount64 - _lastUrgentLogMs > 5000)
            {
                _lastUrgentLogMs = Environment.TickCount64;
                Log.Warn($"Ritmo de envio: {dropped} retransmissões antigas descartadas (fila urgente acima de {MaxUrgentBytes / 1024 / 1024} MB).");
            }
            _work.Set();
        }

        private void Run()
        {
            var batch = new List<Item>(64);
            var failures = 0;
            while (!_stopped)
            {
                try
                {
                    TimeSpan wait;
                    batch.Clear();
                    lock (_gate)
                    {
                        var now = MediaClock.Now;
                        _queue.Take(now, batch);
                        wait = _queue.Wait(now);
                    }

                    foreach (var item in batch)
                    {
                        // Um pacote ruim (viewer que saiu e teve o cifrador descartado, socket fechado) não derruba o
                        // processo nem o envio dos outros: uma exceção aqui numa thread própria encerraria o app.
                        try
                        {
                            var viewer = item.Viewer;
                            if (viewer.State != ViewerState.Streaming) continue;
                            // O servidor (1.4.1) tem um socket próprio, que sai pela rede que chega nele.
                            (viewer.Sender ?? _sender).Send(viewer.Cipher, ref viewer.PacketCounter, item.Chunk, viewer.MediaAddress, item.Retransmit);
                        }
                        catch (Exception exception) when (!_stopped)
                        {
                            if (++failures <= 5 || failures % 1000 == 0) Log.Warn($"Ritmo de envio: pacote descartado ({failures}): {exception.Message}");
                        }
                    }

                    if (wait == Timeout.InfiniteTimeSpan) _work.WaitOne(250);
                    else if (wait.TotalMilliseconds >= 1) _work.WaitOne(wait);
                    else if (wait > TimeSpan.Zero) Thread.Yield();
                }
                catch (ObjectDisposedException) when (_stopped)
                {
                    return;
                }
                catch (Exception exception)
                {
                    // Falha na própria fila: registra, espera um pouco (sem laço apertado) e segue.
                    Log.Error("Falha no ritmo de envio", exception);
                    Thread.Sleep(50);
                }
            }
        }

        public void Dispose()
        {
            _stopped = true;
            _work.Set();
            // Só descarta o evento depois que a thread terminou: ela ainda espera nele.
            if (_thread.Join(TimeSpan.FromSeconds(3))) _work.Dispose();
            else Log.Warn("Ritmo de envio não terminou em 3 s; o evento fica para o coletor.");
        }

        private readonly record struct Item(RemoteViewer Viewer, MediaChunk Chunk, bool Retransmit);
    }
}
