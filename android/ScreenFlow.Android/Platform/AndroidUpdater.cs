using System.Net;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace ScreenFlow.Phone;

public sealed record AndroidUpdateInfo(
    string VersionName,
    long VersionCode,
    Uri ApkUri,
    string Sha256,
    long ApkSize,
    Uri ReleaseUri,
    string ReleaseNotes);

public sealed record UpdateDownloadProgress(long ReceivedBytes, long TotalBytes);

/// <summary>
/// Busca a release pública mais recente do GitHub e baixa o APK oficial. O APK só é devolvido depois de validar
/// o SHA-256 publicado junto dele; a identidade do pacote e a assinatura são validadas pelo Android na instalação.
/// </summary>
public sealed class AndroidUpdater
{
    private const string Repository = "MorfyLabs/ScreenFlow"; // o mesmo do app do PC (antes Morfy3D; o GitHub só redireciona o nome antigo)
    private const string LatestReleaseApi = "https://api.github.com/repos/" + Repository + "/releases/latest";
    private const string ApkAssetName = "ScreenFlow-Android.apk";
    private const string ChecksumAssetName = ApkAssetName + ".sha256";
    private const string VersionAssetName = "ScreenFlow-Android-version.json";

    private static readonly HttpClient Http = CreateClient();

    private static HttpClient CreateClient()
    {
        var client = new HttpClient { Timeout = TimeSpan.FromMinutes(3) };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("ScreenFlow-Android-Updater/1.0");
        client.DefaultRequestHeaders.Accept.Add(new MediaTypeWithQualityHeaderValue("application/vnd.github+json"));
        client.DefaultRequestHeaders.Add("X-GitHub-Api-Version", "2022-11-28");
        return client;
    }

    public async Task<AndroidUpdateInfo> CheckLatestAsync(CancellationToken cancellationToken = default)
    {
        using var response = await Http.GetAsync(LatestReleaseApi, HttpCompletionOption.ResponseHeadersRead, cancellationToken)
            .ConfigureAwait(false);

        if (response.StatusCode == HttpStatusCode.NotFound)
            throw new InvalidOperationException("Ainda não existe uma release pública com APK do ScreenFlow.");
        if (response.StatusCode == HttpStatusCode.Forbidden)
            throw new InvalidOperationException("O GitHub limitou temporariamente as consultas. Tente novamente mais tarde.");
        response.EnsureSuccessStatusCode();

        await using var releaseStream = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
        using var release = await JsonDocument.ParseAsync(releaseStream, cancellationToken: cancellationToken).ConfigureAwait(false);
        var root = release.RootElement;

        var releaseUrl = GetHttpsUri(root, "html_url");
        var notes = root.TryGetProperty("body", out var body) && body.ValueKind == JsonValueKind.String
            ? body.GetString() ?? string.Empty : string.Empty;

        var assets = root.GetProperty("assets").EnumerateArray().ToDictionary(
            item => item.GetProperty("name").GetString() ?? string.Empty,
            item => item,
            StringComparer.OrdinalIgnoreCase);

        if (!assets.TryGetValue(ApkAssetName, out var apkAsset)
            || !assets.TryGetValue(ChecksumAssetName, out var checksumAsset)
            || !assets.TryGetValue(VersionAssetName, out var versionAsset))
        {
            throw new InvalidOperationException("A release mais recente ainda não publicou o APK, o checksum e os metadados de versão.");
        }

        var apkUri = GetHttpsUri(apkAsset, "browser_download_url");
        var checksumUri = GetHttpsUri(checksumAsset, "browser_download_url");
        var versionUri = GetHttpsUri(versionAsset, "browser_download_url");
        var apkSize = apkAsset.TryGetProperty("size", out var size) && size.TryGetInt64(out var parsedSize) ? parsedSize : 0;
        if (apkSize is <= 0 or > 150_000_000)
            throw new InvalidOperationException("O tamanho do APK publicado é inválido ou excede o limite de segurança.");

        var versionText = await GetTextAsync(versionUri, cancellationToken).ConfigureAwait(false);
        using var versionDocument = JsonDocument.Parse(versionText);
        var versionRoot = versionDocument.RootElement;
        var versionName = versionRoot.GetProperty("versionName").GetString();
        var versionCode = versionRoot.GetProperty("versionCode").GetInt64();
        if (string.IsNullOrWhiteSpace(versionName) || versionCode <= 0)
            throw new InvalidOperationException("Os metadados da versão publicada são inválidos.");

        var checksumText = await GetTextAsync(checksumUri, cancellationToken).ConfigureAwait(false);
        var checksum = checksumText.Trim().Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries).FirstOrDefault() ?? string.Empty;
        if (!Regex.IsMatch(checksum, "\\A[0-9a-fA-F]{64}\\z", RegexOptions.CultureInvariant))
            throw new InvalidOperationException("O checksum SHA-256 da release está ausente ou malformado.");

        return new AndroidUpdateInfo(versionName, versionCode, apkUri, checksum.ToLowerInvariant(),
            apkSize, releaseUrl, notes);
    }

    public async Task<string> DownloadApkAsync(
        AndroidUpdateInfo update,
        string destinationPath,
        IProgress<UpdateDownloadProgress>? progress = null,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(update);
        ArgumentException.ThrowIfNullOrWhiteSpace(destinationPath);

        Directory.CreateDirectory(Path.GetDirectoryName(destinationPath)!);
        if (File.Exists(destinationPath)) File.Delete(destinationPath);

        using var request = new HttpRequestMessage(HttpMethod.Get, update.ApkUri);
        request.Headers.Accept.Add(new MediaTypeWithQualityHeaderValue("application/vnd.android.package-archive"));
        using var response = await Http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, cancellationToken).ConfigureAwait(false);
        response.EnsureSuccessStatusCode();

        var totalBytes = response.Content.Headers.ContentLength ?? update.ApkSize;
        if (totalBytes <= 0 || totalBytes > 150_000_000)
            throw new InvalidOperationException("O tamanho informado pelo servidor não é válido.");

        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        await using var source = await response.Content.ReadAsStreamAsync(cancellationToken).ConfigureAwait(false);
        await using var target = new FileStream(destinationPath, FileMode.CreateNew, FileAccess.Write, FileShare.None, 64 * 1024, useAsync: true);

        var buffer = new byte[64 * 1024];
        long received = 0;
        while (true)
        {
            var read = await source.ReadAsync(buffer.AsMemory(0, buffer.Length), cancellationToken).ConfigureAwait(false);
            if (read == 0) break;
            received += read;
            if (received > 150_000_000 || received > update.ApkSize + 1024 * 1024)
                throw new InvalidOperationException("O download ultrapassou o tamanho esperado do APK.");
            hash.AppendData(buffer, 0, read);
            await target.WriteAsync(buffer.AsMemory(0, read), cancellationToken).ConfigureAwait(false);
            progress?.Report(new UpdateDownloadProgress(received, totalBytes));
        }

        await target.FlushAsync(cancellationToken).ConfigureAwait(false);
        var actualHash = Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant();
        if (received != update.ApkSize)
            throw new InvalidDataException($"Download incompleto: esperado {update.ApkSize:N0} bytes, recebido {received:N0}.");
        if (!CryptographicOperations.FixedTimeEquals(
                Convert.FromHexString(actualHash), Convert.FromHexString(update.Sha256)))
            throw new InvalidDataException("O SHA-256 do APK não confere com o checksum publicado pelo GitHub.");

        return destinationPath;
    }

    private static async Task<string> GetTextAsync(Uri uri, CancellationToken cancellationToken)
    {
        using var response = await Http.GetAsync(uri, HttpCompletionOption.ResponseHeadersRead, cancellationToken).ConfigureAwait(false);
        response.EnsureSuccessStatusCode();
        return await response.Content.ReadAsStringAsync(cancellationToken).ConfigureAwait(false);
    }

    private static Uri GetHttpsUri(JsonElement item, string property)
    {
        var value = item.GetProperty(property).GetString();
        if (!Uri.TryCreate(value, UriKind.Absolute, out var uri) || uri.Scheme != Uri.UriSchemeHttps)
            throw new InvalidOperationException($"O endereço de download de '{property}' não é HTTPS.");
        return uri;
    }
}
