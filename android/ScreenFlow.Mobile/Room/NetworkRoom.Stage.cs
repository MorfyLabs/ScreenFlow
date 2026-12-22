using System.Net;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Infrastructure.Room;

/// <summary>
/// (1.7.0) Pedir para falar no Palco: levantar a mão e quem modera dar (ou tirar) a palavra. Os avisos vão no pacote do chat
/// (<see cref="RoomPacketType.ChatControl"/>), assinados com a chave de cada um; versões antigas ignoram o pacote. As regras
/// do que vale estão em <see cref="StageBook"/> e <see cref="StageRules"/>.
/// </summary>
public sealed partial class NetworkRoom
{
    /// <summary>Um aviso do Palco fora do relógio da assinatura por mais que isto não vale (relógios um pouco fora passam).</summary>
    private static readonly TimeSpan StageMaxSkew = TimeSpan.FromMinutes(2);

    private DateTimeOffset _stageNextRepeat;
    private bool _handUp;
    private long _handTime;
    private readonly Dictionary<Guid, string> _grantsIssued = [];
    private readonly object _stageGate = new();

    /// <summary>Mãos levantadas e palavras dadas neste canal de voz.</summary>
    public StageBook Stage { get; } = new();

    /// <summary>As mãos ou as palavras mudaram (chamado fora da thread da interface).</summary>
    public event Action? StageChanged;

    /// <summary>Você está com a mão levantada.</summary>
    public bool HandRaised => _handUp;

    /// <summary>Você pode dar a palavra no Palco: tem a chave cadastrada e é dono ou tem um cargo que pode expulsar.</summary>
    public bool CanGiveStageFloor
        => Governance is { } governance && ControlSigner is { } signer && StageRules.CanSpeak(governance.State, SelfId)
           && governance.State.KeyOf(SelfId) is { } registered && registered.AsSpan().SequenceEqual(signer.PublicKey);

    /// <summary>Levanta ou baixa a mão no canal de voz em que você está. Devolve por que não deu, ou null.</summary>
    public string? SetHand(bool raised)
    {
        if (VoiceChannel is not { } channel) return "Entre no canal de voz primeiro.";
        if (ControlSigner is not { } signer) return "A identidade de assinatura ainda não está disponível.";
        if (channel.Length > RoomChannels.MaxNameLength) return "Este canal tem um nome grande demais.";
        var now = DateTimeOffset.UtcNow;
        _handTime = Math.Max(now.ToUnixTimeMilliseconds(), _handTime + 1);
        _handUp = raised;
        Stage.SetHand(SelfId, channel, raised, _handTime, now);
        SendHand(channel, signer, raised);
        _stageNextRepeat = now + StageBook.RepeatEvery;
        StageChanged?.Invoke();
        return null;
    }

    /// <summary>Dá (ou tira) a palavra de <paramref name="speaker"/> no Palco. Devolve por que não deu, ou null.</summary>
    public string? GrantFloor(Guid speaker, bool allowed)
    {
        if (VoiceChannel is not { } channel) return "Entre no canal de voz primeiro.";
        if (!CanGiveStageFloor || ControlSigner is not { } signer) return "Só o dono ou quem pode expulsar neste servidor dá a palavra.";
        if (channel.Length > RoomChannels.MaxNameLength) return "Este canal tem um nome grande demais.";
        var now = DateTimeOffset.UtcNow;
        lock (_stageGate)
        {
            if (allowed) _grantsIssued[speaker] = channel;
            else _grantsIssued.Remove(speaker);
        }
        SendGrant(channel, signer, speaker, allowed, Math.Max(now.ToUnixTimeMilliseconds(), Stage.LastGrantStamp(speaker) + 1));
        StageChanged?.Invoke();
        return null;
    }

    private void SendHand(string channel, SpaceSigner signer, bool raised)
    {
        var time = _handTime;
        var signature = signer.Sign(ChatControlSigning.StageHandStatement(SelfId, channel, raised, time));
        SendToMany(RoomPacket.ChatControl(SelfId, new StageHandNotice(channel, raised, time, signature)), _peers.All().ToList());
    }

    private void SendGrant(string channel, SpaceSigner signer, Guid speaker, bool allowed, long time)
    {
        var now = DateTimeOffset.UtcNow;
        Stage.SetGrant(speaker, channel, allowed, time, now);
        var signature = signer.Sign(ChatControlSigning.StageGrantStatement(SelfId, speaker, channel, allowed, time));
        SendToMany(RoomPacket.ChatControl(SelfId, new StageGrantNotice(speaker, channel, allowed, time, signature)), _peers.All().ToList());
    }

    /// <summary>A chave de quem mandou confere com a fixada (em servidores) e com a do aviso; null se não confere.</summary>
    private byte[]? SenderKey(Guid sender, RoomPeer peer)
    {
        if (SpaceSigner.DecodePublicKey(peer.Presence.SigningKey) is not { } key) return null;
        if (Governance is not null && (KnownMemberKey?.Invoke(sender) is not { } pinned || !pinned.AsSpan().SequenceEqual(key))) return null;
        return key;
    }

    private void OnStageHand(Guid sender, RoomPeer peer, StageHandNotice hand, DateTimeOffset now)
    {
        // Só interessa para quem está neste canal de voz, e o canal Palco só existe em servidor.
        if (VoiceChannel is not { } mine || !string.Equals(hand.Channel, mine, StringComparison.Ordinal)) return;
        if (Math.Abs(now.ToUnixTimeMilliseconds() - hand.Time) > (long)StageMaxSkew.TotalMilliseconds) return;
        if (SenderKey(sender, peer) is not { } key) return;
        if (!SpaceSigner.Verify(key, ChatControlSigning.StageHandStatement(sender, hand.Channel, hand.Raised, hand.Time), hand.Signature)) return;
        if (Stage.SetHand(sender, hand.Channel, hand.Raised, hand.Time, now)) StageChanged?.Invoke();
    }

    private void OnStageGrant(Guid sender, RoomPeer peer, StageGrantNotice grant, DateTimeOffset now)
    {
        if (VoiceChannel is not { } mine || !string.Equals(grant.Channel, mine, StringComparison.Ordinal)) return;
        if (Governance is not { } governance) return; // sem dono não há quem dê a palavra (e todo mundo já fala)
        if (Math.Abs(now.ToUnixTimeMilliseconds() - grant.Time) > (long)StageMaxSkew.TotalMilliseconds) return;
        if (SenderKey(sender, peer) is not { } key) return;
        // Quem deu precisa ser o dono ou ter o cargo, e a chave do aviso é a cadastrada nos cargos (como numa exclusão).
        if (!StageRules.CanSpeak(governance.State, sender) || governance.State.KeyOf(sender) is not { } registered || !registered.AsSpan().SequenceEqual(key)) return;
        if (!SpaceSigner.Verify(key, ChatControlSigning.StageGrantStatement(sender, grant.Speaker, grant.Channel, grant.Allowed, grant.Time), grant.Signature)) return;
        if (Stage.SetGrant(grant.Speaker, grant.Channel, grant.Allowed, grant.Time, now)) StageChanged?.Invoke();
    }

    /// <summary>A cada 100 ms: repete a sua mão e as palavras que você deu, e tira o que venceu.</summary>
    private void StageTick(DateTimeOffset now)
    {
        if (Stage.Expire(now)) StageChanged?.Invoke();
        if (VoiceChannel is not { } channel)
        {
            bool had;
            lock (_stageGate)
            {
                had = _handUp || _grantsIssued.Count > 0;
                _handUp = false;
                _grantsIssued.Clear();
            }
            if (had)
            {
                Stage.Clear();
                StageChanged?.Invoke();
            }
            return;
        }
        if (_handUp && !Stage.HasHand(SelfId, channel, now))
        {
            _handUp = false; // recebeu a palavra (a mão baixa sozinha) ou venceu
            StageChanged?.Invoke();
        }
        if (now < _stageNextRepeat) return;
        _stageNextRepeat = now + StageBook.RepeatEvery;
        // Horas assinadas fora da janela de tempo já seriam recusadas: pode esquecê-las (a memória não enche).
        Stage.ForgetStampsBefore((now - StageMaxSkew - StageBook.RepeatEvery).ToUnixTimeMilliseconds());
        if (ControlSigner is not { } signer) return;
        if (_handUp)
        {
            _handTime = Math.Max(now.ToUnixTimeMilliseconds(), _handTime + 1);
            Stage.SetHand(SelfId, channel, true, _handTime, now);
            SendHand(channel, signer, raised: true);
        }
        if (!CanGiveStageFloor) return;
        KeyValuePair<Guid, string>[] issued;
        lock (_stageGate) issued = [.. _grantsIssued];
        foreach (var (speaker, grantChannel) in issued)
        {
            // Só repete enquanto a pessoa continua no canal em que a palavra foi dada.
            if (grantChannel != channel || _peers.Find(speaker) is not { } peer || !peer.Presence.InVoiceChannel(channel))
            {
                lock (_stageGate) _grantsIssued.Remove(speaker);
                continue;
            }
            SendGrant(channel, signer, speaker, true, Math.Max(now.ToUnixTimeMilliseconds(), Stage.LastGrantStamp(speaker) + 1));
        }
    }
}
