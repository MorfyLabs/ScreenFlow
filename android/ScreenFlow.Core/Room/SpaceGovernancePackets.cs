namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.6.0) Pacotes dos cargos dos servidores (tipo <see cref="RoomPacketType.Governance"/>). Só valem dentro de um
/// pacote lacrado com a chave do servidor. O corpo começa com o subtipo: a corrente de certidões do dono ou um lote de
/// registros assinados. Cada pacote cabe no tamanho máximo da sala; listas grandes vão em vários.
/// </summary>
public static partial class RoomPacket
{
    private const byte GovernanceCharters = 1;
    private const byte GovernanceEntries = 2;
    private const byte GovernanceCharterStep = 3;

    /// <summary>
    /// A corrente de certidões do dono, inteira num pacote só (ela precisa começar na geração 0 para ser conferida; por
    /// isso o servidor aceita até <see cref="SpaceGovernance.MaxCharterChain"/> transferências).
    /// </summary>
    public static byte[] GovernanceCharterChain(Guid sender, IReadOnlyList<SpaceCharter> chain)
    {
        // (1.8.3) Só as certidões de sempre cabem aqui; o que vem depois de uma troca por enquete vai uma por pacote.
        var count = Math.Min(chain.TakeWhile(c => c.Proof.Length == 0).Count(), MaxChartersPerPacket);
        var buffer = new byte[HeaderSize + 2 + count * SpaceCharter.WireBytes];
        var offset = WriteHeader(buffer, RoomPacketType.Governance, sender);
        buffer[offset++] = GovernanceCharters;
        buffer[offset++] = (byte)count;
        for (var i = 0; i < count; i++)
        {
            chain[i].Write(buffer.AsSpan(offset, SpaceCharter.WireBytes));
            offset += SpaceCharter.WireBytes;
        }
        return buffer;
    }

    /// <summary>
    /// (1.8.3) As gerações da corrente que vêm depois da primeira com prova de enquete (inclusive ela), cada uma no seu pacote,
    /// em ordem: cada PC aceita a seguinte quando confere a anterior.
    /// </summary>
    public static IReadOnlyList<byte[]> GovernanceCharterSteps(Guid sender, IReadOnlyList<SpaceCharter> chain)
    {
        var packets = new List<byte[]>();
        var first = chain.TakeWhile(c => c.Proof.Length == 0).Count();
        for (var i = first; i < chain.Count; i++)
        {
            var bytes = chain[i].ToBytes();
            var buffer = new byte[HeaderSize + 2 + bytes.Length];
            var offset = WriteHeader(buffer, RoomPacketType.Governance, sender);
            buffer[offset++] = GovernanceCharterStep;
            buffer[offset++] = 1;
            bytes.CopyTo(buffer, offset);
            packets.Add(buffer);
        }
        return packets;
    }

    /// <summary>Quantas certidões cabem num pacote (a corrente inteira precisa ir junto).</summary>
    public const int MaxChartersPerPacket = (MaximumSize - HeaderSize - 2) / SpaceCharter.WireBytes;

    /// <summary>Os registros, em quantos pacotes precisar.</summary>
    public static IReadOnlyList<byte[]> GovernanceEntryBatch(Guid sender, IReadOnlyList<GovernanceEntry> entries)
    {
        var packets = new List<byte[]>();
        var buffer = new byte[MaximumSize];
        var offset = 0;
        var count = 0;
        void Start()
        {
            offset = WriteHeader(buffer, RoomPacketType.Governance, sender);
            buffer[offset++] = GovernanceEntries;
            buffer[offset++] = 0;
            count = 0;
        }
        void Finish()
        {
            if (count == 0) return;
            buffer[HeaderSize + 1] = (byte)count;
            packets.Add(buffer[..offset]);
        }
        Start();
        foreach (var entry in entries)
        {
            var size = entry.WireLength;
            if (HeaderSize + 2 + size > MaximumSize) continue; // nunca acontece com os limites dos registros
            if (offset + size > MaximumSize || count == byte.MaxValue)
            {
                Finish();
                Start();
            }
            offset += entry.Write(buffer.AsSpan(offset));
            count++;
        }
        Finish();
        return packets;
    }

    /// <summary>Lê um pacote de cargos: a corrente de certidões ou os registros (o que não veio fica vazio).</summary>
    public static bool TryReadGovernance(ReadOnlySpan<byte> body, out IReadOnlyList<SpaceCharter> charters, out IReadOnlyList<GovernanceEntry> entries)
    {
        charters = [];
        entries = [];
        if (body.Length < 2) return false;
        var count = body[1];
        switch (body[0])
        {
            case GovernanceCharters:
            {
                if (count == 0 || count > MaxChartersPerPacket || body.Length != 2 + count * SpaceCharter.WireBytes) return false;
                var list = new List<SpaceCharter>(count);
                for (var i = 0; i < count; i++)
                {
                    if (SpaceCharter.Read(body.Slice(2 + i * SpaceCharter.WireBytes, SpaceCharter.WireBytes)) is not { } charter) return false;
                    list.Add(charter);
                }
                charters = list;
                return true;
            }
            case GovernanceCharterStep:
            {
                if (count != 1 || SpaceCharter.Read(body[2..]) is not { } step || step.Epoch < 1) return false;
                charters = [step];
                return true;
            }
            case GovernanceEntries:
            {
                var offset = 2;
                var list = new List<GovernanceEntry>(count);
                for (var i = 0; i < count; i++)
                {
                    if (GovernanceEntry.Read(body, ref offset) is not { } entry) return false;
                    list.Add(entry);
                }
                if (offset != body.Length) return false;
                entries = list;
                return true;
            }
            default:
                return false;
        }
    }
}
