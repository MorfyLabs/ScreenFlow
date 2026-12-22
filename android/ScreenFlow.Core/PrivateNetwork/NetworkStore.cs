using System.Net;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using ScreenFlow.Core.Diagnostics;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;

namespace ScreenFlow.Core.PrivateNetwork;

/// <summary>
/// O arquivo da identidade existe mas não abre (outra conta do Windows, outro PC, arquivo corrompido). Não se gera uma
/// identidade nova em silêncio: trocar a chave de um host invalida a rede inteira (os convidados fixam a chave dele no convite),
/// e trocar a de um convidado o tira da rede. Quem chama mostra o problema e, se a pessoa aceitar, chama
/// <see cref="NetworkStore.ResetIdentity"/>.
/// </summary>
public sealed class IdentityUnreadableException(string message, Exception? inner = null) : Exception(message, inner);

/// <summary>A rede que este PC hospeda: o que não muda entre aberturas do app.</summary>
/// <param name="Rendezvous">Servidor de sinalização do P2P (wss://) escolhido pela pessoa; null = sem P2P.</param>
public sealed record HostSettings(string NetworkName, byte[] NetworkId, Ipv4Prefix Prefix, int Port, DateTimeOffset Created, string? Rendezvous = null);

/// <summary>
/// Uma rede em que este PC já entrou. Guarda só o que serve para voltar (a chave do host e os endereços de contato dele): o
/// segredo do convite <b>não</b> é guardado. Quem já foi aceito volta pela própria chave; quem ainda esperava aprovação abre o
/// link de novo.
/// </summary>
public sealed record GuestMembership(byte[] NetworkId, string NetworkName, byte[] HostKey, IReadOnlyList<IPEndPoint> Endpoints, DateTimeOffset Joined)
{
    public string Key => Convert.ToHexString(NetworkId);

    /// <summary>
    /// Um <see cref="Invite"/> para reconectar sem o segredo: credencial zerada. O host procura o membro pela chave pública
    /// <b>antes</b> de olhar o convite, então quem foi aceito entra mesmo assim, e quem foi revogado ou nunca existiu não passa
    /// (a credencial zerada não resgata nada).
    /// </summary>
    public Invite ToRejoinInvite() => new(NetworkId, new byte[16], new byte[16], DateTimeOffset.MaxValue, HostKey, NetworkName, Endpoints, RequiresApproval: false);
}

/// <summary>
/// Guarda no disco o que a rede privada precisa para continuar depois de fechar o app: a identidade (chave privada cifrada pelo
/// protetor do sistema, no Windows o DPAPI), a configuração do host, os convites (só hashes), os membros e as redes em que o
/// PC é convidado. Sem protetor (testes no Linux), a identidade vale só enquanto o app está aberto e nada secreto é gravado.
/// </summary>
public sealed class NetworkStore
{
    public const int MaxMemberships = 8;
    private static readonly byte[] IdentityMagic = "SFID1"u8.ToArray();
    private static readonly JsonSerializerOptions Json = new() { MaxDepth = 8 };

    private readonly string _directory;
    private readonly ISecretProtector? _protector;
    private readonly TimeProvider _time;
    private readonly object _gate = new();

    public NetworkStore(string directory, ISecretProtector? protector, TimeProvider? time = null)
    {
        _directory = directory;
        _protector = protector;
        _time = time ?? TimeProvider.System;
    }

    /// <summary>Só para testes: aceita endereços de loopback nos vínculos guardados (o convite real nunca os traz).</summary>
    public bool AllowLoopback { get; init; }

    /// <summary>Falso: a identidade é nova a cada abertura (não há como cifrar a chave privada).</summary>
    public bool CanPersistIdentity => _protector is not null;

    private string PathOf(string name) => Path.Combine(_directory, name);

    // ---- identidade ----

    /// <exception cref="IdentityUnreadableException">O arquivo existe e não abre. Nada é sobrescrito.</exception>
    public SpaceSigner LoadOrCreateIdentity()
    {
        lock (_gate)
        {
            var path = PathOf("identity.bin");
            if (File.Exists(path))
            {
                var opened = OpenIdentity(path, out var reason);
                return opened ?? throw new IdentityUnreadableException(reason);
            }
            var created = SpaceSigner.Create();
            if (_protector is not null) WriteAtomic(path, SealIdentity(created.Export()));
            return created;
        }
    }

    /// <summary>Põe o arquivo da identidade de lado (não apaga) para <see cref="LoadOrCreateIdentity"/> criar outra.</summary>
    public void ResetIdentity()
    {
        lock (_gate)
        {
            var path = PathOf("identity.bin");
            if (!File.Exists(path)) return;
            var stamp = _time.GetUtcNow().ToString("yyyyMMddHHmmss");
            File.Move(path, PathOf($"identity.bin.sem-uso-{stamp}"), overwrite: true);
        }
    }

    private byte[] SealIdentity(byte[] privateKey)
    {
        var scheme = Encoding.ASCII.GetBytes(_protector!.Scheme);
        try
        {
            var protectedKey = _protector.Protect(privateKey);
            return [.. IdentityMagic, (byte)scheme.Length, .. scheme, .. protectedKey];
        }
        finally
        {
            CryptographicOperations.ZeroMemory(privateKey);
        }
    }

    private SpaceSigner? OpenIdentity(string path, out string reason)
    {
        byte[] data;
        try { data = File.ReadAllBytes(path); }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            reason = $"Não deu para ler a identidade da rede privada: {e.Message}";
            return null;
        }
        var header = IdentityMagic.Length + 1;
        if (data.Length <= header || !data.AsSpan(0, IdentityMagic.Length).SequenceEqual(IdentityMagic) || data.Length < header + data[IdentityMagic.Length])
        {
            reason = "O arquivo da identidade da rede privada está corrompido.";
            return null;
        }
        var schemeLength = data[IdentityMagic.Length];
        var scheme = Encoding.ASCII.GetString(data, header, schemeLength);
        if (_protector is null || scheme != _protector.Scheme)
        {
            reason = "A identidade da rede privada foi guardada de outro jeito (outro PC ou outra conta do Windows) e não abre aqui.";
            return null;
        }
        byte[]? plain = null;
        try
        {
            plain = _protector.Unprotect(data[(header + schemeLength)..]);
            var signer = SpaceSigner.Import(plain);
            if (signer is not null)
            {
                reason = "";
                return signer;
            }
            reason = "A identidade da rede privada guardada não é uma chave válida.";
            return null;
        }
        catch (Exception e) when (e is not OutOfMemoryException)
        {
            // O protetor do sistema pode falhar com tipos diferentes (CryptographicException, ArgumentException, Overflow...)
            // diante de um arquivo estranho; para quem chama é tudo "não abre".
            reason = "A identidade da rede privada não abriu neste PC (outra conta do Windows ou outro PC?).";
            Log.Warn($"Identidade da rede privada: {e.Message}");
            return null;
        }
        finally
        {
            if (plain is not null) CryptographicOperations.ZeroMemory(plain);
        }
    }

    // ---- host ----

    private sealed record HostFile(string Name, string NetworkId, string Prefix, int Port, DateTimeOffset Created, string? Rendezvous = null);

    public HostSettings? LoadHostSettings()
    {
        var file = ReadJson<HostFile>("host.json");
        // Um arquivo parcial ({"Port":80}) vira um registro com textos nulos: é "sem configuração", não uma exceção.
        if (file is null || file.Name is null || file.NetworkId is null || file.Prefix is null) return null;
        try
        {
            var id = Convert.FromHexString(file.NetworkId);
            if (id.Length != 16 || !Ipv4Prefix.TryParse(file.Prefix, out var prefix) || file.Port is < 1024 or > 65535) return null;
            return new HostSettings(Invite.CleanNetworkName(file.Name), id, prefix, file.Port, file.Created, Invite.IsValidRendezvous(file.Rendezvous) ? file.Rendezvous : null);
        }
        catch (FormatException) { return null; }
    }

    public void SaveHostSettings(HostSettings settings)
        => WriteJson("host.json", new HostFile(settings.NetworkName, Convert.ToHexString(settings.NetworkId), settings.Prefix.ToString(), settings.Port, settings.Created, settings.Rendezvous));

    /// <summary>Apaga a configuração, os convites e os membros: a rede deixa de existir neste PC.</summary>
    public void DeleteHost()
    {
        lock (_gate)
            foreach (var name in new[] { "host.json", "invites.json", "members.json" })
                File.Delete(PathOf(name));
    }

    public void LoadInto(InviteBook invites)
    {
        var text = ReadText("invites.json");
        if (text is not null) invites.Load(text);
    }

    public void LoadInto(MemberBook members)
    {
        var text = ReadText("members.json");
        if (text is not null) members.Load(text);
    }

    /// <summary>
    /// Grava os convites e os membros a cada mudança, em segundo plano e juntando mudanças seguidas. <see cref="IDisposable.Dispose"/>
    /// faz a última gravação na hora (sem perder o que ainda estava pendente).
    /// </summary>
    public IDisposable AutoSave(InviteBook invites, MemberBook members) => new AutoSaver(this, invites, members);

    private void SaveNow(InviteBook invites, MemberBook members)
    {
        try
        {
            WriteText("invites.json", invites.Save());
            WriteText("members.json", members.Save());
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Log.Warn($"Não deu para gravar o estado da rede privada: {e.Message}");
        }
    }

    private sealed class AutoSaver : IDisposable
    {
        private readonly NetworkStore _store;
        private readonly InviteBook _invites;
        private readonly MemberBook _members;
        private int _dirty;
        private int _running;
        private int _disposed;

        public AutoSaver(NetworkStore store, InviteBook invites, MemberBook members)
        {
            _store = store;
            _invites = invites;
            _members = members;
            invites.Changed += Mark;
            members.Changed += Mark;
        }

        private void Mark()
        {
            if (Volatile.Read(ref _disposed) == 1) return;
            Volatile.Write(ref _dirty, 1);
            if (Interlocked.Exchange(ref _running, 1) == 1) return;
            _ = Task.Run(async () =>
            {
                try
                {
                    await Task.Delay(100).ConfigureAwait(false);
                    while (Interlocked.Exchange(ref _dirty, 0) == 1 && Volatile.Read(ref _disposed) == 0)
                    {
                        _store.SaveNow(_invites, _members);
                        await Task.Delay(100).ConfigureAwait(false);
                    }
                }
                finally
                {
                    Volatile.Write(ref _running, 0);
                    // Uma mudança que chegou entre o último laço e aqui não pode ficar sem gravar.
                    if (Volatile.Read(ref _dirty) == 1 && Volatile.Read(ref _disposed) == 0) Mark();
                }
            });
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
            _invites.Changed -= Mark;
            _members.Changed -= Mark;
            _store.SaveNow(_invites, _members);
        }
    }

    // ---- convidado ----

    private sealed record MembershipFile(string NetworkId, string Name, string HostKey, List<string> Endpoints, DateTimeOffset Joined);

    public IReadOnlyList<GuestMembership> LoadMemberships()
    {
        var files = ReadJson<List<MembershipFile>>("guest.json");
        var list = new List<GuestMembership>();
        foreach (var file in files?.Take(MaxMemberships) ?? [])
        {
            if (file?.NetworkId is null || file.Name is null || file.HostKey is null || file.Endpoints is null) continue;
            try
            {
                var id = Convert.FromHexString(file.NetworkId);
                var hostKey = Convert.FromBase64String(file.HostKey);
                if (id.Length != 16 || !SpaceSigner.IsValidPublicKey(hostKey)) continue;
                var endpoints = new List<IPEndPoint>();
                foreach (var text in file.Endpoints.Take(Invite.MaxEndpoints))
                    if (IPEndPoint.TryParse(text, out var endpoint) && endpoint.Port != 0 && Invite.IsUsableEndpoint(endpoint.Address, AllowLoopback)) endpoints.Add(endpoint);
                list.Add(new GuestMembership(id, Invite.CleanNetworkName(file.Name), hostKey, endpoints, file.Joined));
            }
            catch (FormatException) { }
        }
        return list;
    }

    /// <summary>Grava (ou atualiza) a rede em que este PC entrou. Passando de <see cref="MaxMemberships"/>, sai a mais antiga.</summary>
    public void SaveMembership(GuestMembership membership)
    {
        lock (_gate)
        {
            var all = LoadMemberships().Where(m => m.Key != membership.Key).Append(membership)
                .OrderByDescending(m => m.Joined).Take(MaxMemberships).ToList();
            WriteMemberships(all);
        }
    }

    public void ForgetMembership(byte[] networkId)
    {
        lock (_gate)
        {
            var key = Convert.ToHexString(networkId);
            WriteMemberships(LoadMemberships().Where(m => m.Key != key).ToList());
        }
    }

    private void WriteMemberships(List<GuestMembership> all)
        => WriteJson("guest.json", all.Select(m => new MembershipFile(m.Key, m.NetworkName, Convert.ToBase64String(m.HostKey),
            m.Endpoints.Select(e => e.ToString()).ToList(), m.Joined)).ToList());

    // ---- arquivos ----

    private T? ReadJson<T>(string name) where T : class
    {
        var text = ReadText(name);
        if (text is null) return null;
        try { return JsonSerializer.Deserialize<T>(text, Json); }
        catch (JsonException) { return null; }
    }

    private void WriteJson<T>(string name, T value) => WriteText(name, JsonSerializer.Serialize(value));

    private string? ReadText(string name)
    {
        lock (_gate)
        {
            try
            {
                var path = PathOf(name);
                if (!File.Exists(path)) return null;
                var info = new FileInfo(path);
                return info.Length > 1_000_000 ? null : File.ReadAllText(path, Encoding.UTF8);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { return null; }
        }
    }

    private void WriteText(string name, string text) => WriteAtomic(PathOf(name), Encoding.UTF8.GetBytes(text));

    /// <summary>Grava num arquivo temporário e troca: uma queda de energia no meio não deixa o arquivo pela metade.</summary>
    private void WriteAtomic(string path, byte[] data)
    {
        lock (_gate)
        {
            Directory.CreateDirectory(_directory);
            var temp = path + ".tmp";
            File.WriteAllBytes(temp, data);
            File.Move(temp, path, overwrite: true);
        }
    }
}
