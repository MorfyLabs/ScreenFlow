using Android.Content;
using Android.Graphics;
using Android.Provider;
using ScreenFlow.Core.Room;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone;

/// <summary>O que entra e sai pelo seletor de arquivos do Android.</summary>
public static class Content
{
    public static string NameOf(Context context, Android.Net.Uri uri)
    {
        using var cursor = context.ContentResolver!.Query(uri, [IOpenableColumns.DisplayName], null, null, null);
        return cursor?.MoveToFirst() == true && cursor.GetString(0) is { Length: > 0 } name ? name : uri.LastPathSegment ?? "arquivo";
    }

    /// <summary>Copia para a pasta do app (a permissão do seletor acaba quando a tela fecha).</summary>
    public static async Task<(string Path, string Name)> ImportAsync(Context context, Android.Net.Uri uri, string folder)
    {
        var name = Core.Files.FileNames.Clean(NameOf(context, uri));
        var target = System.IO.Path.Combine(folder, $"{Guid.NewGuid():N}"[..8] + "-" + name);
        await using var input = context.ContentResolver!.OpenInputStream(uri) ?? throw new IOException("O arquivo não abriu.");
        await using var output = File.Create(target);
        var buffer = new byte[128 * 1024];
        long total = 0;
        while (await input.ReadAsync(buffer) is > 0 and var read)
        {
            total += read;
            if (total > Core.Files.FileTransferProtocol.MaxFileBytes) throw new IOException("O arquivo passa de 4 GB.");
            await output.WriteAsync(buffer.AsMemory(0, read));
        }
        return (target, name);
    }

    public static async Task ExportAsync(Context context, string path, Android.Net.Uri target)
    {
        await using var input = File.OpenRead(path);
        await using var output = context.ContentResolver!.OpenOutputStream(target) ?? throw new IOException("Não deu para gravar nesse lugar.");
        await input.CopyToAsync(output);
    }

    /// <summary>Abre uma imagem escolhida: endireita pela orientação da câmera, reduz e tira os metadados (GPS inclusive).</summary>
    public static PreparedImage? PrepareImage(Context context, Android.Net.Uri uri, int maxSide = 1600)
        => LoadUpright(context, uri, maxSide) is { } upright ? Encode(upright) : null;

    /// <summary>A imagem em pé (o giro da câmera já aplicado) e com no máximo maxSide de lado.</summary>
    public static Bitmap? LoadUpright(Context context, Android.Net.Uri uri, int maxSide)
    {
        var resolver = context.ContentResolver!;
        var bounds = new BitmapFactory.Options { InJustDecodeBounds = true };
        using (var stream = resolver.OpenInputStream(uri)!) BitmapFactory.DecodeStream(stream, null, bounds);
        if (bounds.OutWidth <= 0 || bounds.OutHeight <= 0 || (long)bounds.OutWidth * bounds.OutHeight > 100_000_000) return null;
        var sample = 1;
        while (Math.Max(bounds.OutWidth, bounds.OutHeight) / sample > maxSide * 2) sample *= 2;
        Bitmap? bitmap;
        using (var stream = resolver.OpenInputStream(uri)!) bitmap = BitmapFactory.DecodeStream(stream, null, new BitmapFactory.Options { InSampleSize = sample });
        if (bitmap is null) return null;
        var degrees = 0;
        using (var stream = resolver.OpenInputStream(uri)!)
        {
            var exif = new Android.Media.ExifInterface(stream);
            degrees = exif.GetAttributeInt(Android.Media.ExifInterface.TagOrientation, 1) switch { 3 => 180, 6 => 90, 8 => 270, _ => 0 };
        }
        var scale = Math.Min(1f, maxSide / (float)Math.Max(bitmap.Width, bitmap.Height));
        var matrix = new Matrix();
        matrix.PostScale(scale, scale);
        matrix.PostRotate(degrees);
        return Bitmap.CreateBitmap(bitmap, 0, 0, bitmap.Width, bitmap.Height, matrix, true)!;
    }

    /// <summary>JPEG que cabe no limite da sala (baixa a qualidade até caber).</summary>
    public static PreparedImage? Encode(Bitmap upright)
    {
        foreach (var quality in new[] { 85, 70, 55, 40 })
        {
            using var output = new MemoryStream();
            upright.Compress(Bitmap.CompressFormat.Jpeg!, quality, output);
            if (output.Length <= RoomBlob.MaxImageBytes - 64) return new PreparedImage(output.ToArray(), upright.Width, upright.Height);
        }
        return null;
    }

    public static Bitmap? Decode(byte[]? data, int maxSide)
    {
        if (data is null) return null;
        var bounds = new BitmapFactory.Options { InJustDecodeBounds = true };
        BitmapFactory.DecodeByteArray(data, 0, data.Length, bounds);
        if (bounds.OutWidth <= 0 || (long)bounds.OutWidth * bounds.OutHeight > 50_000_000) return null;
        var sample = 1;
        while (Math.Max(bounds.OutWidth, bounds.OutHeight) / sample > maxSide * 2) sample *= 2;
        return BitmapFactory.DecodeByteArray(data, 0, data.Length, new BitmapFactory.Options { InSampleSize = sample });
    }
}
