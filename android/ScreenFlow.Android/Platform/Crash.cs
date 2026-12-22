using Android.Runtime;

namespace ScreenFlow.Phone;

/// <summary>
/// Guarda o erro que fechou o app. Na próxima abertura ele é mostrado para a pessoa copiar, e a rede só liga depois que ela
/// fecha o aviso (assim um erro na conexão não impede de ler). Só o erro e a versão: nada de mensagens, áudio ou senhas.
/// </summary>
public static class Crash
{
    private static string _file = "";

    /// <summary>O relatório da última queda, até a pessoa fechar o aviso.</summary>
    public static string? Pending { get; private set; }

    public static void Install(string folder)
    {
        _file = Path.Combine(folder, "ultima-falha.txt");
        try { if (File.Exists(_file)) Pending = File.ReadAllText(_file); }
        catch (IOException) { }
        AndroidEnvironment.UnhandledExceptionRaiser += (_, e) => Save(e.Exception.ToString());
        AppDomain.CurrentDomain.UnhandledException += (_, e) => Save(e.ExceptionObject.ToString() ?? "erro desconhecido");
        Java.Lang.Thread.DefaultUncaughtExceptionHandler = new JavaHandler(Java.Lang.Thread.DefaultUncaughtExceptionHandler);
    }

    private static void Save(string error)
    {
        try
        {
            var text = $"ScreenFlow {Android.App.Application.Context.PackageManager!.GetPackageInfo(Android.App.Application.Context.PackageName!, 0)!.VersionName}"
                + $" · Android {Android.OS.Build.VERSION.Release} · {Android.OS.Build.Manufacturer} {Android.OS.Build.Model}\n{DateTime.Now:dd/MM HH:mm:ss}\n\n{error}";
            File.WriteAllText(_file, text.Length > 8000 ? text[..8000] : text);
        }
        catch (Exception) { /* o app já está caindo */ }
    }

    public static void Clear()
    {
        Pending = null;
        try { File.Delete(_file); }
        catch (IOException) { }
    }

    private sealed class JavaHandler(Java.Lang.Thread.IUncaughtExceptionHandler? next) : Java.Lang.Object, Java.Lang.Thread.IUncaughtExceptionHandler
    {
        public void UncaughtException(Java.Lang.Thread t, Java.Lang.Throwable e)
        {
            Save(Android.Util.Log.GetStackTraceString(e) ?? e.ToString());
            next?.UncaughtException(t, e);
        }
    }
}
