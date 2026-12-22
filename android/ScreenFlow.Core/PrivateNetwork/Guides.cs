using System.Text.Json;
using System.Text.Json.Serialization;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>Um valor que a pessoa copia e cola no painel do modem ou no Windows (porta, IP, texto da regra).</summary>
public sealed record GuideValue(string Label, string Value, bool Copyable = true);

/// <summary>Um passo do guia. <see cref="When"/> diz para quais recomendações do diagnóstico ele aparece.</summary>
public sealed record GuideStep(
    string Id, string Title, string Body, string? Advanced, string? Why, string? Illustration, IReadOnlyList<NextAction> When, IReadOnlyList<GuideValue> Values);

/// <summary>Um guia por modelo de roteador/operadora. Os textos são dados (JSON), então dá para atualizar sem recompilar o app.</summary>
public sealed record RouterGuide(string Id, string Name, string? Isp, string? Model, string Notice, IReadOnlyList<GuideStep> Steps);

/// <summary>Os valores reais deste PC (nunca inventados): o que não foi detectado aparece como "não detectado".</summary>
public sealed record GuideContext(string? Gateway, string? LocalIpv4, string? SubnetMask, int UdpPort, string? GlobalIpv6, string? ExePath, string? Mac, string? Firmware);

public static class RouterGuides
{
    public const string NotDetected = "não detectado";
    public const string GenericId = "generico";
    public const string ClaroZteId = "claro-zte-f6600p";

    private static readonly JsonSerializerOptions Json = new() { PropertyNameCaseInsensitive = true, MaxDepth = 16, Converters = { new JsonStringEnumConverter() } };

    private const string Variation = "As telas do modem mudam conforme a versão do firmware e a configuração da operadora. Os nomes abaixo são os mais comuns; "
                                     + "se o seu painel usar outros, procure o item equivalente. As imagens são ilustrações genéricas, não capturas do seu modem.";

    private static GuideStep Intro() => new("diagnostico", "O que o diagnóstico encontrou",
        "O ScreenFlow mediu a sua conexão. Os próximos passos mostram só o que faz sentido para o seu caso.", null, null, "topologia", [], []);

    private static IReadOnlyList<GuideStep> CommonSteps() =>
    [
        new("wan", "Confira o endereço WAN do modem",
            "Abra o painel do modem em http://{gateway} (o endereço detectado neste PC) e procure a página de estado da internet/WAN. Anote o endereço IPv4 de WAN e, se houver, o IPv6.\n"
            + "Compare com o endereço público que o ScreenFlow viu. Se o WAN do modem for 10.x.x.x, 172.16.x.x a 172.31.x.x, 192.168.x.x ou 100.64.x.x a 100.127.x.x, ele NÃO é um IPv4 público.",
            "O ScreenFlow só lê o que o modem informa por UPnP; ele nunca abre o painel do modem nem pede a senha dele.",
            "Para saber se existe um IPv4 público de verdade (e portanto se abrir porta adianta alguma coisa).", "wan", [NextAction.CheckModemWanAddress],
            [new GuideValue("Endereço do modem (gateway)", "{gateway}")]),
        new("cgnat", "Seu IPv4 é compartilhado (CGNAT / NAT em cascata)",
            "Abrir porta no modem de casa NÃO resolve: o bloqueio está na operadora (ou em outro roteador antes do seu).\n"
            + "O caminho é pedir à operadora um IPv4 público (ou a ativação de IPv6) para a sua linha, ou colocar o outro roteador em modo ponte. Enquanto isso, quem se conecta a você precisa de um relay, se houver um configurado.",
            "Não use DMZ, não desligue o firewall e não repita o encaminhamento de porta: nenhum desses passos muda um CGNAT.",
            "Só quem tem um endereço que a internet alcança consegue receber conexões diretas.", "cgnat", [NextAction.AskIspForPublicIpv4OrIpv6], []),
        new("upnp", "Mapeamento automático (UPnP), opcional",
            "O ScreenFlow pode pedir ao modem para abrir sozinho só a porta UDP {port}, com o nome \"ScreenFlow Network\". Isso só acontece se você ativar a opção no app e se o UPnP estiver ligado no modem.\n"
            + "Se estiver desligado, ative-o no painel (procure por UPnP) ou siga o encaminhamento manual abaixo.",
            "O mapeamento é renovado enquanto a rede está aberta e removido quando você a encerra.",
            "Evita mexer em regras manualmente e não deixa porta aberta depois que a rede fecha.", "upnp", [NextAction.EnableUpnp],
            [new GuideValue("Porta UDP", "{port}")]),
        new("reserva", "Reserve o IP do computador host",
            "Para a regra do modem não quebrar quando o computador receber outro endereço, reserve o IP dele (reserva DHCP) usando o MAC.\n"
            + "Se o seu modem não tiver essa opção, use IP fixo no Windows só depois de conferir o gateway, a máscara e a faixa DHCP do modem, escolhendo um endereço fora dessa faixa.",
            "Para IP fixo no Windows: Configurações > Rede > propriedades do adaptador > Atribuição de IP > Manual.",
            "Sem isso, a regra aponta para um endereço que pode passar a ser de outro aparelho.", "reserva", [NextAction.ReserveLocalAddress],
            [new GuideValue("IP deste computador", "{lanIp}"), new GuideValue("MAC", "{mac}"), new GuideValue("Gateway", "{gateway}"), new GuideValue("Máscara", "{mask}")]),
        new("encaminhar", "Encaminhe a porta UDP (só se há IPv4 público)",
            "No painel do modem procure a área de encaminhamento de portas (nomes comuns: Port Forwarding, Virtual Server, NAT, Aplicações). Crie UMA regra:\n"
            + "protocolo UDP, porta externa {port}, porta interna {port}, IP interno {lanIp}. Salve e use \"Testar novamente\" no ScreenFlow.",
            "Não use DMZ e não habilite administração remota do modem. Para remover depois, apague a regra com o mesmo nome.",
            "Uma porta específica expõe só o ScreenFlow; DMZ expõe o computador inteiro.", "encaminhar", [NextAction.ForwardUdpPort],
            [new GuideValue("Protocolo", "UDP"), new GuideValue("Porta externa", "{port}"), new GuideValue("Porta interna", "{port}"), new GuideValue("IP interno", "{lanIp}")]),
        new("firewall", "Libere a porta no Firewall do Windows",
            "O Windows pode estar bloqueando a entrada. Crie uma regra só para o ScreenFlow, UDP, porta {port}: abra o Prompt de Comando como administrador e cole o comando abaixo.",
            "Para desfazer: netsh advfirewall firewall delete rule name=\"ScreenFlow Network\". Não desative o firewall.",
            "A regra vale só para este programa e esta porta.", "firewall", [NextAction.CheckWindowsFirewall],
            [new GuideValue("Comando", "{firewallRule}")]),
        new("ipv6", "IPv6: libere somente o necessário",
            "Se o computador tem endereço IPv6 global ({ipv6}), você normalmente não precisa de encaminhamento de porta: o que costuma bloquear é o firewall do modem e o do Windows.\n"
            + "No modem, procure o firewall de IPv6 e permita a entrada UDP na porta {port} para este computador. No Windows, use a regra do passo anterior (ela vale também para IPv6).",
            "Não desative o firewall IPv6 do modem nem do Windows e não abra portas IPv4 como solução para IPv6.",
            "O ScreenFlow só confirma o alcance por IPv6 depois de um teste vindo de fora.", "ipv6", [NextAction.AllowIpv6InFirewall],
            [new GuideValue("IPv6 deste computador", "{ipv6}", true), new GuideValue("Porta UDP", "{port}")]),
        new("relay", "Sem conexão direta possível",
            "Quando o NAT não permite conexão direta, o P2P do ScreenFlow usa um relay TURN, se houver um servidor de sinalização configurado no anfitrião (campo \"Servidor de sinalização\" ao criar a rede; como subir um está em docs/REDE-PRIVADA.md). "
            + "Os dados continuam cifrados de ponta a ponta e o relay só é usado se nenhum caminho direto (IPv6, porta mapeada, NAT furado) funcionar. Para dispensar o relay, peça à operadora um IPv4 público ou libere o IPv6.",
            null, "A tela mostra \"pelo relay\", nunca \"direto\", quando o tráfego passa pelo relay.", null, [NextAction.UseRelayIfAvailable], []),
        new("testar", "Testar novamente",
            "Depois de cada alteração, use \"Testar novamente\". O ScreenFlow repete o diagnóstico e só considera pronto quando o host está realmente alcançável. A regra aparecer no modem não prova nada.",
            null, null, "testar", [], []),
    ];

    public static IReadOnlyList<RouterGuide> BuiltIn { get; } =
    [
        new(GenericId, "Roteador genérico", null, null, Variation, CommonSteps()),
        new(ClaroZteId, "Claro Fibra — ZTE ZXHN F6600P", "Claro", "ZTE ZXHN F6600P",
            Variation + " Não presumimos usuário nem senha do modem e o ScreenFlow nunca pede a senha do painel.", CommonSteps()),
    ];

    public static RouterGuide? Find(string? id) => BuiltIn.FirstOrDefault(g => g.Id == id);

    /// <summary>Lê guias de um JSON (atualização dos textos sem recompilar). Devolve vazio para JSON inválido; ignora guias sem passos.</summary>
    public static IReadOnlyList<RouterGuide> Parse(string? json)
    {
        if (string.IsNullOrWhiteSpace(json) || json.Length > 500_000) return [];
        try
        {
            var guides = JsonSerializer.Deserialize<List<RouterGuide>>(json, Json) ?? [];
            return guides.Where(g => !string.IsNullOrWhiteSpace(g.Id) && g.Steps is { Count: > 0 and <= 40 }).Take(50).ToList();
        }
        catch (JsonException) { return []; }
    }

    public static string ToJson(IEnumerable<RouterGuide> guides) => JsonSerializer.Serialize(guides, new JsonSerializerOptions(Json) { WriteIndented = true });

    /// <summary>
    /// Os passos que valem para este diagnóstico, com os valores reais no lugar dos marcadores. Passos sem condição (introdução, testar)
    /// aparecem sempre; os outros só se o diagnóstico recomendou a ação. Nada de abrir porta em CGNAT: o passo "encaminhar" só entra se recomendado.
    /// </summary>
    public static IReadOnlyList<GuideStep> StepsFor(RouterGuide guide, ConnectivityReport report, GuideContext context)
    {
        var steps = new List<GuideStep> { Intro() };
        foreach (var step in guide.Steps)
        {
            if (step.When.Count == 0 || step.When.Any(report.Actions.Contains) || step.Id == "cgnat" && report.Evidence.Any(e => e.Finding is Finding.CgnatSharedSpace or Finding.DoubleNat or Finding.ObservedInSharedSpace))
                steps.Add(Render(step, context));
        }
        // O passo de "testar" fica por último.
        var test = steps.FindAll(s => s.Id == "testar");
        steps.RemoveAll(s => s.Id == "testar");
        steps.AddRange(test);
        return steps;
    }

    public static GuideStep Render(GuideStep step, GuideContext c)
    {
        string Fill(string? text) => text is null ? string.Empty : text
            .Replace("{gateway}", c.Gateway ?? NotDetected).Replace("{lanIp}", c.LocalIpv4 ?? NotDetected).Replace("{mask}", c.SubnetMask ?? NotDetected)
            .Replace("{port}", c.UdpPort.ToString()).Replace("{ipv6}", c.GlobalIpv6 ?? NotDetected).Replace("{mac}", c.Mac ?? NotDetected)
            .Replace("{firewallRule}", FirewallRuleCommand(c.ExePath, c.UdpPort));
        return step with
        {
            Body = Fill(step.Body), Advanced = step.Advanced is null ? null : Fill(step.Advanced), Why = step.Why is null ? null : Fill(step.Why),
            Values = step.Values.Select(v => v with { Value = Fill(v.Value), Copyable = v.Copyable && Fill(v.Value) != NotDetected }).ToList(),
        };
    }

    /// <summary>O comando da regra de firewall (UDP, uma porta, só este programa). Recusa porta fora da faixa e caminho com aspas ou quebra de linha.</summary>
    public static string FirewallRuleCommand(string? exePath, int port)
    {
        if (port is < 1024 or > 65535) return NotDetected;
        var program = !string.IsNullOrWhiteSpace(exePath) && exePath.IndexOfAny(['"', '\r', '\n', '&', '|', '<', '>', '^', '%']) < 0 ? $" program=\"{exePath}\"" : string.Empty;
        return $"netsh advfirewall firewall add rule name=\"ScreenFlow Network\" dir=in action=allow protocol=UDP localport={port}{program} profile=private,public";
    }
}
