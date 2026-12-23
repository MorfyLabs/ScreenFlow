using System.Text.Json;
using ScreenFlow.Core.Control;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Protocol;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Infrastructure.Session;

/// <summary>
/// Controle remoto assistindo pelo servidor (o mesmo do PC 2.0.3): um canal cifrado direto com quem transmite, que o
/// servidor só repassa. Só é aberto quando a pessoa pede o controle; um sinal a cada 250 ms o mantém.
/// </summary>
public sealed partial class ViewerSession
{
    /// <summary>A chave deste aparelho, que assina a abertura do canal pelo servidor.</summary>
    public SpaceSigner? Identity { get; set; }

    /// <summary>Existe enquanto o servidor e quem transmite aceitarem o controle repassado.</summary>
    private sealed class Relay
    {
        /// <summary>Selar e escrever juntos, um de cada vez: os números precisam chegar em ordem.</summary>
        public SemaphoreSlim Order { get; } = new(1, 1);
        public RemoteOffer? Offer;
        public volatile RemoteChannel? Channel;
        public ControlRequestMessage? Wanted;
    }

    private volatile Relay? _relay;

    private bool CanRelay => _options.ViaServer && Identity is not null && _options.StreamId is not null;

    private static Task<bool> SendTunnelAsync(ActiveConnection connection, RemoteFrame frame)
        => connection.TrySendAsync(new TunnelMessage("", frame.Encode()));

    /// <summary>Com <see cref="Relay.Order"/>.</summary>
    private async Task<bool> SealAsync(Relay relay, ActiveConnection connection, ControlMessage message)
    {
        if (relay.Channel is not { } channel) return false;
        if (channel.Seal(ControlFraming.SerializeBody(message)) is { } frame && await SendTunnelAsync(connection, frame).ConfigureAwait(false)) return true;
        // Sem este número o outro lado veria a falta: o canal não serve mais, e nada pode ficar preso lá.
        relay.Channel = null;
        SetControlGrant(new ControlGrantMessage(0));
        return false;
    }

    private async Task<bool> RelaySendAsync(Relay relay, ActiveConnection connection, ControlMessage message)
    {
        await relay.Order.WaitAsync().ConfigureAwait(false);
        try { return await SealAsync(relay, connection, message).ConfigureAwait(false); }
        finally { relay.Order.Release(); }
    }

    /// <summary>Pede o controle pelo servidor: abre o canal, se ainda não houver, e manda o pedido.</summary>
    private async Task<bool> RelayRequestAsync(Relay relay, ActiveConnection connection, ControlRequestMessage request)
    {
        await relay.Order.WaitAsync().ConfigureAwait(false);
        try
        {
            if (relay.Channel is not null && await SealAsync(relay, connection, request).ConfigureAwait(false)) return true;
            relay.Offer = new RemoteOffer(_options.StreamId!, Identity!);
            relay.Wanted = request;
            return await SendTunnelAsync(connection, relay.Offer.Open).ConfigureAwait(false);
        }
        finally { relay.Order.Release(); }
    }

    /// <summary>Um quadro que o servidor repassou de quem transmite.</summary>
    private async Task OnTunnelAsync(ActiveConnection connection, TunnelMessage tunnel)
    {
        if (_relay is not { } relay || RemoteFrame.Decode(tunnel.Data) is not { } frame) return;
        await relay.Order.WaitAsync().ConfigureAwait(false);
        try
        {
            switch (frame.Kind)
            {
                case RemoteFrame.Accept when relay.Offer is { } offer && Identity is { } me:
                    relay.Offer = null;
                    // Quem este aparelho já conhece tem de responder com a mesma chave. Um desconhecido aparece para quem
                    // transmite com o código da chave, para conferirem.
                    var host = ExpectedHostKey ?? SpaceSigner.DecodePublicKey(frame.Identity);
                    if (host is null || offer.Finish(frame, host, me, _options.DeviceName) is not { } opened)
                    {
                        Log.Warn("Controle remoto: a resposta não veio de quem transmite. Nada foi enviado.");
                        relay.Wanted = null;
                        SetControlGrant(new ControlGrantMessage(0, "key-changed"));
                        return;
                    }
                    if (!await SendTunnelAsync(connection, opened.Confirm).ConfigureAwait(false)) return;
                    relay.Channel = opened.Channel;
                    if (relay.Wanted is { } wanted)
                    {
                        relay.Wanted = null;
                        await SealAsync(relay, connection, wanted).ConfigureAwait(false);
                    }
                    return;
                case RemoteFrame.Sealed when relay.Channel is { } channel:
                    ControlMessage? message = null;
                    if (channel.Open(frame) is { } plain)
                    {
                        try { message = ControlFraming.Deserialize(plain); }
                        catch (Exception exception) when (exception is JsonException or InvalidDataException or NotSupportedException) { }
                    }
                    if (message is ControlGrantMessage grant) SetControlGrant(grant);
                    else if (message is null)
                    {
                        relay.Channel = null;
                        await SendTunnelAsync(connection, new RemoteFrame(RemoteFrame.Close)).ConfigureAwait(false);
                        SetControlGrant(new ControlGrantMessage(0));
                    }
                    return;
                case RemoteFrame.Close:
                    relay.Offer = null;
                    relay.Wanted = null;
                    relay.Channel = null;
                    SetControlGrant(new ControlGrantMessage(0));
                    return;
            }
        }
        finally { relay.Order.Release(); }
    }
}
