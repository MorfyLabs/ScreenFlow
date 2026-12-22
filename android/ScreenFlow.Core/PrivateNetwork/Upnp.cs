using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Xml;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Network;

namespace ScreenFlow.Core.PrivateNetwork;

public enum UpnpState
{
    /// <summary>Ainda não procurou.</summary>
    NotTried,
    /// <summary>Nenhum roteador respondeu ao SSDP (UPnP desligado no roteador, ou não existe).</summary>
    NotFound,
    /// <summary>Achou o roteador, mas ele recusou criar o mapeamento (ou não confirmou).</summary>
    Failed,
    /// <summary>Mapeamento criado <b>e confirmado</b> perguntando de volta ao roteador.</summary>
    Mapped,
    /// <summary>Mapeamento removido (ao encerrar).</summary>
    Removed,
}

public sealed record UpnpStatus(UpnpState State, IPAddress? ExternalAddress, int ExternalPort, string? Detail);

/// <summary>Descoberta SSDP e leitura segura da resposta (o endereço do aparelho tem que ser o de quem respondeu, na rede local).</summary>
public static class UpnpDiscovery
{
    public static readonly string[] SearchTargets =
    [
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
        "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
        "urn:schemas-upnp-org:service:WANIPConnection:1",
    ];

    public static byte[] BuildSearch(string target)
        => Encoding.ASCII.GetBytes($"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {target}\r\n\r\n");

    /// <summary>
    /// Lê uma resposta SSDP e devolve o endereço da descrição do aparelho. Recusa tudo o que não é um roteador na rede local
    /// falando de si mesmo (evita ser mandado a buscar um endereço da internet ou de outra máquina).
    /// </summary>
    public static Uri? ParseResponse(string text, IPAddress from, bool allowLoopback = false)
    {
        if (text.Length > 4096 || !text.StartsWith("HTTP/1.1 200", StringComparison.OrdinalIgnoreCase)) return null;
        foreach (var line in text.Split("\r\n"))
        {
            if (!line.StartsWith("LOCATION:", StringComparison.OrdinalIgnoreCase)) continue;
            return IsAcceptableLocation(line["LOCATION:".Length..].Trim(), from, allowLoopback);
        }
        return null;
    }

    public static Uri? IsAcceptableLocation(string location, IPAddress from, bool allowLoopback = false)
    {
        if (!Uri.TryCreate(location, UriKind.Absolute, out var uri) || uri.Scheme != Uri.UriSchemeHttp || !string.IsNullOrEmpty(uri.UserInfo)) return null;
        if (!IPAddress.TryParse(uri.IdnHost, out var host) || !host.Equals(from)) return null;
        var local = IPAddress.IsLoopback(host) ? allowLoopback : LocalNetworks.IsPrivate(host) || IsLinkLocalOrUla(host);
        return local && uri.Port is > 0 and <= 65535 ? uri : null;
    }

    private static bool IsLinkLocalOrUla(IPAddress address)
        => address.AddressFamily == AddressFamily.InterNetworkV6 && (address.IsIPv6LinkLocal || address.IsIPv6UniqueLocal);

    /// <summary>Procura roteadores com UPnP. Devolve as descrições achadas (vazio se nenhum respondeu).</summary>
    public static async Task<IReadOnlyList<Uri>> FindAsync(TimeSpan timeout, CancellationToken cancellation)
    {
        var found = new List<Uri>();
        using var socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
        try
        {
            socket.Bind(new IPEndPoint(IPAddress.Any, 0));
            var target = new IPEndPoint(IPAddress.Parse("239.255.255.250"), 1900);
            foreach (var st in SearchTargets) socket.SendTo(BuildSearch(st), target);
        }
        catch (SocketException) { return found; }
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellation);
        linked.CancelAfter(timeout);
        var buffer = new byte[4096];
        try
        {
            while (true)
            {
                var result = await socket.ReceiveFromAsync(buffer, SocketFlags.None, new IPEndPoint(IPAddress.Any, 0), linked.Token).ConfigureAwait(false);
                var text = Encoding.ASCII.GetString(buffer, 0, result.ReceivedBytes);
                if (ParseResponse(text, ((IPEndPoint)result.RemoteEndPoint).Address) is { } uri && !found.Contains(uri)) found.Add(uri);
            }
        }
        catch (OperationCanceledException) { }
        catch (SocketException) { }
        return found;
    }
}

/// <summary>Fala com um roteador UPnP IGD (WANIPConnection/WANPPPConnection) por SOAP.</summary>
public sealed class UpnpClient : IDisposable
{
    private static readonly string[] ServiceTypes =
    [
        "urn:schemas-upnp-org:service:WANIPConnection:2", "urn:schemas-upnp-org:service:WANIPConnection:1", "urn:schemas-upnp-org:service:WANPPPConnection:1",
    ];

    private readonly HttpClient _http;
    private readonly Uri _location;
    private Uri? _control;
    private string? _service;

    public UpnpClient(Uri location, HttpMessageHandler? handler = null)
    {
        _location = location;
        _http = handler is null
            ? new HttpClient(new SocketsHttpHandler { AllowAutoRedirect = false, UseProxy = false, ConnectTimeout = TimeSpan.FromSeconds(3) }) { Timeout = TimeSpan.FromSeconds(6), MaxResponseContentBufferSize = 256 * 1024 }
            : new HttpClient(handler) { Timeout = TimeSpan.FromSeconds(6), MaxResponseContentBufferSize = 256 * 1024 };
    }

    public static XmlReaderSettings SafeXml => new() { DtdProcessing = DtdProcessing.Prohibit, XmlResolver = null, MaxCharactersInDocument = 256 * 1024 };

    /// <summary>Lê a descrição do aparelho e acha o serviço de conexão WAN. false se não há (não é um roteador com IGD).</summary>
    public async Task<bool> InitializeAsync(CancellationToken cancellation)
    {
        string xml;
        try
        {
            using var response = await _http.GetAsync(_location, cancellation).ConfigureAwait(false);
            if (!response.IsSuccessStatusCode) return false;
            xml = await response.Content.ReadAsStringAsync(cancellation).ConfigureAwait(false);
        }
        catch (Exception e) when (e is HttpRequestException or TaskCanceledException or InvalidOperationException) { return false; }
        return ParseDescription(xml, _location, out _service, out _control);
    }

    public static bool ParseDescription(string xml, Uri location, out string? serviceType, out Uri? controlUrl)
    {
        serviceType = null;
        controlUrl = null;
        try
        {
            using var reader = XmlReader.Create(new StringReader(xml), SafeXml);
            string? type = null, control = null;
            var found = new Dictionary<string, string>();
            // ReadElementContentAsString já anda para o nó seguinte: só chama Read() quando não leu um elemento de interesse.
            reader.Read();
            while (!reader.EOF)
            {
                if (reader.NodeType == XmlNodeType.Element && reader.LocalName == "serviceType") type = reader.ReadElementContentAsString().Trim();
                else if (reader.NodeType == XmlNodeType.Element && reader.LocalName == "controlURL")
                {
                    control = reader.ReadElementContentAsString().Trim();
                    if (type is not null && control.Length is > 0 and < 512) found[type] = control;
                }
                else reader.Read();
            }
            foreach (var wanted in ServiceTypes)
            {
                if (!found.TryGetValue(wanted, out var path) || !Uri.TryCreate(location, path, out var absolute)) continue;
                // O endereço de controle tem que ficar no mesmo aparelho que respondeu (nada de ser mandado para outro host).
                if (absolute.Scheme != Uri.UriSchemeHttp || absolute.Host != location.Host || absolute.Port != location.Port) continue;
                serviceType = wanted;
                controlUrl = absolute;
                return true;
            }
        }
        catch (XmlException) { }
        return false;
    }

    private async Task<(bool Ok, string Body)> SoapAsync(string action, string arguments, CancellationToken cancellation)
    {
        if (_control is null || _service is null) return (false, string.Empty);
        var envelope = $"""<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{_service}">{arguments}</u:{action}></s:Body></s:Envelope>""";
        using var request = new HttpRequestMessage(HttpMethod.Post, _control) { Content = new StringContent(envelope, Encoding.UTF8, "text/xml") };
        request.Content.Headers.ContentType = new System.Net.Http.Headers.MediaTypeHeaderValue("text/xml") { CharSet = "utf-8" };
        request.Headers.TryAddWithoutValidation("SOAPAction", $"\"{_service}#{action}\"");
        try
        {
            using var response = await _http.SendAsync(request, cancellation).ConfigureAwait(false);
            var body = await response.Content.ReadAsStringAsync(cancellation).ConfigureAwait(false);
            return (response.IsSuccessStatusCode, body);
        }
        catch (Exception e) when (e is HttpRequestException or TaskCanceledException or InvalidOperationException) { return (false, string.Empty); }
    }

    private static string? ValueOf(string xml, string element)
    {
        try
        {
            using var reader = XmlReader.Create(new StringReader(xml), SafeXml);
            while (reader.Read())
                if (reader.NodeType == XmlNodeType.Element && reader.LocalName == element) return reader.ReadElementContentAsString().Trim();
        }
        catch (XmlException) { }
        return null;
    }

    /// <summary>O endereço da internet que o roteador diz ter (para comparar com o que o STUN viu e achar CGNAT).</summary>
    public async Task<IPAddress?> GetExternalAddressAsync(CancellationToken cancellation)
    {
        var (ok, body) = await SoapAsync("GetExternalIPAddress", string.Empty, cancellation).ConfigureAwait(false);
        return ok && IPAddress.TryParse(ValueOf(body, "NewExternalIPAddress"), out var address) ? address : null;
    }

    public async Task<bool> AddMappingAsync(int externalPort, int internalPort, IPAddress internalClient, string description, int leaseSeconds, CancellationToken cancellation)
    {
        var safe = System.Security.SecurityElement.Escape(description);
        var args = $"<NewRemoteHost></NewRemoteHost><NewExternalPort>{externalPort}</NewExternalPort><NewProtocol>UDP</NewProtocol><NewInternalPort>{internalPort}</NewInternalPort>"
                   + $"<NewInternalClient>{internalClient}</NewInternalClient><NewEnabled>1</NewEnabled><NewPortMappingDescription>{safe}</NewPortMappingDescription><NewLeaseDuration>{leaseSeconds}</NewLeaseDuration>";
        return (await SoapAsync("AddPortMapping", args, cancellation).ConfigureAwait(false)).Ok;
    }

    /// <summary>Pergunta de volta ao roteador se o mapeamento existe e aponta para este PC (a prova de que o pedido valeu).</summary>
    public async Task<bool> VerifyMappingAsync(int externalPort, int internalPort, IPAddress internalClient, CancellationToken cancellation)
    {
        var (ok, body) = await SoapAsync("GetSpecificPortMappingEntry", $"<NewRemoteHost></NewRemoteHost><NewExternalPort>{externalPort}</NewExternalPort><NewProtocol>UDP</NewProtocol>", cancellation).ConfigureAwait(false);
        return ok && ValueOf(body, "NewInternalPort") == internalPort.ToString() && IPAddress.TryParse(ValueOf(body, "NewInternalClient"), out var client) && client.Equals(internalClient);
    }

    public async Task<bool> DeleteMappingAsync(int externalPort, CancellationToken cancellation)
        => (await SoapAsync("DeletePortMapping", $"<NewRemoteHost></NewRemoteHost><NewExternalPort>{externalPort}</NewExternalPort><NewProtocol>UDP</NewProtocol>", cancellation).ConfigureAwait(false)).Ok;

    public void Dispose() => _http.Dispose();
}

/// <summary>
/// Mantém um mapeamento UDP no roteador: cria, confere, renova antes de vencer e remove ao encerrar. Só diz "Mapped" depois de o
/// roteador confirmar. Só pede a porta UDP necessária, com o nome "ScreenFlow Network". Nunca mexe no painel do modem nem usa senha.
/// </summary>
public sealed class PortMapper : IAsyncDisposable
{
    public const string Description = "ScreenFlow Network";
    public const int LeaseSeconds = 3600;

    private readonly UpnpClient _client;
    private readonly int _port;
    private readonly IPAddress _local;
    private readonly CancellationTokenSource _cts = new();
    private Task? _renew;

    public PortMapper(UpnpClient client, int port, IPAddress localAddress)
    {
        _client = client;
        _port = port;
        _local = localAddress;
    }

    public UpnpStatus Status { get; private set; } = new(UpnpState.NotTried, null, 0, null);

    public event Action<UpnpStatus>? Changed;

    public async Task<UpnpStatus> MapAsync(CancellationToken cancellation)
    {
        if (!await _client.InitializeAsync(cancellation).ConfigureAwait(false)) return Set(new UpnpStatus(UpnpState.NotFound, null, 0, "O aparelho não oferece o serviço de conexão WAN."));
        var external = await _client.GetExternalAddressAsync(cancellation).ConfigureAwait(false);
        if (!await _client.AddMappingAsync(_port, _port, _local, Description, LeaseSeconds, cancellation).ConfigureAwait(false))
            return Set(new UpnpStatus(UpnpState.Failed, external, 0, "O roteador recusou o mapeamento (UPnP pode estar desativado para mapear portas)."));
        if (!await _client.VerifyMappingAsync(_port, _port, _local, cancellation).ConfigureAwait(false))
            return Set(new UpnpStatus(UpnpState.Failed, external, 0, "O roteador aceitou o pedido mas não confirmou o mapeamento."));
        _renew ??= Task.Run(() => RenewLoop(_cts.Token));
        Log.Info($"UPnP: porta UDP {_port} mapeada e confirmada pelo roteador.");
        return Set(new UpnpStatus(UpnpState.Mapped, external, _port, null));
    }

    private async Task RenewLoop(CancellationToken cancellation)
    {
        try
        {
            while (true)
            {
                await Task.Delay(TimeSpan.FromSeconds(LeaseSeconds / 2), cancellation).ConfigureAwait(false);
                var ok = await _client.AddMappingAsync(_port, _port, _local, Description, LeaseSeconds, cancellation).ConfigureAwait(false)
                         && await _client.VerifyMappingAsync(_port, _port, _local, cancellation).ConfigureAwait(false);
                Set(ok ? Status with { State = UpnpState.Mapped } : Status with { State = UpnpState.Failed, Detail = "A renovação do mapeamento falhou." });
            }
        }
        catch (OperationCanceledException) { }
    }

    private UpnpStatus Set(UpnpStatus status)
    {
        Status = status;
        Changed?.Invoke(status);
        return status;
    }

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (Status.State == UpnpState.Mapped)
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(4));
            try
            {
                if (await _client.DeleteMappingAsync(_port, timeout.Token).ConfigureAwait(false)) Set(new UpnpStatus(UpnpState.Removed, Status.ExternalAddress, 0, null));
            }
            catch (OperationCanceledException) { }
        }
        if (_renew is not null) { try { await _renew.ConfigureAwait(false); } catch (OperationCanceledException) { } }
        _client.Dispose();
        _cts.Dispose();
    }
}
