using System.Text;

namespace ScreenFlow.Core.Network;

/// <summary>Uma regra de entrada do Firewall do Windows: só a porta e o protocolo, e só para o ScreenFlow.exe.</summary>
public sealed record FirewallRule(string Name, string Protocol, int Port);

/// <summary>
/// (Segurança) As regras de entrada do ScreenFlow no Firewall do Windows, com os mesmos nomes no app (FirewallManager) e no
/// instalador (ScreenFlow.iss). Cada regra libera uma porta só, e só para o executável do ScreenFlow: não existe mais a
/// regra "ScreenFlow (aplicativo)", que liberava a entrada em qualquer porta para o programa. As três portas do servidor
/// embutido só entram quando este PC é o servidor. A tabela está em docs/SEGURANCA.md.
/// </summary>
public static class FirewallRules
{
    public const string Prefix = "ScreenFlow";

    /// <summary>A regra geral das versões até a 1.7.8 (entrada em qualquer porta para o exe). Só é apagada, nunca criada.</summary>
    public const string LegacyApplicationRule = Prefix + " (aplicativo)";

    /// <summary>As portas que todo PC com o ScreenFlow precisa receber (transmitir, sala, voz, conversas e arquivos).</summary>
    public static IReadOnlyList<FirewallRule> App(int mediaPort, int controlPort, int discoveryPort, int filePort) =>
    [
        new($"{Prefix} mídia (UDP {mediaPort})", "UDP", mediaPort),
        new($"{Prefix} controle (TCP {controlPort})", "TCP", controlPort),
        // O nome é o de sempre (as regras antigas são recriadas no lugar), mas a porta também leva a sala, a voz e as conversas privadas.
        new($"{Prefix} descoberta (UDP {discoveryPort})", "UDP", discoveryPort),
        // (1.5.0) Os arquivos do chat chegam direto de um PC para o outro por esta porta.
        new($"{Prefix} arquivos (TCP {filePort})", "TCP", filePort),
    ];

    /// <summary>As portas do servidor ScreenFlow embutido (StreamRelay e RoomRelay): só no PC que é o servidor.</summary>
    public static IReadOnlyList<FirewallRule> Server(int controlPort, int mediaPort, int roomPort) =>
    [
        new($"{Prefix} servidor (TCP {controlPort})", "TCP", controlPort),
        new($"{Prefix} servidor mídia (UDP {mediaPort})", "UDP", mediaPort),
        new($"{Prefix} servidor sala (UDP {roomPort})", "UDP", roomPort),
    ];

    /// <summary>As do servidor com as portas de sempre.</summary>
    public static IReadOnlyList<FirewallRule> DefaultServer
        => Server(AppInfo.DefaultServerControlPort, AppInfo.DefaultServerMediaPort, AppInfo.DefaultServerRoomPort);

    /// <summary>As do app com as portas de sempre (o instalador cria estas).</summary>
    public static IReadOnlyList<FirewallRule> DefaultApp
        => App(AppInfo.DefaultMediaPort, AppInfo.DefaultControlPort, AppInfo.DefaultDiscoveryPort, AppInfo.DefaultFilePort);

    /// <summary>
    /// O script do cmd (rodado uma vez, com elevação) que deixa o firewall como deve: apaga a regra geral antiga, apaga e cria
    /// de novo cada regra pelo nome (não duplica) e, sem <paramref name="server"/>, apaga as do servidor. As regras com as
    /// portas de sempre também saem quando as portas mudaram (não fica porta velha aberta). Só mexe em regras do ScreenFlow.
    /// </summary>
    public static string Script(IReadOnlyList<FirewallRule> app, IReadOnlyList<FirewallRule>? server, string program)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(program);
        if (program.Contains('"')) throw new ArgumentException("Caminho do programa inválido.", nameof(program));
        foreach (var rule in app.Concat(server ?? []))
            if (rule.Port is < 1 or > 65535 || rule.Protocol is not ("TCP" or "UDP") || !rule.Name.StartsWith(Prefix + " ", StringComparison.Ordinal))
                throw new ArgumentException($"Regra inválida: {rule}.");
        var script = new StringBuilder();
        void Delete(string name) => script.Append($"netsh advfirewall firewall delete rule name=\"{name}\" >nul 2>&1 & ");
        Delete(LegacyApplicationRule);
        // (Revisão 1.8.0) Porta personalizada trocada de novo (47800 → X → Y): a regra de X tem um nome que não está mais
        // em lugar nenhum. Saem todas as regras "ScreenFlow …" deste mesmo programa (o filtro pelo caminho do exe garante que
        // não é regra de outro programa) e as atuais são recriadas logo abaixo.
        var quoted = program.Replace("'", "''");
        script.Append("powershell -NoProfile -NonInteractive -Command \"Get-NetFirewallRule -Direction Inbound -DisplayName '")
              .Append(Prefix).Append(" *' -ErrorAction SilentlyContinue | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -eq '")
              .Append(quoted).Append("' } | Remove-NetFirewallRule\" >nul 2>&1 & ");
        var current = app.Concat(server ?? []).Select(r => r.Name).ToHashSet(StringComparer.Ordinal);
        // Sem servidor, as regras dele (portas de sempre) também saem aqui.
        foreach (var stale in DefaultApp.Concat(DefaultServer).Select(r => r.Name).Where(n => !current.Contains(n))) Delete(stale);
        foreach (var rule in app.Concat(server ?? []))
        {
            Delete(rule.Name);
            script.Append($"netsh advfirewall firewall add rule name=\"{rule.Name}\" dir=in action=allow protocol={rule.Protocol} localport={rule.Port} program=\"{program}\" profile=any enable=yes & ");
        }
        script.Append("exit /b 0");
        return script.ToString();
    }
}
