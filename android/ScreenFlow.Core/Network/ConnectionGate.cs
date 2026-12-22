using System.Net;

namespace ScreenFlow.Core.Network;

/// <summary>
/// (Segurança) Limita as conexões TCP que ainda não se autenticaram: no máximo <see cref="MaxTotal"/> handshakes ao mesmo
/// tempo e <see cref="MaxPerAddress"/> do mesmo IP (como o <c>FileTransferServer</c> faz com os downloads). Sem isso,
/// qualquer um que alcança a porta abria conexões sem fim, cada uma com uma tarefa e um temporizador, antes de provar
/// qualquer coisa. Quem passa ganha um <see cref="Lease"/>, devolvido quando o handshake termina (deu certo ou não).
/// </summary>
public sealed class ConnectionGate(int maxTotal = ConnectionGate.DefaultMaxTotal, int maxPerAddress = ConnectionGate.DefaultMaxPerAddress)
{
    public const int DefaultMaxTotal = 32;
    public const int DefaultMaxPerAddress = 4;

    private readonly object _gate = new();
    private readonly Dictionary<IPAddress, int> _perAddress = [];
    private int _active;

    public int MaxTotal { get; } = maxTotal > 0 ? maxTotal : throw new ArgumentOutOfRangeException(nameof(maxTotal));
    public int MaxPerAddress { get; } = maxPerAddress > 0 ? maxPerAddress : throw new ArgumentOutOfRangeException(nameof(maxPerAddress));

    /// <summary>Quantos handshakes estão em andamento agora.</summary>
    public int Active
    {
        get { lock (_gate) return _active; }
    }

    /// <summary>Quantos handshakes deste IP estão em andamento.</summary>
    public int ActiveFrom(IPAddress address)
    {
        lock (_gate) return _perAddress.GetValueOrDefault(Normalize(address));
    }

    /// <summary>Entra, se couber. Null: já tem handshakes demais (no total ou deste IP); a conexão deve ser fechada.</summary>
    public Lease? TryEnter(IPAddress address)
    {
        address = Normalize(address);
        lock (_gate)
        {
            if (_active >= MaxTotal) return null;
            var count = _perAddress.GetValueOrDefault(address);
            if (count >= MaxPerAddress) return null;
            _perAddress[address] = count + 1;
            _active++;
        }
        return new Lease(this, address);
    }

    private void Leave(IPAddress address)
    {
        lock (_gate)
        {
            _active--;
            if (_perAddress.TryGetValue(address, out var count) && count > 1) _perAddress[address] = count - 1;
            else _perAddress.Remove(address);
        }
    }

    private static IPAddress Normalize(IPAddress address) => address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;

    /// <summary>A vaga de um handshake. Devolver duas vezes não faz nada.</summary>
    public sealed class Lease : IDisposable
    {
        private ConnectionGate? _owner;
        private readonly IPAddress _address;

        internal Lease(ConnectionGate owner, IPAddress address)
        {
            _owner = owner;
            _address = address;
        }

        public void Dispose() => Interlocked.Exchange(ref _owner, null)?.Leave(_address);
    }
}

/// <summary>
/// (Segurança) Quem errou a senha ou o PIN: depois de <c>maxFailures</c> erros dentro de <c>window</c>, o endereço espera o
/// fim da janela. Guarda no máximo <c>capacity</c> endereços (os vencidos saem primeiro, depois os mais antigos): antes o
/// dicionário crescia com cada IP que errava uma vez.
/// </summary>
public sealed class FailureThrottle(int maxFailures = 5, TimeSpan? window = null, int capacity = FailureThrottle.DefaultCapacity)
{
    public const int DefaultCapacity = 1024;
    private readonly TimeSpan _window = window ?? TimeSpan.FromMinutes(1);
    private readonly object _gate = new();
    private readonly Dictionary<string, (DateTimeOffset Start, int Count)> _failures = new(StringComparer.Ordinal);

    /// <summary>Quantos endereços estão guardados.</summary>
    public int Count
    {
        get { lock (_gate) return _failures.Count; }
    }

    public bool IsThrottled(string key, DateTimeOffset now)
    {
        lock (_gate) return _failures.TryGetValue(key, out var f) && f.Count >= maxFailures && now - f.Start < _window;
    }

    public void RegisterFailure(string key, DateTimeOffset now)
    {
        lock (_gate)
        {
            if (_failures.TryGetValue(key, out var f) && now - f.Start <= _window) _failures[key] = (f.Start, f.Count + 1);
            else
            {
                if (!_failures.ContainsKey(key) && _failures.Count >= capacity) MakeRoom(now);
                _failures[key] = (now, 1);
            }
        }
    }

    /// <summary>Acertou: o endereço sai da lista.</summary>
    public void Reset(string key)
    {
        lock (_gate) _failures.Remove(key);
    }

    private void MakeRoom(DateTimeOffset now)
    {
        foreach (var stale in _failures.Where(p => now - p.Value.Start > _window).Select(p => p.Key).ToList()) _failures.Remove(stale);
        if (_failures.Count < capacity) return;
        // Ainda cheio (muitos endereços errando ao mesmo tempo): sai o mais antigo. Quem está bloqueado agora fica por último.
        var oldest = _failures.OrderBy(p => p.Value.Count >= maxFailures ? 1 : 0).ThenBy(p => p.Value.Start).Take(_failures.Count - capacity + 1).Select(p => p.Key).ToList();
        foreach (var key in oldest) _failures.Remove(key);
    }
}
