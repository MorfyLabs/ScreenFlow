using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

namespace ScreenFlow.Core.Room;

/// <summary>
/// (1.6.0) O que cada cargo deixa fazer num servidor. O dono do servidor pode tudo, sempre. O cargo "@todos" vale para
/// todo mundo do servidor (o que ele não dá, só quem tem um cargo que dá pode fazer).
/// </summary>
/// <remarks>
/// Os valores vão nos pacotes e no arquivo dos servidores: nunca mude o número de uma permissão, só acrescente.
/// O que é "do servidor" (cargos, expulsar, foto) vai assinado e é conferido por todo mundo. As permissões que só
/// dependem de quem recebe (mandar mensagem, voz, assistir) são cumpridas pelo app de cada pessoa: um app modificado
/// com a chave do servidor ainda lê o que passa por ele. Por isso expulsar e banir também cortam a pessoa das
/// transmissões só para membros (o host confere a assinatura de quem entra).
/// </remarks>
[Flags]
public enum SpacePermission : ulong
{
    None = 0,
    /// <summary>Assistir às transmissões do servidor.</summary>
    ViewStreams = 1UL << 0,
    /// <summary>Transmitir no servidor (tela, câmera, festa de música).</summary>
    Stream = 1UL << 1,
    /// <summary>Mandar mensagens nos canais de texto.</summary>
    SendMessages = 1UL << 2,
    /// <summary>Entrar nos canais de voz.</summary>
    Voice = 1UL << 3,
    /// <summary>Excluir mensagens dos outros (as próprias, todo mundo pode).</summary>
    ManageMessages = 1UL << 4,
    /// <summary>Expulsar (fora por até 24 horas).</summary>
    Kick = 1UL << 5,
    /// <summary>Banir (fora por mais de 24 horas ou para sempre) e tirar o banimento.</summary>
    Ban = 1UL << 6,
    /// <summary>Abrir uma enquete de administração (silenciar, proibir o chat, expulsar, passar o servidor).</summary>
    StartKickPoll = 1UL << 7,
    /// <summary>Votar nas enquetes.</summary>
    VoteKick = 1UL << 8,
    /// <summary>Criar, renomear e apagar canais.</summary>
    ManageChannels = 1UL << 9,
    /// <summary>Criar e mudar cargos abaixo do seu, e dar ou tirar esses cargos das pessoas abaixo de você.</summary>
    ManageRoles = 1UL << 10,
    /// <summary>Mudar o nome, a foto e a cor do servidor.</summary>
    ManageServer = 1UL << 11,
    /// <summary>Mandar o convite do servidor.</summary>
    CreateInvites = 1UL << 12,
    /// <summary>Pedir o controle remoto a quem transmite (quem transmite sempre decide se libera).</summary>
    RequestRemoteControl = 1UL << 13,
    /// <summary>Silenciar os outros na voz.</summary>
    MuteMembers = 1UL << 14,
    /// <summary>(1.7.0) Mandar e apagar os emojis do servidor.</summary>
    ManageEmojis = 1UL << 15,
    /// <summary>Todas as permissões (menos ser o dono: transferir o servidor é só do dono).</summary>
    Administrator = 1UL << 30,
}

/// <summary>(1.6.0) Os conjuntos de permissões e os nomes que aparecem na tela.</summary>
public static class SpacePermissions
{
    /// <summary>Todas as permissões que existem nesta versão.</summary>
    public const SpacePermission All = SpacePermission.ViewStreams | SpacePermission.Stream | SpacePermission.SendMessages | SpacePermission.Voice
        | SpacePermission.ManageMessages | SpacePermission.Kick | SpacePermission.Ban | SpacePermission.StartKickPoll | SpacePermission.VoteKick
        | SpacePermission.ManageChannels | SpacePermission.ManageRoles | SpacePermission.ManageServer | SpacePermission.CreateInvites
        | SpacePermission.RequestRemoteControl | SpacePermission.MuteMembers | SpacePermission.ManageEmojis | SpacePermission.Administrator;

    /// <summary>
    /// O que o "@todos" dá enquanto o dono não muda: o que todo mundo já fazia na 1.5 (canais livres, transmitir,
    /// chat, voz, convites) e as enquetes de expulsão. Expulsar, banir, cargos e foto ficam com o dono.
    /// </summary>
    public const SpacePermission EveryoneDefault = SpacePermission.ViewStreams | SpacePermission.Stream | SpacePermission.SendMessages
        | SpacePermission.Voice | SpacePermission.StartKickPoll | SpacePermission.VoteKick | SpacePermission.ManageChannels
        | SpacePermission.CreateInvites | SpacePermission.RequestRemoteControl;

    /// <summary>As permissões que deixam mudar o servidor (quem tem alguma delas assina o que faz).</summary>
    public const SpacePermission Governing = SpacePermission.ManageRoles | SpacePermission.Kick | SpacePermission.Ban | SpacePermission.ManageServer
        | SpacePermission.ManageEmojis | SpacePermission.Administrator;

    /// <summary>Só as permissões que existem; com <see cref="SpacePermission.Administrator"/>, todas.</summary>
    public static SpacePermission Expand(SpacePermission permissions)
    {
        permissions &= All;
        return permissions.HasFlag(SpacePermission.Administrator) ? All : permissions;
    }

    /// <summary>Cada permissão com o nome e a explicação que aparecem na tela de cargos, na ordem da tela.</summary>
    public static IReadOnlyList<(SpacePermission Permission, string Name, string Description)> Catalog { get; } =
    [
        (SpacePermission.Administrator, "Administrador", "Pode tudo, menos transferir o servidor (isso é só do dono)."),
        (SpacePermission.ManageServer, "Gerenciar o servidor", "Muda o nome, a foto e a cor do servidor."),
        (SpacePermission.ManageRoles, "Gerenciar cargos", "Cria e muda cargos abaixo do seu, e dá ou tira esses cargos de quem está abaixo."),
        (SpacePermission.ManageEmojis, "Gerenciar emojis", "Manda e apaga os emojis do servidor (imagens que todo mundo usa no chat e nas reações)."),
        (SpacePermission.ManageChannels, "Gerenciar canais", "Cria, renomeia e apaga canais de texto e de voz."),
        (SpacePermission.Kick, "Expulsar", "Tira alguém do servidor por até 24 horas."),
        (SpacePermission.Ban, "Banir", "Tira alguém do servidor por mais tempo ou para sempre, e desfaz banimentos."),
        (SpacePermission.ManageMessages, "Excluir mensagens dos outros", "Apaga mensagens de quem está abaixo (as suas, todo mundo apaga)."),
        (SpacePermission.MuteMembers, "Silenciar na voz", "Deixa alguém sem microfone na voz do servidor."),
        (SpacePermission.StartKickPoll, "Abrir enquetes", "Pergunta ao servidor se algo deve mudar: silenciar, proibir o chat, expulsar ou passar o servidor."),
        (SpacePermission.VoteKick, "Votar em enquetes", "Conta como voto nas enquetes (o dono vale 2 pontos, os outros 1)."),
        (SpacePermission.Stream, "Transmitir", "Transmite tela, câmera ou festa de música para o servidor."),
        (SpacePermission.ViewStreams, "Assistir", "Assiste às transmissões do servidor."),
        (SpacePermission.RequestRemoteControl, "Pedir controle remoto", "Pede para mexer no PC de quem transmite (quem transmite decide)."),
        (SpacePermission.SendMessages, "Mandar mensagens", "Escreve nos canais de texto."),
        (SpacePermission.Voice, "Entrar na voz", "Entra nos canais de voz."),
        (SpacePermission.CreateInvites, "Convidar", "Copia e manda o convite do servidor."),
    ];
}

/// <summary>
/// (1.6.0) Um cargo do servidor. <see cref="Position"/> é a altura na lista: quem tem um cargo mais alto manda em quem
/// está abaixo (como no Discord). O "@todos" tem a posição 0 e não pode ser apagado; o dono fica acima de todos.
/// </summary>
public sealed record SpaceRole(string Id, string Name, int Color, SpacePermission Permissions, int Position)
{
    public const string EveryoneId = "todos";
    public const string EveryoneName = "@todos";
    public const int IdLength = 12;
    public const int MaxNameLength = 32;
    public const int MaxPosition = 9999;

    public bool IsEveryone => Id == EveryoneId;

    /// <summary>As permissões de verdade (com <see cref="SpacePermission.Administrator"/>, todas).</summary>
    public SpacePermission Effective => SpacePermissions.Expand(Permissions);

    public static SpaceRole Everyone(SpacePermission permissions = SpacePermissions.EveryoneDefault)
        => new(EveryoneId, EveryoneName, 0, permissions & SpacePermissions.All, 0);

    public static bool IsValidId(string? id)
        => id == EveryoneId || (id is { Length: IdLength } && id.All(c => c is (>= '0' and <= '9') or (>= 'a' and <= 'f')));

    public static string NewId() => Convert.ToHexString(RandomNumberGenerator.GetBytes(IdLength / 2)).ToLowerInvariant();

    /// <summary>Nome do cargo: sem caracteres de controle nem invisíveis, sem espaços sobrando, até 32 letras.</summary>
    public static string CleanName(string? name)
    {
        var clean = RoomPacket.CleanName(name);
        if (clean.Length > MaxNameLength) clean = clean[..(char.IsHighSurrogate(clean[MaxNameLength - 1]) ? MaxNameLength - 1 : MaxNameLength)].TrimEnd();
        return clean;
    }
}

/// <summary>(1.6.0) O que um registro de cargos muda (o tipo da chave do registro).</summary>
public enum GovernanceKind : byte
{
    /// <summary>Um cargo (chave: o id do cargo).</summary>
    Role = 1,
    /// <summary>Os cargos de uma pessoa (chave: o id da pessoa).</summary>
    Member = 2,
    /// <summary>Expulsão ou banimento de uma pessoa (chave: o id da pessoa).</summary>
    Sanction = 3,
    /// <summary>Nome, foto e cor do servidor (chave: "perfil").</summary>
    Profile = 4,
    /// <summary>(1.7.0) Um emoji do servidor (chave: "emoji" e o número do lugar, de 1 a <see cref="SpaceEmojis.MaxPerServer"/>).</summary>
    Emoji = 5,
    /// <summary>
    /// (1.8.3) Um castigo por tempo decidido numa enquete de administração (chave: o id da pessoa, ":" e o número da ação):
    /// microfone silenciado, chat proibido, fora da chamada de voz. Só vale com a prova da enquete.
    /// </summary>
    Decree = 6,
}

/// <summary>(1.8.3) Um castigo por tempo decidido por enquete: a ação, até quando vale (ms desde 1970) e a prova assinada dos votos.</summary>
public sealed record SpaceDecree(AdminAction Action, long Until, byte[] Proof, string Text = "")
{
    /// <summary>Quando o registro foi assinado (não vai no pacote: vem do registro; serve para saber o que é mais novo).</summary>
    public long Version { get; init; }

    /// <summary>O pedido que a prova diz (a pessoa, o argumento e a duração).</summary>
    public AdminActionSpec? Spec => AdminPolls.SpecOf(Proof);

    public bool ActiveAt(DateTimeOffset now) => Until > now.ToUnixTimeMilliseconds();
}

/// <summary>(1.7.0) Um emoji do servidor: o lugar (o número que vai nas reações), o nome (":nome:" no chat) e a imagem.</summary>
public sealed record SpaceEmoji(int Slot, string Name, RoomBlobRef Icon)
{
    /// <summary>O texto que se digita no chat para usar o emoji.</summary>
    public string Code => $":{Name}:";

    /// <summary>O número que a reação com este emoji leva na rede (depois dos emojis de <see cref="ChatReactionSet"/>).</summary>
    public int ReactionIndex => SpaceEmojis.ReactionBase + Slot - 1;
}

/// <summary>(1.7.0) O que um registro de emoji diz (apagado: sem nome nem imagem).</summary>
public sealed record EmojiDefinition(string Name, RoomBlobRef? Icon, bool Deleted);

/// <summary>(1.7.0) As regras dos emojis do servidor.</summary>
public static partial class SpaceEmojis
{
    public const int MaxPerServer = 50;
    public const int MinNameLength = 2;
    public const int MaxNameLength = 24;
    /// <summary>O tamanho máximo do arquivo (PNG pequeno, igual ao da foto do servidor).</summary>
    public const int MaxBytes = SpaceProfile.MaxIconBytes;
    /// <summary>O primeiro número de reação de um emoji de servidor (os de <see cref="ChatReactionSet"/> vêm antes).</summary>
    public const int ReactionBase = 64;
    private const string KeyPrefix = "emoji";

    public static string KeyOf(int slot) => KeyPrefix + slot.ToString(System.Globalization.CultureInfo.InvariantCulture);

    public static bool TrySlot(string? key, out int slot)
    {
        slot = 0;
        if (key is null || !key.StartsWith(KeyPrefix, StringComparison.Ordinal) || key.Length > KeyPrefix.Length + 2) return false;
        var digits = key[KeyPrefix.Length..];
        if (digits.Length == 0 || digits[0] == '0' || !digits.All(char.IsAsciiDigit)) return false;
        slot = int.Parse(digits, System.Globalization.CultureInfo.InvariantCulture);
        return slot is >= 1 and <= MaxPerServer;
    }

    /// <summary>De um número de reação ao lugar do emoji do servidor (false se é um dos emojis comuns ou passou do limite).</summary>
    public static bool TrySlotOfReaction(int reaction, out int slot)
    {
        slot = reaction - ReactionBase + 1;
        return reaction >= ReactionBase && slot <= MaxPerServer;
    }

    /// <summary>O nome como vale: minúsculas, números e "_" (letras com acento e outros símbolos são tirados). Vazio se sobrou pouco.</summary>
    public static string CleanName(string? name)
    {
        if (string.IsNullOrWhiteSpace(name)) return string.Empty;
        var builder = new StringBuilder(name.Length);
        foreach (var c in name.Trim().ToLowerInvariant())
            if (char.IsAsciiLetterLower(c) || char.IsAsciiDigit(c) || c == '_') builder.Append(c);
        var clean = builder.ToString();
        return clean.Length > MaxNameLength ? clean[..MaxNameLength] : clean;
    }

    [GeneratedRegex(":([a-z0-9_]{2,24}):")]
    private static partial Regex Token();

    /// <summary>Os pedaços do texto com os ":nome:" dos emojis do servidor separados (<paramref name="emojis"/>: nome para emoji).</summary>
    public static IReadOnlyList<(string Text, SpaceEmoji? Emoji)> Split(string? text, Func<string, SpaceEmoji?> emojis)
    {
        if (string.IsNullOrEmpty(text)) return [];
        var parts = new List<(string, SpaceEmoji?)>();
        var last = 0;
        var used = 0;
        foreach (Match match in Token().Matches(text))
        {
            if (used >= 30 || emojis(match.Groups[1].Value) is not { } emoji) continue;
            if (match.Index > last) parts.Add((text[last..match.Index], null));
            parts.Add((match.Value, emoji));
            last = match.Index + match.Length;
            used++;
        }
        if (last < text.Length) parts.Add((text[last..], null));
        return parts;
    }
}

/// <summary>(1.6.0) A definição de um cargo, como vai no registro.</summary>
public sealed record RoleDefinition(string Name, int Color, SpacePermission Permissions, int Position, bool Deleted = false);

/// <summary>
/// (1.6.0) Os cargos de uma pessoa. <see cref="Key"/> é a chave de assinatura dela (65 bytes, ou vazio): quem dá o
/// cargo diz qual chave é da pessoa, e é com ela que se confere o que a pessoa assinar com o poder do cargo.
/// </summary>
public sealed record MemberGrant(byte[] Key, IReadOnlyList<string> Roles);

/// <summary>
/// (1.6.0) Expulsão ou banimento. <see cref="Until"/> é a hora (ms desde 1970) em que a pessoa pode voltar:
/// <see cref="Permanent"/> é para sempre e 0 desfaz. <see cref="Proof"/> é o resultado de uma enquete (vazio quando
/// quem assina tem a permissão), conferido por <see cref="SpaceGovernance.PollProofValidator"/>.
/// </summary>
public sealed record SpaceSanction(long Until, string Reason, byte[] Proof)
{
    public const long Permanent = long.MaxValue;
    public const int MaxReasonLength = 120;
    public const int MaxProofBytes = 900;

    public bool Lifted => Until == 0;
    public bool IsPermanent => Until == Permanent;

    public bool ActiveAt(DateTimeOffset now) => !Lifted && (IsPermanent || Until > now.ToUnixTimeMilliseconds());
}

/// <summary>(1.6.0) Nome, foto e cor do servidor, iguais para todo mundo (quem tem "Gerenciar o servidor" muda).</summary>
public sealed record SpaceProfile(string Name, RoomBlobRef? Icon, int Color)
{
    /// <summary>A foto do servidor: até 96 KB (o mesmo da foto de perfil), PNG ou JPEG quadrado.</summary>
    public const int MaxIconBytes = RoomBlob.MaxAvatarBytes;
}

/// <summary>(1.6.0) Quem o convite diz que é o dono (id e o começo do hash da chave dele), para ninguém se passar por ele.</summary>
public sealed record SpaceOwnerHint(Guid Owner, byte[] KeyHash)
{
    public bool Matches(SpaceCharter charter)
        => charter.Owner == Owner && KeyHash.Length == 8 && SpaceSigner.ShortHash(charter.OwnerKey).AsSpan().SequenceEqual(KeyHash);

    public override string ToString() => $"{Owner:N}:{Convert.ToHexString(KeyHash).ToLowerInvariant()}";

    public static SpaceOwnerHint? Parse(string? text)
    {
        if (text is null) return null;
        var parts = text.Split(':');
        if (parts.Length != 2 || !Guid.TryParseExact(parts[0], "N", out var owner) || owner == Guid.Empty || parts[1].Length != 16) return null;
        try { return new SpaceOwnerHint(owner, Convert.FromHexString(parts[1])); }
        catch (FormatException) { return null; }
    }
}

/// <summary>
/// (1.6.0) A certidão do dono do servidor: quem é o dono e a chave dele, assinada. A primeira (geração 0) é assinada
/// pelo próprio dono quando ele cria o servidor; cada transferência é uma geração nova assinada pelo dono anterior.
/// </summary>
public sealed class SpaceCharter
{
    public const int WireBytes = 16 + SpaceSigner.PublicKeyBytes + 8 + 4 + SpaceSigner.SignatureBytes;

    public SpaceCharter(Guid owner, byte[] ownerKey, long created, int epoch, byte[] signature, byte[]? proof = null)
    {
        Owner = owner;
        OwnerKey = ownerKey;
        Created = created;
        Epoch = epoch;
        Signature = signature;
        Proof = proof ?? [];
    }

    /// <summary>
    /// (1.8.3) Vazio nas certidões de sempre (assinadas pelo dono anterior). Numa troca de dono decidida por enquete, é a prova
    /// dos votos e a assinatura é de quem abriu a enquete (veja <see cref="SpaceGovernance.TransferByPoll"/>).
    /// </summary>
    public byte[] Proof { get; }

    /// <summary>Tamanho em bytes de <see cref="ToBytes"/> (com a prova, se houver).</summary>
    public int WireLength => WireBytes + (Proof.Length > 0 ? 2 + Proof.Length : 0);

    public Guid Owner { get; }
    public byte[] OwnerKey { get; }
    public long Created { get; }
    public int Epoch { get; }
    public byte[] Signature { get; }

    public string OwnerFingerprint => SpaceSigner.Fingerprint(OwnerKey);

    public bool SameAs(SpaceCharter other)
        => Owner == other.Owner && Created == other.Created && Epoch == other.Epoch && OwnerKey.AsSpan().SequenceEqual(other.OwnerKey)
           && Signature.AsSpan().SequenceEqual(other.Signature) && Proof.AsSpan().SequenceEqual(other.Proof);

    internal static byte[] SignedData(ReadOnlySpan<byte> tag, Guid owner, ReadOnlySpan<byte> ownerKey, long created, int epoch, ReadOnlySpan<byte> proof = default)
    {
        // Sem prova os bytes são os mesmos de sempre; com prova, o resumo dela entra no que se assina.
        var data = new byte[10 + tag.Length + 16 + ownerKey.Length + 12 + (proof.IsEmpty ? 0 : 32)];
        "SFCHARTER1"u8.CopyTo(data);
        var offset = 10;
        tag.CopyTo(data.AsSpan(offset)); offset += tag.Length;
        owner.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        ownerKey.CopyTo(data.AsSpan(offset)); offset += ownerKey.Length;
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(offset), created); offset += 8;
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(offset), epoch); offset += 4;
        if (!proof.IsEmpty) SHA256.HashData(proof, data.AsSpan(offset, 32));
        return data;
    }

    /// <summary>
    /// (1.8.3) A certidão de uma troca de dono decidida por enquete: <paramref name="initiator"/> (quem abriu a enquete) assina
    /// com a prova dos votos no lugar da assinatura do dono anterior.
    /// </summary>
    public static SpaceCharter TransferByProof(ReadOnlySpan<byte> tag, SpaceCharter previous, SpaceSigner initiator, Guid newOwner, byte[] newOwnerKey, byte[] proof, DateTimeOffset now, long notBefore)
    {
        var created = Math.Max(Math.Max(now.ToUnixTimeMilliseconds(), notBefore), previous.Created + 1);
        var epoch = previous.Epoch + 1;
        return new SpaceCharter(newOwner, newOwnerKey, created, epoch, initiator.Sign(SignedData(tag, newOwner, newOwnerKey, created, epoch, proof)), proof);
    }

    /// <summary>A certidão da geração 0: <paramref name="signer"/> é o dono.</summary>
    public static SpaceCharter Create(ReadOnlySpan<byte> tag, SpaceSigner signer, Guid owner, DateTimeOffset now)
    {
        var created = now.ToUnixTimeMilliseconds();
        return new SpaceCharter(owner, signer.PublicKey, created, 0, signer.Sign(SignedData(tag, owner, signer.PublicKey, created, 0)));
    }

    /// <summary>Transfere: <paramref name="currentOwner"/> assina a geração seguinte com o novo dono.</summary>
    public static SpaceCharter Transfer(ReadOnlySpan<byte> tag, SpaceCharter previous, SpaceSigner currentOwner, Guid newOwner, byte[] newOwnerKey, DateTimeOffset now)
    {
        var created = Math.Max(now.ToUnixTimeMilliseconds(), previous.Created + 1);
        var epoch = previous.Epoch + 1;
        return new SpaceCharter(newOwner, newOwnerKey, created, epoch, currentOwner.Sign(SignedData(tag, newOwner, newOwnerKey, created, epoch)));
    }

    /// <summary>
    /// A corrente de certidões é válida: começa na geração 0 assinada pelo próprio dono e cada uma seguinte foi assinada
    /// pelo dono da anterior, com a hora sempre andando para frente.
    /// </summary>
    public static bool IsValidChain(ReadOnlySpan<byte> tag, IReadOnlyList<SpaceCharter> chain)
    {
        if (chain.Count == 0 || chain.Count > SpaceGovernance.MaxCharterChain) return false;
        for (var i = 0; i < chain.Count; i++)
        {
            var charter = chain[i];
            if (charter.Proof.Length > 0) return false; // troca por enquete só se confere com o estado do servidor (SpaceGovernance)
            if (charter.Epoch != i || charter.Owner == Guid.Empty || !SpaceSigner.IsValidPublicKey(charter.OwnerKey) || charter.Created <= 0) return false;
            var signer = i == 0 ? charter.OwnerKey : chain[i - 1].OwnerKey;
            if (i > 0 && charter.Created <= chain[i - 1].Created) return false;
            if (!SpaceSigner.Verify(signer, SignedData(tag, charter.Owner, charter.OwnerKey, charter.Created, charter.Epoch), charter.Signature)) return false;
        }
        return true;
    }

    public void Write(Span<byte> destination)
    {
        Owner.TryWriteBytes(destination[..16], bigEndian: true, out _);
        OwnerKey.CopyTo(destination[16..]);
        BinaryPrimitives.WriteInt64BigEndian(destination[(16 + SpaceSigner.PublicKeyBytes)..], Created);
        BinaryPrimitives.WriteInt32BigEndian(destination[(24 + SpaceSigner.PublicKeyBytes)..], Epoch);
        Signature.CopyTo(destination[(28 + SpaceSigner.PublicKeyBytes)..]);
    }

    public byte[] ToBytes()
    {
        var bytes = new byte[WireLength];
        Write(bytes);
        if (Proof.Length > 0)
        {
            BinaryPrimitives.WriteUInt16BigEndian(bytes.AsSpan(WireBytes), (ushort)Proof.Length);
            Proof.CopyTo(bytes, WireBytes + 2);
        }
        return bytes;
    }

    public static SpaceCharter? Read(ReadOnlySpan<byte> data)
    {
        if (data.Length < WireBytes) return null;
        byte[] proof = [];
        if (data.Length > WireBytes)
        {
            if (data.Length < WireBytes + 3) return null;
            var length = BinaryPrimitives.ReadUInt16BigEndian(data[WireBytes..]);
            if (length == 0 || length > GovernanceEntry.MaxPayloadBytes || data.Length != WireBytes + 2 + length) return null;
            proof = data.Slice(WireBytes + 2, length).ToArray();
            data = data[..WireBytes];
        }
        var owner = new Guid(data[..16], bigEndian: true);
        var key = data.Slice(16, SpaceSigner.PublicKeyBytes).ToArray();
        var created = BinaryPrimitives.ReadInt64BigEndian(data[(16 + SpaceSigner.PublicKeyBytes)..]);
        var epoch = BinaryPrimitives.ReadInt32BigEndian(data[(24 + SpaceSigner.PublicKeyBytes)..]);
        var signature = data[(28 + SpaceSigner.PublicKeyBytes)..].ToArray();
        return owner == Guid.Empty || !SpaceSigner.IsValidPublicKey(key) || epoch < 0 ? null : new SpaceCharter(owner, key, created, epoch, signature, proof);
    }
}

/// <summary>
/// (1.6.0) Um registro assinado dos cargos do servidor: o que muda (<see cref="Kind"/> e <see cref="Key"/>), quando
/// (<see cref="Version"/>, ms), quem assinou e o conteúdo. Cada PC guarda os registros, manda para quem chega e
/// calcula o mesmo resultado (<see cref="SpaceGovernance.State"/>), mesmo com o dono desligado.
/// </summary>
public sealed class GovernanceEntry
{
    public const int MaxKeyBytes = 40;
    public const int MaxPayloadBytes = 1000;
    public const string ProfileKey = "perfil";
    private string? _id;

    public GovernanceEntry(GovernanceKind kind, string key, long version, Guid author, byte[] payload, byte[] signature)
    {
        Kind = kind;
        Key = key;
        Version = version;
        Author = author;
        Payload = payload;
        Signature = signature;
    }

    public GovernanceKind Kind { get; }
    public string Key { get; }
    public long Version { get; }
    public Guid Author { get; }
    public byte[] Payload { get; }
    public byte[] Signature { get; }

    /// <summary>Identifica o registro (SHA-256 dos bytes, com a assinatura): o mesmo registro tem o mesmo id em todo PC.</summary>
    public string Id => _id ??= Convert.ToHexString(SHA256.HashData(ToBytes())).ToLowerInvariant();

    /// <summary>O id da pessoa (nos registros de cargos de uma pessoa e de expulsão).</summary>
    public Guid? Target => Kind is GovernanceKind.Member or GovernanceKind.Sanction && Guid.TryParseExact(Key, "N", out var id) && id != Guid.Empty ? id
        : Kind == GovernanceKind.Decree && DecreeKey.TryParse(Key, out var who, out _) ? who : null;

    /// <summary>A chave e o tipo têm o formato certo.</summary>
    public bool HasValidKey => Kind switch
    {
        GovernanceKind.Role => SpaceRole.IsValidId(Key),
        GovernanceKind.Member or GovernanceKind.Sanction or GovernanceKind.Decree => Target is not null,
        GovernanceKind.Profile => Key == ProfileKey,
        GovernanceKind.Emoji => SpaceEmojis.TrySlot(Key, out _),
        _ => false,
    };

    internal static byte[] SignedData(ReadOnlySpan<byte> tag, GovernanceKind kind, string key, long version, Guid author, ReadOnlySpan<byte> payload)
    {
        var keyBytes = Encoding.ASCII.GetBytes(key);
        var data = new byte[6 + tag.Length + 1 + 1 + keyBytes.Length + 8 + 16 + 2 + payload.Length];
        "SFGOV1"u8.CopyTo(data);
        var offset = 6;
        tag.CopyTo(data.AsSpan(offset)); offset += tag.Length;
        data[offset++] = (byte)kind;
        data[offset++] = (byte)keyBytes.Length;
        keyBytes.CopyTo(data, offset); offset += keyBytes.Length;
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(offset), version); offset += 8;
        author.TryWriteBytes(data.AsSpan(offset, 16), bigEndian: true, out _); offset += 16;
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(offset), (ushort)payload.Length); offset += 2;
        payload.CopyTo(data.AsSpan(offset));
        return data;
    }

    /// <summary>Monta e assina um registro.</summary>
    public static GovernanceEntry Create(ReadOnlySpan<byte> tag, SpaceSigner signer, GovernanceKind kind, string key, long version, Guid author, byte[] payload)
        => new(kind, key, version, author, payload, signer.Sign(SignedData(tag, kind, key, version, author, payload)));

    /// <summary>A assinatura bate com <paramref name="publicKey"/>.</summary>
    public bool VerifyWith(ReadOnlySpan<byte> tag, ReadOnlySpan<byte> publicKey)
        => SpaceSigner.Verify(publicKey, SignedData(tag, Kind, Key, Version, Author, Payload), Signature);

    public int WireLength => 1 + 1 + Encoding.ASCII.GetByteCount(Key) + 8 + 16 + 2 + Payload.Length + SpaceSigner.SignatureBytes;

    public int Write(Span<byte> destination)
    {
        var keyBytes = Encoding.ASCII.GetBytes(Key);
        var offset = 0;
        destination[offset++] = (byte)Kind;
        destination[offset++] = (byte)keyBytes.Length;
        keyBytes.CopyTo(destination[offset..]); offset += keyBytes.Length;
        BinaryPrimitives.WriteInt64BigEndian(destination[offset..], Version); offset += 8;
        Author.TryWriteBytes(destination.Slice(offset, 16), bigEndian: true, out _); offset += 16;
        BinaryPrimitives.WriteUInt16BigEndian(destination[offset..], (ushort)Payload.Length); offset += 2;
        Payload.CopyTo(destination[offset..]); offset += Payload.Length;
        Signature.CopyTo(destination[offset..]); offset += Signature.Length;
        return offset;
    }

    public byte[] ToBytes()
    {
        var bytes = new byte[WireLength];
        Write(bytes);
        return bytes;
    }

    /// <summary>Lê um registro a partir de <paramref name="offset"/> (que anda). Null se estiver malformado.</summary>
    public static GovernanceEntry? Read(ReadOnlySpan<byte> data, ref int offset)
    {
        if (offset + 2 > data.Length) return null;
        var kind = (GovernanceKind)data[offset];
        var keyLength = data[offset + 1];
        if (keyLength == 0 || keyLength > MaxKeyBytes || offset + 2 + keyLength + 26 > data.Length) return null;
        var start = offset + 2;
        foreach (var b in data.Slice(start, keyLength)) if (b is < 0x21 or > 0x7E) return null;
        var key = Encoding.ASCII.GetString(data.Slice(start, keyLength));
        var at = start + keyLength;
        var version = BinaryPrimitives.ReadInt64BigEndian(data[at..]); at += 8;
        var author = new Guid(data.Slice(at, 16), bigEndian: true); at += 16;
        var payloadLength = BinaryPrimitives.ReadUInt16BigEndian(data[at..]); at += 2;
        if (payloadLength > MaxPayloadBytes || at + payloadLength + SpaceSigner.SignatureBytes > data.Length) return null;
        var payload = data.Slice(at, payloadLength).ToArray(); at += payloadLength;
        var signature = data.Slice(at, SpaceSigner.SignatureBytes).ToArray(); at += SpaceSigner.SignatureBytes;
        offset = at;
        var entry = new GovernanceEntry(kind, key, version, author, payload, signature);
        return Enum.IsDefined(kind) && author != Guid.Empty && version > 0 && entry.HasValidKey ? entry : null;
    }

    public static GovernanceEntry? FromBytes(ReadOnlySpan<byte> data)
    {
        var offset = 0;
        var entry = Read(data, ref offset);
        return entry is not null && offset == data.Length ? entry : null;
    }
}

/// <summary>(1.8.3) A chave de um registro de castigo por enquete: a pessoa e a ação.</summary>
public static class DecreeKey
{
    public static string Of(Guid target, AdminAction action) => target.ToString("N") + ":" + ((byte)action).ToString(System.Globalization.CultureInfo.InvariantCulture);

    public static bool TryParse(string key, out Guid target, out AdminAction action)
    {
        target = Guid.Empty;
        action = 0;
        if (key.Length < 34 || key[32] != ':' || !Guid.TryParseExact(key[..32], "N", out target) || target == Guid.Empty) return false;
        if (!byte.TryParse(key.AsSpan(33), System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out var number) || !Enum.IsDefined((AdminAction)number)) return false;
        action = (AdminAction)number;
        return true;
    }
}

/// <summary>(1.6.0) O conteúdo de cada tipo de registro, em bytes.</summary>
public static class GovernancePayload
{
    private const byte DeletedFlag = 1;
    /// <summary>O texto de um registro de enquete (nome novo do servidor, canal, cargo) cabe nisto.</summary>
    public const int MaxDecreeTextBytes = 100;

    public static byte[] Role(RoleDefinition role)
    {
        var name = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(SpaceRole.CleanName(role.Name), SpaceRole.MaxNameLength * 4));
        var data = new byte[1 + name.Length + 4 + 8 + 4 + 1];
        var offset = 0;
        data[offset++] = (byte)name.Length;
        name.CopyTo(data, offset); offset += name.Length;
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(offset), role.Color & 0xFFFFFF); offset += 4;
        BinaryPrimitives.WriteUInt64BigEndian(data.AsSpan(offset), (ulong)(role.Permissions & SpacePermissions.All)); offset += 8;
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(offset), role.Position); offset += 4;
        data[offset] = role.Deleted ? DeletedFlag : (byte)0;
        return data;
    }

    public static RoleDefinition? ReadRole(ReadOnlySpan<byte> data)
    {
        if (data.Length < 1) return null;
        var nameLength = data[0];
        if (data.Length != 1 + nameLength + 17) return null;
        string name;
        try { name = new UTF8Encoding(false, true).GetString(data.Slice(1, nameLength)); }
        catch (DecoderFallbackException) { return null; }
        var offset = 1 + nameLength;
        var color = BinaryPrimitives.ReadInt32BigEndian(data[offset..]) & 0xFFFFFF; offset += 4;
        var permissions = (SpacePermission)BinaryPrimitives.ReadUInt64BigEndian(data[offset..]) & SpacePermissions.All; offset += 8;
        var position = BinaryPrimitives.ReadInt32BigEndian(data[offset..]); offset += 4;
        var deleted = (data[offset] & DeletedFlag) != 0;
        var clean = SpaceRole.CleanName(name);
        if (position is < 0 or > SpaceRole.MaxPosition || (!deleted && clean.Length == 0)) return null;
        return new RoleDefinition(clean, color, permissions, position, deleted);
    }

    public static byte[] Member(MemberGrant grant)
    {
        var roles = grant.Roles.Where(SpaceRole.IsValidId).Where(r => r != SpaceRole.EveryoneId).Distinct(StringComparer.Ordinal)
            .Order(StringComparer.Ordinal).Take(SpaceGovernance.MaxRolesPerMember).ToList();
        var key = SpaceSigner.IsValidPublicKey(grant.Key) ? grant.Key : [];
        var data = new byte[1 + key.Length + 1 + roles.Count * (1 + SpaceRole.IdLength)];
        var offset = 0;
        data[offset++] = (byte)key.Length;
        key.CopyTo(data, offset); offset += key.Length;
        data[offset++] = (byte)roles.Count;
        foreach (var role in roles)
        {
            var bytes = Encoding.ASCII.GetBytes(role);
            data[offset++] = (byte)bytes.Length;
            bytes.CopyTo(data, offset); offset += bytes.Length;
        }
        return data[..offset];
    }

    public static MemberGrant? ReadMember(ReadOnlySpan<byte> data)
    {
        if (data.Length < 2) return null;
        var keyLength = data[0];
        if (keyLength is not 0 and not SpaceSigner.PublicKeyBytes || data.Length < 2 + keyLength) return null;
        var key = data.Slice(1, keyLength).ToArray();
        if (keyLength > 0 && !SpaceSigner.IsValidPublicKey(key)) return null;
        var offset = 1 + keyLength;
        var count = data[offset++];
        if (count > SpaceGovernance.MaxRolesPerMember) return null;
        var roles = new List<string>(count);
        for (var i = 0; i < count; i++)
        {
            if (offset >= data.Length) return null;
            var length = data[offset++];
            if (offset + length > data.Length) return null;
            var id = Encoding.ASCII.GetString(data.Slice(offset, length));
            offset += length;
            if (!SpaceRole.IsValidId(id) || id == SpaceRole.EveryoneId) return null;
            if (!roles.Contains(id)) roles.Add(id);
        }
        return offset == data.Length ? new MemberGrant(key, roles) : null;
    }

    public static byte[] Sanction(SpaceSanction sanction)
    {
        var reason = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(CleanReason(sanction.Reason), 255));
        var proof = sanction.Proof.Length <= SpaceSanction.MaxProofBytes ? sanction.Proof : [];
        var data = new byte[8 + 1 + reason.Length + 2 + proof.Length];
        BinaryPrimitives.WriteInt64BigEndian(data, sanction.Until);
        data[8] = (byte)reason.Length;
        reason.CopyTo(data, 9);
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(9 + reason.Length), (ushort)proof.Length);
        proof.CopyTo(data, 11 + reason.Length);
        return data;
    }

    public static SpaceSanction? ReadSanction(ReadOnlySpan<byte> data)
    {
        if (data.Length < 11) return null;
        var until = BinaryPrimitives.ReadInt64BigEndian(data);
        var reasonLength = data[8];
        if (data.Length < 11 + reasonLength) return null;
        string reason;
        try { reason = new UTF8Encoding(false, true).GetString(data.Slice(9, reasonLength)); }
        catch (DecoderFallbackException) { return null; }
        var proofLength = BinaryPrimitives.ReadUInt16BigEndian(data[(9 + reasonLength)..]);
        if (proofLength > SpaceSanction.MaxProofBytes || data.Length != 11 + reasonLength + proofLength || until < 0) return null;
        return new SpaceSanction(until, CleanReason(reason), data.Slice(11 + reasonLength, proofLength).ToArray());
    }

    public static byte[] Decree(SpaceDecree decree)
    {
        var text = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(decree.Text, MaxDecreeTextBytes));
        var data = new byte[1 + 8 + 2 + decree.Proof.Length + 1 + text.Length];
        data[0] = (byte)decree.Action;
        BinaryPrimitives.WriteInt64BigEndian(data.AsSpan(1), decree.Until);
        BinaryPrimitives.WriteUInt16BigEndian(data.AsSpan(9), (ushort)decree.Proof.Length);
        decree.Proof.CopyTo(data, 11);
        data[11 + decree.Proof.Length] = (byte)text.Length;
        text.CopyTo(data, 12 + decree.Proof.Length);
        return data;
    }

    public static SpaceDecree? ReadDecree(ReadOnlySpan<byte> data)
    {
        if (data.Length < 12 || !Enum.IsDefined((AdminAction)data[0])) return null;
        var proofLength = BinaryPrimitives.ReadUInt16BigEndian(data[9..]);
        if (data.Length < 12 + proofLength) return null;
        int textLength = data[11 + proofLength];
        if (data.Length != 12 + proofLength + textLength || textLength > MaxDecreeTextBytes) return null;
        return new SpaceDecree((AdminAction)data[0], BinaryPrimitives.ReadInt64BigEndian(data[1..]), data.Slice(11, proofLength).ToArray(),
            Encoding.UTF8.GetString(data.Slice(12 + proofLength, textLength)));
    }

    public static byte[] Profile(SpaceProfile profile)
    {
        var name = Encoding.UTF8.GetBytes(RoomPacket.TrimToBytes(RoomSpace.CleanName(profile.Name), RoomSpace.MaxNameLength * 4));
        var hasIcon = profile.Icon is { } icon && RoomBlob.TryParseId(icon.Id, out _) && icon.Size is > 0 and <= SpaceProfile.MaxIconBytes;
        var data = new byte[1 + name.Length + 1 + (hasIcon ? RoomBlob.IdBytes + 4 : 0) + 4];
        var offset = 0;
        data[offset++] = (byte)name.Length;
        name.CopyTo(data, offset); offset += name.Length;
        data[offset++] = hasIcon ? (byte)(RoomBlob.IdBytes + 4) : (byte)0;
        if (hasIcon && RoomBlob.TryParseId(profile.Icon!.Id, out var hash))
        {
            hash.CopyTo(data, offset); offset += RoomBlob.IdBytes;
            BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(offset), profile.Icon.Size); offset += 4;
        }
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(offset), profile.Color & 0xFFFFFF);
        return data;
    }

    public static SpaceProfile? ReadProfile(ReadOnlySpan<byte> data)
    {
        if (data.Length < 6) return null;
        var nameLength = data[0];
        if (data.Length < 1 + nameLength + 1 + 4) return null;
        string name;
        try { name = new UTF8Encoding(false, true).GetString(data.Slice(1, nameLength)); }
        catch (DecoderFallbackException) { return null; }
        var offset = 1 + nameLength;
        var iconLength = data[offset++];
        if (iconLength is not 0 and not RoomBlob.IdBytes + 4 || data.Length != offset + iconLength + 4) return null;
        RoomBlobRef? icon = null;
        if (iconLength > 0)
        {
            var size = BinaryPrimitives.ReadInt32BigEndian(data[(offset + RoomBlob.IdBytes)..]);
            if (size is <= 0 or > SpaceProfile.MaxIconBytes) return null;
            icon = new RoomBlobRef(RoomBlob.IdText(data.Slice(offset, RoomBlob.IdBytes)), size);
            offset += iconLength;
        }
        var color = BinaryPrimitives.ReadInt32BigEndian(data[offset..]) & 0xFFFFFF;
        return new SpaceProfile(RoomSpace.CleanName(name), icon, color);
    }

    public static byte[] Emoji(EmojiDefinition emoji)
    {
        if (emoji.Deleted) return [DeletedFlag, 0];
        var name = Encoding.ASCII.GetBytes(SpaceEmojis.CleanName(emoji.Name));
        if (name.Length == 0 || emoji.Icon is not { } icon || !RoomBlob.TryParseId(icon.Id, out var hash) || icon.Size is <= 0 or > SpaceEmojis.MaxBytes)
            throw new ArgumentException("Emoji inválido.", nameof(emoji));
        var data = new byte[1 + name.Length + 1 + RoomBlob.IdBytes + 4];
        var offset = 0;
        data[offset++] = (byte)name.Length;
        name.CopyTo(data, offset); offset += name.Length;
        data[offset++] = 0;
        hash.CopyTo(data, offset); offset += RoomBlob.IdBytes;
        BinaryPrimitives.WriteInt32BigEndian(data.AsSpan(offset), icon.Size);
        return data;
    }

    public static EmojiDefinition? ReadEmoji(ReadOnlySpan<byte> data)
    {
        if (data.Length == 2) return data[0] == DeletedFlag && data[1] == 0 ? new EmojiDefinition(string.Empty, null, true) : null;
        if (data.Length < 1) return null;
        var nameLength = data[0];
        if (nameLength is < SpaceEmojis.MinNameLength or > SpaceEmojis.MaxNameLength || data.Length != 1 + nameLength + 1 + RoomBlob.IdBytes + 4) return null;
        var name = Encoding.ASCII.GetString(data.Slice(1, nameLength));
        if (SpaceEmojis.CleanName(name) != name || data[1 + nameLength] != 0) return null;
        var offset = 2 + nameLength;
        var size = BinaryPrimitives.ReadInt32BigEndian(data[(offset + RoomBlob.IdBytes)..]);
        if (size is <= 0 or > SpaceEmojis.MaxBytes) return null;
        return new EmojiDefinition(name, new RoomBlobRef(RoomBlob.IdText(data.Slice(offset, RoomBlob.IdBytes)), size), false);
    }

    /// <summary>O motivo de uma expulsão: uma linha, sem caracteres de controle, até 120 letras.</summary>
    public static string CleanReason(string? reason)
    {
        var clean = RoomPacket.CleanText(reason).ReplaceLineEndings(" ");
        return clean.Length <= SpaceSanction.MaxReasonLength ? clean : clean[..SpaceSanction.MaxReasonLength].TrimEnd();
    }
}

/// <summary>
/// (1.6.0) Como o servidor está agora (o resultado dos registros): quem é o dono, os cargos, quem tem qual cargo, quem
/// está expulso e o perfil. Não muda: cada mudança gera um novo. Pode ser lido de qualquer thread.
/// </summary>
public sealed class SpaceGovernanceState
{
    private static readonly IReadOnlyList<string> NoRoles = [];
    private static readonly IReadOnlyDictionary<int, SpaceEmoji> NoEmojis = new Dictionary<int, SpaceEmoji>();
    private static readonly IReadOnlyDictionary<(Guid, AdminAction), SpaceDecree> NoDecrees = new Dictionary<(Guid, AdminAction), SpaceDecree>();

    internal SpaceGovernanceState(SpaceCharter? charter, IReadOnlyDictionary<string, SpaceRole> roles,
        IReadOnlyDictionary<Guid, MemberGrant> members, IReadOnlyDictionary<Guid, SpaceSanction> sanctions, SpaceProfile? profile,
        IReadOnlyDictionary<int, SpaceEmoji>? emojis = null, IReadOnlyDictionary<(Guid, AdminAction), SpaceDecree>? decrees = null)
    {
        Decrees = decrees ?? NoDecrees;
        Emojis = emojis ?? NoEmojis;
        Charter = charter;
        Roles = roles;
        Members = members;
        Sanctions = sanctions;
        Profile = profile;
        Everyone = roles.GetValueOrDefault(SpaceRole.EveryoneId) ?? SpaceRole.Everyone();
    }

    /// <summary>Sem dono ainda (servidor da 1.5, ou ninguém reivindicou): todo mundo tem o "@todos" padrão e ninguém manda.</summary>
    public static SpaceGovernanceState Unowned { get; } = new(null,
        new Dictionary<string, SpaceRole> { [SpaceRole.EveryoneId] = SpaceRole.Everyone() },
        new Dictionary<Guid, MemberGrant>(), new Dictionary<Guid, SpaceSanction>(), null);

    /// <summary>
    /// (1.7.1) Só para a demonstração e as capturas de tela do app: um dono e cargos sem assinatura nenhuma. Nunca sai do
    /// PC nem passa pela conferência das assinaturas: o estado de verdade só nasce de <see cref="SpaceGovernance"/>.
    /// </summary>
    public static SpaceGovernanceState Preview(Guid owner, IReadOnlyList<SpaceRole> roles, IReadOnlyDictionary<Guid, IReadOnlyList<string>> members)
    {
        var byId = new Dictionary<string, SpaceRole> { [SpaceRole.EveryoneId] = SpaceRole.Everyone() };
        foreach (var role in roles) byId[role.Id] = role;
        var grants = members.ToDictionary(m => m.Key, m => new MemberGrant([], m.Value));
        return new SpaceGovernanceState(new SpaceCharter(owner, [], 0, 0, []), byId, grants, new Dictionary<Guid, SpaceSanction>(), null);
    }

    public SpaceCharter? Charter { get; }
    public Guid? Owner => Charter?.Owner;
    public byte[]? OwnerKey => Charter?.OwnerKey;
    public bool HasOwner => Charter is not null;

    /// <summary>Os cargos que existem (com o "@todos"), pelo id.</summary>
    public IReadOnlyDictionary<string, SpaceRole> Roles { get; }

    /// <summary>Quem tem cargos (e a chave de assinatura que quem deu o cargo disse ser da pessoa).</summary>
    public IReadOnlyDictionary<Guid, MemberGrant> Members { get; }

    /// <summary>A última expulsão ou banimento de cada pessoa (inclusive as desfeitas e as que já acabaram).</summary>
    public IReadOnlyDictionary<Guid, SpaceSanction> Sanctions { get; }

    /// <summary>Nome, foto e cor do servidor (null enquanto ninguém mudou).</summary>
    public SpaceProfile? Profile { get; }

    /// <summary>(1.7.0) Os emojis do servidor, pelo número do lugar (de 1 a <see cref="SpaceEmojis.MaxPerServer"/>).</summary>
    public IReadOnlyDictionary<int, SpaceEmoji> Emojis { get; }

    /// <summary>(1.8.3) Os castigos por tempo decididos em enquete (o último de cada pessoa e ação, inclusive os que já acabaram).</summary>
    public IReadOnlyDictionary<(Guid Member, AdminAction Action), SpaceDecree> Decrees { get; }

    /// <summary>A pessoa está sob este castigo agora (o dono nunca).</summary>
    public bool IsUnder(Guid member, AdminAction action, DateTimeOffset now)
        => !IsOwner(member) && Decrees.TryGetValue((member, action), out var decree) && decree.ActiveAt(now);

    /// <summary>O microfone dela está silenciado pelo servidor (silenciada ou fora da chamada).</summary>
    public bool IsVoiceMuted(Guid member, DateTimeOffset now) => IsUnder(member, AdminAction.MuteVoice, now) || IsUnder(member, AdminAction.VoiceTimeout, now);

    /// <summary>Ela não pode entrar na chamada de voz.</summary>
    public bool IsVoiceBanned(Guid member, DateTimeOffset now) => IsUnder(member, AdminAction.VoiceTimeout, now);

    /// <summary>Ela não pode mandar mensagens (proibida de escrever ou sem o chat).</summary>
    public bool IsChatMuted(Guid member, DateTimeOffset now) => IsUnder(member, AdminAction.MuteChat, now) || IsUnder(member, AdminAction.BanChat, now);

    /// <summary>Ela está ensurdecida pelo servidor (não ouve a chamada).</summary>
    public bool IsDeafened(Guid member, DateTimeOffset now) => IsUnder(member, AdminAction.Deafen, now);

    /// <summary>Ela está em modo lento no chat (uma mensagem a cada <see cref="AdminPolls.SlowChatSeconds"/> s).</summary>
    public bool IsChatSlowed(Guid member, DateTimeOffset now) => IsUnder(member, AdminAction.SlowChat, now);

    /// <summary>(1.8.3) O canal de texto está travado por enquete (só o dono e quem gerencia o servidor escrevem).</summary>
    public bool IsChannelLocked(string? channel, DateTimeOffset now)
        => Decrees.TryGetValue((AdminPolls.ArgOf(AdminAction.LockChannel, channel ?? RoomChannels.DefaultTextName), AdminAction.LockChannel), out var decree) && decree.ActiveAt(now);

    /// <summary>(1.8.3) Quando uma enquete limpou o canal pela última vez (ms desde 1970), ou null: o que veio antes disso sumiu.</summary>
    public long? ChannelClearedAt(string? channel)
        => Decrees.TryGetValue((AdminPolls.ArgOf(AdminAction.ClearChat, channel ?? RoomChannels.DefaultTextName), AdminAction.ClearChat), out var decree) ? decree.Version : null;

    /// <summary>(1.8.3) As mensagens fixadas para todo mundo por enquete (e até quando).</summary>
    public IReadOnlyList<(Guid Author, ulong MessageId, long Until)> PinnedMessages(DateTimeOffset now)
        => Decrees.Where(d => d.Key.Action == AdminAction.PinMessage && d.Value.ActiveAt(now) && d.Value.Spec is not null)
            .Select(d => (d.Value.Spec!.Value.Target, AdminPolls.MessageIdOf(d.Value.Spec.Value.Arg), d.Value.Until)).ToList();

    /// <summary>(1.8.3) A mensagem está fixada para todo mundo por enquete.</summary>
    public bool IsMessagePinned(Guid author, ulong messageId, DateTimeOffset now)
        => Decrees.TryGetValue((new AdminActionSpec(AdminAction.PinMessage, author, 0, AdminPolls.MessageArg(messageId)).Subject, AdminAction.PinMessage), out var decree) && decree.ActiveAt(now);

    /// <summary>Ela não vê o chat do servidor.</summary>
    public bool IsChatBanned(Guid member, DateTimeOffset now) => IsUnder(member, AdminAction.BanChat, now);

    /// <summary>O emoji do servidor com este nome (sem os dois pontos), ou null.</summary>
    public SpaceEmoji? EmojiNamed(string? name)
        => name is { Length: > 0 } && SpaceEmojis.CleanName(name) is var clean && clean.Length > 0 ? Emojis.Values.FirstOrDefault(e => e.Name == clean) : null;

    public SpaceRole Everyone { get; }

    /// <summary>Os cargos do mais alto para o mais baixo (o "@todos" por último).</summary>
    public IReadOnlyList<SpaceRole> OrderedRoles => Roles.Values.OrderByDescending(r => r.Position).ThenBy(r => r.Name, StringComparer.CurrentCultureIgnoreCase)
        .ThenBy(r => r.Id, StringComparer.Ordinal).ToList();

    public bool IsOwner(Guid member) => Charter is { } charter && charter.Owner == member;

    /// <summary>Os cargos de uma pessoa (sem o "@todos"), do mais alto para o mais baixo.</summary>
    public IReadOnlyList<SpaceRole> RolesOf(Guid member)
    {
        if (!Members.TryGetValue(member, out var grant)) return [];
        return grant.Roles.Select(id => Roles.GetValueOrDefault(id)).OfType<SpaceRole>().OrderByDescending(r => r.Position).ToList();
    }

    /// <summary>Os ids dos cargos de uma pessoa que existem (sem o "@todos").</summary>
    public IReadOnlyList<string> RoleIdsOf(Guid member)
        => Members.TryGetValue(member, out var grant) ? grant.Roles.Where(Roles.ContainsKey).ToList() : NoRoles;

    /// <summary>O que a pessoa pode fazer: o dono, tudo; os outros, o "@todos" mais os cargos dela.</summary>
    public SpacePermission PermissionsOf(Guid member)
    {
        if (IsOwner(member)) return SpacePermissions.All;
        var permissions = Everyone.Permissions;
        foreach (var role in RolesOf(member)) permissions |= role.Permissions;
        return SpacePermissions.Expand(permissions);
    }

    /// <summary>A pessoa tem todas as permissões de <paramref name="permission"/>.</summary>
    public bool Can(Guid member, SpacePermission permission) => (PermissionsOf(member) & permission) == permission;

    /// <summary>A altura da pessoa: o dono acima de todos; os outros, o cargo mais alto (0 sem cargo).</summary>
    public int RankOf(Guid member)
    {
        if (IsOwner(member)) return int.MaxValue;
        var rank = 0;
        foreach (var role in RolesOf(member)) rank = Math.Max(rank, role.Position);
        return rank;
    }

    /// <summary>
    /// <paramref name="actor"/> pode usar <paramref name="permission"/> contra <paramref name="target"/>: tem a
    /// permissão, está acima dele e não é ele mesmo. Ninguém age contra o dono.
    /// </summary>
    public bool CanActOn(Guid actor, Guid target, SpacePermission permission)
        => actor != target && !IsOwner(target) && Can(actor, permission) && RankOf(actor) > RankOf(target);

    /// <summary>A chave com que se confere o que a pessoa assina com o poder de um cargo (null: ela não tem como assinar).</summary>
    public byte[]? KeyOf(Guid member)
    {
        if (Charter is { } charter && charter.Owner == member) return charter.OwnerKey;
        return Members.TryGetValue(member, out var grant) && grant.Key.Length == SpaceSigner.PublicKeyBytes ? grant.Key : null;
    }

    /// <summary>A expulsão ou o banimento em vigor (null se a pessoa pode estar no servidor). O dono nunca.</summary>
    public SpaceSanction? ActiveSanction(Guid member, DateTimeOffset now)
        => !IsOwner(member) && Sanctions.TryGetValue(member, out var sanction) && sanction.ActiveAt(now) ? sanction : null;

    public bool IsExcluded(Guid member, DateTimeOffset now) => ActiveSanction(member, now) is not null;

    /// <summary>A cor do nome da pessoa (a do cargo mais alto com cor), ou null.</summary>
    public int? ColorOf(Guid member) => RolesOf(member).FirstOrDefault(r => r.Color != 0)?.Color;
}

/// <summary>(1.6.0) Os cargos de um servidor como ficam guardados em "servers.json" (registros em base64).</summary>
public sealed class SpaceGovernanceData
{
    public List<string> Charters { get; set; } = [];
    public List<string> Entries { get; set; } = [];
    /// <summary>Quem o convite disse ser o dono ("id:hash").</summary>
    public string? ExpectedOwner { get; set; }
    /// <summary>Servidor criado neste PC na 1.6.0 que ainda não tem dono: vira seu se ninguém mais aparecer com um.</summary>
    public bool AutoClaim { get; set; }
}

/// <summary>
/// (1.6.0) Os cargos e o dono de um servidor, iguais em todos os PCs dele, sem servidor central.
/// </summary>
/// <remarks>
/// <para><b>Dono</b>: quem cria o servidor assina a certidão (<see cref="SpaceCharter"/>) com a chave dele. Cada PC fixa
/// a primeira certidão que vê (ou a que o convite indicou) e não troca por outra; uma certidão diferente vira um aviso
/// (<see cref="ConflictDetected"/>). Só o dono transfere.</para>
/// <para><b>Registros</b>: cada mudança é um <see cref="GovernanceEntry"/> assinado. O resultado
/// (<see cref="State"/>) é calculado do mesmo jeito em todo PC: primeiro o que o dono assinou, depois quem manda, do
/// cargo mais alto para o mais baixo, cada um só podendo mexer no que está abaixo dele (como no Discord). Por registro
/// vale o mais novo que foi permitido. Como ninguém mexe em quem está acima, a ordem não cria ciclos.</para>
/// <para>Tirar o poder de alguém desfaz o que essa pessoa fez com ele (os registros dela deixam de valer). O registro
/// anterior de outra pessoa sobre a mesma coisa volta a valer.</para>
/// </remarks>
public sealed class SpaceGovernance
{
    /// <summary>Até quantas certidões (a criação e 7 transferências): a corrente inteira cabe num pacote.</summary>
    public const int MaxCharterChain = 8;
    public const int MaxEntries = 4096;
    public const int MaxAuthorsPerKey = 6;
    public const int MaxRoles = 64;
    public const int MaxRolesPerMember = 16;
    public static readonly TimeSpan MaxClockSkew = TimeSpan.FromMinutes(10);
    /// <summary>Até quanto tempo uma expulsão é só "expulsar" (mais que isso é banimento).</summary>
    public static readonly TimeSpan KickMaximum = TimeSpan.FromHours(24);

    private readonly object _gate = new();
    private readonly byte[] _tag;
    private readonly List<SpaceCharter> _charters = [];
    private readonly Dictionary<(GovernanceKind, string), Dictionary<Guid, GovernanceEntry>> _entries = [];
    private readonly Dictionary<string, string> _verified = new(StringComparer.Ordinal);
    private readonly HashSet<string> _conflictsSeen = new(StringComparer.Ordinal);
    private readonly List<GovernanceEntry> _waiting = [];
    private int _count;
    private SpaceGovernanceState _state = SpaceGovernanceState.Unowned;
    private IReadOnlyList<SpaceCharter>? _conflict;

    public SpaceGovernance(ReadOnlySpan<byte> tag, SpaceGovernanceData? data = null)
    {
        if (tag.Length != RoomKeys.TagBytes) throw new ArgumentException("Etiqueta do servidor com tamanho errado.", nameof(tag));
        _tag = tag.ToArray();
        if (data is null) return;
        ExpectedOwner = SpaceOwnerHint.Parse(data.ExpectedOwner);
        AutoClaim = data.AutoClaim;
        var chain = new List<SpaceCharter>();
        foreach (var text in data.Charters)
            if (Decode(text) is { } bytes && SpaceCharter.Read(bytes) is { } charter) chain.Add(charter);
        // As certidões de sempre conferem sozinhas; as seguintes (e as trocas por enquete) dependem dos registros guardados.
        var plain = chain.TakeWhile(c => c.Proof.Length == 0).ToList();
        var rest = chain.Skip(plain.Count).ToList();
        if (SpaceCharter.IsValidChain(_tag, plain) && (ExpectedOwner is null || ExpectedOwner.Matches(chain[0]))) _charters.AddRange(plain);
        else rest.Clear();
        var entries = data.Entries.Select(Decode).OfType<byte[]>().Select(b => GovernanceEntry.FromBytes(b)).OfType<GovernanceEntry>().ToList();
        lock (_gate)
        {
            Recompute();
            // Guardados: entram sem o filtro de quem pode mandar agora (o cálculo decide o que vale).
            foreach (var entry in entries) Store(entry);
            Recompute();
            foreach (var next in rest)
                if (!TryExtend(next)) break;
        }
    }

    /// <summary>A etiqueta do servidor (8 bytes): todo registro é assinado junto com ela, então não vale em outro servidor.</summary>
    public ReadOnlySpan<byte> Tag => _tag;

    /// <summary>Quem o convite disse ser o dono: certidões de outra pessoa são recusadas.</summary>
    public SpaceOwnerHint? ExpectedOwner { get; set; }

    /// <summary>Criado neste PC na 1.6.0 e ainda sem dono: o app reivindica sozinho se ninguém aparecer com uma certidão.</summary>
    public bool AutoClaim { get; set; }

    /// <summary>Como o servidor está agora.</summary>
    public SpaceGovernanceState State
    {
        get { lock (_gate) return _state; }
    }

    /// <summary>A corrente de certidões fixada (vazia sem dono).</summary>
    public IReadOnlyList<SpaceCharter> Charters
    {
        get { lock (_gate) return _charters.ToList(); }
    }

    public SpaceCharter? Charter
    {
        get { lock (_gate) return _charters.Count == 0 ? null : _charters[^1]; }
    }

    /// <summary>Outra certidão (de outro dono) que chegou e foi recusada, para a tela avisar. Null sem conflito.</summary>
    public IReadOnlyList<SpaceCharter>? Conflict
    {
        get { lock (_gate) return _conflict; }
    }

    /// <summary>Todos os registros guardados (para mandar a quem chega e guardar no disco).</summary>
    public IReadOnlyList<GovernanceEntry> Entries
    {
        get { lock (_gate) return _entries.Values.SelectMany(g => g.Values).OrderBy(e => e.Version).ThenBy(e => e.Id, StringComparer.Ordinal).ToList(); }
    }

    /// <summary>
    /// Confere uma expulsão por enquete (registro de expulsão com <see cref="SpaceSanction.Proof"/>). Precisa ser
    /// determinística (só olhar o registro, a expulsão e o estado) e conferir ela mesma as assinaturas: a do registro
    /// (com <see cref="GovernanceEntry.VerifyWith"/>) e as dos votos. Null: expulsão por enquete não vale.
    /// </summary>
    public Func<GovernanceEntry, SpaceSanction, SpaceGovernanceState, bool>? PollProofValidator { get; set; }

    /// <summary>O resultado mudou (chamado fora do lock, na thread de quem mudou).</summary>
    public event Action? Changed;

    /// <summary>Chegou uma certidão de outro dono (recusada). A tela pode perguntar à pessoa.</summary>
    public event Action<IReadOnlyList<SpaceCharter>>? ConflictDetected;

    // ───────────────────────── Dono ─────────────────────────

    /// <summary>
    /// Junta uma corrente de certidões que chegou: fixa a primeira, aceita transferências que continuam a fixada e
    /// guarda as de outro dono como conflito. true quando algo mudou aqui.
    /// </summary>
    public bool MergeCharters(IReadOnlyList<SpaceCharter> chain)
    {
        if (!SpaceCharter.IsValidChain(_tag, chain)) return false;
        if (ExpectedOwner is { } hint && !hint.Matches(chain[0])) return false;
        IReadOnlyList<SpaceCharter>? conflict = null;
        lock (_gate)
        {
            if (_charters.Count == 0)
            {
                _charters.AddRange(chain);
                AutoClaim = false;
                Recompute();
            }
            else if (chain[0].SameAs(_charters[0]))
            {
                if (chain.Count <= _charters.Count) return false;
                for (var i = 0; i < _charters.Count; i++)
                    if (!chain[i].SameAs(_charters[i])) return false;
                _charters.Clear();
                _charters.AddRange(chain);
                Recompute();
            }
            else
            {
                var id = Convert.ToHexString(SHA256.HashData(chain[0].ToBytes()));
                if (!_conflictsSeen.Add(id)) return false;
                _conflict = chain.ToList();
                conflict = _conflict;
            }
        }
        if (conflict is not null)
        {
            ConflictDetected?.Invoke(conflict);
            return false;
        }
        Changed?.Invoke();
        // Os registros que chegaram antes da certidão agora podem ser conferidos.
        bool waiting;
        lock (_gate) waiting = _waiting.Count > 0;
        if (waiting) Merge([], DateTimeOffset.UtcNow);
        return true;
    }

    /// <summary>
    /// A pessoa escolheu a outra certidão (depois de conferir com quem é o dono de verdade): passa a valer no lugar da
    /// fixada. Os registros assinados pelo dono anterior deixam de valer.
    /// </summary>
    public bool AcceptConflict()
    {
        lock (_gate)
        {
            if (_conflict is not { } chain) return false;
            if (ExpectedOwner is { } hint && !hint.Matches(chain[0])) return false;
            _charters.Clear();
            _charters.AddRange(chain);
            _conflict = null;
            Recompute();
        }
        Changed?.Invoke();
        return true;
    }

    /// <summary>Esquece o aviso de conflito (a pessoa decidiu manter o dono que já estava).</summary>
    public void DismissConflict()
    {
        lock (_gate) _conflict = null;
    }

    /// <summary>
    /// (1.8.3) Uma geração da corrente que chegou sozinha (as que vêm depois de uma troca por enquete não cabem na corrente
    /// inteira). Entra só se continua a nossa e se confere: assinatura do dono anterior, ou a prova da enquete olhando o
    /// servidor como está. true quando entrou.
    /// </summary>
    public bool MergeCharterStep(SpaceCharter next)
    {
        lock (_gate)
        {
            if (!TryExtend(next)) return false;
        }
        Changed?.Invoke();
        bool waiting;
        lock (_gate) waiting = _waiting.Count > 0;
        if (waiting) Merge([], DateTimeOffset.UtcNow);
        return true;
    }

    /// <summary>Acrescenta a geração seguinte da corrente, se ela confere (chamar com o lock).</summary>
    private bool TryExtend(SpaceCharter next)
    {
        if (_charters.Count == 0 || _charters.Count >= MaxCharterChain) return false;
        var previous = _charters[^1];
        if (next.Epoch != previous.Epoch + 1 || next.Created <= previous.Created || next.Owner == Guid.Empty || !SpaceSigner.IsValidPublicKey(next.OwnerKey)) return false;
        if (next.Proof.Length == 0)
        {
            if (!SpaceSigner.Verify(previous.OwnerKey, SpaceCharter.SignedData(_tag, next.Owner, next.OwnerKey, next.Created, next.Epoch), next.Signature)) return false;
        }
        else
        {
            if (AdminPolls.ProofAuthor(next.Proof) is not { } author) return false;
            var tag = _tag;
            if (!AdminPolls.VerifyProof(tag, next.Proof, author, next.Created, _state,
                    key => SpaceSigner.Verify(key, SpaceCharter.SignedData(tag, next.Owner, next.OwnerKey, next.Created, next.Epoch, next.Proof), next.Signature), out var spec)) return false;
            if (spec.Action != AdminAction.TransferOwner || spec.Target != next.Owner || _state.KeyOf(next.Owner) is not { } known || !known.AsSpan().SequenceEqual(next.OwnerKey)) return false;
        }
        _charters.Add(next);
        Recompute();
        return true;
    }

    /// <summary>
    /// (1.8.3) Passa o servidor para a pessoa escolhida numa enquete que passou (mesmo que o dono tenha votado contra). Quem
    /// abriu a enquete assina a certidão nova com a prova dos votos; todo PC confere a prova antes de aceitar.
    /// </summary>
    public SpaceCharter? TransferByPoll(SpaceSigner signer, Guid self, AdminPoll poll, DateTimeOffset now, out string? problem)
    {
        problem = null;
        if (poll.Initiator != self || poll.Spec.Action != AdminAction.TransferOwner) { problem = "Só quem abriu a enquete de troca de dono assina o resultado."; return null; }
        if (AdminPolls.BuildProof(poll) is not { } proof) { problem = "A enquete ainda não passou."; return null; }
        SpaceCharter next;
        lock (_gate)
        {
            if (_charters.Count == 0) { problem = "Este servidor ainda não tem dono."; return null; }
            if (_charters.Count >= MaxCharterChain) { problem = "Este servidor já foi transferido vezes demais."; return null; }
            if (_state.KeyOf(self) is not { } bound || !bound.AsSpan().SequenceEqual(signer.PublicKey)) { problem = "Você não pode assinar isto neste servidor."; return null; }
            if (_state.KeyOf(poll.Spec.Target) is not { } newKey) { problem = "Essa pessoa ainda não tem chave de assinatura neste servidor."; return null; }
            next = SpaceCharter.TransferByProof(_tag, _charters[^1], signer, poll.Spec.Target, newKey, proof, now, poll.Started);
            if (!TryExtend(next)) { problem = "A prova da enquete não foi aceita."; return null; }
        }
        Changed?.Invoke();
        return next;
    }

    /// <summary>Este PC vira o dono (só se o servidor ainda não tem). A certidão volta para ser mandada a todos.</summary>
    public SpaceCharter? Claim(SpaceSigner signer, Guid self, DateTimeOffset now, out string? problem)
    {
        problem = null;
        SpaceCharter charter;
        lock (_gate)
        {
            if (_charters.Count > 0)
            {
                problem = "Este servidor já tem dono.";
                return null;
            }
            charter = SpaceCharter.Create(_tag, signer, self, now);
            if (ExpectedOwner is { } hint && !hint.Matches(charter))
            {
                problem = "O convite diz que o dono deste servidor é outra pessoa.";
                return null;
            }
            _charters.Add(charter);
            AutoClaim = false;
            Recompute();
        }
        Changed?.Invoke();
        return charter;
    }

    /// <summary>O dono passa o servidor para outra pessoa (que precisa ter chave de assinatura).</summary>
    public SpaceCharter? Transfer(SpaceSigner signer, Guid self, Guid newOwner, byte[] newOwnerKey, DateTimeOffset now, out string? problem)
    {
        problem = null;
        SpaceCharter next;
        lock (_gate)
        {
            if (_charters.Count == 0 || _charters[^1].Owner != self || !_charters[^1].OwnerKey.AsSpan().SequenceEqual(signer.PublicKey))
            {
                problem = "Só o dono pode transferir o servidor.";
                return null;
            }
            if (newOwner == Guid.Empty || newOwner == self || !SpaceSigner.IsValidPublicKey(newOwnerKey))
            {
                problem = "Essa pessoa ainda não pode receber o servidor (ela precisa estar com o ScreenFlow 1.6.0 aberto no servidor).";
                return null;
            }
            if (_charters.Count >= MaxCharterChain)
            {
                problem = "Este servidor já foi transferido vezes demais.";
                return null;
            }
            next = SpaceCharter.Transfer(_tag, _charters[^1], signer, newOwner, newOwnerKey, now);
            _charters.Add(next);
            Recompute();
        }
        Changed?.Invoke();
        return next;
    }

    // ───────────────────────── Registros ─────────────────────────

    /// <summary>
    /// Junta registros que chegaram. Entra só o que tem assinatura de quem hoje pode mandar em algo (o dono, ou alguém
    /// com cargo que dá poder): o resto é ignorado, para ninguém encher a lista. Devolve quantos entraram.
    /// </summary>
    public int Merge(IEnumerable<GovernanceEntry> entries, DateTimeOffset now)
    {
        var accepted = 0;
        lock (_gate)
        {
            // Os que ainda não dava para conferir (chegaram antes do cargo de quem assinou) entram junto na conta.
            var pending = entries.Concat(_waiting).DistinctBy(e => e.Id).ToList();
            _waiting.Clear();
            // Em várias voltas: um registro do dono que dá um cargo deixa entrar, na volta seguinte, o que essa pessoa assinou.
            while (pending.Count > 0)
            {
                var round = 0;
                for (var i = pending.Count - 1; i >= 0; i--)
                {
                    if (!Acceptable(pending[i], now)) continue;
                    if (Store(pending[i])) round++;
                    pending.RemoveAt(i);
                }
                if (round == 0) break;
                accepted += round;
                Recompute();
            }
            // Espera um pouco os que ainda não deu para conferir (poucos, e os mais novos ficam): a rede não garante ordem.
            foreach (var entry in pending.Where(e => e.HasValidKey && e.Version <= (now + MaxClockSkew).ToUnixTimeMilliseconds()).OrderByDescending(e => e.Version).Take(MaxWaiting))
                _waiting.Add(entry);
        }
        if (accepted > 0) Changed?.Invoke();
        return accepted;
    }

    /// <summary>Quantos registros ainda sem como conferir ficam esperando o cargo de quem assinou chegar.</summary>
    public const int MaxWaiting = 256;

    private bool Acceptable(GovernanceEntry entry, DateTimeOffset now)
    {
        if (!entry.HasValidKey || entry.Version <= 0 || entry.Version > (now + MaxClockSkew).ToUnixTimeMilliseconds()) return false;
        if (_charters.Count == 0) return false;
        if (entry.Kind == GovernanceKind.Decree) return AdminPolls.ValidateDecree(_tag, entry, _state);
        if (entry.Kind == GovernanceKind.Sanction && GovernancePayload.ReadSanction(entry.Payload) is { Proof.Length: > 0 } sanction)
            return PollProofValidator is { } validator && SafeValidate(validator, entry, sanction, _state);
        var key = _state.KeyOf(entry.Author);
        if (key is null || !Verified(entry, key)) return false;
        return _state.IsOwner(entry.Author) || (_state.PermissionsOf(entry.Author) & SpacePermissions.Governing) != 0;
    }

    /// <summary>Guarda (o mais novo de cada pessoa por registro). true quando entrou algo novo.</summary>
    private bool Store(GovernanceEntry entry)
    {
        var slot = (entry.Kind, entry.Key);
        if (!_entries.TryGetValue(slot, out var byAuthor))
        {
            if (_count >= MaxEntries) return false;
            _entries[slot] = byAuthor = [];
        }
        if (byAuthor.TryGetValue(entry.Author, out var current))
        {
            if (current.Id == entry.Id || Compare(current, entry) >= 0) return false;
            byAuthor[entry.Author] = entry;
            return true;
        }
        if (_count >= MaxEntries) return false;
        byAuthor[entry.Author] = entry;
        _count++;
        // Por registro, guarda no máximo as versões de 6 pessoas (sai a mais antiga, nunca a do dono).
        while (byAuthor.Count > MaxAuthorsPerKey)
        {
            var oldest = byAuthor.Values.Where(e => !_state.IsOwner(e.Author)).OrderBy(e => e, Comparer<GovernanceEntry>.Create(Compare)).First();
            byAuthor.Remove(oldest.Author);
            _count--;
        }
        return byAuthor.ContainsKey(entry.Author);
    }

    // ───────────────────────── Mudanças feitas aqui ─────────────────────────

    /// <summary>Cria (com <paramref name="roleId"/> null) ou muda um cargo. O registro volta para ser mandado a todos.</summary>
    public GovernanceEntry? SaveRole(SpaceSigner signer, Guid self, string? roleId, RoleDefinition role, DateTimeOffset now, out string? problem)
    {
        problem = null;
        var state = State;
        var clean = role with { Name = SpaceRole.CleanName(role.Name), Permissions = role.Permissions & SpacePermissions.All, Color = role.Color & 0xFFFFFF };
        if (roleId is null)
        {
            if (state.Roles.Count - 1 >= MaxRoles) { problem = $"O servidor já tem {MaxRoles} cargos."; return null; }
            roleId = SpaceRole.NewId();
        }
        else if (!SpaceRole.IsValidId(roleId)) { problem = "Cargo inválido."; return null; }
        if (roleId == SpaceRole.EveryoneId) clean = clean with { Name = SpaceRole.EveryoneName, Position = 0, Deleted = false };
        else if (!clean.Deleted && clean.Name.Length == 0) { problem = "Dê um nome ao cargo."; return null; }
        else if (!clean.Deleted && clean.Position < 1) clean = clean with { Position = 1 };
        if (!clean.Deleted && roleId != SpaceRole.EveryoneId && state.Roles.Values.Any(r => r.Id != roleId && RoomChannels.SameName(r.Name, clean.Name)))
        {
            problem = "Já existe um cargo com esse nome.";
            return null;
        }
        return Sign(signer, self, GovernanceKind.Role, roleId, GovernancePayload.Role(clean), now, out problem);
    }

    /// <summary>Apaga um cargo (o "@todos" não).</summary>
    public GovernanceEntry? DeleteRole(SpaceSigner signer, Guid self, string roleId, DateTimeOffset now, out string? problem)
    {
        problem = null;
        if (roleId == SpaceRole.EveryoneId) { problem = "O @todos não pode ser apagado."; return null; }
        if (!State.Roles.TryGetValue(roleId, out var role)) { problem = "Esse cargo não existe mais."; return null; }
        return Sign(signer, self, GovernanceKind.Role, roleId, GovernancePayload.Role(new RoleDefinition(role.Name, role.Color, role.Permissions, role.Position, true)), now, out problem);
    }

    /// <summary>
    /// Troca os cargos de uma pessoa. <paramref name="memberKey"/> é a chave de assinatura dela (a fixada ou a da
    /// presença): sem ela a pessoa tem o cargo, mas não consegue usar o poder dele.
    /// </summary>
    /// <remarks>
    /// (Segurança) A chave que os cargos já ligaram à pessoa continua valendo: a presença não prova quem é quem (qualquer
    /// um com a chave do servidor pode anunciar o id de outra pessoa), então uma chave diferente só entra com
    /// <paramref name="replaceKey"/>, quando alguém conferiu com a pessoa e aceitou a chave nova.
    /// </remarks>
    public GovernanceEntry? SetMemberRoles(SpaceSigner signer, Guid self, Guid member, byte[]? memberKey, IReadOnlyList<string> roles, DateTimeOffset now, out string? problem, bool replaceKey = false)
    {
        problem = null;
        if (member == Guid.Empty) { problem = "Pessoa inválida."; return null; }
        if (roles.Count > MaxRolesPerMember) { problem = $"Cada pessoa pode ter até {MaxRolesPerMember} cargos."; return null; }
        var bound = State.Members.GetValueOrDefault(member)?.Key is { Length: SpaceSigner.PublicKeyBytes } existing ? existing : null;
        var given = memberKey is { } candidate && SpaceSigner.IsValidPublicKey(candidate) ? candidate : null;
        var key = (replaceKey ? given ?? bound : bound ?? given) ?? [];
        return Sign(signer, self, GovernanceKind.Member, member.ToString("N"), GovernancePayload.Member(new MemberGrant(key, roles)), now, out problem);
    }

    /// <summary>
    /// Expulsa (<paramref name="duration"/> até 24 h), bane (mais que isso, ou null para sempre) ou desfaz
    /// (<see cref="TimeSpan.Zero"/>). <paramref name="proof"/> é o resultado de uma enquete, quando for o caso.
    /// </summary>
    public GovernanceEntry? Sanction(SpaceSigner signer, Guid self, Guid member, TimeSpan? duration, string? reason, DateTimeOffset now, out string? problem, byte[]? proof = null)
    {
        problem = null;
        if (member == Guid.Empty) { problem = "Pessoa inválida."; return null; }
        var until = duration switch
        {
            null => SpaceSanction.Permanent,
            { } d when d <= TimeSpan.Zero => 0,
            { } d => now.ToUnixTimeMilliseconds() + (long)d.TotalMilliseconds,
        };
        var payload = GovernancePayload.Sanction(new SpaceSanction(until, reason ?? string.Empty, proof ?? []));
        return Sign(signer, self, GovernanceKind.Sanction, member.ToString("N"), payload, now, out problem);
    }

    /// <summary>
    /// (1.8.3) Assina a ação de uma enquete de administração que passou (quem abriu a enquete assina) e a guarda. Expulsar vira
    /// uma expulsão com a prova dos votos; silenciar voz, proibir chat e tirar da voz viram um castigo por tempo
    /// (<see cref="GovernanceKind.Decree"/>). A troca de dono é outra coisa: <see cref="TransferByPoll"/>.
    /// </summary>
    public GovernanceEntry? ApplyPoll(SpaceSigner signer, Guid self, AdminPoll poll, DateTimeOffset now, out string? problem)
    {
        problem = null;
        if (poll.Initiator != self) { problem = "Só quem abriu a enquete assina o resultado."; return null; }
        if (poll.Spec.Action == AdminAction.TransferOwner) { problem = "A troca de dono tem o próprio caminho."; return null; }
        if (AdminPolls.BuildProof(poll) is not { } proof) { problem = "A enquete ainda não passou."; return null; }
        GovernanceEntry entry;
        lock (_gate)
        {
            if (_charters.Count == 0) { problem = "Este servidor ainda não tem dono."; return null; }
            if (_state.KeyOf(self) is not { } bound || !bound.AsSpan().SequenceEqual(signer.PublicKey)) { problem = "Você não pode assinar isto neste servidor."; return null; }
            var kind = poll.Spec.Action == AdminAction.Kick ? GovernanceKind.Sanction : GovernanceKind.Decree;
            var key = kind == GovernanceKind.Sanction ? poll.Spec.Target.ToString("N") : DecreeKey.Of(poll.Spec.Subject, poll.Spec.Action);
            var latest = _entries.TryGetValue((kind, key), out var byAuthor) && byAuthor.Count > 0 ? byAuthor.Values.Max(e => e.Version) : 0;
            var version = Math.Max(Math.Max(now.ToUnixTimeMilliseconds(), poll.Started), latest + 1);
            if (AdminPolls.CheckText(_state, poll.Spec, poll.Text) is { } textProblem) { problem = textProblem; return null; }
            var until = version + (long)AdminPolls.DecreeSeconds(poll.Spec) * 1000;
            var payload = kind == GovernanceKind.Sanction
                ? GovernancePayload.Sanction(new SpaceSanction(until, "Enquete de administração", proof))
                : GovernancePayload.Decree(new SpaceDecree(poll.Spec.Action, until, proof, AdminPolls.NeedsText(poll.Spec.Action) ? AdminPolls.CleanText(poll.Spec.Action, poll.Text) : string.Empty));
            entry = GovernanceEntry.Create(_tag, signer, kind, key, version, self, payload);
        }
        if (Merge([entry], now) == 0) { problem = "A prova da enquete não foi aceita."; return null; }
        return entry;
    }

    /// <summary>Muda o nome, a foto e a cor do servidor (iguais para todo mundo).</summary>
    public GovernanceEntry? SetProfile(SpaceSigner signer, Guid self, SpaceProfile profile, DateTimeOffset now, out string? problem)
        => Sign(signer, self, GovernanceKind.Profile, GovernanceEntry.ProfileKey, GovernancePayload.Profile(profile), now, out problem);

    /// <summary>
    /// (1.7.0) Manda um emoji para o servidor (<paramref name="name"/> sem os dois pontos). Com <paramref name="slot"/> null usa o
    /// primeiro lugar livre; repetir o nome de outro emoji não vale.
    /// </summary>
    public GovernanceEntry? SetEmoji(SpaceSigner signer, Guid self, int? slot, string name, RoomBlobRef icon, DateTimeOffset now, out string? problem)
    {
        problem = null;
        var clean = SpaceEmojis.CleanName(name);
        if (clean.Length < SpaceEmojis.MinNameLength) { problem = $"O nome do emoji precisa de {SpaceEmojis.MinNameLength} a {SpaceEmojis.MaxNameLength} letras minúsculas, números ou _."; return null; }
        if (icon.Size is <= 0 or > SpaceEmojis.MaxBytes || !RoomBlob.IsValidId(icon.Id)) { problem = "A imagem do emoji não serve."; return null; }
        var current = State.Emojis;
        if (current.Values.Any(e => e.Name == clean && e.Slot != slot)) { problem = "Já existe um emoji com esse nome."; return null; }
        var target = slot ?? Enumerable.Range(1, SpaceEmojis.MaxPerServer).FirstOrDefault(s => !current.ContainsKey(s));
        if (target is < 1 or > SpaceEmojis.MaxPerServer) { problem = $"O servidor já tem {SpaceEmojis.MaxPerServer} emojis."; return null; }
        return Sign(signer, self, GovernanceKind.Emoji, SpaceEmojis.KeyOf(target), GovernancePayload.Emoji(new EmojiDefinition(clean, icon, false)), now, out problem);
    }

    /// <summary>(1.7.0) Apaga um emoji do servidor (o lugar fica livre).</summary>
    public GovernanceEntry? DeleteEmoji(SpaceSigner signer, Guid self, int slot, DateTimeOffset now, out string? problem)
    {
        problem = null;
        if (!State.Emojis.ContainsKey(slot)) { problem = "Esse emoji já não existe."; return null; }
        return Sign(signer, self, GovernanceKind.Emoji, SpaceEmojis.KeyOf(slot), GovernancePayload.Emoji(new EmojiDefinition(string.Empty, null, true)), now, out problem);
    }

    private GovernanceEntry? Sign(SpaceSigner signer, Guid self, GovernanceKind kind, string key, byte[] payload, DateTimeOffset now, out string? problem)
    {
        problem = null;
        GovernanceEntry entry;
        lock (_gate)
        {
            if (_charters.Count == 0) { problem = "Este servidor ainda não tem dono, então ninguém mexe nos cargos."; return null; }
            var bound = _state.KeyOf(self);
            if (bound is null || !bound.AsSpan().SequenceEqual(signer.PublicKey))
            {
                problem = "Você não tem permissão para isso neste servidor.";
                return null;
            }
            var latest = _entries.TryGetValue((kind, key), out var byAuthor) && byAuthor.Count > 0 ? byAuthor.Values.Max(e => e.Version) : 0;
            var version = Math.Max(now.ToUnixTimeMilliseconds(), latest + 1);
            entry = GovernanceEntry.Create(_tag, signer, kind, key, version, self, payload);
            var reason = Authorize(_state, entry);
            if (reason is not null) { problem = reason; return null; }
            _verified[entry.Id] = Convert.ToBase64String(signer.PublicKey);
            if (!Store(entry)) { problem = "O servidor tem registros demais."; return null; }
            Recompute();
        }
        Changed?.Invoke();
        return entry;
    }

    // ───────────────────────── Cálculo ─────────────────────────

    private void Recompute()
    {
        var all = _entries.Values.SelectMany(g => g.Values).ToList();
        _state = Evaluate(_charters.Count == 0 ? null : _charters[^1], all);
    }

    private SpaceGovernanceState Evaluate(SpaceCharter? charter, IReadOnlyList<GovernanceEntry> all)
    {
        if (charter is null) return SpaceGovernanceState.Unowned;
        var chosen = new Dictionary<(GovernanceKind, string), GovernanceEntry>();
        var state = Build(charter, chosen);
        var ordered = all.OrderBy(e => e, Comparer<GovernanceEntry>.Create(Compare)).ToList();
        var polls = new List<(GovernanceEntry Entry, SpaceSanction Sanction)>();
        var decrees = new List<GovernanceEntry>();
        var byAuthor = new Dictionary<Guid, List<GovernanceEntry>>();
        foreach (var entry in ordered)
        {
            if (entry.Kind == GovernanceKind.Decree)
            {
                decrees.Add(entry);
                continue;
            }
            if (entry.Kind == GovernanceKind.Sanction && GovernancePayload.ReadSanction(entry.Payload) is { Proof.Length: > 0 } sanction)
            {
                polls.Add((entry, sanction));
                continue;
            }
            if (!byAuthor.TryGetValue(entry.Author, out var list)) byAuthor[entry.Author] = list = [];
            list.Add(entry);
        }

        // 1) O dono: sempre vale (o que estiver bem formado).
        if (byAuthor.Remove(charter.Owner, out var mine))
        {
            foreach (var entry in mine)
                if (Verified(entry, charter.OwnerKey) && Authorize(state, entry) is null) Choose(chosen, entry);
            state = Build(charter, chosen);
        }

        // 2) Quem manda, do cargo mais alto para o mais baixo: cada nível confere as permissões como estavam no começo dele.
        for (var guard = 0; guard < 4096 && byAuthor.Count > 0; guard++)
        {
            var snapshot = state;
            var ready = byAuthor.Keys.Where(a => snapshot.KeyOf(a) is not null && (snapshot.PermissionsOf(a) & SpacePermissions.Governing) != 0).ToList();
            if (ready.Count == 0) break;
            var top = ready.Max(snapshot.RankOf);
            var tier = ready.Where(a => snapshot.RankOf(a) == top).ToList();
            foreach (var entry in tier.SelectMany(a => byAuthor[a]).OrderBy(e => e, Comparer<GovernanceEntry>.Create(Compare)))
                if (Verified(entry, snapshot.KeyOf(entry.Author)!) && Authorize(snapshot, entry) is null) Choose(chosen, entry);
            foreach (var author in tier) byAuthor.Remove(author);
            state = Build(charter, chosen);
        }

        // 3) Expulsões por enquete, conferidas por quem implementa a enquete. (Segurança) Uma enquete nunca encurta nem
        // troca uma expulsão ou banimento de quem tem o poder: sem isso, um cúmplice abriria uma enquete contra quem foi
        // banido para trocar o "para sempre" por 1 hora. Só vale se a pessoa não estava fora na hora da enquete.
        if (polls.Count > 0 && PollProofValidator is { } validator)
        {
            var snapshot = state;
            foreach (var (entry, sanction) in polls)
            {
                if (entry.Target is not { } target || snapshot.IsOwner(target)) continue;
                if (chosen.TryGetValue((GovernanceKind.Sanction, entry.Key), out var current) && OverridesPoll(current, sanction)) continue;
                if (SafeValidate(validator, entry, sanction, snapshot)) Choose(chosen, entry);
            }
            state = Build(charter, chosen);
        }

        // 4) (1.8.3) Castigos por tempo decididos em enquete: cada PC confere a prova com os cargos como estão agora.
        if (decrees.Count > 0)
        {
            var snapshot = state;
            foreach (var entry in decrees)
                if (AdminPolls.ValidateDecree(_tag, entry, snapshot)) Choose(chosen, entry);
            state = Build(charter, chosen);
        }
        return state;
    }

    /// <summary>
    /// A expulsão que já vale (assinada por quem tem o poder) fica no lugar da enquete: a não ser que já tenha sido
    /// desfeita ou acabe antes da expulsão da enquete.
    /// </summary>
    internal static bool OverridesPoll(GovernanceEntry current, SpaceSanction poll)
    {
        if (GovernancePayload.ReadSanction(current.Payload) is not { } existing || existing.Lifted) return false;
        if (existing.Proof.Length > 0) return false; // outra enquete: vale a mais nova, como sempre
        return existing.IsPermanent || existing.Until >= poll.Until;
    }

    private static bool SafeValidate(Func<GovernanceEntry, SpaceSanction, SpaceGovernanceState, bool> validator, GovernanceEntry entry, SpaceSanction sanction, SpaceGovernanceState state)
    {
        try { return validator(entry, sanction, state); }
        catch (Exception) { return false; }
    }

    /// <summary>Fica o mais novo por registro (no empate, o do autor com o maior id; depois o id do registro).</summary>
    private static void Choose(Dictionary<(GovernanceKind, string), GovernanceEntry> chosen, GovernanceEntry entry)
    {
        var slot = (entry.Kind, entry.Key);
        if (!chosen.TryGetValue(slot, out var current) || Compare(entry, current) > 0) chosen[slot] = entry;
    }

    private static int Compare(GovernanceEntry a, GovernanceEntry b)
    {
        var byVersion = a.Version.CompareTo(b.Version);
        if (byVersion != 0) return byVersion;
        var byAuthor = a.Author.CompareTo(b.Author);
        return byAuthor != 0 ? byAuthor : string.CompareOrdinal(a.Id, b.Id);
    }

    private bool Verified(GovernanceEntry entry, byte[] key)
    {
        var keyText = Convert.ToBase64String(key);
        if (_verified.TryGetValue(entry.Id, out var known) && known == keyText) return true;
        if (!entry.VerifyWith(_tag, key)) return false;
        if (_verified.Count > MaxEntries * 2) _verified.Clear();
        _verified[entry.Id] = keyText;
        return true;
    }

    /// <summary>
    /// O registro é permitido para quem assinou, olhando o servidor como está em <paramref name="state"/>. Null se pode;
    /// senão, o motivo (para quem tentou aqui).
    /// </summary>
    internal static string? Authorize(SpaceGovernanceState state, GovernanceEntry entry)
    {
        var author = entry.Author;
        var isOwner = state.IsOwner(author);
        var permissions = state.PermissionsOf(author);
        var rank = state.RankOf(author);
        switch (entry.Kind)
        {
            case GovernanceKind.Role:
            {
                if (GovernancePayload.ReadRole(entry.Payload) is not { } role) return "Cargo inválido.";
                var everyone = entry.Key == SpaceRole.EveryoneId;
                if (everyone && (role.Deleted || role.Position != 0)) return "O @todos não pode ser apagado nem mudar de lugar.";
                if (!everyone && !role.Deleted && role.Position < 1) return "Cargo inválido.";
                if (isOwner) return null;
                if (!permissions.HasFlag(SpacePermission.ManageRoles)) return "Você não pode mexer nos cargos deste servidor.";
                if (state.Roles.TryGetValue(entry.Key, out var existing) && existing.Position >= rank) return "Esse cargo está no seu nível ou acima: só quem está acima dele muda.";
                if (!role.Deleted && role.Position >= rank) return "Você só cria e move cargos abaixo do seu.";
                if (!role.Deleted && (role.Permissions & ~permissions) != 0) return "Você só dá permissões que você mesmo tem.";
                return null;
            }
            case GovernanceKind.Member:
            {
                if (GovernancePayload.ReadMember(entry.Payload) is not { } grant || entry.Target is not { } target) return "Cargos inválidos.";
                if (state.IsOwner(target)) return "O dono não tem cargos: ele pode tudo.";
                if (isOwner) return null;
                if (!permissions.HasFlag(SpacePermission.ManageRoles)) return "Você não pode dar cargos neste servidor.";
                if (target == author) return "Você não pode mudar os seus próprios cargos.";
                if (state.RankOf(target) >= rank) return "Essa pessoa está no seu nível ou acima.";
                var before = state.RoleIdsOf(target);
                foreach (var id in before.Except(grant.Roles).Concat(grant.Roles.Except(before)))
                {
                    if (!state.Roles.TryGetValue(id, out var role)) continue; // cargo que já não existe: só some
                    if (role.Position >= rank) return $"O cargo {role.Name} está no seu nível ou acima.";
                    if ((role.Effective & ~permissions) != 0) return $"O cargo {role.Name} dá permissões que você não tem.";
                }
                return null;
            }
            case GovernanceKind.Sanction:
            {
                if (GovernancePayload.ReadSanction(entry.Payload) is not { } sanction || entry.Target is not { } target) return "Expulsão inválida.";
                if (sanction.Proof.Length > 0) return "Expulsão por enquete vai pela enquete.";
                if (state.IsOwner(target)) return "Ninguém expulsa o dono do servidor.";
                if (target == author) return "Você não pode se expulsar.";
                if (isOwner) return null;
                if (state.RankOf(target) >= rank) return "Essa pessoa está no seu nível ou acima.";
                SpacePermission needed;
                if (sanction.Lifted)
                    needed = state.Sanctions.TryGetValue(target, out var current) && !current.Lifted && (current.IsPermanent || current.Until - entry.Version > KickMaximum.TotalMilliseconds)
                        ? SpacePermission.Ban : SpacePermission.Kick;
                else needed = sanction.IsPermanent || sanction.Until - entry.Version > (long)KickMaximum.TotalMilliseconds ? SpacePermission.Ban : SpacePermission.Kick;
                // Quem bane também expulsa.
                if (!permissions.HasFlag(needed) && !(needed == SpacePermission.Kick && permissions.HasFlag(SpacePermission.Ban)))
                    return needed == SpacePermission.Ban ? "Você não pode banir neste servidor." : "Você não pode expulsar neste servidor.";
                return null;
            }
            case GovernanceKind.Profile:
                if (GovernancePayload.ReadProfile(entry.Payload) is null) return "Perfil inválido.";
                return isOwner || permissions.HasFlag(SpacePermission.ManageServer) ? null : "Você não pode mudar o servidor.";
            case GovernanceKind.Emoji:
                if (GovernancePayload.ReadEmoji(entry.Payload) is null) return "Emoji inválido.";
                return isOwner || permissions.HasFlag(SpacePermission.ManageEmojis) ? null : "Você não pode mexer nos emojis do servidor.";
            case GovernanceKind.Decree:
                return "Castigo por enquete só vale com a prova da enquete.";
            default:
                return "Registro desconhecido.";
        }
    }

    private static SpaceGovernanceState Build(SpaceCharter charter, Dictionary<(GovernanceKind, string), GovernanceEntry> chosen)
    {
        var roles = new Dictionary<string, SpaceRole>(StringComparer.Ordinal) { [SpaceRole.EveryoneId] = SpaceRole.Everyone() };
        var members = new Dictionary<Guid, MemberGrant>();
        var sanctions = new Dictionary<Guid, SpaceSanction>();
        SpaceProfile? profile = null;
        var emojis = new Dictionary<int, SpaceEmoji>();
        var decrees = new Dictionary<(Guid, AdminAction), SpaceDecree>();
        var custom = 0;
        foreach (var entry in chosen.Values.Where(e => e.Kind == GovernanceKind.Role).OrderBy(e => e.Version).ThenBy(e => e.Key, StringComparer.Ordinal))
        {
            if (GovernancePayload.ReadRole(entry.Payload) is not { } role) continue;
            if (entry.Key == SpaceRole.EveryoneId)
            {
                roles[SpaceRole.EveryoneId] = SpaceRole.Everyone(role.Permissions);
                continue;
            }
            if (role.Deleted || custom >= MaxRoles) continue;
            roles[entry.Key] = new SpaceRole(entry.Key, role.Name, role.Color, role.Permissions, role.Position);
            custom++;
        }
        foreach (var entry in chosen.Values)
        {
            switch (entry.Kind)
            {
                case GovernanceKind.Member when entry.Target is { } target && GovernancePayload.ReadMember(entry.Payload) is { } grant:
                    var kept = grant.Roles.Where(roles.ContainsKey).ToList();
                    if (kept.Count > 0 || grant.Key.Length > 0) members[target] = grant with { Roles = kept };
                    break;
                case GovernanceKind.Sanction when entry.Target is { } target && GovernancePayload.ReadSanction(entry.Payload) is { } sanction:
                    sanctions[target] = sanction;
                    break;
                case GovernanceKind.Profile when GovernancePayload.ReadProfile(entry.Payload) is { } read:
                    profile = read;
                    break;
                case GovernanceKind.Decree when DecreeKey.TryParse(entry.Key, out var who, out var action) && GovernancePayload.ReadDecree(entry.Payload) is { } decree:
                    decrees[(who, action)] = decree with { Version = entry.Version };
                    break;
            }
        }
        // (1.8.3) O que as enquetes deixam de uma vez (nome novo do servidor, cargo dado) vale se for mais novo que o último registro de quem manda.
        var profileVersion = chosen.TryGetValue((GovernanceKind.Profile, GovernanceEntry.ProfileKey), out var profileEntry) ? profileEntry.Version : 0;
        foreach (var rename in decrees.Where(d => d.Key.Item2 == AdminAction.RenameServer && d.Value.Version > profileVersion).OrderBy(d => d.Value.Version).Select(d => d.Value))
        {
            profileVersion = rename.Version;
            profile = (profile ?? new SpaceProfile(string.Empty, null, 0)) with { Name = RoomSpace.CleanName(rename.Text) };
        }
        foreach (var given in decrees.Where(d => d.Key.Item2 == AdminAction.GiveRole).Select(d => d.Value).OrderBy(d => d.Version))
        {
            if (given.Spec is not { } spec || !roles.TryGetValue(given.Text, out var role) || role.IsEveryone || (role.Effective & SpacePermissions.Governing) != 0) continue;
            var memberVersion = chosen.TryGetValue((GovernanceKind.Member, spec.Target.ToString("N")), out var memberEntry) ? memberEntry.Version : 0;
            if (given.Version <= memberVersion) continue;
            members.TryGetValue(spec.Target, out var current);
            var have = current?.Roles ?? [];
            if (have.Contains(role.Id) || have.Count >= MaxRolesPerMember) continue;
            members[spec.Target] = new MemberGrant(current?.Key ?? [], [.. have, role.Id]);
        }
        // (1.7.0) Emojis na ordem dos lugares; um nome repetido fica só no primeiro lugar (igual em todo PC).
        var names = new HashSet<string>(StringComparer.Ordinal);
        foreach (var entry in chosen.Values.Where(e => e.Kind == GovernanceKind.Emoji).OrderBy(e => SpaceEmojis.TrySlot(e.Key, out var s) ? s : int.MaxValue))
        {
            if (!SpaceEmojis.TrySlot(entry.Key, out var slot) || GovernancePayload.ReadEmoji(entry.Payload) is not { Deleted: false, Icon: { } icon } emoji) continue;
            if (names.Add(emoji.Name)) emojis[slot] = new SpaceEmoji(slot, emoji.Name, icon);
        }
        return new SpaceGovernanceState(charter, roles, members, sanctions, profile, emojis, decrees);
    }

    // ───────────────────────── Guardar ─────────────────────────

    public SpaceGovernanceData Export()
    {
        lock (_gate)
        {
            return new SpaceGovernanceData
            {
                Charters = _charters.Select(c => Convert.ToBase64String(c.ToBytes())).ToList(),
                Entries = _entries.Values.SelectMany(g => g.Values).OrderBy(e => e.Version).Select(e => Convert.ToBase64String(e.ToBytes())).ToList(),
                ExpectedOwner = ExpectedOwner?.ToString(),
                AutoClaim = AutoClaim && _charters.Count == 0,
            };
        }
    }

    private static byte[]? Decode(string? base64)
    {
        if (string.IsNullOrEmpty(base64)) return null;
        try { return Convert.FromBase64String(base64); }
        catch (FormatException) { return null; }
    }
}
