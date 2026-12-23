using Android.Content;
using Android.Database;
using Android.OS;

namespace ScreenFlow.Phone;

/// <summary>
/// Por onde o app de câmera do Android entrega a foto tirada numa conversa: um arquivo só, na pasta temporária do app.
/// Não é exportado; a câmera recebe permissão apenas para esse endereço, e a foto não vai para a galeria.
/// </summary>
[ContentProvider(["com.morfy3d.screenflow.foto"], Name = "com.morfy3d.screenflow.PhotoProvider", Exported = false, GrantUriPermissions = true)]
public sealed class PhotoProvider : ContentProvider
{
    public static readonly Android.Net.Uri Address = Android.Net.Uri.Parse("content://com.morfy3d.screenflow.foto/foto.jpg")!;
    public static string FileOf(Context context) => System.IO.Path.Combine(context.CacheDir!.AbsolutePath, "foto.jpg");

    public override bool OnCreate() => true;
    public override string GetType(Android.Net.Uri uri) => "image/jpeg";

    public override ParcelFileDescriptor? OpenFile(Android.Net.Uri uri, string mode)
    {
        if (uri.Path != Address.Path) throw new Java.IO.FileNotFoundException();
        return ParcelFileDescriptor.Open(new Java.IO.File(FileOf(Context!)), ParcelFileDescriptor.ParseMode(mode));
    }

    public override ICursor? Query(Android.Net.Uri uri, string[]? projection, string? selection, string[]? selectionArgs, string? sortOrder) => null;
    public override Android.Net.Uri? Insert(Android.Net.Uri uri, ContentValues? values) => null;
    public override int Delete(Android.Net.Uri uri, string? selection, string[]? selectionArgs) => 0;
    public override int Update(Android.Net.Uri uri, ContentValues? values, string? selection, string[]? selectionArgs) => 0;
}
