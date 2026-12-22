using Android.Text;
using Android.Views;
using Android.Widget;
using ScreenFlow.Core.Files;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Room;
using ScreenFlow.Infrastructure.Room;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Uma conversa: um canal de sala ou uma mensagem direta.</summary>
public sealed class ChatPage : Page
{
    private readonly ChatRoom? _room;
    private readonly Guid? _peer;
    private LinearLayout _list = null!, _compose = null!;
    private ScrollView _scroll = null!;
    private TextView _replying = null!;
    private EditText _input = null!;
    private ChatReply? _reply;
    private string _search = "";
    private VoiceNoteRecorder? _recorder;
    private TrackOutput? _playing;
    private int _last;

    private ChatPage(ChatRoom? room, Guid? peer) { _room = room; _peer = peer; }
    public static ChatPage Channel(ChatRoom room) => new(room, null);
    public static ChatPage Direct(Guid peer) => new(null, peer);

    private Kit Kit => K;
    public override string Title => _room is not null ? $"{_room.TextName(_room.Channel)} · {_room.Title}" : Core.Direct.NameOf(_peer!.Value);
    protected override Topic Watches => Topic.Messages | Topic.Direct | Topic.Rooms | Topic.Typing | Topic.Files;

    public override View Create()
    {
        var column = K.Column();
        var tools = K.Row();
        tools.SetPadding(K.Dp(14), 0, K.Dp(8), 0);
        tools.AddView(K.Muted(_room is null ? (Core.Direct.IsOnline(_peer!.Value) ? "Online · criptografia de ponta a ponta" : "Offline · entrega quando a pessoa aparecer") : ""), Kit_Weight());
        tools.AddView(K.IconButton(Resource.Drawable.ic_dots, "Opções da conversa", Options, size: 40));
        if (_peer is { } peer) tools.AddView(K.IconButton(Resource.Drawable.ic_call, "Ligar", () => _ = Host.CallAsync(peer), size: 40));
        column.AddView(tools);

        _scroll = new ScrollView(Host) { FillViewport = true };
        _list = K.Column();
        _list.SetPadding(K.Dp(12), K.Dp(4), K.Dp(12), K.Dp(8));
        _list.SetGravity(GravityFlags.Bottom);
        _scroll.AddView(_list);
        column.AddView(_scroll, new LinearLayout.LayoutParams(-1, 0, 1));

        _replying = K.Muted("");
        _replying.SetPadding(K.Dp(16), K.Dp(4), K.Dp(16), K.Dp(4));
        _replying.Visibility = ViewStates.Gone;
        _replying.Click += (_, _) => SetReply(null);
        column.AddView(_replying);

        _compose = K.Row();
        _compose.SetPadding(K.Dp(8), K.Dp(6), K.Dp(8), K.Dp(8));
        column.AddView(_compose);
        _input = new EditText(Host) { Hint = "Mensagem", InputType = InputTypes.ClassText | InputTypes.TextFlagCapSentences | InputTypes.TextFlagMultiLine };
        _input.SetMaxLines(4);
        _input.SetTextColor(Kit.C(K.P.Text));
        _input.SetHintTextColor(Kit.C(K.P.TextSubtle));
        _input.Background = K.Box(K.P.Surface, 22, K.P.Border);
        _input.SetPadding(K.Dp(16), K.Dp(10), K.Dp(16), K.Dp(10));
        _input.TextChanged += (_, _) => { if (_input.Text?.Length > 0) _room?.Typing(); };
        BuildCompose();
        Fill(true);
        return column;
    }

    private static LinearLayout.LayoutParams Kit_Weight() => Ui.Kit.Weight();

    private void BuildCompose()
    {
        _compose.RemoveAllViews();
        if (_recorder is not null)
        {
            _compose.AddView(K.IconButton(Resource.Drawable.ic_close, "Cancelar gravação", () => { _recorder.Dispose(); _recorder = null; BuildCompose(); }, K.P.Danger));
            var label = K.Bold("● Gravando… toque em enviar para mandar", 13, K.P.Live);
            _compose.AddView(label, Ui.Kit.Weight());
            _compose.AddView(K.IconButton(Resource.Drawable.ic_send, "Enviar mensagem de voz", SendVoice, K.P.OnAccent, K.P.Accent));
            return;
        }
        _compose.AddView(K.IconButton(Resource.Drawable.ic_attach, "Anexar", Attach, size: 42));
        (_input.Parent as ViewGroup)?.RemoveView(_input);
        _compose.AddView(_input, Ui.Kit.Weight());
        _compose.AddView(K.IconButton(Resource.Drawable.ic_mic, "Gravar mensagem de voz", () => _ = Record(), size: 42));
        _compose.AddView(K.IconButton(Resource.Drawable.ic_send, "Enviar", () => Send(), K.P.OnAccent, K.P.Accent, 42));
    }

    public override void Shown() { Core.Reading(_room, _peer); MarkRead(); }

    public override void Hidden()
    {
        _recorder?.Dispose();
        _recorder = null;
        _playing?.Dispose();
        _playing = null;
    }

    private void MarkRead() { if (_room is not null) _room.MarkRead(); else Core.Direct.MarkRead(_peer!.Value); }

    protected override void Refresh() => Fill(false);

    private void Fill(bool bottom)
    {
        if (_list is null) return;
        var atBottom = bottom || _scroll.ScrollY + _scroll.Height >= _list.Height - K.Dp(80);
        _list.RemoveAllViews();
        var count = 0;
        DateTime day = default;
        void Day(DateTimeOffset time)
        {
            if (time.LocalDateTime.Date == day) return;
            day = time.LocalDateTime.Date;
            var label = K.Muted(day == DateTime.Today ? "Hoje" : day.ToString("dd/MM/yyyy"), 11);
            label.Gravity = GravityFlags.Center;
            _list.AddView(label, K.Gap(12));
        }
        bool Matches(string text) => _search.Length == 0 || text.Contains(_search, StringComparison.CurrentCultureIgnoreCase);
        if (_room is not null)
        {
            var messages = _room.Messages().Where(m => Matches(m.Text) || Matches(m.AuthorName)).TakeLast(200).ToList();
            foreach (var message in messages) { Day(message.Time); Bubble(message); count++; }
        }
        else
        {
            var messages = Core.Direct.Messages(_peer!.Value).Where(m => Matches(m.Text)).TakeLast(200).ToList();
            foreach (var message in messages) { Day(message.Time); Bubble(message); count++; }
        }
        if (count == 0)
        {
            var empty = K.Muted(_search.Length > 0 ? "Nada encontrado." : "Nenhuma mensagem ainda.", 13);
            empty.Gravity = GravityFlags.Center;
            _list.AddView(empty, K.Gap(24));
        }
        if (atBottom || count != _last) _scroll.Post(() => _scroll.FullScroll(FocusSearchDirection.Down));
        _last = count;
    }

    private LinearLayout Balloon(bool mine, string author, DateTimeOffset time, string status)
    {
        var bubble = K.Column(10);
        bubble.Background = K.Box(mine ? K.P.AccentSoft : K.P.Surface, 16, mine ? null : K.P.Border);
        if (!mine) bubble.AddView(K.Bold(author, 12, K.P.AccentText));
        var p = new LinearLayout.LayoutParams(-2, -2) { Gravity = mine ? GravityFlags.End : GravityFlags.Start, TopMargin = K.Dp(6) };
        if (mine) p.LeftMargin = K.Dp(48); else p.RightMargin = K.Dp(48);
        _list.AddView(bubble, p);
        bubble.Tag = $"{time.LocalDateTime:HH:mm}{status}";
        return bubble;
    }

    private void Stamp(LinearLayout bubble) => bubble.AddView(K.Text(bubble.Tag!.ToString(), 10, K.P.TextSubtle));

    private void TextPart(LinearLayout bubble, string text)
    {
        if (text.Length == 0) return;
        var view = K.Text(text, 14);
        view.SetMaxWidth(K.Dp(280));
        bubble.AddView(view);
        foreach (var word in text.Split([' ', '\n'], StringSplitOptions.RemoveEmptyEntries))
        {
            if (!word.StartsWith("screenflow://", StringComparison.OrdinalIgnoreCase)) continue;
            bubble.AddView(K.Button("Abrir convite", () => Host.OpenLink(word), ButtonKind.Ghost));
            break;
        }
    }

    private void Picture(LinearLayout bubble, byte[]? data, int width, int height, Action fetch, bool failed, string what)
    {
        if (data is not null && Content.Decode(data, K.Dp(240)) is { } bitmap)
        {
            var image = new ImageView(Host) { ContentDescription = what };
            image.SetImageBitmap(bitmap);
            image.SetAdjustViewBounds(true);
            var scale = Math.Min(240.0 / Math.Max(1, width), 240.0 / Math.Max(1, height));
            bubble.AddView(image, new LinearLayout.LayoutParams(K.Dp(width * scale), K.Dp(height * scale)) { TopMargin = K.Dp(4) });
            image.Click += (_, _) => Preview(data, what);
            return;
        }
        if (data is null && !failed) fetch();
        bubble.AddView(K.Button(failed ? $"{what}: não deu para baixar. Tentar de novo" : $"Baixando {what.ToLowerInvariant()}…", fetch, ButtonKind.Ghost));
    }

    private void Preview(byte[] data, string name)
    {
        var image = new ImageView(Host) { ContentDescription = name };
        image.SetImageBitmap(Content.Decode(data, 2048));
        image.SetAdjustViewBounds(true);
        new Android.App.AlertDialog.Builder(Host).SetView(image)!.SetPositiveButton("Fechar", (_, _) => { })!.SetNeutralButton("Salvar", async (_, _) =>
        {
            var path = Path.Combine(Host.CacheDir!.AbsolutePath, "imagem.jpg");
            await File.WriteAllBytesAsync(path, data);
            await Host.SaveCopy(path, "screenflow.jpg");
        })!.Show();
    }

    private void StickerPart(LinearLayout bubble, byte[]? data, string name, Action fetch)
    {
        if (data is null) { fetch(); bubble.AddView(K.Muted("Baixando figurinha…")); return; }
        if (Sticker.TryRead(data) is not { } sticker) { bubble.AddView(K.Muted("Figurinha inválida")); return; }
        // No celular a figurinha mostra o primeiro quadro (e toca o som dela ao toque).
        var frame = sticker.Frames[0];
        var bytes = frame.Color.ToArray();
        var image = new ImageView(Host) { ContentDescription = name.Length > 0 ? "Figurinha: " + name : "Figurinha" };
        image.SetImageBitmap(Android.Graphics.BitmapFactory.DecodeByteArray(bytes, 0, bytes.Length));
        bubble.AddView(image, new LinearLayout.LayoutParams(K.Dp(128), K.Dp(128)));
        if (sticker.Audio is { } audio) image.Click += (_, _) => Play(audio);
    }

    private void Play(VoiceNote note)
    {
        _playing?.Dispose();
        var mono = VoiceNoteAudio.Decode(note);
        var position = 0;
        _playing = new TrackOutput((buffer, offset, count) =>
        {
            var written = 0;
            while (written + 1 < count && position < mono.Length) { buffer[offset + written++] = mono[position]; buffer[offset + written++] = mono[position++]; }
            return written;
        }, voice: false);
    }

    private void VoicePart(LinearLayout bubble, byte[]? data, int durationMs, Action fetch)
        => bubble.AddView(K.Button($"▶ Mensagem de voz · {VoiceNote.Clock(durationMs)}", () =>
        {
            if (data is null) { fetch(); Host.Toast("Baixando…"); return; }
            if (VoiceNote.TryDecode(data) is { } note) Play(note); else Host.Toast("Não deu para abrir o áudio.");
        }, ButtonKind.Secondary));

    private void FilePart(LinearLayout bubble, ChatFile file, Guid author)
    {
        var item = Core.Files.Item(file, author);
        var card = K.Column(8);
        card.Background = K.Box(K.P.SurfaceSunken, 12, K.P.Border);
        card.AddView(K.Bold((file.IsDangerous ? "⚠ " : "") + file.Name, 13));
        card.AddView(K.Muted($"{file.SizeText} · {item.StateText}" + (item.Progress is > 0 and < 1 ? $" · {item.Progress:P0}" : "")));
        if (!item.Mine && item.Path is null)
            card.AddView(K.Button(item.Download is { State: FileDownloadState.Downloading } ? "Pausar" : "Baixar", async () =>
            {
                if (item.Download is { State: FileDownloadState.Downloading }) { Core.Files.Pause(item); return; }
                if (file.IsDangerous && !await K.Confirm("Arquivo que pode ser perigoso", $"{file.Name} é um programa ou script. Baixe só se confiar em quem mandou.", "Baixar")) return;
                if (Core.Files.Download(item) is { } problem) K.Say("Arquivo", problem);
            }, ButtonKind.Secondary, Resource.Drawable.ic_download));
        else if (item.Path is { } path && File.Exists(path))
            card.AddView(K.Button("Salvar uma cópia", () => _ = Host.SaveCopy(path, file.Name), ButtonKind.Secondary));
        bubble.AddView(card, new LinearLayout.LayoutParams(K.Dp(260), -2) { TopMargin = K.Dp(4) });
    }

    private void Bubble(RoomChatMessage m)
    {
        var mine = m.AuthorId == Core.Self;
        var bubble = Balloon(mine, m.AuthorName, m.Time, mine && _room!.Delivering(m) ? " · enviando" : "");
        if (m.Reply is { } reply) bubble.AddView(K.Muted($"↪ {reply.AuthorName}: {reply.Snippet}", 11));
        TextPart(bubble, m.Caption);
        if (m.Image is { } image) Picture(bubble, Core.Blobs.Get(image.Id), image.Width, image.Height, () => _room!.RetryBlob(image.Blob, m.AuthorId), _room!.BlobFailed(image.Id), "Imagem");
        if (m.Sticker is { } sticker) StickerPart(bubble, Core.Blobs.Get(sticker.Id), sticker.Name, () => _room!.Fetch(new RoomBlobRef(sticker.Id, sticker.Size), m.AuthorId));
        if (m.Voice is { } voice) VoicePart(bubble, Core.Blobs.Get(voice.Id), voice.DurationMs, () => _room!.Fetch(new RoomBlobRef(voice.Id, voice.Size), m.AuthorId));
        if (m.File is { } file) FilePart(bubble, file, m.AuthorId);
        var reactions = _room!.Reactions(m);
        if (reactions.Count > 0)
            bubble.AddView(K.Chips(reactions.Where(r => r.Emoji >= 0 && r.Emoji < ChatReactionSet.Emojis.Count)
                .Select(r => K.Chip($"{ChatReactionSet.Emojis[r.Emoji]} {r.Count}", r.Mine, () => _room.React(m, r.Emoji))).ToArray()));
        Stamp(bubble);
        bubble.ContentDescription = $"{m.AuthorName}: {m.Text}";
        bubble.LongClick += (_, _) => MessageMenu(m);
        foreach (var child in Enumerable.Range(0, bubble.ChildCount).Select(bubble.GetChildAt))
            if (child is TextView { Clickable: false } text) text.LongClick += (_, _) => MessageMenu(m);
    }

    private void MessageMenu(RoomChatMessage m)
    {
        var items = new List<(string, Action)>
        {
            ("Reagir", () => Kit.Menu("Reagir", ChatReactionSet.Emojis.Select((e, i) => (e, (Action)(() => { if (_room!.React(m, i) is { } problem) Host.Toast(problem); }))).ToArray())),
            ("Responder", () => SetReply(ChatReplies.For(m))),
            ("Copiar texto", () => Host.Copy("Mensagem", m.Text)),
        };
        if (_room!.CanDelete(m)) items.Add(("Apagar", async () => { if (await K.Confirm("Apagar mensagem?", m.Text, "Apagar")) _room.Delete(m); }));
        K.Menu(m.AuthorName, items.ToArray());
    }

    private void Bubble(DirectRecord m)
    {
        var peer = _peer!.Value;
        var mine = m.Author == Core.Self;
        if (m.Friend != FriendAction.None)
        {
            var note = K.Muted(m.Friend switch { FriendAction.Request => mine ? "Você pediu amizade." : "Pediu amizade.", FriendAction.Accept => "Vocês são amigos.", _ => "A amizade terminou." });
            note.Gravity = GravityFlags.Center;
            _list.AddView(note, K.Gap(10));
            return;
        }
        var state = !mine ? "" : m.State switch { DirectState.Pending => " · esperando", DirectState.Sent => " · enviada", DirectState.Delivered => " · entregue ✓", _ => "" };
        var bubble = Balloon(mine, Core.Direct.NameOf(peer), m.Time, state);
        TextPart(bubble, m.Text);
        if (m.Image is { } image)
            Picture(bubble, Core.Direct.OpenBlob(image.BlobId, image.Key), image.Width, image.Height, () => Core.Direct.Fetch(peer, new RoomBlobRef(image.BlobId, image.Size)), false, "Imagem");
        if (m.Sticker is { } sticker) StickerPart(bubble, Core.Direct.OpenBlob(sticker.Id, sticker.Key), sticker.Name, () => Core.Direct.Fetch(peer, new RoomBlobRef(sticker.Id, sticker.Size)));
        if (m.Voice is { } voice) VoicePart(bubble, Core.Direct.OpenBlob(voice.Id, voice.Key), voice.DurationMs, () => Core.Direct.Fetch(peer, new RoomBlobRef(voice.Id, voice.Size)));
        if (m.File is { } file) FilePart(bubble, file, m.Author);
        Stamp(bubble);
        bubble.LongClick += (_, _) => K.Menu("Mensagem", ("Copiar texto", () => Host.Copy("Mensagem", m.Text)));
    }

    private void SetReply(ChatReply? reply)
    {
        _reply = reply;
        _replying.Text = reply is null ? "" : $"Respondendo {reply.AuthorName}: {reply.Snippet}   ✕";
        _replying.Visibility = reply is null ? ViewStates.Gone : ViewStates.Visible;
    }

    private bool Send(string? text = null, PreparedImage? image = null, ChatFile? file = null, RecordedVoiceNote? voice = null)
    {
        var typed = text ?? _input.Text?.Trim() ?? "";
        if (typed.Length == 0 && image is null && file is null && voice is null) return false;
        var problem = _room is not null ? _room.Send(typed, image, file, _reply, voice) : Core.Direct.Send(_peer!.Value, typed, image, file, voice);
        if (problem is not null) { Host.Toast(problem); return false; }
        if (text is null) _input.Text = "";
        SetReply(null);
        Fill(true);
        return true;
    }

    private async Task Record()
    {
        if (!await Host.Ensure(Android.Manifest.Permission.RecordAudio, "Para gravar a mensagem, o ScreenFlow precisa usar o microfone.")) return;
        try
        {
            _recorder = new VoiceNoteRecorder(new MicrophoneInput(), Core.Settings.MicGainDb, Core.Settings.VoiceAutoGain);
            _recorder.LimitReached += () => Host.RunOnUiThread(SendVoice);
            _recorder.Start();
        }
        catch (Exception exception) { _recorder?.Dispose(); _recorder = null; Host.Toast(exception.Message); }
        BuildCompose();
    }

    private void SendVoice()
    {
        var note = _recorder?.Finish();
        _recorder = null;
        BuildCompose();
        if (note is null) Host.Toast("Gravação curta demais.");
        else Send("", voice: note);
    }

    private void Attach() => K.Menu("Anexar", ("Imagem", () => _ = AttachImage()), ("Arquivo", () => _ = AttachFile()));

    private async Task AttachImage()
    {
        if (await Host.PickFile("image/*") is not { } uri) return;
        try
        {
            if (await Task.Run(() => Content.PrepareImage(Host, uri)) is not { } image) { Host.Toast("Não deu para abrir essa imagem."); return; }
            Send(image: image);
        }
        catch (Exception exception) { Host.Toast(exception.Message); }
    }

    private async Task AttachFile()
    {
        if (await Host.PickFile() is not { } uri) return;
        try
        {
            Host.Toast("Preparando o arquivo…");
            Directory.CreateDirectory(Core.Files.Outgoing);
            var (path, name) = await Content.ImportAsync(Host, uri, Core.Files.Outgoing);
            var (file, problem) = await Core.Files.ShareAsync(path, name, ChatFileKind.File, _peer);
            if (file is null) { Host.Toast(problem ?? "Não deu para compartilhar."); return; }
            Send(file: file);
        }
        catch (Exception exception) { Host.Toast(exception.Message); }
    }

    private void Options()
    {
        var items = new List<(string, Action)>
        {
            (_search.Length == 0 ? "Buscar na conversa" : "Limpar busca", async () =>
            {
                _search = _search.Length == 0 ? await K.Prompt("Buscar", "texto") ?? "" : "";
                Fill(true);
            }),
        };
        if (_room is not null)
        {
            items.Add(("Mencionar alguém", () => K.Menu("Mencionar", _room.People().Where(p => !p.Me).Select(p => (p.Name, (Action)(() => _input.Append($"@{p.Name} ")))).Prepend(("Todos", () => _input.Append("@todos "))).ToArray())));
            items.Add(("Limpar o histórico neste celular", async () => { if (await K.Confirm("Limpar histórico?", "Só neste celular.", "Limpar")) { _room.ClearHistory(); Fill(true); } }));
        }
        else
        {
            var peer = _peer!.Value;
            items.Add(("Apagar a conversa neste celular", async () => { if (await K.Confirm("Apagar conversa?", "Só neste celular.", "Apagar")) { Core.Direct.Delete(peer); Host.Pop(); } }));
        }
        K.Menu(Title, items.ToArray());
    }
}
