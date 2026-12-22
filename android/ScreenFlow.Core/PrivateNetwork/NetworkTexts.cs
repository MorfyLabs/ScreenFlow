using ScreenFlow.Core.PrivateNetwork.Ice;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>
/// Os textos de estado da rede privada que a tela mostra. Ficam aqui (e não no WPF) para serem testados: relay nunca aparece como
/// direto, mapeamento confirmado nunca aparece como "porta aberta para a internet" e CGNAT é dito com todas as letras.
/// </summary>
public static class NetworkTexts
{
    public static string Path(PathKind path) => path switch
    {
        PathKind.Ipv4Direct => "IPv4 direto",
        PathKind.Ipv6Direct => "IPv6 direto",
        PathKind.RelayIpv4 => "pelo relay (TURN, IPv4), não é direto; os dados seguem cifrados de ponta a ponta",
        PathKind.RelayIpv6 => "pelo relay (TURN, IPv6), não é direto; os dados seguem cifrados de ponta a ponta",
        _ => "sem caminho confirmado",
    };

    public static bool IsRelay(PathKind path) => path is PathKind.RelayIpv4 or PathKind.RelayIpv6;

    public static bool IsDirect(PathKind path) => path is PathKind.Ipv4Direct or PathKind.Ipv6Direct;

    public static string Nat(NatBehavior nat) => nat switch
    {
        NatBehavior.NoNat => "sem NAT (só firewall)",
        NatBehavior.EndpointIndependent => "NAT que mantém a porta (furar costuma funcionar)",
        NatBehavior.EndpointDependent => "NAT simétrico (muda a porta por destino; costuma precisar de relay)",
        NatBehavior.SingleObservation => "só um servidor STUN respondeu (não deu para classificar)",
        _ => "sem resposta de STUN",
    };

    public static string Stage(P2PStage stage) => stage switch
    {
        P2PStage.NoRendezvous => "sem servidor de sinalização (só os endereços do convite)",
        P2PStage.Signaling => "conectando ao servidor de sinalização",
        P2PStage.WaitingAnswer => "esperando a resposta do anfitrião",
        P2PStage.Gathering => "coletando candidatos (STUN/TURN)",
        P2PStage.Checking => "negociando P2P (verificações ICE)",
        P2PStage.Connected => "caminho encontrado",
        P2PStage.Failed => "falhou",
        _ => "não iniciado",
    };

    public static string Wan(WanKind wan) => wan switch
    {
        WanKind.Public => "público",
        WanKind.Shared => "compartilhado da operadora (CGNAT 100.64/10)",
        WanKind.Private => "privado (há outro roteador antes deste)",
        _ => "desconhecido",
    };

    public static string Protocol(MappingProtocol protocol) => protocol switch
    {
        MappingProtocol.Pcp => "PCP",
        MappingProtocol.NatPmp => "NAT-PMP",
        MappingProtocol.Upnp => "UPnP",
        _ => "nenhum protocolo respondeu",
    };

    /// <summary>
    /// A linha da porta UDP do anfitrião: separa pedido, confirmado pelo roteador e o tipo do WAN. Nunca diz que a porta está aberta
    /// para a internet: isso só um convidado de fora comprova.
    /// </summary>
    public static string PortMapping(int port, PortMappingView? mapping)
    {
        if (mapping is null || !mapping.Requested) return $"{port}  (mapeamento automático não pedido)";
        if (!mapping.Confirmed && mapping.Protocol == MappingProtocol.None)
            return $"{port}  (pedido ao roteador sem resposta: {mapping.Detail ?? "nenhum roteador respondeu"})";
        if (!mapping.Confirmed)
            return $"{port}  (pedido ao roteador por {Protocol(mapping.Protocol)}, NÃO confirmado: {mapping.Detail ?? "sem detalhe"})";
        if (mapping.Wan == WanKind.Public)
            return $"{port}  (mapeada por {Protocol(mapping.Protocol)} para a porta externa {mapping.ExternalPort}, confirmada pelo roteador; WAN público; alcance de fora ainda não comprovado)";
        return $"{port}  (o roteador confirmou o mapeamento por {Protocol(mapping.Protocol)}, mas o WAN dele é {Wan(mapping.Wan)}: ninguém de fora chega por essa porta, então o mapeamento foi desfeito)";
    }

    /// <summary>A linha "alcance de fora" do anfitrião: só "comprovado" quando um convidado autenticado chegou direto da internet.</summary>
    public static string InboundReach(IReadOnlyList<MemberView> members)
    {
        var online = members.Where(m => m.State == PeerState.Online).ToList();
        if (online.Any(m => m.FromInternet)) return "conexão direta de fora comprovada: um convidado autenticado chegou da internet sem relay";
        if (online.Any(m => IsRelay(m.Path))) return "não comprovado: quem está de fora chegou pelo relay";
        if (online.Count > 0) return "não comprovado: os convidados conectados estão na mesma rede local ou num túnel (Radmin/Tailscale)";
        return "não comprovado: nenhum convidado de fora conectou ainda";
    }
}
