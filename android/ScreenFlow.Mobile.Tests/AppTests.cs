using System.Collections.Concurrent;
using System.Diagnostics;
using System.Net;
using ScreenFlow.Core.Files;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Network;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Security;
using ScreenFlow.Infrastructure.Media;
using ScreenFlow.Infrastructure.Room;
using ScreenFlow.Infrastructure.Session;

namespace ScreenFlow.Mobile.Tests;

/// <summary>Faz o papel do Android Keystore nos testes.</summary>
internal sealed class Xor : ISecretProtector
{
    public string Scheme => "teste";
    public byte[] Protect(byte[] data) => data.Select(b => (byte)(b ^ 0x5A)).ToArray();
    public byte[] Unprotect(byte[] data) => Protect(data);
    [System.Runtime.CompilerServices.ModuleInitializer] internal static void Register() => SecretProtection.Register(new Xor());
}

/// <summary>Um celular inteiro (sem telas) numa pasta própria e com a sua fila de interface.</summary>
internal sealed class Phone : IAsyncDisposable
{
    private readonly BlockingCollection<Action> _queue = [];
    private readonly Thread _thread;
    public readonly ConcurrentQueue<string> Said = new();
    public readonly ConcurrentQueue<MobileNotice> Notices = new();
    public readonly List<Exception> Failures = [];

    public Phone(string name, string? folder = null, Action<MobileSettings>? setup = null)
    {
        Folder = folder ?? Directory.CreateTempSubdirectory("sf-").FullName;
        _thread = new Thread(() => { foreach (var action in _queue.GetConsumingEnumerable()) try { action(); } catch (Exception e) { lock (Failures) Failures.Add(e); } }) { IsBackground = true };
        _thread.Start();
        if (folder is null)
        {
            var store = new MobileSettingsStore(Folder);
            var s = store.Current;
            (s.DeviceName, s.DiscoveryPort, s.ControlPort, s.MediaPort, s.FilePort) = (name, Net.FreePort(), Net.FreePort(), Net.FreePort(), Net.FreePort());
            setup?.Invoke(s);
            store.Save();
        }
        Core = new AppCore(Folder, action => { try { _queue.Add(action); } catch (InvalidOperationException) { } });
        Core.Said += Said.Enqueue;
        Core.Notices.Show += Notices.Enqueue;
    }

    public string Folder { get; }
    public AppCore Core { get; }
    public T Do<T>(Func<T> action)
    {
        var done = new TaskCompletionSource<T>();
        _queue.Add(() => { try { done.SetResult(action()); } catch (Exception e) { done.SetException(e); } });
        return done.Task.GetAwaiter().GetResult();
    }
    public void Do(Action action) => Do(() => { action(); return 0; });
    public Task<T> DoAsync<T>(Func<Task<T>> action) => Do(action);
    public Task DoAsync(Func<Task> action) => Do(action);
    public Task Until(Func<AppCore, bool> condition, string what, int seconds = 15) => Net.Until(() => Do(() => condition(Core)), what, seconds);

    public async ValueTask DisposeAsync()
    {
        await DoAsync(async () => await Core.DisposeAsync());
        _queue.CompleteAdding();
        Assert.Empty(Failures);
    }

    public static void Link(Phone a, Phone b, Func<AppCore, ChatRoom> room)
    {
        a.Do(() => room(a.Core).Room!.AddManualPeer(IPAddress.Loopback, b.Core.Settings.DiscoveryPort));
        b.Do(() => room(b.Core).Room!.AddManualPeer(IPAddress.Loopback, a.Core.Settings.DiscoveryPort));
    }

    public static async Task<(Phone A, Phone B)> PairAsync(Action<MobileSettings>? setupB = null)
    {
        var a = new Phone("Ana");
        var b = new Phone("Beto", setup: setupB);
        a.Do(a.Core.Start);
        b.Do(b.Core.Start);
        Link(a, b, c => c.Local);
        await a.Until(c => c.Local.Peer(b.Core.Self) is not null, "Ana ver Beto");
        await b.Until(c => c.Local.Peer(a.Core.Self) is not null, "Beto ver Ana");
        return (a, b);
    }

    /// <summary>Dois celulares na mesma sala privada (com código): é a única sala da rede que mostra chat de texto.</summary>
    public static async Task<(Phone A, Phone B)> PairInPrivateRoomAsync()
    {
        var (a, b) = await PairAsync();
        var invite = a.Do(() => a.Core.CreatePrivateRoom());
        b.Do(() => b.Core.UsePrivateRoom(invite));
        await a.Until(c => c.Local.Peer(b.Core.Self) is not null, "Ana ver Beto na sala privada");
        await b.Until(c => c.Local.Peer(a.Core.Self) is not null, "Beto ver Ana na sala privada");
        return (a, b);
    }
}

public class AppTests
{
    private static async Task MakeFriends(Phone a, Phone b)
    {
        Assert.Null(a.Do(() => a.Core.Direct.Open(b.Core.Self)));
        a.Do(() => a.Core.Direct.RequestFriend(b.Core.Self));
        await b.Until(c => c.Direct.Chat.Store.Find(a.Core.Self)?.Friend == FriendState.Incoming, "o pedido de amizade chegar");
        b.Do(() => b.Core.Direct.Chat.AcceptFriend(a.Core.Self, DateTimeOffset.UtcNow));
        await a.Until(c => c.Direct.Chat.Store.Find(b.Core.Self)?.Friend == FriendState.Friends, "os dois ficarem amigos");
    }

    [Fact]
    public async Task Room_chat_counts_unread_reacts_and_deletes()
    {
        var (a, b) = await Phone.PairInPrivateRoomAsync();
        await using var _ = a; await using var __ = b;
        Assert.Null(a.Do(() => a.Core.Local.Send("oi, @Beto!")));
        await b.Until(c => c.Local.Messages().Any(m => m.Caption == "oi, @Beto!"), "a mensagem chegar");
        Assert.Equal(1, b.Do(() => b.Core.Local.Unread));
        await Net.Until(() => b.Notices.Any(n => n.Record.Kind == Core.Notifications.NotificationKind.Mention), "o aviso de menção");
        var message = b.Do(() => b.Core.Local.Messages()[^1]);
        Assert.Null(b.Do(() => b.Core.Local.React(message, 0)));
        await a.Until(c => c.Local.Reactions(message) is [{ Count: 1, Mine: false }], "a reação chegar");
        b.Do(() => b.Core.Reading(b.Core.Local));
        Assert.Equal(0, b.Do(() => b.Core.Local.Unread));
        Assert.Null(a.Do(() => a.Core.Local.Delete(message)));
        await b.Until(c => c.Local.Messages().Count == 0, "a mensagem sumir");
    }

    [Fact]
    public async Task Open_network_room_has_no_general_chat_and_is_not_listed()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a; await using var __ = b;
        Assert.Empty(a.Do(() => a.Core.VisibleRooms.ToList()));        // sem servidor nem sala privada: lista vazia
        a.Do(() => a.Core.Local.Send("alguém aí?"));
        await Task.Delay(1500);
        Assert.Empty(b.Do(() => b.Core.Local.Messages()));             // o chat geral não chega
        Assert.Equal(0, b.Do(() => b.Core.Unread));
        Assert.Empty(b.Notices);
        // As mensagens diretas e a presença continuam: Ana ainda enxerga o Beto.
        Assert.NotNull(a.Do(() => a.Core.Local.Peer(b.Core.Self)));
        // Um servidor criado por convite aparece.
        var space = a.Do(() => a.Core.CreateSpace("Amigos").Room!);
        Assert.Contains(space, a.Do(() => a.Core.VisibleRooms.ToList()));
    }

    [Fact]
    public async Task Message_in_open_channel_does_not_notify()
    {
        var (a, b) = await Phone.PairInPrivateRoomAsync();
        await using var _ = a; await using var __ = b;
        b.Do(() => b.Core.Reading(b.Core.Local));
        a.Do(() => a.Core.Local.Send("lendo agora"));
        await b.Until(c => c.Local.Messages().Count == 1, "a mensagem chegar");
        Assert.Equal(0, b.Do(() => b.Core.Local.Unread));
        Assert.Empty(b.Notices);
    }

    [Fact]
    public async Task Server_by_invite_has_owner_channels_and_history()
    {
        var a = new Phone("Ana"); var b = new Phone("Beto");
        a.Do(a.Core.Start); b.Do(b.Core.Start);
        var (created, problem) = a.Do(() => a.Core.CreateSpace("Amigos"));
        Assert.Null(problem);
        Assert.True(a.Do(() => created!.IsOwner));
        var code = a.Do(() => created!.InviteCode)!;
        Assert.StartsWith("SF3-", code);
        var link = InviteLinks.Parse(InviteLinks.ForCode(code));
        Assert.Equal((LinkKind.Space, "Amigos"), (link.Kind, link.Name));
        Assert.Null(b.Do(() => b.Core.JoinSpace(link.Code!)).Problem);
        Phone.Link(a, b, c => c.Spaces[0]);
        await b.Until(c => c.Spaces[0].Online == 2 && c.Spaces[0].Rules.IsOwner(a.Core.Self), "Beto entrar e conhecer a dona");
        Assert.Null(a.Do(() => created!.CreateChannel(RoomChannelKind.Text, "planos")));
        Assert.Null(a.Do(() => created!.Send("vamos jogar")));
        await b.Until(c => c.Spaces[0].TextChannels.Any(x => x.Title == "planos" && x.Unread == 1), "o canal e a mensagem chegarem");
        await b.DisposeAsync();

        // Abrir de novo: o servidor, o canal e a conversa continuam lá.
        var again = new Phone("Beto", b.Folder);
        again.Do(again.Core.Start);
        Assert.Contains(again.Do(() => again.Core.Spaces[0].TextChannels), x => x.Title == "planos");
        again.Do(() => again.Core.Spaces[0].OpenChannel(again.Core.Spaces[0].TextChannels[0].Name));
        Assert.Equal("vamos jogar", again.Do(() => again.Core.Spaces[0].Messages().Single().Caption));
        await again.DisposeAsync(); await a.DisposeAsync();
    }

    [Fact]
    public async Task Direct_message_waits_offline_and_arrives_later()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a;
        Assert.Null(a.Do(() => a.Core.Direct.Open(b.Core.Self)));
        Assert.Null(a.Do(() => a.Core.Direct.Send(b.Core.Self, "primeira")));
        await b.Until(c => c.Direct.Unread == 1, "a direta chegar");
        await a.Until(c => c.Direct.Messages(b.Core.Self)[^1].State == DirectState.Delivered, "a confirmação");
        var (folder, id) = (b.Folder, b.Core.Self);
        await b.DisposeAsync();
        await a.Until(c => !c.Direct.IsOnline(id), "Beto sair", 40);
        Assert.Null(a.Do(() => a.Core.Direct.Send(id, "enquanto você dormia")));
        Assert.Equal(DirectState.Pending, a.Do(() => a.Core.Direct.Messages(id)[^1].State));
        await using var again = new Phone("Beto", folder);
        again.Do(again.Core.Start);
        Phone.Link(a, again, c => c.Local);
        await again.Until(c => c.Direct.Messages(a.Core.Self) is [.., { Text: "enquanto você dormia" }], "a mensagem guardada chegar", 30);
    }

    [Fact]
    public async Task Deleting_a_direct_message_and_the_conversation_list()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a;
        await using var __ = b;
        Assert.Contains(a.Do(() => a.Core.Direct.Conversations()), c => c.Peer == b.Core.Self && c is { Online: true, Last: null });
        a.Do(() => a.Core.Direct.Open(b.Core.Self));
        a.Do(() => a.Core.Direct.Send(b.Core.Self, "fica"));
        a.Do(() => a.Core.Direct.Send(b.Core.Self, DirectQuote.Compose("Beto", "oi", "some")));
        await b.Until(c => c.Direct.Unread == 2, "as duas chegarem");
        await a.Until(c => c.Direct.Last(b.Core.Self)?.State == DirectState.Delivered, "a confirmação");
        Assert.True(a.Do(() => a.Core.Direct.Conversations())[0] is { Mine: true });
        a.Do(() => a.Core.Direct.DeleteMessage(b.Core.Self, a.Core.Direct.Last(b.Core.Self)!));
        Assert.Equal("fica", a.Do(() => a.Core.Direct.Last(b.Core.Self))!.Text);
        Assert.Equal("fica", Assert.Single(a.Do(() => a.Core.Direct.Chat.Store.Load(b.Core.Self))).Text);
        Assert.Equal(2, b.Do(() => b.Core.Direct.Messages(a.Core.Self)).Count);
    }

    [Fact]
    public async Task Direct_image_is_encrypted_at_rest_and_opens()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a; await using var __ = b;
        a.Do(() => a.Core.Direct.Open(b.Core.Self));
        var picture = Enumerable.Range(0, 60_000).Select(i => (byte)(i * 31)).ToArray();
        Assert.Null(a.Do(() => a.Core.Direct.Send(b.Core.Self, "", new PreparedImage(picture, 300, 200))));
        await b.Until(c => c.Direct.Messages(a.Core.Self) is [{ Image: { } i }] && c.Blobs.Has(i.BlobId), "a imagem chegar");
        var image = b.Do(() => b.Core.Direct.Messages(a.Core.Self)[0].Image!);
        Assert.NotEqual(picture, b.Core.Blobs.Get(image.BlobId));
        Assert.Equal(picture, b.Core.Direct.OpenBlob(image.BlobId, image.Key));
    }

    [Fact]
    public async Task Call_rings_connects_and_ends_on_both_sides()
    {
        AudioDevices.OpenMicrophone = () => new ToneVoiceInput();
        try
        {
            var (a, b) = await Phone.PairAsync();
            await using var _ = a; await using var __ = b;
            await MakeFriends(a, b);
            Assert.Null(a.Do(() => a.Core.Calls.Dial(b.Core.Self)));
            await b.Until(c => c.Calls.IsRinging, "tocar");
            Assert.Contains(b.Notices, n => n.Record.Kind == Core.Notifications.NotificationKind.IncomingCall);
            Assert.True(b.Do(b.Core.Calls.Accept));
            await a.Until(c => c.Calls.Current?.State == CallState.Connected, "conectar");
            await b.Until(c => c.Calls.Current?.State == CallState.Connected, "conectar dos dois lados");
            await b.Until(c => c.Local.VoiceMembers(c.Calls.Current!.Channel).Any(p => p.Id == a.Core.Self && p.Speaking), "ouvir a voz");
            Assert.True(a.Do(a.Core.Calls.Hangup));
            await b.Until(c => c.Calls.Current is null && c.VoiceRoom is null, "desligar");
            Assert.Equal(CallResult.Completed, b.Do(() => b.Core.Calls.History[0].Result));
        }
        finally { AudioDevices.OpenMicrophone = null; }
    }

    [Fact]
    public async Task Refused_call_and_missed_call_are_recorded()
    {
        AudioDevices.OpenMicrophone = () => new ToneVoiceInput();
        try
        {
            var (a, b) = await Phone.PairAsync();
            await using var _ = a; await using var __ = b;
            await MakeFriends(a, b);
            a.Do(() => a.Core.Calls.Dial(b.Core.Self));
            await b.Until(c => c.Calls.IsRinging, "tocar");
            b.Do(b.Core.Calls.Decline);
            await a.Until(c => c.Calls.History is [{ Result: CallResult.Declined }], "a recusa chegar");
            a.Do(() => a.Core.Calls.Dial(b.Core.Self));
            await b.Until(c => c.Calls.IsRinging, "tocar de novo");
            a.Do(a.Core.Calls.Hangup);
            await b.Until(c => c.Calls.History[0].Result == CallResult.Missed, "a perdida");
            Assert.Contains(b.Notices, n => n.Record.Kind == Core.Notifications.NotificationKind.MissedCall);
        }
        finally { AudioDevices.OpenMicrophone = null; }
    }

    [Fact]
    public async Task File_is_downloaded_whole_and_checked()
    {
        var (a, b) = await Phone.PairInPrivateRoomAsync();
        await using var _ = a; await using var __ = b;
        var content = new byte[3_000_000];
        new Random(7).NextBytes(content);
        var path = Path.Combine(a.Core.Files.Outgoing, "foto.zip");
        File.WriteAllBytes(path, content);
        var (file, problem) = await a.DoAsync(() => a.Core.Files.ShareAsync(path, "foto.zip", ChatFileKind.File, null));
        Assert.Null(problem);
        // Neste teste os dois estão no mesmo aparelho: o endereço local basta.
        var local = file! with { Addresses = ["127.0.0.1"] };
        a.Do(() => a.Core.Local.Send("", file: local));
        await b.Until(c => c.Local.Messages().Any(m => m.File is not null), "a mensagem do arquivo");
        var item = b.Do(() => { var m = b.Core.Local.Messages()[^1]; return b.Core.Files.Item(m.File!, m.AuthorId); });
        Assert.Null(b.Do(() => b.Core.Files.Download(item)));
        await b.Until(_ => item.State == FileDownloadState.Completed, "o download terminar");
        Assert.Equal(content, File.ReadAllBytes(item.Path!));
        Assert.StartsWith(Path.Combine(b.Folder, "arquivos"), item.Path);
    }

    [Fact]
    public async Task Phone_transmits_and_another_phone_watches_after_approval()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a; await using var __ = b;
        var asked = 0;
        a.Core.Live.ApprovalRequested += p => { asked++; a.Core.Live.Answer(p.Id, true); };
        var video = new FakeVideo();
        Assert.Null(await a.DoAsync(() => a.Core.Live.StartAsync(new LiveSetup(StreamMode.Screen, video, null, [new EncoderInfo("teste", VideoCodec.H264, true, 4096, 4096)]))));
        await b.Until(c => c.Computers.Now().Any(x => x.Target.Person == a.Core.Self), "a transmissão aparecer na lista");
        var target = b.Do(() => b.Core.Computers.Now().First(x => x.Target.Person == a.Core.Self).Target);
        var player = await b.DoAsync(() => b.Core.WatchAsync(target));
        b.Do(() => player.Start(r => new FakeDecoder(r), [VideoCodec.H264], 1920, 1080, 60, new Prompts()));
        await b.Until(_ => player.HasPicture, "a imagem aparecer");
        Assert.Equal(1, asked);
        await a.Until(c => c.Live.Session!.WatchingCount == 1, "contar quem assiste");
        Assert.False(b.Do(() => player.CanControl && player.Controlling));
        await a.DoAsync(() => a.Core.Live.StopAsync());
        await b.Until(c => c.Computers.Now().All(x => x.Target.Person != a.Core.Self), "sumir da lista", 25);
        Assert.False(a.Do(() => a.Core.Live.IsLive));
    }

    [Fact]
    public async Task Server_only_stream_refuses_who_is_outside()
    {
        var a = new Phone("Ana"); var b = new Phone("Beto");
        a.Do(a.Core.Start); b.Do(b.Core.Start);
        await using var _ = a; await using var __ = b;
        var space = a.Do(() => a.Core.CreateSpace("Clube").Room!);
        a.Do(() => a.Core.Settings.ApproveEachViewer = false);
        Assert.Null(await a.DoAsync(() => a.Core.Live.StartAsync(new LiveSetup(StreamMode.Screen, new FakeVideo(), null, [new EncoderInfo("teste", VideoCodec.H264, true, 4096, 4096)], Room: space))));
        var address = a.Do(() => a.Core.Live.Address!.ToString());
        var outsider = await b.DoAsync(() => b.Core.WatchAsync(new WatchTarget(address, a.Core.Settings.ControlPort, "Ana")));
        b.Do(() => outsider.Start(r => new FakeDecoder(r), [VideoCodec.H264], 1920, 1080, 60, new Prompts()));
        await b.Until(_ => outsider.State == ConnectionState.Error, "a recusa");
        Assert.False(outsider.HasPicture);

        b.Do(() => b.Core.JoinSpace(space.InviteCode!));
        Phone.Link(a, b, c => c.Spaces[0]);
        await b.Until(c => c.Computers.Now().Any(x => x.Target.MembersOnly), "aparecer para o membro");
        var target = b.Do(() => b.Core.Computers.Now().First(x => x.Target.MembersOnly).Target);
        var member = await b.DoAsync(() => b.Core.WatchAsync(target));
        b.Do(() => member.Start(r => new FakeDecoder(r), [VideoCodec.H264], 1920, 1080, 60, new Prompts()));
        await b.Until(_ => member.HasPicture, "o membro assistir");
    }

    [Fact]
    public async Task Blocked_person_cannot_reach_me()
    {
        var (a, b) = await Phone.PairAsync();
        await using var _ = a; await using var __ = b;
        b.Do(() => b.Core.Block(a.Core.Self, "Ana", true));
        a.Do(() => a.Core.Local.Send("me ouve?"));
        await Task.Delay(1500);
        Assert.Empty(b.Do(() => b.Core.Local.Messages()));
    }

    [ServerFact]
    public async Task Talks_through_the_rust_server()
    {
        var port = Net.FreePort();
        var data = Directory.CreateTempSubdirectory("sf-servidor-").FullName;
        using var server = Process.Start(new ProcessStartInfo(ServerFactAttribute.Path!, ["--nome", "Casa", "--senha", "segredo123", "--endereco", "127.0.0.1", "--porta", port.ToString(), "--pasta", data]) { RedirectStandardOutput = true, RedirectStandardError = true })!;
        try
        {
            await using var a = new Phone("Ana"); await using var b = new Phone("Beto"); await using var wrong = new Phone("Caio");
            foreach (var phone in new[] { a, b, wrong }) phone.Do(phone.Core.Start);
            await Task.Delay(500);
            Assert.Null(await a.DoAsync(() => a.Core.SetServerAsync($"127.0.0.1:{port}", "segredo123")));
            await b.DoAsync(() => b.Core.SetServerAsync($"127.0.0.1:{port}", "segredo123"));
            await wrong.DoAsync(() => wrong.Core.SetServerAsync($"127.0.0.1:{port}", "errada"));
            await a.Until(c => c.Local.Title == "Casa" && c.Local.Peer(b.Core.Self) is not null, "os dois no servidor");
            await b.Until(c => c.Local.Peer(a.Core.Self) is not null, "Beto ver Ana");
            Assert.Null(a.Do(() => a.Core.Local.Send("pelo servidor")));
            await b.Until(c => c.Local.Messages().Any(m => m.Caption == "pelo servidor"), "a mensagem passar");
            Assert.Null(a.Do(() => a.Core.Local.CreateChannel(RoomChannelKind.Text, "jogos")));
            await b.Until(c => c.Local.TextChannels.Any(x => x.Title == "jogos"), "o canal do servidor aparecer");
            Assert.Null(wrong.Do(() => wrong.Core.Local.Peer(a.Core.Self)));
            await wrong.Until(c => c.Local.ServerStatus!.State == RoomServerState.WrongPassword, "o aviso de senha errada");

            a.Do(() => a.Core.Settings.ApproveEachViewer = false);
            Assert.Null(await a.DoAsync(() => a.Core.Live.StartAsync(new LiveSetup(StreamMode.Screen, new FakeVideo(), null, [new EncoderInfo("teste", VideoCodec.H264, true, 4096, 4096)]))));
            await b.Until(c => c.Computers.Now().Any(x => x.Target.ViaServer), "a transmissão pelo servidor aparecer");
            var target = b.Do(() => b.Core.Computers.Now().First(x => x.Target.ViaServer).Target);
            var player = await b.DoAsync(() => b.Core.WatchAsync(target));
            b.Do(() => player.Start(r => new FakeDecoder(r), [VideoCodec.H264], 1920, 1080, 60, new Prompts()));
            await b.Until(_ => player.HasPicture, "assistir pelo servidor");
            Assert.NotNull(await b.DoAsync(player.RequestControlAsync));
        }
        finally { server.Kill(); await server.WaitForExitAsync(); }
    }

    private sealed class Prompts : IPlayerPrompts
    {
        public Task<string?> AskPinAsync(string computer, bool wrong, bool serverPassword) => Task.FromResult<string?>(null);
        public Task<bool> ConfirmIdentityAsync(HostIdentityCheck check) => Task.FromResult(false);
    }
}

/// <summary>Só roda com o servidor Rust compilado (variável SCREENFLOW_SERVIDOR com o caminho); sem ele aparece como pulado.</summary>
public sealed class ServerFactAttribute : FactAttribute
{
    public static readonly string? Path = Environment.GetEnvironmentVariable("SCREENFLOW_SERVIDOR");
    public ServerFactAttribute() { if (!File.Exists(Path)) Skip = "Sem SCREENFLOW_SERVIDOR (cargo build -p screenflow-server)."; }
}
