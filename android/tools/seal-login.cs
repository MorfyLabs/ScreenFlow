#:project ../ScreenFlow.Mobile/ScreenFlow.Mobile.csproj
// Gera o login de fábrica (cifrado) a partir da variável ANDROID_VPS_LOGIN ("endereço senha"). Uso:
//   dotnet run android/tools/seal-login.cs -- android/ScreenFlow.Android/Assets/login.bin
using ScreenFlow.Mobile;

var text = Environment.GetEnvironmentVariable("ANDROID_VPS_LOGIN");
if (string.IsNullOrWhiteSpace(text))
{
    Console.WriteLine("::warning::Sem o secret ANDROID_VPS_LOGIN: o APK sai sem o login da VPS pronto.");
    return 0;
}
if (PresetLogin.Parse(text) is not { } login)
{
    Console.WriteLine("::error::ANDROID_VPS_LOGIN precisa ser o endereço, um espaço e a senha.");
    return 1;
}
var target = args[0];
Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(target))!);
File.WriteAllBytes(target, PresetLogin.Seal(login.Server, login.Password));
Console.WriteLine("Login de fábrica gerado.");
return 0;
