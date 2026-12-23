using System.Reflection;

namespace ScreenFlow.Core;

/// <summary>Identidade do app e constantes de rede compartilhadas entre host e viewer.</summary>
public static class AppInfo
{
    public const string Name = "ScreenFlow";

    /// <summary>(1.8.0) O AppUserModelID: liga o app ao atalho do instalador (installer/ScreenFlow.iss) e às notificações do Windows.</summary>
    public const string AppUserModelId = "Morfy3D.ScreenFlow";

    /// <summary>Versão do protocolo de controle/mídia. Host e viewer precisam usar a mesma.</summary>
    public const int ProtocolVersion = 1;

    public const int DefaultMediaPort = 47800;      // UDP: vídeo, áudio, FEC
    public const int DefaultControlPort = 47801;    // TCP: handshake, controle, NACK, estatísticas
    public const int DefaultDiscoveryPort = 47802;  // UDP broadcast: descoberta de hosts
    public const int DefaultFilePort = 47803;       // TCP (1.5.0): arquivos do chat, direto de um PC para o outro

    // Servidor ScreenFlow (1.4.1): um PC que recebe a tela e o chat de todo mundo e repassa para quem assiste.
    public const int DefaultServerControlPort = 47810; // TCP: quem transmite e quem assiste entram por aqui
    public const int DefaultServerMediaPort = 47811;   // UDP: vídeo e som chegando de quem transmite e saindo para quem assiste
    public const int DefaultServerRoomPort = 47812;    // UDP: sala do servidor (presença, chat, voz e canais)

    public const string GitHubOwner = "MorfyLabs"; // repositório oficial (antes Morfy3D e KaykyFerro; o app do PC usa o mesmo)
    public const string GitHubRepository = "ScreenFlow";

    /// <summary>(1.4.1) O guia do servidor ScreenFlow (montar o PC servidor no Linux ou no Windows).</summary>
    public const string ServerGuideUrl = "https://github.com/" + GitHubOwner + "/" + GitHubRepository + "/blob/main/docs/SERVIDOR.md";

    public static Version Version { get; } =
        typeof(AppInfo).Assembly.GetName().Version ?? new Version(1, 0, 0);

    public static string DisplayVersion
    {
        get
        {
            var informational = typeof(AppInfo).Assembly
                .GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion;
            if (string.IsNullOrWhiteSpace(informational)) return Version.ToString(3);
            var plus = informational.IndexOf('+');
            return plus > 0 ? informational[..plus] : informational;
        }
    }

    public static string DataDirectory
    {
        get
        {
            var root = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (string.IsNullOrEmpty(root)) root = Path.GetTempPath();
            var path = Path.Combine(root, Name);
            Directory.CreateDirectory(path);
            return path;
        }
    }
}
