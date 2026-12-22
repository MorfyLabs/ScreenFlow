using System.Net;
using System.Net.Sockets;

namespace ScreenFlow.Core.Network;

/// <summary>
/// (1.6.0) Conexão que se ajusta sozinha: quem transmite atende em todas as redes dele (Radmin, Tailscale, rede local)
/// e anuncia todos os IPs; quem assiste tenta primeiro os da rede que também tem, um pouco depois os outros, e fica
/// com o primeiro que conectar. Ninguém precisa escolher a rede.
/// </summary>
public static class ConnectionCandidates
{
    /// <summary>Quanto esperar antes de tentar o próximo endereço (como o "Happy Eyeballs" dos navegadores).</summary>
    public static readonly TimeSpan DefaultStagger = TimeSpan.FromMilliseconds(300);

    /// <summary>
    /// A ordem de tentativa: o que funcionou da última vez, depois os endereços de uma rede que este PC também tem
    /// ligada (Tailscale com Tailscale, depois Radmin com Radmin, depois a mesma rede local), depois o resto, sem repetir.
    /// </summary>
    public static IReadOnlyList<IPAddress> Order(IEnumerable<IPAddress> hostAddresses, IReadOnlyList<LocalNetworkAddress> local, IPAddress? lastWorked = null)
    {
        var candidates = hostAddresses.Where(a => a.AddressFamily == AddressFamily.InterNetwork && !a.Equals(IPAddress.Any) && !a.Equals(IPAddress.Broadcast))
            .Distinct().ToList();
        var up = local.Where(l => l.IsUp).ToList();
        int Score(IPAddress address)
        {
            if (lastWorked is not null && address.Equals(lastWorked)) return 0;
            if (IPAddress.IsLoopback(address)) return 1;
            var kind = LocalNetworks.Classify(null, null, address);
            // (1.7.3) Tailscale antes do Radmin VPN quando os dois PCs têm os dois.
            if (kind == NetworkKind.Tailscale && up.Any(l => l.Kind == kind)) return 2;
            if (kind == NetworkKind.Radmin && up.Any(l => l.Kind == kind)) return 3;
            if (kind == NetworkKind.Local && up.Any(l => l.Kind == NetworkKind.Local && SameSubnet24(l.Address, address))) return 4;
            if (kind == NetworkKind.Local && up.Any(l => l.Kind == NetworkKind.Local)) return 5;
            return kind == NetworkKind.Other ? 7 : 6;
        }
        // OrderBy é estável: no empate fica a ordem de quem anunciou (o endereço principal dele primeiro).
        return candidates.OrderBy(Score).ToList();
    }

    private static bool SameSubnet24(IPAddress a, IPAddress b)
    {
        var x = a.GetAddressBytes();
        var y = b.GetAddressBytes();
        return x.Length == 4 && y.Length == 4 && x[0] == y[0] && x[1] == y[1] && x[2] == y[2];
    }

    /// <summary>
    /// Tenta conectar em cada endereço, começando o próximo depois de <paramref name="stagger"/> (ou na hora, se o
    /// anterior falhar), e devolve o primeiro que der certo. Os que conectarem depois são fechados. Se nenhum der,
    /// lança o erro do primeiro endereço (o mais provável), para a mensagem continuar fazendo sentido.
    /// </summary>
    public static async Task<(T Connection, IPAddress Address)> RaceAsync<T>(IReadOnlyList<IPAddress> candidates,
        Func<IPAddress, CancellationToken, Task<T>> connect, TimeSpan stagger, CancellationToken token) where T : IDisposable
    {
        if (candidates.Count == 0) throw new SocketException((int)SocketError.HostNotFound);
        if (candidates.Count == 1) return (await connect(candidates[0], token).ConfigureAwait(false), candidates[0]);

        using var race = CancellationTokenSource.CreateLinkedTokenSource(token);
        var running = new List<(Task<T> Task, IPAddress Address)>();
        var errors = new Exception?[candidates.Count];
        var next = 0;
        (T, IPAddress)? winner = null;
        try
        {
            while (winner is null)
            {
                if (next < candidates.Count)
                {
                    var address = candidates[next++];
                    running.Add((StartSafely(connect, address, race.Token), address));
                }
                if (running.Count == 0) break;
                var waits = running.Select(r => (Task)r.Task).ToList();
                Task? timer = null;
                if (next < candidates.Count)
                {
                    timer = Task.Delay(stagger, race.Token);
                    waits.Add(timer);
                }
                var done = await Task.WhenAny(waits).ConfigureAwait(false);
                token.ThrowIfCancellationRequested();
                if (done == timer) continue; // hora de tentar o próximo, sem desistir dos que estão tentando
                var finished = running.First(r => r.Task == done);
                running.Remove(finished);
                if (finished.Task.Status == TaskStatus.RanToCompletion)
                {
                    winner = (finished.Task.Result, finished.Address);
                    break;
                }
                errors[IndexOf(candidates, finished.Address)] = finished.Task.Exception?.GetBaseException() ?? new OperationCanceledException();
                // Este falhou: o próximo começa na hora (o laço não espera o intervalo).
            }
        }
        finally
        {
            race.Cancel();
            // Quem ainda estava tentando: se conectar depois, fecha.
            foreach (var (task, _) in running)
                _ = task.ContinueWith(t => { if (t.Status == TaskStatus.RanToCompletion) t.Result.Dispose(); }, TaskScheduler.Default);
        }
        if (winner is { } result) return result;
        token.ThrowIfCancellationRequested();
        throw errors.FirstOrDefault(e => e is not null and not OperationCanceledException) ?? errors.FirstOrDefault(e => e is not null)
              ?? new SocketException((int)SocketError.HostUnreachable);
    }

    private static int IndexOf(IReadOnlyList<IPAddress> list, IPAddress address)
    {
        for (var i = 0; i < list.Count; i++) if (list[i].Equals(address)) return i;
        return 0;
    }

    private static async Task<T> StartSafely<T>(Func<IPAddress, CancellationToken, Task<T>> connect, IPAddress address, CancellationToken token)
    {
        await Task.Yield();
        return await connect(address, token).ConfigureAwait(false);
    }
}
