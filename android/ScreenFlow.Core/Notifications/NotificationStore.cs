using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Core.Notifications;

/// <summary>
/// (1.8.0) O histórico da central num arquivo cifrado (<see cref="EncryptedHistory{T}"/>: AES-256-GCM, chave
/// <c>NotificationHistoryKey</c> das configurações). Cada gravação troca o arquivo inteiro de uma vez (arquivo temporário
/// e troca), então um corte no meio não deixa metade. Arquivo corrompido, de outra chave ou cortado nunca derruba: o
/// que não abre é ignorado.
/// </summary>
public sealed class NotificationStore
{
    public const string FileName = "notificacoes.history";
    private readonly EncryptedHistory<NotificationRecord> _history;

    public NotificationStore(string path, byte[] key)
    {
        _history = new EncryptedHistory<NotificationRecord>(path, key, keep: NotificationCenter.DefaultMaxEntries);
    }

    public string FilePath => _history.FilePath;

    /// <summary>O que estava guardado (sem os avisos que só valem para o momento: versão nova, firewall).</summary>
    public List<NotificationRecord> Load()
    {
        try
        {
            return _history.Load(NotificationCenter.DefaultMaxEntries).Where(n => NotificationRecord.IsPersistentKind(n.Kind)).ToList();
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            Log.Warn($"As notificações guardadas não abriram: {exception.Message}");
            return [];
        }
    }

    /// <summary>Grava o estado atual (do mais antigo para o mais novo). Falha de disco vira registro no log.</summary>
    public void Save(IReadOnlyList<NotificationRecord> snapshot)
    {
        try
        {
            _history.ReplaceAll(snapshot.Where(n => NotificationRecord.IsPersistentKind(n.Kind)).Reverse());
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            Log.Warn($"As notificações não foram guardadas: {exception.Message}");
        }
    }

    public void Delete() => _history.Delete();
}

/// <summary>
/// Liga a central ao arquivo: carrega ao abrir e grava (no máximo uma vez por intervalo) quando algo muda. Chame
/// <see cref="Flush"/> ao sair.
/// </summary>
public sealed class NotificationPersistence : IDisposable
{
    private readonly NotificationCenter _center;
    private readonly NotificationStore _store;
    private readonly Timer _timer;
    private readonly TimeSpan _delay;
    private int _dirty;
    private bool _disposed;

    public NotificationPersistence(NotificationCenter center, NotificationStore store, TimeSpan? delay = null)
    {
        _center = center;
        _store = store;
        _delay = delay ?? TimeSpan.FromSeconds(1.5);
        _timer = new Timer(_ => Flush(), null, Timeout.Infinite, Timeout.Infinite);
        _center.Load(_store.Load());
        _center.Changed += OnChanged;
    }

    private void OnChanged()
    {
        if (_disposed) return;
        Interlocked.Exchange(ref _dirty, 1);
        try { _timer.Change(_delay, Timeout.InfiniteTimeSpan); }
        catch (ObjectDisposedException) { }
    }

    /// <summary>Grava agora, se algo mudou desde a última gravação.</summary>
    public void Flush()
    {
        if (Interlocked.Exchange(ref _dirty, 0) == 0) return;
        _store.Save(_center.Snapshot());
    }

    public void Dispose()
    {
        if (_disposed) return;
        _center.Changed -= OnChanged;
        Flush();
        _disposed = true;
        _timer.Dispose();
    }
}
