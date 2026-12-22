using System.Buffers.Binary;
using System.Net;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>As operações que o app pode pedir ao serviço da rede privada. Tudo que o serviço faz passa por aqui e é validado lá.</summary>
public enum ControlOp
{
    Ping, Snapshot,
    HostStart, HostStop,
    InviteCreate, InviteRevoke, InviteRevokeAll,
    MemberApprove, MemberDecline, MemberRevoke, MemberPermissions,
    Pause, Join, Leave,
}

/// <summary>Pedido do app. Só os campos da operação são usados; o resto é ignorado (e validado) pelo serviço.</summary>
public sealed class ControlRequest
{
    public int Id { get; set; }
    public ControlOp Op { get; set; }
    public string? Text { get; set; }          // nome da rede, convite colado, id de membro/convite
    public string? Prefix { get; set; }        // "10.x.y.0/24" (vazio = escolher)
    public int Number { get; set; }            // porta (HostStart), usos (InviteCreate), permissões (MemberPermissions)
    public int Minutes { get; set; }           // validade do convite
    public bool Flag { get; set; }             // exige aprovação / esquecer a rede / pausar / pedir UPnP (HostStart)
    public string? Extra { get; set; }         // IPv4 público informado pela pessoa (HostStart, porta encaminhada no modem)
    /// <summary>HostStart: servidor de sinalização do P2P (wss://). null = manter o salvo; "" = desligar o P2P.</summary>
    public string? Rendezvous { get; set; }
}

public sealed class ControlResponse
{
    public int Id { get; set; }
    public bool Ok { get; set; }
    public ControllerError Error { get; set; }
    public string? Message { get; set; }
    public string? Link { get; set; }
    public JoinOutcomeKind? Outcome { get; set; }
    public NetworkSnapshot? Snapshot { get; set; }
    /// <summary>Versão do protocolo do serviço (para o app avisar se instalou um serviço de outra versão).</summary>
    public int ServiceProtocol { get; set; } = ControlCodec.Version;
}

/// <summary>Quadros do canal: 4 bytes de tamanho (big-endian) + JSON UTF-8. O leitor recusa tamanho absurdo antes de alocar.</summary>
public static class ControlCodec
{
    public const int Version = 1;
    public const int MaxMessageBytes = 64 * 1024;

    private static readonly JsonSerializerOptions Json = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        Converters = { new JsonStringEnumConverter() },
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        MaxDepth = 16,
    };

    public static byte[] Frame<T>(T message)
    {
        var body = JsonSerializer.SerializeToUtf8Bytes(message, Json);
        if (body.Length > MaxMessageBytes) throw new InvalidOperationException("Mensagem grande demais para o canal de controle.");
        var frame = new byte[4 + body.Length];
        BinaryPrimitives.WriteInt32BigEndian(frame, body.Length);
        body.CopyTo(frame, 4);
        return frame;
    }

    /// <summary>Lê um quadro. null = o outro lado fechou limpo antes de começar um; lança <see cref="InvalidDataException"/> para tamanho ou JSON inválido.</summary>
    public static async Task<T?> ReadAsync<T>(Stream stream, CancellationToken cancellation) where T : class
    {
        var header = new byte[4];
        var got = await ReadExactAsync(stream, header, cancellation).ConfigureAwait(false);
        if (got == 0) return null;
        if (got < 4) throw new InvalidDataException("Quadro cortado no cabeçalho.");
        var length = BinaryPrimitives.ReadInt32BigEndian(header);
        if (length is <= 0 or > MaxMessageBytes) throw new InvalidDataException("Tamanho de mensagem inválido.");
        var body = new byte[length];
        if (await ReadExactAsync(stream, body, cancellation).ConfigureAwait(false) < length) throw new InvalidDataException("Quadro cortado.");
        try { return JsonSerializer.Deserialize<T>(body, Json) ?? throw new InvalidDataException("Mensagem vazia."); }
        catch (JsonException e) { throw new InvalidDataException("JSON inválido.", e); }
    }

    public static async Task WriteAsync<T>(Stream stream, T message, CancellationToken cancellation)
    {
        await stream.WriteAsync(Frame(message), cancellation).ConfigureAwait(false);
        await stream.FlushAsync(cancellation).ConfigureAwait(false);
    }

    private static async Task<int> ReadExactAsync(Stream stream, byte[] buffer, CancellationToken cancellation)
    {
        var total = 0;
        while (total < buffer.Length)
        {
            var n = await stream.ReadAsync(buffer.AsMemory(total), cancellation).ConfigureAwait(false);
            if (n == 0) break;
            total += n;
        }
        return total;
    }
}

/// <summary>Executa um pedido no <see cref="NetworkController"/>. Aqui ficam as validações do serviço: o app nunca é confiável.</summary>
public sealed class ControlDispatcher(NetworkController controller)
{
    public const int MaxTextLength = 4096;

    public async Task<ControlResponse> HandleAsync(ControlRequest request, CancellationToken cancellation)
    {
        ControlResponse Reply(ControllerResult result) => new() { Id = request.Id, Ok = result.Ok, Error = result.Error, Message = result.Message, Snapshot = controller.Snapshot() };
        ControlResponse Bad(string why) => new() { Id = request.Id, Ok = false, Error = ControllerError.Failed, Message = why };

        if (!Enum.IsDefined(request.Op)) return Bad("Operação desconhecida.");
        if (request.Text is { Length: > MaxTextLength }) return Bad("Texto grande demais.");
        switch (request.Op)
        {
            case ControlOp.Ping:
                return new ControlResponse { Id = request.Id, Ok = true };
            case ControlOp.Snapshot:
                return new ControlResponse { Id = request.Id, Ok = true, Snapshot = controller.Snapshot() };
            case ControlOp.HostStart:
            {
                Ipv4Prefix? prefix = null;
                if (!string.IsNullOrWhiteSpace(request.Prefix))
                {
                    if (!Ipv4Prefix.TryParse(request.Prefix, out var parsed)) return Bad("Faixa de endereços inválida.");
                    prefix = parsed; // a regra de 10/8, /8-/30 e colisão é do controlador
                }
                if (request.Number != 0 && request.Number is < 1024 or > 65535) return Bad("A porta precisa estar entre 1024 e 65535 (ou 0 para escolher).");
                IPAddress? publicAddress = null;
                if (!string.IsNullOrWhiteSpace(request.Extra))
                {
                    if (!IPAddress.TryParse(request.Extra.Trim(), out publicAddress) || !Connectivity.IsPublicIpv4(publicAddress))
                        return Bad("O endereço público precisa ser um IPv4 público (não vale 192.168.x.x, 10.x.x.x nem 100.64.x.x: esses são de rede interna ou de CGNAT).");
                }
                if (!string.IsNullOrWhiteSpace(request.Rendezvous) && !Invite.IsValidRendezvous(request.Rendezvous.Trim()))
                    return Bad("O servidor P2P precisa ser um endereço wss:// (ex.: wss://sinal.seudominio.com.br/v1).");
                return Reply(await controller.StartHostAsync(request.Text, prefix, request.Number, cancellation, useUpnp: request.Flag, publicAddress: publicAddress,
                    rendezvous: request.Rendezvous?.Trim()).ConfigureAwait(false));
            }
            case ControlOp.HostStop:
                return Reply(await controller.StopHostAsync(request.Flag).ConfigureAwait(false));
            case ControlOp.InviteCreate:
            {
                var created = controller.CreateInvite(TimeSpan.FromMinutes(request.Minutes), request.Number, request.Flag);
                return new ControlResponse { Id = request.Id, Ok = created.Ok, Message = created.Message, Link = created.Link, Snapshot = controller.Snapshot() };
            }
            case ControlOp.InviteRevoke: return Reply(controller.RevokeInvite(request.Text ?? ""));
            case ControlOp.InviteRevokeAll: return Reply(controller.RevokeAllInvites());
            case ControlOp.MemberApprove: return Reply(controller.Approve(request.Text ?? ""));
            case ControlOp.MemberDecline: return Reply(controller.Decline(request.Text ?? ""));
            case ControlOp.MemberRevoke: return Reply(controller.RevokeMember(request.Text ?? ""));
            case ControlOp.MemberPermissions:
                // Só bits conhecidos: um valor com bits desconhecidos é recusado, não ignorado.
                return Enum.IsDefined(typeof(MemberPermissions), request.Number) || IsKnownFlags(request.Number)
                    ? Reply(controller.SetPermissions(request.Text ?? "", (MemberPermissions)request.Number))
                    : Bad("Permissão desconhecida.");
            case ControlOp.Pause: return Reply(controller.Pause(request.Flag));
            case ControlOp.Join:
            {
                var join = await controller.JoinAsync(request.Text, TimeSpan.FromSeconds(15), cancellation).ConfigureAwait(false);
                return new ControlResponse { Id = request.Id, Ok = join.Ok, Message = join.Message, Outcome = join.Outcome, Snapshot = controller.Snapshot() };
            }
            case ControlOp.Leave: return Reply(await controller.LeaveAsync().ConfigureAwait(false));
            default: return Bad("Operação desconhecida.");
        }
    }

    private static bool IsKnownFlags(int value)
    {
        var all = 0;
        foreach (var flag in Enum.GetValues<MemberPermissions>()) all |= (int)flag;
        return value >= 0 && (value & ~all) == 0;
    }
}
