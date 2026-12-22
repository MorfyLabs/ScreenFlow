using System.Buffers.Binary;
using System.Diagnostics;
using System.Net;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

/// <summary>O resultado de uma medição de caminho: o caminho real (direto/relay), latência, variação, perda e vazão.</summary>
public sealed record PathBenchResult(
    PathKind Path,
    int Sent,
    int Received,
    double LossPercent,
    double? RttMinMs,
    double? RttP50Ms,
    double? RttP95Ms,
    double? RttMaxMs,
    double? JitterMs,
    double? ThroughputMbps,
    int BulkBytes)
{
    public string Describe() =>
        $"caminho: {NetworkTexts.Path(Path)}\n" +
        $"pacotes: {Received}/{Sent} (perda {LossPercent:0.##}%)\n" +
        (RttP50Ms is null ? "latência: sem resposta\n" : $"latência (ida e volta): mín {RttMinMs:0.##} ms, mediana {RttP50Ms:0.##} ms, p95 {RttP95Ms:0.##} ms, máx {RttMaxMs:0.##} ms\n") +
        (JitterMs is null ? "" : $"variação (jitter): {JitterMs:0.##} ms\n") +
        (ThroughputMbps is null ? "vazão: não medida\n" : $"vazão (ida e volta, {BulkBytes / 1024} KiB): {ThroughputMbps:0.##} Mbit/s\n");
}

/// <summary>
/// Mede o caminho que o ICE escolheu, pelo mesmo socket do túnel. O lado "eco" só responde a pares que o ICE negociou
/// (<see cref="IceTransport.HasRoute"/>) e com o mesmo tamanho do pedido: não serve de amplificador para terceiros. Os pacotes do
/// teste não carregam nada do usuário. É uma ferramenta de medição, não parte do túnel: roda fora do serviço.
/// </summary>
public static class PathBench
{
    private static readonly byte[] Magic = "SFB1"u8.ToArray();
    private const byte Probe = 1, Echo = 2, Bulk = 3, BulkEcho = 4;
    private const int Header = 4 + 1 + 4 + 8;
    public const int MaxPacket = 1200;

    public static bool IsBench(ReadOnlySpan<byte> data) => data.Length >= Header && data[..4].SequenceEqual(Magic);

    /// <summary>Responde às medições que chegarem até cancelar. Ignora quem não é par negociado e qualquer coisa que não seja do teste.</summary>
    public static async Task EchoAsync(IceTransport mux, CancellationToken cancellation)
    {
        var buffer = new byte[2048];
        while (!cancellation.IsCancellationRequested)
        {
            int length;
            IPEndPoint from;
            try { (length, from) = await mux.ReceiveAsync(buffer, cancellation).ConfigureAwait(false); }
            catch (OperationCanceledException) { return; }
            if (length > MaxPacket || !IsBench(buffer.AsSpan(0, length)) || !mux.HasRoute(from)) continue;
            var kind = buffer[4];
            if (kind is not (Probe or Bulk)) continue;
            buffer[4] = kind == Probe ? Echo : BulkEcho;
            mux.Send(buffer.AsSpan(0, length), from);
        }
    }

    /// <summary>
    /// Mede: <paramref name="count"/> sondas espaçadas de <paramref name="interval"/> (latência, jitter, perda) e depois uma rajada de
    /// <paramref name="bulkBytes"/> em pacotes de 1200 bytes, em janelas, para a vazão de ida e volta. bulkBytes 0 pula a vazão.
    /// </summary>
    public static async Task<PathBenchResult> RunAsync(IceTransport mux, IPEndPoint remote, int count, TimeSpan interval, int bulkBytes, CancellationToken cancellation)
    {
        count = Math.Clamp(count, 1, 10_000);
        bulkBytes = Math.Clamp(bulkBytes, 0, 64 * 1024 * 1024);
        var clock = Stopwatch.StartNew();
        var rtts = new double?[count];
        var bulkReceived = 0;
        var bulkDone = new TaskCompletionSource();
        var bulkExpected = (bulkBytes + MaxPacket - 1) / MaxPacket;
        using var stop = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        var lastBulk = TimeSpan.Zero;

        var receiver = Task.Run(async () =>
        {
            var buffer = new byte[2048];
            while (!stop.IsCancellationRequested)
            {
                int length;
                IPEndPoint from;
                try { (length, from) = await mux.ReceiveAsync(buffer, stop.Token).ConfigureAwait(false); }
                catch (OperationCanceledException) { return; }
                if (!IsBench(buffer.AsSpan(0, length)) || !from.Equals(remote)) continue;
                var seq = BinaryPrimitives.ReadInt32BigEndian(buffer.AsSpan(5));
                var sent = BinaryPrimitives.ReadInt64BigEndian(buffer.AsSpan(9));
                if (buffer[4] == Echo && seq >= 0 && seq < count && rtts[seq] is null)
                    rtts[seq] = (clock.ElapsedTicks - sent) * 1000.0 / Stopwatch.Frequency;
                else if (buffer[4] == BulkEcho && Interlocked.Increment(ref bulkReceived) >= bulkExpected)
                {
                    lastBulk = clock.Elapsed;
                    bulkDone.TrySetResult();
                }
                else if (buffer[4] == BulkEcho) lastBulk = clock.Elapsed;
            }
        }, CancellationToken.None);

        var packet = new byte[64];
        for (var i = 0; i < count; i++)
        {
            Fill(packet, Probe, i, clock.ElapsedTicks);
            mux.Send(packet, remote);
            await Task.Delay(interval, cancellation).ConfigureAwait(false);
        }
        await Task.Delay(TimeSpan.FromSeconds(1), cancellation).ConfigureAwait(false); // as últimas respostas

        double? mbps = null;
        if (bulkBytes > 0)
        {
            var bulk = new byte[MaxPacket];
            var start = clock.Elapsed;
            for (var i = 0; i < bulkExpected; i++)
            {
                Fill(bulk, Bulk, i, clock.ElapsedTicks);
                mux.Send(bulk, remote);
                // Janela simples: no máximo 64 pacotes adiante do que já voltou, para não medir só o buffer do sistema.
                for (var spin = 0; i - Volatile.Read(ref bulkReceived) > 64 && spin < 200; spin++) await Task.Delay(1, cancellation).ConfigureAwait(false);
            }
            await Task.WhenAny(bulkDone.Task, Task.Delay(TimeSpan.FromSeconds(3), cancellation)).ConfigureAwait(false);
            var got = Volatile.Read(ref bulkReceived);
            var seconds = (lastBulk - start).TotalSeconds;
            if (got > 0 && seconds > 0) mbps = got * (double)MaxPacket * 8 / seconds / 1_000_000;
        }
        stop.Cancel();
        await receiver.ConfigureAwait(false);
        return Summarize(mux.Classify(remote), rtts, mbps, bulkBytes);
    }

    internal static PathBenchResult Summarize(PathKind path, IReadOnlyList<double?> rtts, double? mbps, int bulkBytes)
    {
        var got = rtts.Where(r => r is not null).Select(r => r!.Value).ToList();
        var loss = rtts.Count == 0 ? 0 : (rtts.Count - got.Count) * 100.0 / rtts.Count;
        if (got.Count == 0) return new PathBenchResult(path, rtts.Count, 0, loss, null, null, null, null, null, mbps, bulkBytes);
        var sorted = got.Order().ToList();
        // Jitter como no RFC 3550: média da diferença entre amostras consecutivas (na ordem em que foram enviadas).
        double? jitter = got.Count < 2 ? null : got.Zip(got.Skip(1), (a, b) => Math.Abs(b - a)).Average();
        return new PathBenchResult(path, rtts.Count, got.Count, loss, sorted[0], Percentile(sorted, 0.5), Percentile(sorted, 0.95), sorted[^1], jitter, mbps, bulkBytes);
    }

    private static double Percentile(List<double> sorted, double p) => sorted[Math.Clamp((int)Math.Ceiling(p * sorted.Count) - 1, 0, sorted.Count - 1)];

    private static void Fill(byte[] packet, byte kind, int seq, long ticks)
    {
        Magic.CopyTo(packet, 0);
        packet[4] = kind;
        BinaryPrimitives.WriteInt32BigEndian(packet.AsSpan(5), seq);
        BinaryPrimitives.WriteInt64BigEndian(packet.AsSpan(9), ticks);
    }
}
