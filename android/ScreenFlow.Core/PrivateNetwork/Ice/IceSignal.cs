using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text;
using ScreenFlow.Core.Room;

namespace ScreenFlow.Core.PrivateNetwork.Ice;

public enum IceSignalKind : byte { Offer = 1, Answer = 2 }

/// <summary>
/// O que os dois lados trocam pela sinalização para o ICE: credenciais temporárias (ufrag/senha, novas a cada sessão) e
/// candidatos. Assinado de ponta a ponta com a chave do ScreenFlow de quem manda: o servidor de sinalização só repassa bytes e
/// não consegue se passar por ninguém nem trocar candidatos (RFC 8445 exige que a troca seja íntegra).
/// </summary>
/// <remarks>
/// Formato (versão 1): "SFI1" | tipo | sessão (16) | hora (ms, 8) | ufrag | senha | n | candidatos | chave (65) |
/// convite? (0/1, id 16, HMAC-SHA256 32) | assinatura ECDSA P-256 (64) sobre "SF-NET-v1 ice|" + tudo antes dela.
/// O HMAC (chave = SHA256 do segredo do convite) prova a quem ainda não é membro que o pedido vem de quem tem o convite.
/// </remarks>
public sealed record IceSignal(
    IceSignalKind Kind,
    byte[] SessionId,
    DateTimeOffset Time,
    string Ufrag,
    string Password,
    IReadOnlyList<IceCandidate> Candidates,
    byte[] SenderKey,
    byte[]? InviteId)
{
    public const int MaxCandidates = 16;
    public const int MaxBytes = 4096;
    public static readonly TimeSpan MaxClockSkew = TimeSpan.FromMinutes(2);
    private static readonly byte[] Magic = "SFI1"u8.ToArray();
    private static readonly byte[] Context = "SF-NET-v1 ice|"u8.ToArray();
    private const int MacBytes = 32;

    public static byte[] NewSessionId() => RandomNumberGenerator.GetBytes(16);

    /// <summary>A chave do HMAC do convite: o mesmo SHA256 do segredo que o host guarda.</summary>
    public static byte[] InviteMacKey(byte[] secret) => SHA256.HashData(secret);

    /// <summary>Monta e assina. <paramref name="inviteMacKey"/> só na oferta de quem ainda não é membro.</summary>
    public byte[] Encode(SpaceSigner signer, byte[]? inviteMacKey = null)
    {
        if (!signer.PublicKey.AsSpan().SequenceEqual(SenderKey)) throw new ArgumentException("A chave de quem assina não é a do remetente.", nameof(signer));
        if (SessionId.Length != 16 || Candidates.Count > MaxCandidates) throw new ArgumentException("Sinal ICE inválido.");
        var body = new List<byte>(1024);
        body.AddRange(Magic);
        body.Add((byte)Kind);
        body.AddRange(SessionId);
        Span<byte> number = stackalloc byte[8];
        BinaryPrimitives.WriteInt64BigEndian(number, Time.ToUnixTimeMilliseconds());
        body.AddRange(number.ToArray());
        AddText(body, Ufrag, 64);
        AddText(body, Password, 128);
        body.Add((byte)Candidates.Count);
        foreach (var candidate in Candidates) AddText(body, candidate.Encode(), 160);
        body.AddRange(SenderKey);
        if (InviteId is { Length: InviteCredential.IdBytes } invite && inviteMacKey is not null)
        {
            body.Add(1);
            body.AddRange(invite);
            body.AddRange(HMACSHA256.HashData(inviteMacKey, body.ToArray()));
        }
        else body.Add(0);
        body.AddRange(signer.Sign([.. Context, .. body]));
        if (body.Count > MaxBytes) throw new InvalidOperationException("Sinal ICE grande demais.");
        return body.ToArray();
    }

    /// <summary>Resultado da leitura: o sinal (assinatura de <see cref="SenderKey"/> já conferida) e o que o HMAC cobre.</summary>
    public sealed record Decoded(IceSignal Signal, byte[] MacCoveredBody, byte[]? Mac);

    /// <summary>
    /// Lê e confere a assinatura pela chave que veio junto. Quem chama ainda decide se essa chave tem autoridade (o host do convite,
    /// um membro, ou um convite válido pelo HMAC) e confere a hora e a repetição.
    /// </summary>
    public static Decoded? TryDecode(ReadOnlySpan<byte> data)
    {
        try { return Decode(data); }
        catch (Exception exception) when (exception is ArgumentException or IndexOutOfRangeException or ArgumentOutOfRangeException or FormatException) { return null; }
    }

    private static Decoded? Decode(ReadOnlySpan<byte> data)
    {
        if (data.Length is < 4 + 1 + 16 + 8 + 3 + 1 + 65 + 1 + 64 or > MaxBytes || !data[..4].SequenceEqual(Magic)) return null;
        var at = 4;
        var kind = (IceSignalKind)data[at++];
        if (kind is not (IceSignalKind.Offer or IceSignalKind.Answer)) return null;
        var session = data.Slice(at, 16).ToArray(); at += 16;
        var millis = BinaryPrimitives.ReadInt64BigEndian(data[at..]); at += 8;
        if (millis is < 0 or > 253402300799000) return null;
        var ufrag = ReadText(data, ref at, 64);
        var password = ReadText(data, ref at, 128);
        if (ufrag is null || password is null || ufrag.Length < 4 || password.Length < 22) return null;
        var count = data[at++];
        if (count > MaxCandidates) return null;
        var candidates = new List<IceCandidate>(count);
        for (var i = 0; i < count; i++)
        {
            var text = ReadText(data, ref at, 160);
            if (text is null) return null;
            if (IceCandidate.Decode(text) is { } candidate) candidates.Add(candidate);
        }
        var key = data.Slice(at, SpaceSigner.PublicKeyBytes).ToArray(); at += SpaceSigner.PublicKeyBytes;
        if (!SpaceSigner.IsValidPublicKey(key)) return null;
        byte[]? inviteId = null;
        byte[]? mac = null;
        byte[] macCovered = [];
        var hasInvite = data[at++];
        if (hasInvite == 1)
        {
            inviteId = data.Slice(at, InviteCredential.IdBytes).ToArray(); at += InviteCredential.IdBytes;
            macCovered = data[..at].ToArray();
            mac = data.Slice(at, MacBytes).ToArray(); at += MacBytes;
        }
        else if (hasInvite != 0) return null;
        if (data.Length - at != SpaceSigner.SignatureBytes) return null;
        if (!SpaceSigner.Verify(key, [.. Context, .. data[..at]], data[at..])) return null;
        var signal = new IceSignal(kind, session, DateTimeOffset.FromUnixTimeMilliseconds(millis), ufrag, password, candidates, key, inviteId);
        return new Decoded(signal, macCovered, mac);
    }

    /// <summary>A hora do sinal está perto da nossa (contra repetição de um sinal antigo gravado).</summary>
    public bool IsFresh(DateTimeOffset now) => (now - Time).Duration() <= MaxClockSkew;

    private static void AddText(List<byte> body, string text, int max)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        if (bytes.Length > max) throw new ArgumentException("Texto grande demais no sinal ICE.");
        body.Add((byte)bytes.Length);
        body.AddRange(bytes);
    }

    private static string? ReadText(ReadOnlySpan<byte> data, ref int at, int max)
    {
        var length = data[at++];
        if (length > max || at + length > data.Length) return null;
        var text = Encoding.UTF8.GetString(data.Slice(at, length));
        at += length;
        return text;
    }
}

/// <summary>Lembra as sessões já vistas por alguns minutos: o mesmo sinal reenviado (por um servidor ou por quem gravou) é ignorado.</summary>
public sealed class IceReplayGuard
{
    private readonly Dictionary<string, DateTimeOffset> _seen = new(StringComparer.Ordinal);
    private readonly object _gate = new();
    private readonly int _capacity;

    public IceReplayGuard(int capacity = 4096) => _capacity = capacity;

    /// <summary>true na primeira vez que a sessão aparece (dentro da janela de hora); false se é repetição ou se a memória encheu.</summary>
    public bool FirstTime(byte[] sessionId, IceSignalKind kind, DateTimeOffset now)
    {
        var key = (byte)kind + Convert.ToHexString(sessionId);
        lock (_gate)
        {
            if (_seen.Count >= _capacity)
                foreach (var old in _seen.Where(e => now - e.Value > IceSignal.MaxClockSkew * 2).Select(e => e.Key).ToList()) _seen.Remove(old);
            if (_seen.ContainsKey(key) || _seen.Count >= _capacity) return false;
            _seen[key] = now;
            return true;
        }
    }
}
