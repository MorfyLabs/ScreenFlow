using System.Net;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Infrastructure.Room;

/// <summary>
/// (1.6.0) Cargos e dono do servidor na sala: cada PC manda a certidão do dono e os registros assinados para quem chega
/// e de minuto em minuto, junta o que recebe (<see cref="SpaceGovernance"/> confere tudo) e deixa de ouvir quem está
/// expulso ou banido (presença, chat, voz e arquivos dele são ignorados).
/// </summary>
public sealed partial class NetworkRoom
{
    private readonly RateLimiter<Guid> _governanceLimit = new(burst: 24, perSecond: 4);

    /// <summary>Os cargos e o dono do servidor (null: não é um servidor por rede).</summary>
    public SpaceGovernance? Governance { get; init; }

    /// <summary>A chave de assinatura dos servidores deste PC (vai na presença, para receber cargos). Null: nenhuma.</summary>
    public string? SigningKey { get; init; }

    /// <summary>A chave de assinatura que a pessoa anuncia nesta sala (null: não está aqui ou está numa versão antiga).</summary>
    public string? SigningKeyOf(Guid peer) => _peers.Find(peer)?.Presence.SigningKey;

    /// <summary>Manda a certidão do dono para todo mundo do servidor, na hora (ao criar, reivindicar ou transferir).</summary>
    public void PublishCharters()
    {
        if (Governance is not { } governance || governance.Charters is not { Count: > 0 } chain) return;
        var peers = _peers.All().ToList();
        SendToMany(RoomPacket.GovernanceCharterChain(SelfId, chain), peers);
        foreach (var step in RoomPacket.GovernanceCharterSteps(SelfId, chain)) SendToMany(step, peers);
    }

    /// <summary>Manda registros novos (feitos aqui) para todo mundo do servidor, na hora.</summary>
    public void PublishGovernance(IReadOnlyList<GovernanceEntry> entries)
    {
        if (Governance is null || entries.Count == 0) return;
        var peers = _peers.All().ToList();
        foreach (var packet in RoomPacket.GovernanceEntryBatch(SelfId, entries)) SendToMany(packet, peers);
    }

    /// <summary>Tudo dos cargos para uma pessoa (quem acabou de chegar) ou para todos (a cada minuto).</summary>
    private void SendGovernance(RoomPeer? only)
    {
        if (Governance is not { } governance) return;
        var chain = governance.Charters;
        if (chain.Count == 0) return; // sem dono não há o que mandar: registros sem certidão não valem
        var packets = new List<byte[]> { RoomPacket.GovernanceCharterChain(SelfId, chain) };
        packets.AddRange(RoomPacket.GovernanceCharterSteps(SelfId, chain));
        packets.AddRange(RoomPacket.GovernanceEntryBatch(SelfId, governance.Entries));
        if (only is not null)
        {
            foreach (var packet in packets) SendTo(packet, only);
            return;
        }
        var peers = _peers.All().ToList();
        foreach (var packet in packets) SendToMany(packet, peers);
    }

    private void OnGovernance(Guid sender, ReadOnlySpan<byte> body, DateTimeOffset now)
    {
        if (Governance is not { } governance || _peers.Find(sender) is null || !_governanceLimit.TryTake(sender, now)) return;
        if (!RoomPacket.TryReadGovernance(body, out var charters, out var entries)) return;
        if (charters.Count == 1 && charters[0].Epoch > 0)
        {
            if (governance.MergeCharterStep(charters[0])) Log.Info("Servidor por rede: troca de dono recebida.");
        }
        else if (charters.Count > 0 && governance.MergeCharters(charters)) Log.Info("Servidor por rede: certidão do dono recebida.");
        if (entries.Count > 0)
        {
            var accepted = governance.Merge(entries, now);
            if (accepted > 0) Log.Debug($"Servidor por rede: {accepted} registro(s) de cargos recebidos.");
        }
    }

    /// <summary>(1.8.3) Castigos por tempo decididos em enquete, vistos agora (só nos servidores; o dono nunca).</summary>
    public bool IsVoiceMuted(Guid peer) => Governance is { } governance && IsSpace && governance.State.IsVoiceMuted(peer, DateTimeOffset.UtcNow);
    public bool IsVoiceBanned(Guid peer) => Governance is { } governance && IsSpace && governance.State.IsVoiceBanned(peer, DateTimeOffset.UtcNow);
    public bool IsChatMuted(Guid peer) => Governance is { } governance && IsSpace && governance.State.IsChatMuted(peer, DateTimeOffset.UtcNow);
    public bool IsDeafenedByPoll(Guid peer) => Governance is { } governance && IsSpace && governance.State.IsDeafened(peer, DateTimeOffset.UtcNow);
    public bool IsChatSlowed(Guid peer) => Governance is { } governance && IsSpace && governance.State.IsChatSlowed(peer, DateTimeOffset.UtcNow);

    // Modo lento por enquete: quando saiu (ou foi lida) a última mensagem de cada pessoa em modo lento.
    private readonly Dictionary<Guid, DateTimeOffset> _slowLast = [];

    /// <summary>A pessoa em modo lento pode mandar agora? Conta a mensagem se pode. Quem não está em modo lento sempre pode.</summary>
    private bool SlowChatAllows(Guid peer, DateTimeOffset now)
    {
        if (!IsChatSlowed(peer))
        {
            lock (_slowLast) _slowLast.Remove(peer);
            return true;
        }
        lock (_slowLast)
        {
            if (_slowLast.TryGetValue(peer, out var last) && now - last < TimeSpan.FromSeconds(AdminPolls.SlowChatSeconds - 1)) return false;
            _slowLast[peer] = now;
            return true;
        }
    }

    /// <summary>(1.8.3) O canal está travado por enquete agora.</summary>
    public bool IsChannelLocked(string? channel) => Governance is { } governance && IsSpace && governance.State.IsChannelLocked(channel, DateTimeOffset.UtcNow);

    /// <summary>(1.8.3) O canal está travado e a pessoa não é o dono nem gerencia o servidor: o que ela escreve nele não vale.</summary>
    private bool LockBlocks(Guid peer, string? channel, DateTimeOffset now)
        => Governance is { } governance && IsSpace && governance.State.IsChannelLocked(channel, now)
           && !governance.State.IsOwner(peer) && !governance.State.Can(peer, SpacePermission.ManageServer);

    /// <summary>(1.8.3) A mensagem é de antes de uma enquete limpar o canal dela (não vale mais, nem no histórico que alguém repassa).</summary>
    private bool WasCleared(RoomChatMessage message)
        => Governance is { } governance && IsSpace && governance.State.ChannelClearedAt(message.Channel) is { } cleared && message.Time.ToUnixTimeMilliseconds() <= cleared;

    /// <summary>
    /// (1.8.3) Uma enquete limpou um canal: tira do histórico o que veio antes (e avisa o app, que tira da tela). Chamado pelo
    /// app depois de <see cref="SpaceGovernance.Changed"/>, junto com <see cref="ApplyExclusions"/>.
    /// </summary>
    public void ApplyClears()
    {
        if (Governance is not { } governance || !IsSpace || !governance.State.Decrees.Keys.Any(k => k.Action == AdminAction.ClearChat)) return;
        foreach (var message in _history.All().Where(WasCleared).ToList())
        {
            if (_history.Remove(message.AuthorId, message.MessageId) is null) continue;
            Reactions.Forget(message.AuthorId, message.MessageId);
            MessageDeleted?.Invoke(message.AuthorId, message.MessageId);
        }
    }

    public bool IsChatBanned(Guid peer) => Governance is { } governance && IsSpace && governance.State.IsChatBanned(peer, DateTimeOffset.UtcNow);

    private DateTimeOffset _nextRestrictionCheck;

    /// <summary>
    /// A cada segundo: quem foi tirado da chamada por enquete sai dela, e quem foi silenciado fica com o microfone mudo (o
    /// app de cada pessoa cumpre o castigo dela; os outros PCs também deixam de tocar a voz).
    /// </summary>
    private void RestrictionTick(DateTimeOffset now)
    {
        if (now < _nextRestrictionCheck || Governance is not { } governance || !IsSpace) return;
        _nextRestrictionCheck = now + TimeSpan.FromSeconds(1);
        var state = governance.State;
        if (state.IsVoiceBanned(SelfId, now))
        {
            if (VoiceChannel is not null) _ = LeaveVoiceAsync();
        }
        else if (state.IsVoiceMuted(SelfId, now) && !_muted) SetMuted(true);
        if (state.IsDeafened(SelfId, now) && !_deafened) SetDeafened(true);
    }

    /// <summary>A pessoa está expulsa ou banida deste servidor agora (o que ela manda é ignorado).</summary>
    public bool IsExcluded(Guid peer) => Governance is { } governance && governance.State.IsExcluded(peer, DateTimeOffset.UtcNow);

    /// <summary>
    /// Os cargos mudaram: quem acabou de ser expulso sai da lista na hora (sem esperar a presença dele parar de chegar).
    /// Chamado pelo app depois de <see cref="SpaceGovernance.Changed"/>.
    /// </summary>
    public void ApplyExclusions()
    {
        if (Governance is not { } governance) return;
        var state = governance.State;
        var now = DateTimeOffset.UtcNow;
        var removed = false;
        foreach (var peer in _peers.All())
        {
            if (!state.IsExcluded(peer.Id, now) || !_peers.Remove(peer.Id, out var gone) || gone is null) continue;
            OnPeerGone(gone, "foi tirado do servidor");
            removed = true;
        }
        if (removed) PeersChanged?.Invoke();
    }

    /// <summary>Quem está ao vivo neste servidor pode transmitir nele (o "Transmitir" dos cargos).</summary>
    private bool MayStream(Guid peer) => Governance is not { } governance || governance.State.Can(peer, SpacePermission.Stream);
}
