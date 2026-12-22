using System.Globalization;
using System.IO.Compression;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.Media;

/// <summary>(1.5.0) Os limites das figurinhas (os das Configurações ficam entre o mínimo e o máximo daqui).</summary>
public static class StickerLimits
{
    public const int DefaultMaxKb = 1024;
    public const int MinKb = 128;
    /// <summary>Com folga para caber como anexo da sala (2 MB, cifrado no privado).</summary>
    public const int MaxKb = 1900;
    public const int DefaultMaxSeconds = 6;
    public const int MinSeconds = 1;
    public const int MaxSeconds = 10;
    public const int DefaultMaxAudioSeconds = 15;
    public const int MinAudioSeconds = 1;
    public const int MaxAudioSeconds = 30;
    public const int MaxStickersPerPack = 120;
    public const int MaxPacks = 100;
    public const int MaxRecents = 32;
    public const int MaxFavorites = 500;
    public const int MaxTags = 8;
    public const int MaxTagLength = 24;
    public const int MaxPackNameLength = 40;
}

/// <summary>Uma figurinha guardada neste PC (o arquivo fica em "figurinhas/stickers/&lt;id&gt;.sfst").</summary>
public sealed class StickerInfo
{
    /// <summary>O começo do SHA-256 do arquivo (o mesmo id do anexo da sala: quem já tem não baixa de novo).</summary>
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public string[] Tags { get; set; } = [];
    public int Size { get; set; }
    public int Width { get; set; }
    public int Height { get; set; }
    public bool Animated { get; set; }
    public int AudioMs { get; set; }

    /// <summary>Criada neste PC (as suas dá para apagar de vez).</summary>
    public bool Mine { get; set; }
    public DateTimeOffset Added { get; set; }

    [JsonIgnore]
    public bool HasAudio => AudioMs > 0;

    [JsonIgnore]
    public string Description => Sticker.Describe(Animated, AudioMs);

    public StickerInfo Copy() => (StickerInfo)MemberwiseClone();
}

/// <summary>Um pacote (coleção) de figurinhas.</summary>
public sealed class StickerPack
{
    public Guid Id { get; set; }
    public string Name { get; set; } = string.Empty;

    /// <summary>A figurinha da capa (null: a primeira).</summary>
    public string? Cover { get; set; }
    public DateTimeOffset Created { get; set; }

    /// <summary>Quem criou o pacote (o nome de quando criou) e o id da pessoa (vazio se não souber).</summary>
    public string Creator { get; set; } = string.Empty;
    public Guid CreatorId { get; set; }

    /// <summary>Veio de um arquivo de pacote (de outra pessoa ou de outro PC).</summary>
    public bool Imported { get; set; }
    public List<string> Stickers { get; set; } = [];

    [JsonIgnore]
    public string? CoverId => Cover is { } cover && Stickers.Contains(cover) ? cover : Stickers.FirstOrDefault();

    public StickerPack Copy()
    {
        var copy = (StickerPack)MemberwiseClone();
        copy.Stickers = [.. Stickers];
        return copy;
    }
}

/// <summary>O que aconteceu ao importar um pacote.</summary>
public sealed record StickerImportResult(StickerPack Pack, int Added, int AlreadyHad, int Skipped, bool Merged);

/// <summary>
/// (1.5.0) As figurinhas deste PC: os pacotes, as favoritas e as recentes. Cada figurinha fica num arquivo com o id dela
/// (o SHA-256), conferido toda vez que é lido; a lista fica em "biblioteca.json" (gravada de uma vez, sem deixar arquivo
/// pela metade). Uma figurinha que não está em pacote nenhum, nem nas favoritas nem nas recentes, é apagada. Seguro entre
/// threads.
/// </summary>
public sealed class StickerLibrary
{
    public const string FileExtension = ".sfst";
    public const string PackExtension = ".sfpack";
    private const string IndexName = "biblioteca.json";
    private const int IndexVersion = 1;

    private static readonly JsonSerializerOptions Json = new()
    {
        WriteIndented = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
    };

    private readonly object _gate = new();
    private readonly string _stickers;
    private readonly string _index;
    private readonly Func<DateTimeOffset> _now;
    private Index _data = new();

    /// <param name="folder">A pasta das figurinhas (fica criada).</param>
    public StickerLibrary(string folder, Func<DateTimeOffset>? now = null)
    {
        Folder = folder;
        _stickers = Path.Combine(folder, "stickers");
        _index = Path.Combine(folder, IndexName);
        _now = now ?? (() => DateTimeOffset.Now);
        Directory.CreateDirectory(_stickers);
        Load();
    }

    public string Folder { get; }

    /// <summary>Alguma coisa mudou (pode vir de qualquer thread).</summary>
    public event Action? Changed;

    public IReadOnlyList<StickerPack> Packs
    {
        get { lock (_gate) return _data.Packs.Select(p => p.Copy()).ToArray(); }
    }

    public StickerPack? FindPack(Guid id)
    {
        lock (_gate) return _data.Packs.FirstOrDefault(p => p.Id == id)?.Copy();
    }

    public StickerInfo? Find(string id)
    {
        lock (_gate) return Info(id)?.Copy();
    }

    public bool Has(string id)
    {
        lock (_gate) return Info(id) is not null && File.Exists(PathOf(id));
    }

    public IReadOnlyList<StickerInfo> InPack(Guid packId)
    {
        lock (_gate) return _data.Packs.FirstOrDefault(p => p.Id == packId) is { } pack ? Infos(pack.Stickers) : [];
    }

    public IReadOnlyList<StickerInfo> Favorites
    {
        get { lock (_gate) return Infos(_data.Favorites); }
    }

    public IReadOnlyList<StickerInfo> Recents
    {
        get { lock (_gate) return Infos(_data.Recents); }
    }

    public bool IsFavorite(string id)
    {
        lock (_gate) return _data.Favorites.Contains(id);
    }

    /// <summary>As figurinhas cujo nome, etiquetas ou pacote têm todas as palavras procuradas (sem ligar para acentos).</summary>
    public IReadOnlyList<StickerInfo> Search(string? query)
    {
        var words = Fold(query).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        if (words.Length == 0) return [];
        lock (_gate)
        {
            var result = new List<StickerInfo>();
            foreach (var info in _data.Stickers)
            {
                var packs = string.Join(' ', _data.Packs.Where(p => p.Stickers.Contains(info.Id)).Select(p => p.Name));
                var text = Fold($"{info.Name} {string.Join(' ', info.Tags)} {packs}");
                if (words.All(w => text.Contains(w, StringComparison.Ordinal))) result.Add(info.Copy());
            }
            return result;
        }
    }

    /// <summary>O arquivo da figurinha, conferido pelo SHA-256 (null se não tiver ou se o arquivo mudou).</summary>
    public byte[]? Read(string id)
    {
        if (!RoomBlob.IsValidId(id)) return null;
        try
        {
            var file = new FileInfo(PathOf(id));
            if (!file.Exists || file.Length is 0 or > Sticker.MaxBytes) return null;
            var data = File.ReadAllBytes(file.FullName);
            return RoomBlob.IdOf(data) == id ? data : null;
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException) { return null; }
    }

    /// <summary>
    /// Guarda uma figurinha (conferida) e, com <paramref name="packId"/>, põe no pacote. Se já tiver, só atualiza o nome
    /// quando ele estiver vazio. Null se o arquivo não for uma figurinha válida ou o pacote estiver cheio.
    /// </summary>
    public StickerInfo? Add(byte[] data, string? name, IEnumerable<string>? tags = null, Guid? packId = null, bool mine = false)
    {
        if (Sticker.TryRead(data) is not { } sticker) return null;
        var id = RoomBlob.IdOf(data);
        StickerInfo info;
        lock (_gate)
        {
            var pack = packId is { } wanted ? _data.Packs.FirstOrDefault(p => p.Id == wanted) : null;
            if (packId is not null && (pack is null || (!pack.Stickers.Contains(id) && pack.Stickers.Count >= StickerLimits.MaxStickersPerPack))) return null;
            if (!WriteSticker(id, data)) return null;
            info = Info(id) ?? AddInfo(new StickerInfo { Id = id, Added = _now() });
            info.Size = data.Length;
            info.Width = sticker.Width;
            info.Height = sticker.Height;
            info.Animated = sticker.IsAnimated;
            info.AudioMs = sticker.AudioMs;
            info.Mine |= mine;
            var clean = ChatStickers.CleanName(name);
            if (clean.Length > 0 && (info.Name.Length == 0 || mine)) info.Name = clean;
            if (tags is not null) info.Tags = CleanTags(tags);
            if (pack is not null && !pack.Stickers.Contains(id)) pack.Stickers.Add(id);
            Save();
            info = info.Copy();
        }
        Changed?.Invoke();
        return info;
    }

    public StickerPack? CreatePack(string? name, string creator, Guid creatorId)
    {
        StickerPack pack;
        lock (_gate)
        {
            if (_data.Packs.Count >= StickerLimits.MaxPacks) return null;
            pack = new StickerPack
            {
                Id = Guid.NewGuid(),
                Name = CleanPackName(name) is { Length: > 0 } clean ? clean : "Minhas figurinhas",
                Created = _now(),
                Creator = RoomPacket.CleanName(creator),
                CreatorId = creatorId,
            };
            _data.Packs.Add(pack);
            Save();
            pack = pack.Copy();
        }
        Changed?.Invoke();
        return pack;
    }

    public bool RenamePack(Guid packId, string? name) => Change(() =>
    {
        if (_data.Packs.FirstOrDefault(p => p.Id == packId) is not { } pack || CleanPackName(name) is not { Length: > 0 } clean) return false;
        pack.Name = clean;
        return true;
    });

    /// <summary>Apaga o pacote (as figurinhas dele que não estão em outro lugar somem também).</summary>
    public bool DeletePack(Guid packId) => Change(() => _data.Packs.RemoveAll(p => p.Id == packId) > 0);

    public bool AddToPack(Guid packId, string stickerId) => Change(() =>
    {
        if (_data.Packs.FirstOrDefault(p => p.Id == packId) is not { } pack || Info(stickerId) is null || pack.Stickers.Contains(stickerId)
            || pack.Stickers.Count >= StickerLimits.MaxStickersPerPack)
            return false;
        pack.Stickers.Add(stickerId);
        return true;
    });

    public bool RemoveFromPack(Guid packId, string stickerId) => Change(() =>
        _data.Packs.FirstOrDefault(p => p.Id == packId) is { } pack && pack.Stickers.Remove(stickerId));

    /// <summary>Muda a figurinha de lugar dentro do pacote (para organizar).</summary>
    public bool Move(Guid packId, string stickerId, int index) => Change(() =>
    {
        if (_data.Packs.FirstOrDefault(p => p.Id == packId) is not { } pack || pack.Stickers.IndexOf(stickerId) is not (>= 0 and var from)) return false;
        var to = Math.Clamp(index, 0, pack.Stickers.Count - 1);
        if (from == to) return false;
        pack.Stickers.RemoveAt(from);
        pack.Stickers.Insert(to, stickerId);
        return true;
    });

    /// <summary>Muda o pacote de lugar na lista.</summary>
    public bool MovePack(Guid packId, int index) => Change(() =>
    {
        var from = _data.Packs.FindIndex(p => p.Id == packId);
        if (from < 0) return false;
        var to = Math.Clamp(index, 0, _data.Packs.Count - 1);
        if (from == to) return false;
        var pack = _data.Packs[from];
        _data.Packs.RemoveAt(from);
        _data.Packs.Insert(to, pack);
        return true;
    });

    public bool SetCover(Guid packId, string stickerId) => Change(() =>
    {
        if (_data.Packs.FirstOrDefault(p => p.Id == packId) is not { } pack || !pack.Stickers.Contains(stickerId) || pack.Cover == stickerId) return false;
        pack.Cover = stickerId;
        return true;
    });

    public bool Rename(string stickerId, string? name, IEnumerable<string>? tags = null) => Change(() =>
    {
        if (Info(stickerId) is not { } info) return false;
        info.Name = ChatStickers.CleanName(name);
        if (tags is not null) info.Tags = CleanTags(tags);
        return true;
    });

    public bool SetFavorite(string stickerId, bool favorite) => Change(() =>
    {
        if (Info(stickerId) is null) return false;
        if (!favorite) return _data.Favorites.Remove(stickerId);
        if (_data.Favorites.Contains(stickerId)) return false;
        _data.Favorites.Insert(0, stickerId);
        if (_data.Favorites.Count > StickerLimits.MaxFavorites) _data.Favorites.RemoveRange(StickerLimits.MaxFavorites, _data.Favorites.Count - StickerLimits.MaxFavorites);
        return true;
    });

    /// <summary>A figurinha foi usada agora: vai para o começo das recentes.</summary>
    public void MarkUsed(string stickerId) => Change(() =>
    {
        if (Info(stickerId) is null || _data.Recents.FirstOrDefault() == stickerId) return false;
        _data.Recents.Remove(stickerId);
        _data.Recents.Insert(0, stickerId);
        if (_data.Recents.Count > StickerLimits.MaxRecents) _data.Recents.RemoveRange(StickerLimits.MaxRecents, _data.Recents.Count - StickerLimits.MaxRecents);
        return true;
    });

    /// <summary>Apaga a figurinha de tudo (pacotes, favoritas e recentes) e o arquivo dela.</summary>
    public bool Delete(string stickerId) => Change(() =>
    {
        if (Info(stickerId) is null) return false;
        foreach (var pack in _data.Packs) pack.Stickers.Remove(stickerId);
        _data.Favorites.Remove(stickerId);
        _data.Recents.Remove(stickerId);
        return true;
    });

    // ───────────────────────── Arquivo de pacote (.sfpack) ─────────────────────────

    /// <summary>
    /// Grava o pacote num arquivo .sfpack (um zip com "pack.json" e as figurinhas em "stickers/"), para mandar pelo chat ou
    /// guardar. Lança se o pacote não existir ou estiver vazio.
    /// </summary>
    public void ExportPack(Guid packId, Stream output)
    {
        StickerPack pack;
        List<(StickerInfo Info, byte[] Data)> items = [];
        lock (_gate)
        {
            pack = _data.Packs.FirstOrDefault(p => p.Id == packId)?.Copy() ?? throw new InvalidOperationException("Esse pacote não existe mais.");
            foreach (var info in Infos(pack.Stickers))
                if (Read(info.Id) is { } data) items.Add((info, data));
        }
        if (items.Count == 0) throw new InvalidOperationException("O pacote está vazio.");
        StickerPackFile.Write(output, pack, items);
    }

    /// <summary>
    /// Importa um arquivo .sfpack (conferido: cada figurinha bate com o id e abre inteira; o resto é ignorado). Um pacote
    /// com o mesmo id de um que já existe ganha as figurinhas que faltam. Lança <see cref="InvalidDataException"/> quando o
    /// arquivo não é um pacote do ScreenFlow.
    /// </summary>
    public StickerImportResult ImportPack(Stream input)
    {
        var read = StickerPackFile.Read(input);
        int added = 0, had = 0, skipped = read.Skipped;
        StickerPack result;
        bool merged;
        lock (_gate)
        {
            var pack = _data.Packs.FirstOrDefault(p => p.Id == read.Pack.Id);
            merged = pack is not null;
            if (pack is null)
            {
                if (_data.Packs.Count >= StickerLimits.MaxPacks) throw new InvalidOperationException($"Você já tem {StickerLimits.MaxPacks} pacotes. Apague algum para importar.");
                pack = new StickerPack
                {
                    Id = read.Pack.Id,
                    Name = read.Pack.Name,
                    Created = read.Pack.Created,
                    Creator = read.Pack.Creator,
                    CreatorId = read.Pack.CreatorId,
                    Imported = true,
                };
                _data.Packs.Add(pack);
            }
            foreach (var (meta, data) in read.Stickers)
            {
                if (pack.Stickers.Contains(meta.Id)) { had++; continue; }
                if (pack.Stickers.Count >= StickerLimits.MaxStickersPerPack || !WriteSticker(meta.Id, data)) { skipped++; continue; }
                var sticker = Sticker.TryRead(data)!;
                var info = Info(meta.Id);
                if (info is null)
                {
                    info = AddInfo(new StickerInfo { Id = meta.Id, Name = meta.Name, Tags = meta.Tags, Added = _now() });
                    added++;
                }
                else had++;
                info.Size = data.Length;
                info.Width = sticker.Width;
                info.Height = sticker.Height;
                info.Animated = sticker.IsAnimated;
                info.AudioMs = sticker.AudioMs;
                pack.Stickers.Add(meta.Id);
            }
            if (read.Pack.Cover is { } cover && pack.Stickers.Contains(cover) && pack.Cover is null) pack.Cover = cover;
            Save();
            result = pack.Copy();
        }
        Changed?.Invoke();
        return new StickerImportResult(result, added, had, skipped, merged);
    }

    // ───────────────────────── Por dentro ─────────────────────────

    private string PathOf(string id) => Path.Combine(_stickers, id + FileExtension);

    private StickerInfo? Info(string id) => _data.Stickers.FirstOrDefault(s => s.Id == id);

    private StickerInfo AddInfo(StickerInfo info)
    {
        _data.Stickers.Add(info);
        return info;
    }

    private IReadOnlyList<StickerInfo> Infos(IEnumerable<string> ids)
    {
        var result = new List<StickerInfo>();
        foreach (var id in ids)
            if (Info(id) is { } info) result.Add(info.Copy());
        return result;
    }

    private bool WriteSticker(string id, byte[] data)
    {
        var path = PathOf(id);
        try
        {
            if (File.Exists(path) && new FileInfo(path).Length == data.Length) return true;
            var temp = path + ".tmp";
            File.WriteAllBytes(temp, data);
            File.Move(temp, path, overwrite: true);
            return true;
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            Log.Warn($"Não deu para guardar a figurinha: {exception.Message}");
            return false;
        }
    }

    private bool Change(Func<bool> change)
    {
        lock (_gate)
        {
            if (!change()) return false;
            Save();
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Tira o que não está em lugar nenhum (e o arquivo) e grava a lista.</summary>
    private void Save()
    {
        var used = new HashSet<string>(_data.Packs.SelectMany(p => p.Stickers).Concat(_data.Favorites).Concat(_data.Recents), StringComparer.Ordinal);
        foreach (var orphan in _data.Stickers.Where(s => !used.Contains(s.Id)).ToArray())
        {
            _data.Stickers.Remove(orphan);
            try { File.Delete(PathOf(orphan.Id)); }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException) { Log.Debug($"Figurinha sem uso não apagada: {exception.Message}"); }
        }
        foreach (var pack in _data.Packs)
            if (pack.Cover is { } cover && !pack.Stickers.Contains(cover)) pack.Cover = null;
        try
        {
            var temp = _index + ".tmp";
            File.WriteAllText(temp, JsonSerializer.Serialize(_data, Json), Encoding.UTF8);
            File.Move(temp, _index, overwrite: true);
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            Log.Warn($"Não deu para gravar a lista de figurinhas: {exception.Message}");
        }
    }

    private void Load()
    {
        if (!File.Exists(_index)) return;
        try
        {
            var data = JsonSerializer.Deserialize<Index>(File.ReadAllText(_index, Encoding.UTF8), Json) ?? new Index();
            _data = Clean(data);
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException or JsonException)
        {
            Log.Warn($"A lista de figurinhas não abriu ({exception.Message}); começando uma nova (a antiga fica como .bad).");
            try { File.Copy(_index, _index + ".bad", overwrite: true); }
            catch (Exception copy) when (copy is IOException or UnauthorizedAccessException) { Log.Debug(copy.Message); }
            _data = new Index();
        }
    }

    /// <summary>Confere o que veio do disco: ids válidos, sem repetir, e só o que tem arquivo.</summary>
    private Index Clean(Index data)
    {
        var clean = new Index();
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var info in data.Stickers ?? [])
        {
            if (info is null || !RoomBlob.IsValidId(info.Id) || !seen.Add(info.Id) || !File.Exists(PathOf(info.Id))) continue;
            info.Name = ChatStickers.CleanName(info.Name);
            info.Tags = CleanTags(info.Tags ?? []);
            clean.Stickers.Add(info);
        }
        var packs = new HashSet<Guid>();
        foreach (var pack in data.Packs ?? [])
        {
            if (pack is null || pack.Id == Guid.Empty || !packs.Add(pack.Id) || clean.Packs.Count >= StickerLimits.MaxPacks) continue;
            pack.Name = CleanPackName(pack.Name) is { Length: > 0 } name ? name : "Figurinhas";
            pack.Creator = RoomPacket.CleanName(pack.Creator ?? string.Empty);
            pack.Stickers = (pack.Stickers ?? []).Where(seen.Contains).Distinct(StringComparer.Ordinal).Take(StickerLimits.MaxStickersPerPack).ToList();
            clean.Packs.Add(pack);
        }
        clean.Favorites = (data.Favorites ?? []).Where(seen.Contains).Distinct(StringComparer.Ordinal).Take(StickerLimits.MaxFavorites).ToList();
        clean.Recents = (data.Recents ?? []).Where(seen.Contains).Distinct(StringComparer.Ordinal).Take(StickerLimits.MaxRecents).ToList();
        return clean;
    }

    public static string CleanPackName(string? name)
    {
        var clean = ChatStickers.CleanName(name);
        return clean.Length <= StickerLimits.MaxPackNameLength ? clean : clean[..StickerLimits.MaxPackNameLength].TrimEnd();
    }

    public static string[] CleanTags(IEnumerable<string> tags)
        => tags.Select(t => ChatStickers.CleanName(t).ToLowerInvariant())
            .Select(t => t.Length > StickerLimits.MaxTagLength ? t[..StickerLimits.MaxTagLength].TrimEnd() : t)
            .Where(t => t.Length > 0).Distinct(StringComparer.Ordinal).Take(StickerLimits.MaxTags).ToArray();

    /// <summary>Minúsculas sem acentos, para procurar.</summary>
    public static string Fold(string? text)
    {
        if (string.IsNullOrWhiteSpace(text)) return string.Empty;
        var decomposed = text.Normalize(NormalizationForm.FormD);
        var builder = new StringBuilder(decomposed.Length);
        foreach (var c in decomposed)
            if (CharUnicodeInfo.GetUnicodeCategory(c) != UnicodeCategory.NonSpacingMark) builder.Append(char.IsWhiteSpace(c) ? ' ' : char.ToLowerInvariant(c));
        return builder.ToString().Normalize(NormalizationForm.FormC).Trim();
    }

    private sealed class Index
    {
        public int Version { get; set; } = IndexVersion;
        public List<StickerInfo> Stickers { get; set; } = [];
        public List<StickerPack> Packs { get; set; } = [];
        public List<string> Favorites { get; set; } = [];
        public List<string> Recents { get; set; } = [];
    }
}

/// <summary>Uma figurinha lida de um arquivo de pacote.</summary>
public sealed record StickerPackItem(string Id, string Name, string[] Tags);

/// <summary>O que veio num arquivo de pacote (já conferido).</summary>
public sealed record StickerPackContents(StickerPack Pack, IReadOnlyList<(StickerPackItem Meta, byte[] Data)> Stickers, int Skipped);

/// <summary>
/// (1.5.0) O arquivo de pacote de figurinhas (.sfpack): um zip com "pack.json" e "stickers/&lt;id&gt;.sfst". Ao ler, nada é
/// extraído para o disco pelo nome que vem no zip: cada parte é lida para a memória com limite de tamanho (um zip que diz
/// ter pouco e descompacta muito para no limite), e cada figurinha precisa bater com o id e abrir inteira.
/// </summary>
public static class StickerPackFile
{
    public const string Format = "screenflow-figurinhas";
    public const int Version = 1;
    public const long MaxFileBytes = 300L * 1024 * 1024;
    public const int MaxEntries = 1000;
    public const int MaxManifestBytes = 512 * 1024;
    private const string ManifestName = "pack.json";
    private const string StickersPrefix = "stickers/";

    private static readonly JsonSerializerOptions Json = new()
    {
        WriteIndented = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
    };

    public static void Write(Stream output, StickerPack pack, IReadOnlyList<(StickerInfo Info, byte[] Data)> stickers)
    {
        var manifest = new Manifest
        {
            Format = Format,
            Version = Version,
            Id = pack.Id,
            Name = pack.Name,
            Creator = pack.Creator,
            CreatorId = pack.CreatorId == Guid.Empty ? null : pack.CreatorId,
            Created = pack.Created,
            Cover = pack.CoverId,
            Stickers = stickers.Select(s => new ManifestSticker { Id = s.Info.Id, Name = s.Info.Name, Tags = s.Info.Tags.Length > 0 ? s.Info.Tags : null }).ToList(),
        };
        // A data de cada parte é a de criação do pacote: o mesmo pacote dá sempre o mesmo arquivo (e o mesmo SHA-256).
        var stamp = ZipStamp(pack.Created);
        using var zip = new ZipArchive(output, ZipArchiveMode.Create, leaveOpen: true, Encoding.UTF8);
        var entry = zip.CreateEntry(ManifestName, CompressionLevel.Optimal);
        entry.LastWriteTime = stamp;
        using (var stream = entry.Open()) JsonSerializer.Serialize(stream, manifest, Json);
        foreach (var (info, data) in stickers)
        {
            // As figurinhas já vão comprimidas (JPEG, PNG e Opus): guardar sem comprimir de novo.
            var file = zip.CreateEntry(StickersPrefix + info.Id + StickerLibrary.FileExtension, CompressionLevel.NoCompression);
            file.LastWriteTime = stamp;
            using var stream = file.Open();
            stream.Write(data);
        }
    }

    /// <summary>Uma data que cabe no zip (de 1980 a 2107).</summary>
    private static DateTimeOffset ZipStamp(DateTimeOffset created)
        => created.UtcDateTime.Year is >= 1981 and <= 2106 ? created : new DateTimeOffset(1981, 1, 1, 0, 0, 0, TimeSpan.Zero);

    /// <summary>Lê e confere o pacote. Lança <see cref="InvalidDataException"/> quando não é um pacote do ScreenFlow.</summary>
    public static StickerPackContents Read(Stream input)
    {
        if (input.CanSeek && input.Length - input.Position > MaxFileBytes) throw new InvalidDataException("O arquivo de pacote é grande demais.");
        ZipArchive zip;
        try { zip = new ZipArchive(input, ZipArchiveMode.Read, leaveOpen: true, Encoding.UTF8); }
        catch (Exception exception) when (exception is InvalidDataException or ArgumentException or IOException or NotSupportedException)
        {
            throw new InvalidDataException("Esse arquivo não é um pacote de figurinhas do ScreenFlow.", exception);
        }
        using (zip)
        {
            if (zip.Entries.Count > MaxEntries) throw new InvalidDataException("O pacote tem arquivos demais.");
            var manifestEntry = zip.Entries.FirstOrDefault(e => e.FullName == ManifestName)
                ?? throw new InvalidDataException("Esse arquivo não é um pacote de figurinhas do ScreenFlow (falta o pack.json).");
            Manifest manifest;
            try
            {
                var bytes = ReadBounded(manifestEntry, MaxManifestBytes) ?? throw new InvalidDataException("O pack.json é grande demais.");
                manifest = JsonSerializer.Deserialize<Manifest>(bytes, Json) ?? throw new InvalidDataException("O pack.json está vazio.");
            }
            catch (JsonException exception) { throw new InvalidDataException("O pack.json não abriu.", exception); }
            if (manifest.Format != Format || manifest.Version is < 1 or > Version) throw new InvalidDataException("Esse pacote é de um formato que esta versão não conhece.");
            if (manifest.Id == Guid.Empty) throw new InvalidDataException("O pacote não tem um id.");

            var entries = new Dictionary<string, ZipArchiveEntry>(StringComparer.Ordinal);
            foreach (var entry in zip.Entries)
                if (entry.FullName.StartsWith(StickersPrefix, StringComparison.Ordinal) && entry.FullName.EndsWith(StickerLibrary.FileExtension, StringComparison.Ordinal))
                    entries.TryAdd(entry.FullName[StickersPrefix.Length..^StickerLibrary.FileExtension.Length], entry);

            var stickers = new List<(StickerPackItem, byte[])>();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            var skipped = 0;
            foreach (var item in manifest.Stickers ?? [])
            {
                if (stickers.Count >= StickerLimits.MaxStickersPerPack) { skipped++; continue; }
                if (item?.Id is not { } id || !RoomBlob.IsValidId(id) || !seen.Add(id) || !entries.TryGetValue(id, out var entry)) { skipped++; continue; }
                var data = ReadBounded(entry, Sticker.MaxBytes);
                if (data is null || RoomBlob.IdOf(data) != id || Sticker.TryRead(data) is null) { skipped++; continue; }
                stickers.Add((new StickerPackItem(id, ChatStickers.CleanName(item.Name), StickerLibrary.CleanTags(item.Tags ?? [])), data));
            }
            if (stickers.Count == 0) throw new InvalidDataException("O pacote não tem nenhuma figurinha que abra.");
            var pack = new StickerPack
            {
                Id = manifest.Id,
                Name = StickerLibrary.CleanPackName(manifest.Name) is { Length: > 0 } name ? name : "Figurinhas importadas",
                Creator = RoomPacket.CleanName(manifest.Creator ?? string.Empty),
                CreatorId = manifest.CreatorId ?? Guid.Empty,
                Created = manifest.Created,
                Cover = manifest.Cover is { } cover && seen.Contains(cover) ? cover : null,
                Imported = true,
                Stickers = stickers.Select(s => s.Item1.Id).ToList(),
            };
            return new StickerPackContents(pack, stickers, skipped);
        }
    }

    /// <summary>Lê a parte do zip para a memória, parando em <paramref name="max"/> bytes (null se passar).</summary>
    private static byte[]? ReadBounded(ZipArchiveEntry entry, int max)
    {
        if (entry.Length > max) return null;
        try
        {
            using var stream = entry.Open();
            using var memory = new MemoryStream((int)Math.Min(entry.Length, max));
            var buffer = new byte[81920];
            int read;
            while ((read = stream.Read(buffer, 0, buffer.Length)) > 0)
            {
                if (memory.Length + read > max) return null;
                memory.Write(buffer, 0, read);
            }
            return memory.ToArray();
        }
        catch (Exception exception) when (exception is InvalidDataException or IOException) { return null; }
    }

    private sealed class Manifest
    {
        public string? Format { get; set; }
        public int Version { get; set; }
        public Guid Id { get; set; }
        public string? Name { get; set; }
        public string? Creator { get; set; }
        public Guid? CreatorId { get; set; }
        public DateTimeOffset Created { get; set; }
        public string? Cover { get; set; }
        public List<ManifestSticker>? Stickers { get; set; }
    }

    private sealed class ManifestSticker
    {
        public string? Id { get; set; }
        public string? Name { get; set; }
        public string[]? Tags { get; set; }
    }
}
