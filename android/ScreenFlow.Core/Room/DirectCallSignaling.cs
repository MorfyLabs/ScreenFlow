namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.8.0) A sinalização de chamadas de hoje: mensagens privadas efêmeras (<see cref="DirectChat.SendCall"/>) pela sala
/// ou servidor que as duas pessoas têm em comum, cifradas com a chave do par. Só funciona com sala em comum.
/// </summary>
public sealed class DirectCallSignaling : ICallSignaling
{
    private readonly DirectChat _chat;
    private readonly Func<Guid, CallLocation?> _locate;

    public DirectCallSignaling(DirectChat chat, Func<Guid, CallLocation?> locate)
    {
        _chat = chat;
        _locate = locate;
        _chat.CallSignalReceived += (peer, signal) => SignalReceived?.Invoke(peer, signal);
    }

    public string SelfKey => _chat.PublicKey;

    public event Action<Guid, CallSignal>? SignalReceived;

    public bool CanCall(Guid peer) => _chat.CanCall(peer);

    public CallLocation? Locate(Guid peer) => _locate(peer);

    public string? IdentityKeyOf(Guid peer) => _chat.Store.Find(peer)?.IdentityKey;

    public string NameOf(Guid peer) => _chat.Store.Find(peer)?.Name is { Length: > 0 } name ? name : "Alguém";

    public bool Send(Guid peer, CallSignal signal) => _chat.SendCall(peer, signal, signal.Issued);
}
