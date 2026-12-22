using System.Net;
using System.Net.Sockets;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Files;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Mobile;

/// <summary>Um arquivo do chat: como está o download (de quem recebeu) ou quem está baixando (de quem mandou).</summary>
public sealed class FileItem(ChatFile file, Guid author, bool mine)
{
    public ChatFile File => file;
    public Guid Author => author;
    public bool Mine => mine;
    public FileDownload? Download { get; internal set; }
    public string? Path { get; internal set; }
    public string? UploadText { get; internal set; }
    public bool Stopped { get; internal set; }
    public FileDownloadState? State => Download?.State ?? (Path is not null && !mine ? FileDownloadState.Completed : null);
    public double Progress => Download is { } d && file.Size > 0 ? Math.Clamp(d.Received / (double)file.Size, 0, 1) : 0;

    public string StateText => mine
        ? Stopped ? "Você parou de compartilhar." : UploadText ?? "Fica neste celular: dá para baixar enquanto o ScreenFlow estiver aberto."
        : State switch
        {
            null or FileDownloadState.Canceled => file.SizeText,
            FileDownloadState.Waiting => "Na fila",
            FileDownloadState.Connecting => "Conectando…",
            FileDownloadState.Downloading => $"{Progress:P0} · {FileNames.SpeedText(Download!.BytesPerSecond)}",
            FileDownloadState.Verifying => "Conferindo (SHA-256)…",
            FileDownloadState.Completed => $"{file.SizeText} · conferido",
            FileDownloadState.Paused => $"Pausado em {Progress:P0}",
            _ => Download?.Error ?? "O download parou.",
        };
}

/// <summary>
/// Os arquivos do chat: compartilha direto deste celular (TCP 47803, cifrado) e baixa dos outros, continuando de onde parou e
/// conferindo o SHA-256 antes de liberar. Nada é aberto sozinho.
/// </summary>
public sealed class FileCenter : IDisposable
{
    private const int Parallel = 2;
    private readonly AppCore _app;
    private readonly byte[] _key;
    private readonly FileShareRegistry _shares;
    private readonly FileReceipts _receipts;
    private readonly Dictionary<string, FileItem> _items = [];
    private readonly Dictionary<string, FileDownload> _downloads = [];
    private readonly Dictionary<(string, IPAddress), FileUploadProgress> _uploads = [];
    private readonly Dictionary<string, int> _uploaded = [];
    private FileTransferServer? _server;

    internal FileCenter(AppCore app)
    {
        _app = app;
        _key = app.Settings.Secrets.Files!;
        Directory.CreateDirectory(States);
        Directory.CreateDirectory(Downloads);
        Directory.CreateDirectory(Outgoing);
        _shares = new FileShareRegistry(Path.Combine(app.Folder("arquivos"), "mandados.dat"), _key);
        _receipts = new FileReceipts(Path.Combine(app.Folder("arquivos"), "baixados.dat"), _key);
        foreach (var state in Directory.EnumerateFiles(States, "*.state"))
            if (FileDownload.Restore(state, _key) is { } download) { _downloads[download.File.Share] = download; Watch(download); }
    }

    private string States => Path.Combine(_app.Folder("arquivos"), "baixando");
    private string Downloads => Path.Combine(_app.Folder("arquivos"), "recebidos");

    /// <summary>Onde o app copia o que vai mandar (o arquivo escolhido no Android só dá acesso temporário).</summary>
    public string Outgoing => Path.Combine(_app.Folder("arquivos"), "enviados");
    public string? Problem { get; private set; }
    public event Action<FileItem>? Finished;

    internal void Start()
    {
        if (_server is not null) return;
        _server = new FileTransferServer(_shares);
        _server.Progress += progress => _app.Post(() => OnUpload(progress));
        try { _server.Start(_app.Settings.FilePort); Problem = null; }
        catch (SocketException exception)
        {
            Problem = $"A porta {_app.Settings.FilePort} dos arquivos está ocupada: ninguém consegue baixar o que você manda.";
            Log.Warn($"{Problem} ({exception.Message})");
            _server.Dispose();
            _server = null;
        }
    }

    /// <summary>Prepara um arquivo que já está na pasta <see cref="Outgoing"/>: confere o tamanho, calcula o SHA-256 e compartilha.</summary>
    public async Task<(ChatFile? File, string? Problem)> ShareAsync(string path, string name, ChatFileKind kind, Guid? peer, IProgress<double>? progress = null, CancellationToken token = default)
    {
        if (_server is null) return (null, Problem ?? "Os arquivos não estão funcionando agora.");
        var info = new FileInfo(path);
        if (!info.Exists || info.Length == 0) return (null, "O arquivo está vazio.");
        if (info.Length > FileTransferProtocol.MaxFileBytes) return (null, "O arquivo passa de 4 GB, o limite do chat.");
        var hash = await FileHasher.HashAsync(path, progress, token);
        var entry = _shares.Add(path, hash, info.Length, info.LastWriteTimeUtc, peer, name);
        var addresses = LocalNetworks.List().Where(a => a.IsUp && a.Kind != NetworkKind.Other).Select(a => a.Address.ToString()).Distinct().Take(ChatFile.MaxAddresses);
        var file = entry.ToChatFile(_server.Port, kind, 0, addresses);
        _items[file.Share] = new FileItem(file, _app.Self, true) { Path = path };
        return (file, null);
    }

    public FileItem Item(ChatFile file, Guid author)
    {
        if (_items.TryGetValue(file.Share, out var known)) return known;
        var item = new FileItem(file, author, author == _app.Self);
        if (item.Mine) { if (_shares.Find(file.Share) is null) item.Stopped = true; }
        else if (_downloads.TryGetValue(file.Share, out var download)) item.Download = download;
        else if (_receipts.Find(file.Share) is { } receipt && File.Exists(receipt.Path)) item.Path = receipt.Path;
        return _items[file.Share] = item;
    }

    public string? Download(FileItem item)
    {
        if (item.Mine || item.Download is { IsRunning: true } || item.Path is not null) return null;
        if (item.Download is { State: FileDownloadState.Paused or FileDownloadState.Failed } old) { Run(old, item.Author); return null; }
        var free = new DriveInfo(Downloads).AvailableFreeSpace;
        if (free < item.File.Size + 50L * 1024 * 1024) return $"Falta espaço no celular: o arquivo tem {item.File.SizeText}.";
        // O nome vem de outra pessoa: FileNames.Clean tira caminhos; o prefixo evita trocar um arquivo pelo outro.
        var destination = Path.Combine(Downloads, item.File.Share[..8] + "-" + FileNames.Clean(item.File.Name));
        var download = new FileDownload(item.File, destination, States, _key);
        _downloads[item.File.Share] = download;
        item.Download = download;
        Watch(download);
        Run(download, item.Author);
        return null;
    }

    public void Pause(FileItem item) => item.Download?.Pause();
    public void Cancel(FileItem item) { item.Download?.Cancel(); _downloads.Remove(item.File.Share); item.Download = null; _app.Raise(Topic.Files); }
    public void StopSharing(FileItem item) { if (item.Mine && _shares.Remove(item.File.Share)) { item.Stopped = true; TryDelete(item.Path); _app.Raise(Topic.Files); } }

    private void Watch(FileDownload download) => download.Changed += changed => _app.Post(() => OnChanged(changed));

    private void Run(FileDownload download, Guid author)
    {
        if (_downloads.Values.Count(d => d.IsRunning) >= Parallel) { download.Queue(); _app.Raise(Topic.Files); return; }
        _ = download.StartAsync(() => _app.AddressesOf(author).Concat(download.File.AddressList).Distinct().Select(a => new IPEndPoint(a, download.File.Port)).ToList());
        _app.Raise(Topic.Files);
    }

    private void OnChanged(FileDownload download)
    {
        var item = _items.GetValueOrDefault(download.File.Share);
        if (download.State == FileDownloadState.Completed)
        {
            _receipts.Add(download.File.Share, download.Destination, DateTimeOffset.UtcNow);
            _downloads.Remove(download.File.Share);
            if (item is not null)
            {
                item.Path = download.Destination;
                item.Download = null;
                _app.Notices.FileReceived(item);
                Finished?.Invoke(item);
            }
        }
        if (download.State is FileDownloadState.Completed or FileDownloadState.Failed or FileDownloadState.Paused or FileDownloadState.Canceled
            && _downloads.Values.FirstOrDefault(d => d.State == FileDownloadState.Waiting && d != download) is { } next)
            Run(next, _items.GetValueOrDefault(next.File.Share)?.Author ?? Guid.Empty);
        _app.Raise(Topic.Files);
    }

    private void OnUpload(FileUploadProgress progress)
    {
        var key = (progress.Share, progress.Remote);
        if (progress.Finished || progress.Failed)
        {
            _uploads.Remove(key);
            if (progress.Finished) _uploaded[progress.Share] = _uploaded.GetValueOrDefault(progress.Share) + 1;
        }
        else _uploads[key] = progress;
        if (!_items.TryGetValue(progress.Share, out var item)) return;
        var active = _uploads.Values.Where(u => u.Share == progress.Share).ToList();
        item.UploadText = active.Count switch
        {
            0 => _uploaded.GetValueOrDefault(progress.Share) is > 0 and var n ? n == 1 ? "Baixado 1 vez deste celular." : $"Baixado {n} vezes deste celular." : null,
            1 => $"{_app.Rooms.Select(r => r.Room?.NameAt(active[0].Remote)).FirstOrDefault(x => x is not null) ?? active[0].Remote.ToString()} está baixando · {(active[0].Total == 0 ? 0 : active[0].Sent / (double)active[0].Total):P0}",
            _ => $"{active.Count} pessoas baixando agora",
        };
        _app.Raise(Topic.Files);
    }

    private static void TryDelete(string? path) { try { if (path is not null) File.Delete(path); } catch (IOException) { } }

    public void Dispose()
    {
        foreach (var download in _downloads.Values) download.Pause();
        _server?.Dispose();
    }
}
