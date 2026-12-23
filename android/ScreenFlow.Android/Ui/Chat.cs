using Android.App;
using Android.Content;
using Android.Graphics.Drawables;
using Android.Text;
using Android.Text.Style;
using Android.Views;
using Android.Views.InputMethods;
using Android.Widget;
using ScreenFlow.Core.Files;
using ScreenFlow.Core.Media;
using ScreenFlow.Core.Room;
using ScreenFlow.Core.Settings;
using ScreenFlow.Infrastructure.Room;
using ScreenFlow.Mobile;

namespace ScreenFlow.Phone.Ui;

/// <summary>Uma conversa: um canal de sala ou uma mensagem direta. As duas se mexem do mesmo jeito.</summary>
public sealed class ChatPage : Page
{
    /// <summary>Uma imagem, figurinha ou voz: o conteúdo pode ainda não ter chegado.</summary>
    private sealed record Media(string Id, int Width, int Height, Func<byte[]?> Data, Action Fetch, bool Failed);

    /// <summary>Uma mensagem de qualquer um dos dois tipos, do jeito que a tela precisa.</summary>
    private sealed record Line(string Key, Guid Author, string Name, DateTimeOffset Time, string Text, object Source)
    {
        public (string Name, string Snippet)? Quote { get; init; }
        public Ticks Ticks { get; init; }
        public Media? Image { get; init; }
        public Media? Sticker { get; init; }
        public string StickerName { get; init; } = "";
        public Media? Sound { get; init; }
        public ChatVoice? Voice { get; init; }
        public ChatFile? File { get; init; }
        public CallRecord? Call { get; init; }
        public string? Notice { get; init; }
        public IReadOnlyList<(int Emoji, int Count, bool Mine)> Reactions { get; init; } = [];
    }

    private static readonly Dictionary<string, string> Drafts = [];
    private readonly ChatRoom? _room;
    private readonly Guid? _peer;
    private readonly HashSet<string> _selected = [];
    private readonly List<(string Key, string Signature)> _shown = [];
    private List<Line> _lines = [];
    private FrameLayout _overlay = null!, _emojis = null!;
    private LinearLayout _list = null!, _compose = null!, _replying = null!, _box = null!, _warning = null!;
    private ScrollView _scroll = null!;
    private EditText _input = null!;
    private ImageButton _round = null!;
    private View? _down, _lock;
    private TextView? _downCount;
    private Line? _reply;
    private string? _search;
    private int _limit = 80, _unread, _missed;
    private VoiceNoteRecorder? _recorder;
    private bool _locked;
    private TrackOutput? _output;
    private string? _playing;
    private bool _paused;
    private float _progress;

    private ChatPage(ChatRoom? room, Guid? peer) { _room = room; _peer = peer; }
    public static ChatPage Channel(ChatRoom room) => new(room, null);
    public static ChatPage Direct(Guid peer) => new(null, peer);

    private string DraftKey => _room is not null ? _room.Key + "/" + _room.Channel : _peer!.Value.ToString("N");
    private bool Selecting => _selected.Count > 0;

    // ───────────────────────── Topo ─────────────────────────

    public override string Title => Selecting ? $"{_selected.Count}" : _room is not null ? _room.TextName(_room.Channel) : Core.Direct.NameOf(_peer!.Value);
    public override string? Subtitle => Selecting ? null : _room is not null ? $"{_room.Title} · {_room.Online} online" : Core.Direct.IsOnline(_peer!.Value) ? "online" : "offline";

    public override View? Lead()
    {
        if (Selecting) return null;
        if (_peer is not { } peer) return K.IconTile(Resource.Drawable.ic_hash, K.P.AccentGradient, 38);
        return Photo(peer, 40);
    }

    public override void OnHeader()
    {
        if (Selecting) return;
        if (_peer is { } peer) Host.Push(new ContactPage(peer)); else Host.Pop();
    }

    public override IEnumerable<View> Actions()
    {
        if (Selecting)
        {
            var chosen = _lines.Where(l => _selected.Contains(l.Key)).ToList();
            if (chosen.Count == 1)
            {
                if (_room is not null) yield return K.IconButton(Resource.Drawable.ic_emoji, "Reagir", () => React(chosen[0]));
                yield return K.IconButton(Resource.Drawable.ic_reply, "Responder", () => { Unselect(); SetReply(chosen[0]); });
            }
            if (chosen.Any(l => l.Text.Length > 0))
                yield return K.IconButton(Resource.Drawable.ic_copy, "Copiar", () => { Host.Copy("Mensagem", string.Join("\n", chosen.Where(l => l.Text.Length > 0).Select(l => l.Text))); Unselect(); });
            if (chosen.All(CanForward)) yield return K.IconButton(Resource.Drawable.ic_forward, "Encaminhar", () => Forward(chosen));
            if (_peer is not null || chosen.All(l => l.Source is RoomChatMessage m && _room!.CanDelete(m))) yield return K.IconButton(Resource.Drawable.ic_trash, "Apagar", () => _ = Delete(chosen));
            yield break;
        }
        if (_peer is { } peer) yield return K.IconButton(Resource.Drawable.ic_call, "Ligar", () => _ = Host.CallAsync(peer));
        yield return K.IconButton(Resource.Drawable.ic_dots, "Opções da conversa", Options);
    }

    protected override Topic Watches => Topic.Messages | Topic.Direct | Topic.Rooms | Topic.Files | Topic.Call;

    private View Photo(Guid person, double size, bool presence = true)
    {
        var me = person == Core.Self;
        var name = me ? Core.Settings.DeviceName : _room?.NameOf(person) ?? Core.Direct.NameOf(person);
        var id = me ? Core.Settings.AvatarId : Core.Direct.Contacts.FirstOrDefault(c => c.Id == person)?.Avatar ?? _room?.People().FirstOrDefault(p => p.Id == person)?.AvatarId;
        return K.Avatar(name, id is null ? null : Core.Blobs.Get(id), size, me ? K.P.AccentGradient : null, presence ? Core.Direct.IsOnline(person) : null);
    }

    // ───────────────────────── Montagem ─────────────────────────

    public override View Create()
    {
        _shown.Clear();
        _down = _lock = null;
        _unread = _peer is { } peer ? Math.Max(_unread, Core.Direct.Contacts.FirstOrDefault(c => c.Id == peer)?.Unread ?? 0) : 0;
        var page = new FrameLayout(Host);
        var column = K.Column();
        page.AddView(column, new FrameLayout.LayoutParams(-1, -1));

        _warning = K.Column();
        column.AddView(_warning);

        _overlay = new FrameLayout(Host) { Background = new WallpaperDrawable(K) };
        _scroll = new ScrollView(Host) { FillViewport = true, VerticalScrollBarEnabled = false };
        _list = K.Column();
        _list.SetPadding(0, K.Dp(6), 0, K.Dp(8));
        _list.SetGravity(GravityFlags.Bottom);
        _scroll.AddView(_list);
        _scroll.ScrollChange += (_, _) => Scrolled();
        // O teclado abrindo encolhe a lista: a última mensagem continua à vista.
        _scroll.LayoutChange += (_, e) => { if (e.Bottom - e.Top < e.OldBottom - e.OldTop && _scroll.ScrollY + (e.OldBottom - e.OldTop) >= _list.Height - K.Dp(90)) ToEnd(); };
        _overlay.AddView(_scroll, new FrameLayout.LayoutParams(-1, -1));
        column.AddView(_overlay, new LinearLayout.LayoutParams(-1, 0, 1));

        _replying = K.Row();
        _replying.Visibility = ViewStates.Gone;
        column.AddView(_replying, new LinearLayout.LayoutParams(-1, -2) { LeftMargin = K.Dp(8), RightMargin = K.Dp(64), TopMargin = K.Dp(4) });

        _compose = K.Row();
        _compose.SetGravity(GravityFlags.Bottom);
        _compose.SetPadding(K.Dp(8), K.Dp(5), K.Dp(8), K.Dp(8));
        _compose.SetClipChildren(false);
        column.AddView(_compose);
        column.SetClipChildren(false);

        _emojis = new FrameLayout(Host) { Visibility = ViewStates.Gone };
        column.AddView(_emojis, new LinearLayout.LayoutParams(-1, K.Dp(286)));

        _input = new EditText(Host) { Hint = "Mensagem", ContentDescription = "Mensagem", InputType = InputTypes.ClassText | InputTypes.TextFlagCapSentences | InputTypes.TextFlagMultiLine | InputTypes.TextFlagAutoCorrect };
        _input.SetMaxLines(6);
        _input.SetTextColor(Kit.C(K.P.Text));
        _input.SetHintTextColor(Kit.C(K.P.TextSubtle));
        _input.Typeface = K.Font("Inter-Regular");
        _input.SetTextSize(Android.Util.ComplexUnitType.Sp, 16);
        _input.Background = null;
        K.Cursor(_input);
        _input.SetMinHeight(K.Dp(48));
        _input.SetPadding(K.Dp(2), K.Dp(8), K.Dp(4), K.Dp(8));
        _input.Text = Drafts.GetValueOrDefault(DraftKey, "");
        _input.SetSelection(_input.Text!.Length);
        _input.TextChanged += (_, _) =>
        {
            Drafts[DraftKey] = _input.Text ?? "";
            if (_input.Text?.Length > 0) _room?.Typing();
            Buttons();
        };
        _input.Click += (_, _) => ShowEmojis(false);
        _input.FocusChange += (_, e) => { if (e.HasFocus) ShowEmojis(false); };

        BuildCompose();
        SetReply(_reply);
        Fill(true);
        return page;
    }

    public override bool OnBack()
    {
        if (Selecting) { Unselect(); return true; }
        if (_emojis?.Visibility == ViewStates.Visible) { ShowEmojis(false); return true; }
        if (_search is not null) { _search = null; Fill(true); return true; }
        return false;
    }

    public override void Shown() { Core.Reading(_room, _peer); MarkRead(); }

    public override void Hidden()
    {
        CancelRecording();
        StopSound();
        _unread = 0;
    }

    private void MarkRead() { if (_room is not null) _room.MarkRead(); else Core.Direct.MarkRead(_peer!.Value); }

    protected override void Refresh() => Fill(false);

    // ───────────────────────── Lista ─────────────────────────

    private List<Line> Load()
    {
        var lines = new List<Line>();
        if (_room is { } room)
        {
            foreach (var m in room.Messages())
                lines.Add(new Line($"{m.AuthorId:N}{m.MessageId}", m.AuthorId, m.AuthorName, m.Time, m.Caption, m)
                {
                    Quote = m.Reply is { } r ? (r.AuthorId == Core.Self ? "Você" : r.AuthorName, r.Snippet) : null,
                    Ticks = m.AuthorId != Core.Self ? Ticks.None : room.Delivering(m) ? Ticks.Waiting : Ticks.Sent,
                    Image = m.Image is { } i ? new Media(i.Id, i.Width, i.Height, () => Core.Blobs.Get(i.Id), () => room.RetryBlob(i.Blob, m.AuthorId), room.BlobFailed(i.Id)) : null,
                    Sticker = m.Sticker is { } s ? new Media(s.Id, 0, 0, () => Core.Blobs.Get(s.Id), () => room.Fetch(new RoomBlobRef(s.Id, s.Size), m.AuthorId), false) : null,
                    StickerName = m.Sticker?.Name ?? "",
                    Sound = m.Voice is { } v ? new Media(v.Id, 0, 0, () => Core.Blobs.Get(v.Id), () => room.Fetch(new RoomBlobRef(v.Id, v.Size), m.AuthorId), false) : null,
                    Voice = m.Voice, File = m.File, Reactions = room.Reactions(m),
                });
            return lines;
        }
        var peer = _peer!.Value;
        var name = Core.Direct.NameOf(peer);
        foreach (var m in Core.Direct.Messages(peer))
        {
            var mine = m.Author == Core.Self;
            var (quoted, snippet, text) = DirectQuote.Split(m.Text);
            lines.Add(new Line($"{m.Author:N}{m.Id}", m.Author, name, m.Time, text, m)
            {
                Notice = m.Friend switch { FriendAction.None => null, FriendAction.Request => mine ? "Você pediu amizade" : $"{name} pediu amizade", FriendAction.Accept => "Agora vocês são amigos", _ => "A amizade foi desfeita" },
                Quote = quoted is null ? null : (quoted == Core.Settings.DeviceName ? "Você" : quoted, snippet),
                Ticks = !mine ? Ticks.None : m.State switch { DirectState.Delivered => Ticks.Delivered, DirectState.Sent => Ticks.Sent, _ => Ticks.Waiting },
                Image = m.Image is { } i ? new Media(i.BlobId, i.Width, i.Height, () => Core.Direct.OpenBlob(i.BlobId, i.Key), () => Core.Direct.Fetch(peer, new RoomBlobRef(i.BlobId, i.Size)), false) : null,
                Sticker = m.Sticker is { } s ? new Media(s.Id, 0, 0, () => Core.Direct.OpenBlob(s.Id, s.Key), () => Core.Direct.Fetch(peer, new RoomBlobRef(s.Id, s.Size)), false) : null,
                StickerName = m.Sticker?.Name ?? "",
                Sound = m.Voice is { } v ? new Media(v.Id, 0, 0, () => Core.Direct.OpenBlob(v.Id, v.Key), () => Core.Direct.Fetch(peer, new RoomBlobRef(v.Id, v.Size)), false) : null,
                Voice = m.Voice, File = m.File,
            });
        }
        // As chamadas com a pessoa entram na conversa, na hora em que aconteceram.
        foreach (var call in Core.Calls.History.Where(c => !c.IsRoom && c.Peer == peer))
            lines.Add(new Line($"c{call.Id:N}", call.Outgoing ? Core.Self : peer, name, call.Started, "", call) { Call = call });
        return lines.OrderBy(l => l.Time).ToList();
    }

    private void Fill(bool bottom)
    {
        if (_list is null) return;
        var atBottom = bottom || _scroll.ScrollY + _scroll.Height >= _list.Height - K.Dp(90);
        var before = _lines.Count;
        _lines = Load();
        _selected.IntersectWith(_lines.Select(l => l.Key));
        var search = _search ?? "";
        var found = _lines.Where(l => search.Length == 0 || l.Text.Contains(search, StringComparison.CurrentCultureIgnoreCase)).ToList();
        var visible = found.TakeLast(_limit).ToList();

        // Cada linha tem uma assinatura: só é redesenhada a que mudou (a voz tocando não para, a lista não pisca).
        var rows = new List<(string Key, string Signature, Func<View> Make)>();
        DateTime day = default;
        Line? last = null;
        var divider = _unread > 0 && search.Length == 0 ? found.Where(l => l.Author != Core.Self && l.Call is null).TakeLast(_unread).FirstOrDefault()?.Key : null;
        foreach (var line in visible)
        {
            var date = line.Time.LocalDateTime.Date;
            if (date != day) { day = date; last = null; rows.Add(($"d{date:yyyyMMdd}", $"{DateTime.Today:d}", () => Notice(ChatText.Day(date, DateTime.Now)))); }
            if (line.Key == divider) { last = null; var count = _unread; rows.Add(("novas", $"{count}", () => Notice(count == 1 ? "1 mensagem não lida" : $"{count} mensagens não lidas", true))); }
            if (line.Notice is { } notice) { last = null; rows.Add((line.Key, notice, () => Notice(notice))); continue; }
            var first = last is null || last.Author != line.Author;
            last = line;
            var file = line.File is { } f ? Core.Files.Item(f, line.Author) : null;
            var signature = $"{first}|{line.Ticks}|{_selected.Contains(line.Key)}|{Has(line.Image)}|{Has(line.Sticker)}|{Has(line.Sound)}|{line.Text}|{file?.StateText}{file?.Progress:P0}{file?.Path}|{string.Join(",", line.Reactions)}|{_playing == line.Key && !_paused}";
            rows.Add((line.Key, signature, () => Row(line, first)));
        }
        static string Has(Media? media) => media is null ? "" : media.Failed ? "x" : media.Data() is null ? "0" : "1";

        if (rows.Count == 0) rows.Add(("vazio", search, () => EmptyChat(search)));
        var same = 0;
        while (same < rows.Count && same < _shown.Count && rows[same].Key == _shown[same].Key)
        {
            if (rows[same].Signature != _shown[same].Signature) { _list.RemoveViewAt(same); _list.AddView(rows[same].Make(), same); }
            same++;
        }
        if (_shown.Count > same) _list.RemoveViews(same, _shown.Count - same);
        foreach (var row in rows.Skip(same)) _list.AddView(row.Make());
        _shown.Clear();
        _shown.AddRange(rows.Select(r => (r.Key, r.Signature)));
        _list.SetGravity(rows[0].Key == "vazio" ? GravityFlags.Center : GravityFlags.Bottom);

        ShowWarning();
        if (atBottom) ToEnd();
        else if (_lines.Count > before) { _missed += _lines.Count - before; Scrolled(); }
    }

    private void ToEnd() => _scroll.Post(() => { _missed = 0; _scroll.ScrollTo(0, Math.Max(0, _list.Height - _scroll.Height)); Scrolled(); });

    /// <summary>Longe do fim aparece o botão de descer; no topo entram as mensagens mais antigas.</summary>
    private void Scrolled()
    {
        var away = _list.Height - _scroll.Height - _scroll.ScrollY;
        if (away <= K.Dp(20)) _missed = 0;
        var show = away > K.Dp(180);
        if (show && _down is null)
        {
            var button = new FrameLayout(Host);
            var round = K.IconButton(Resource.Drawable.ic_down, "Ir para o fim", () => { _missed = 0; _scroll.SmoothScrollTo(0, _list.Height); }, K.P.Text, size: 42);
            round.Background = K.Box(K.P.SurfaceRaised, 21, K.P.BorderStrong);
            button.AddView(round, new FrameLayout.LayoutParams(K.Dp(42), K.Dp(42), GravityFlags.Bottom));
            _downCount = K.Text("", 11, K.P.OnAccent, "Inter-Bold");
            _downCount.Gravity = GravityFlags.Center;
            _downCount.SetPadding(K.Dp(5), 0, K.Dp(5), 0);
            _downCount.SetMinWidth(K.Dp(19));
            _downCount.Background = K.Gradient(K.P.AccentGradient, 10);
            button.AddView(_downCount, new FrameLayout.LayoutParams(-2, K.Dp(19), GravityFlags.Top | GravityFlags.CenterHorizontal));
            _down = button;
            _overlay.AddView(button, new FrameLayout.LayoutParams(K.Dp(42), K.Dp(52), GravityFlags.Bottom | GravityFlags.End) { RightMargin = K.Dp(12), BottomMargin = K.Dp(10) });
        }
        if (_down is not null) _down.Visibility = show ? ViewStates.Visible : ViewStates.Gone;
        if (_downCount is not null) { _downCount.Visibility = _missed > 0 ? ViewStates.Visible : ViewStates.Gone; _downCount.Text = $"{_missed}"; }
        if (_scroll.ScrollY == 0 && _list.Height > _scroll.Height && _lines.Count > _limit)
        {
            var height = _list.Height;
            _limit += 80;
            Fill(false);
            _scroll.Post(() => _scroll.ScrollTo(0, _list.Height - height));
        }
    }

    private View Notice(string text, bool strong = false)
    {
        var label = K.Text(text, 12, strong ? K.P.AccentText : K.P.TextMuted, "Inter-Medium");
        label.Gravity = GravityFlags.Center;
        label.SetPadding(K.Dp(13), K.Dp(5), K.Dp(13), K.Dp(5));
        label.Background = K.Box(ColorThemes.WithAlpha(K.P.SurfaceRaised, 0xE6), 9);
        label.LayoutParameters = new LinearLayout.LayoutParams(-2, -2) { Gravity = GravityFlags.CenterHorizontal, TopMargin = K.Dp(9), BottomMargin = K.Dp(5) };
        return label;
    }

    private View EmptyChat(string search)
    {
        var column = K.Column();
        column.SetPadding(K.Dp(28), 0, K.Dp(28), 0);
        column.LayoutParameters = Kit.Fill();
        if (search.Length > 0) K.Empty(column, "Nada encontrado", "Nenhuma mensagem com esse texto.", Resource.Drawable.ic_search);
        else if (_room is not null) K.Empty(column, "Comece a conversa", "Ninguém escreveu neste canal ainda.", Resource.Drawable.ic_chat);
        else K.Empty(column, "Diga oi", "As mensagens têm criptografia de ponta a ponta: só vocês dois conseguem ler.", Resource.Drawable.ic_lock);
        return column;
    }

    /// <summary>Aviso no alto: a busca aberta, ou uma chave diferente da que era da pessoa.</summary>
    private void ShowWarning()
    {
        _warning.RemoveAllViews();
        if (_search is { } search)
        {
            var row = K.Row();
            row.SetPadding(K.Dp(16), 0, K.Dp(4), 0);
            row.Background = K.Box(K.P.SurfaceRaised, 0);
            row.AddView(K.Icon(Resource.Drawable.ic_search, K.P.AccentText, 18));
            row.AddView(K.Bold($"“{search}”", 14), new LinearLayout.LayoutParams(0, -2, 1) { LeftMargin = K.Dp(10) });
            row.AddView(K.IconButton(Resource.Drawable.ic_close, "Fechar busca", () => { _search = null; Fill(true); }));
            _warning.AddView(row);
        }
        if (_peer is not { } peer || Core.Direct.Contacts.FirstOrDefault(c => c.Id == peer)?.ChangedKey is null) return;
        var name = Core.Direct.NameOf(peer);
        var card = K.Column(14);
        card.Background = K.Box(K.P.SurfaceRaised, 18, K.P.Warning);
        card.AddView(K.Bold($"A identidade de {name} mudou", 14));
        card.AddView(K.Muted("Acontece quando a pessoa reinstala o ScreenFlow ou troca de aparelho, mas também se alguém tentar se passar por ela. Confirme com a pessoa antes de aceitar.", 12.5), K.Gap(4));
        card.AddView(K.Even(
            K.Button("Manter bloqueada", () => { Core.Direct.Chat.KeepKey(peer); Host.UpdateChrome(); Fill(false); }, ButtonKind.Secondary),
            K.Button("Aceitar", async () =>
            {
                if (!await K.Confirm("Aceitar a nova identidade?", $"A partir de agora as mensagens de {name} vão para esse aparelho novo.", "Aceitar")) return;
                Core.Direct.Chat.AcceptKey(peer, DateTimeOffset.UtcNow);
                Host.UpdateChrome();
                Fill(false);
            })), K.Gap(12));
        _warning.AddView(card, new LinearLayout.LayoutParams(-1, -2) { LeftMargin = K.Dp(10), RightMargin = K.Dp(10), TopMargin = K.Dp(4), BottomMargin = K.Dp(6) });
    }

    // ───────────────────────── Uma mensagem ─────────────────────────

    private View Row(Line line, bool first)
    {
        var mine = line.Author == Core.Self;
        var row = new SwipeRow(K, line.Call is null ? () => SetReply(line) : null, () => Select(line), () => { if (!Selecting) return false; Select(line); return true; }) { Selecting = () => Selecting };
        row.LayoutParameters = new LinearLayout.LayoutParams(-1, -2) { TopMargin = K.Dp(first ? 7 : 2) };
        if (_selected.Contains(line.Key)) row.SetBackgroundColor(Kit.C(ColorThemes.WithAlpha(K.P.Accent, 0x38)));

        var whole = K.Row();
        whole.SetGravity(GravityFlags.Top);
        if (_room is not null && !mine)
        {
            var photo = first ? Photo(line.Author, 32, false) : new View(Host) { LayoutParameters = new LinearLayout.LayoutParams(K.Dp(32), 1) };
            whole.AddView(photo);
        }
        var stack = K.Column();
        whole.AddView(stack, new LinearLayout.LayoutParams(-2, -2));
        var body = Bubble(line, mine, first);
        stack.AddView(body, new LinearLayout.LayoutParams(-2, -2) { Gravity = mine ? GravityFlags.End : GravityFlags.Start });
        if (line.Reactions.Count > 0) stack.AddView(ReactionChips(line), new LinearLayout.LayoutParams(-2, -2) { Gravity = mine ? GravityFlags.End : GravityFlags.Start, TopMargin = K.Dp(-5), LeftMargin = K.Dp(16), RightMargin = K.Dp(16) });
        row.AddView(whole, new FrameLayout.LayoutParams(-2, -2, mine ? GravityFlags.End : GravityFlags.Start)
        {
            LeftMargin = K.Dp(mine ? 56 : 6), RightMargin = K.Dp(mine ? 6 : 48), TopMargin = K.Dp(1), BottomMargin = K.Dp(1),
        });
        row.Body = whole;
        row.ContentDescription = Describe(line, mine);
        return row;
    }

    private string Describe(Line line, bool mine)
    {
        var state = line.Ticks switch { Ticks.Waiting => ", esperando", Ticks.Sent => ", enviada", Ticks.Delivered => ", entregue", _ => "" };
        return $"{(mine ? "Você" : line.Name)}: {(line.Call is { } call ? "chamada de voz, " + call.Description : Snippet(line))}, {line.Time.LocalDateTime:HH:mm}{state}";
    }

    private static string Snippet(Line line) => line.Text.Length > 0 ? line.Text
        : line.Sticker is not null ? "🖼️ Figurinha" : line.Voice is { } v ? $"🎤 Mensagem de voz ({VoiceNote.Clock(v.DurationMs)})" : line.File is { } f ? "📎 " + f.Name : line.Image is not null ? "📷 Foto" : "";

    private View Bubble(Line line, bool mine, bool first)
    {
        var frame = new FrameLayout(Host);
        const double beak = 9;
        var big = line.Sticker is not null || line.Quote is null && line.Image is null && line.Voice is null && line.File is null && line.Call is null && ChatText.IsBigEmoji(line.Text);
        var column = K.Column();
        if (!big)
            frame.Background = new BubbleDrawable(mine ? K.P.Mine : [ColorThemes.WithAlpha(K.P.Dark ? K.P.SurfaceRaised : K.P.Surface, 0xF2)], K.P.Edge, mine, first, K.Dp(14), K.Dp(beak), Math.Max(1, K.Dp(0.8)));
        var photo = line.Image is not null;
        int pad = K.Dp(photo ? 4 : 10), edge = pad + K.Dp(beak);
        frame.SetPadding(mine ? pad : edge, K.Dp(photo ? 4 : 6), mine ? edge : pad, K.Dp(photo ? 4 : 6));
        frame.AddView(column, new FrameLayout.LayoutParams(-2, -2));

        void Add(View view, int top = 0, bool inset = true)
            => column.AddView(view, new LinearLayout.LayoutParams(-2, -2) { TopMargin = K.Dp(top), LeftMargin = photo && inset ? K.Dp(6) : 0, RightMargin = photo && inset ? K.Dp(6) : 0 });
        if (!mine && first && _room is not null && !big) Add(K.Text(line.Name, 13, NameColor(line.Author), "Inter-SemiBold"));
        if (line.Quote is { } quote)
        {
            // A citação ocupa a largura do balão, e o balão nunca fica mais estreito que ela.
            var box = QuoteBox(quote.Name, quote.Snippet);
            box.Measure(0, 0);
            column.SetMinimumWidth(box.MeasuredWidth);
            column.AddView(box, new LinearLayout.LayoutParams(-1, -2) { TopMargin = K.Dp(2), BottomMargin = K.Dp(5) });
        }

        // Por cima da foto sem legenda a hora fica numa pastilha escura; no resto, na mesma linha do fim do texto.
        var over = photo && line.Text.Length == 0;
        var stamp = Stamp(line, over);
        if (line.Image is { } image) column.AddView(Picture(image, line));
        if (line.Sticker is { } sticker) Add(StickerView(sticker, line));
        if (line.Voice is { } voice) Add(VoiceView(line, voice, mine));
        if (line.File is { } file) Add(FileView(file, line.Author), 2);
        if (line.Call is { } call) Add(CallView(call));
        if (line.Text.Length > 0) Add(big ? BigText(line.Text) : Words(line.Text, stamp), photo ? 5 : 0);
        if (line.Text.Split([' ', '\n'], StringSplitOptions.RemoveEmptyEntries).FirstOrDefault(w => w.StartsWith("screenflow://", StringComparison.OrdinalIgnoreCase)) is { } link)
        {
            Add(K.Button("Abrir convite", () => Host.OpenLink(link), ButtonKind.Secondary, Resource.Drawable.ic_link), 4);
            Add(new View(Host) { LayoutParameters = null! }, 18);
        }
        else if (line.Text.Length == 0 && !over && line.Voice is null || big) Add(new Space(Host), 17);
        frame.AddView(stamp, new FrameLayout.LayoutParams(-2, -2, GravityFlags.Bottom | GravityFlags.End) { RightMargin = photo ? K.Dp(over ? 7 : 5) : 0, BottomMargin = over ? K.Dp(6) : 0 });
        return frame;
    }

    private uint NameColor(Guid person)
    {
        uint[] colors = [K.P.AccentText, K.P.Cyan, K.P.Violet, K.P.Pink, K.P.Amber, K.P.Blue];
        return colors[person.ToByteArray().Sum(b => b) % colors.Length];
    }

    private View Stamp(Line line, bool over)
    {
        var row = K.Row();
        var color = over ? 0xFFFFFFFF : K.P.TextMuted;
        row.AddView(K.Text($"{line.Time.LocalDateTime:HH:mm}", 11, color));
        if (line.Ticks != Ticks.None)
        {
            var ticks = new ImageView(Host);
            ticks.SetImageDrawable(new TicksDrawable(line.Ticks, line.Ticks == Ticks.Delivered && !over ? K.P.AccentText : color, K.Dp(100) / 100f));
            row.AddView(ticks, new LinearLayout.LayoutParams(-2, -2) { LeftMargin = K.Dp(4) });
        }
        if (over || line.Sticker is not null || line.Text.Length > 0 && ChatText.IsBigEmoji(line.Text) && line.Quote is null && line.Image is null)
        {
            row.SetPadding(K.Dp(7), K.Dp(2), K.Dp(7), K.Dp(2));
            row.Background = K.Box(over ? 0x8C000000 : ColorThemes.WithAlpha(K.P.SurfaceRaised, 0xE6), 10);
        }
        return row;
    }

    /// <summary>O texto, com espaço no fim para a hora caber na última linha.</summary>
    private TextView Words(string text, View stamp)
    {
        var view = K.Text("", 15.5);
        view.SetLineSpacing(0, 1.1f);
        view.SetMaxWidth(Math.Min(Host.Resources!.DisplayMetrics!.WidthPixels, K.Dp(560)) - K.Dp(108));
        var styled = Styled(text);
        stamp.Measure(0, 0);
        var blank = (int)Math.Ceiling((stamp.MeasuredWidth + K.Dp(9)) / view.Paint!.MeasureText("\u00A0"));
        styled.Append("\u2060 " + new string('\u00A0', blank) + "\u2060");
        view.TextFormatted = styled;
        view.SetLinkTextColor(Kit.C(K.P.AccentText));
        if (text.Contains("http", StringComparison.OrdinalIgnoreCase) || text.Contains("www.", StringComparison.OrdinalIgnoreCase))
        {
            Android.Text.Util.Linkify.AddLinks(view, Android.Text.Util.MatchOptions.WebUrls);
            view.MovementMethod = Android.Text.Method.LinkMovementMethod.Instance;
        }
        return view;
    }

    /// <summary>*negrito*, _itálico_, ~riscado~ e `código`.</summary>
    private static SpannableStringBuilder Styled(string text)
    {
        var result = new SpannableStringBuilder();
        var at = 0;
        foreach (System.Text.RegularExpressions.Match m in System.Text.RegularExpressions.Regex.Matches(text, @"(?<![\w*_~`])([*_~`])(?=\S)([^\n]*?\S)\1(?![\w*_~`])"))
        {
            result.Append(text[at..m.Index]);
            var start = result.Length();
            result.Append(m.Groups[2].Value);
            Java.Lang.Object span = m.Groups[1].Value switch
            {
                "*" => new StyleSpan(Android.Graphics.TypefaceStyle.Bold), "_" => new StyleSpan(Android.Graphics.TypefaceStyle.Italic),
                "~" => new StrikethroughSpan(), _ => new TypefaceSpan("monospace"),
            };
            result.SetSpan(span, start, result.Length(), SpanTypes.ExclusiveExclusive);
            at = m.Index + m.Length;
        }
        result.Append(text[at..]);
        return result;
    }

    private View BigText(string text) { var view = K.Text(text.Trim(), 44); view.SetPadding(K.Dp(2), 0, K.Dp(2), K.Dp(2)); return view; }

    private LinearLayout QuoteBox(string name, string snippet)
    {
        var box = K.Row();
        box.Background = K.Box(ColorThemes.WithAlpha(K.P.Dark ? 0xFF000000 : K.P.SurfaceSunken, K.P.Dark ? (byte)0x3D : (byte)0xB0), 9);
        box.ClipToOutline = true;
        box.AddView(new View(Host) { Background = K.Gradient(K.P.AccentGradient, 0, GradientDrawable.Orientation.TopBottom) }, new LinearLayout.LayoutParams(K.Dp(4), -1));
        var texts = K.Column();
        texts.SetPadding(K.Dp(9), K.Dp(6), K.Dp(12), K.Dp(7));
        texts.AddView(K.Text(name, 12.5, K.P.AccentText, "Inter-SemiBold"), Kit.Wrap());
        var detail = K.Text(snippet, 13, K.P.TextMuted);
        detail.SetMaxLines(2);
        detail.Ellipsize = TextUtils.TruncateAt.End;
        detail.SetMaxWidth(K.Dp(230));
        texts.AddView(detail, Kit.Wrap());
        box.AddView(texts, Kit.Wrap());
        return box;
    }

    private View Picture(Media media, Line line)
    {
        double w = Math.Max(1, media.Width), h = Math.Max(1, media.Height);
        var scale = Math.Min(252 / w, 330 / h);
        int width = K.Dp(Math.Max(120, w * scale)), height = K.Dp(Math.Max(90, h * scale));
        var frame = new FrameLayout(Host) { Background = K.Box(K.P.SurfaceSunken, 11), ClipToOutline = true, LayoutParameters = new LinearLayout.LayoutParams(width, height) };
        var data = media.Data();
        if (data is not null && Content.Decode(data, K.Dp(300)) is { } bitmap)
        {
            var image = new ImageView(Host) { ContentDescription = "Foto" };
            image.SetScaleType(ImageView.ScaleType.CenterCrop);
            image.SetImageBitmap(bitmap);
            image.Click += (_, _) => View(data, line);
            frame.AddView(image, new FrameLayout.LayoutParams(-1, -1));
            return frame;
        }
        if (data is null && !media.Failed) media.Fetch();
        var ask = K.Button(media.Failed ? "Tentar de novo" : "Baixando…", media.Fetch, ButtonKind.Ghost, Resource.Drawable.ic_download);
        frame.AddView(ask, new FrameLayout.LayoutParams(-1, -2, GravityFlags.Center));
        return frame;
    }

    /// <summary>A foto na tela toda.</summary>
    private void View(byte[] data, Line line)
    {
        var dialog = new Dialog(Host, Android.Resource.Style.ThemeBlackNoTitleBarFullScreen);
        var frame = new FrameLayout(Host);
        frame.SetBackgroundColor(Android.Graphics.Color.Black);
        var image = new ImageView(Host) { ContentDescription = "Foto" };
        image.SetScaleType(ImageView.ScaleType.FitCenter);
        image.SetImageBitmap(Content.Decode(data, 2048));
        frame.AddView(image, new FrameLayout.LayoutParams(-1, -1));
        // Dois dedos ampliam; dois toques voltam ao normal.
        var zoom = new ScaleGestureDetector(Host, new Zoom(image));
        var taps = new GestureDetector(Host, new Reset(image));
        frame.Touch += (_, e) => { zoom.OnTouchEvent(e.Event!); taps.OnTouchEvent(e.Event!); e.Handled = true; };
        var bar = K.Row();
        bar.SetPadding(K.Dp(8), K.Dp(12), K.Dp(8), K.Dp(26));
        bar.Background = K.Gradient([0xCC000000, 0], 0, GradientDrawable.Orientation.TopBottom);
        bar.AddView(K.IconButton(Resource.Drawable.ic_back, "Fechar", dialog.Dismiss, 0xFFFFFFFF));
        var texts = K.Column();
        texts.AddView(K.Bold(line.Author == Core.Self ? "Você" : line.Name, 16, 0xFFFFFFFF));
        texts.AddView(K.Text($"{ChatText.Day(line.Time.LocalDateTime, DateTime.Now)}, {line.Time.LocalDateTime:HH:mm}", 12, 0xFFD0D0D0));
        bar.AddView(texts, new LinearLayout.LayoutParams(0, -2, 1) { LeftMargin = K.Dp(8) });
        bar.AddView(K.IconButton(Resource.Drawable.ic_download, "Salvar", async () =>
        {
            var path = Path.Combine(Host.CacheDir!.AbsolutePath, "imagem.jpg");
            await File.WriteAllBytesAsync(path, data);
            await Host.SaveCopy(path, "screenflow.jpg");
        }, 0xFFFFFFFF));
        frame.AddView(bar, new FrameLayout.LayoutParams(-1, -2, GravityFlags.Top));
        if (line.Text.Length > 0)
        {
            var caption = K.Text(line.Text, 15, 0xFFFFFFFF);
            caption.Gravity = GravityFlags.Center;
            caption.SetPadding(K.Dp(20), K.Dp(26), K.Dp(20), K.Dp(26));
            caption.Background = K.Gradient([0, 0xCC000000], 0, GradientDrawable.Orientation.TopBottom);
            frame.AddView(caption, new FrameLayout.LayoutParams(-1, -2, GravityFlags.Bottom));
        }
        dialog.SetContentView(frame);
        dialog.Show();
    }

    private sealed class Zoom(ImageView image) : ScaleGestureDetector.SimpleOnScaleGestureListener
    {
        public override bool OnScale(ScaleGestureDetector detector)
        {
            image.PivotX = detector.FocusX;
            image.PivotY = detector.FocusY;
            image.ScaleX = image.ScaleY = Math.Clamp(image.ScaleX * detector.ScaleFactor, 1, 6);
            return true;
        }
    }

    private sealed class Reset(ImageView image) : GestureDetector.SimpleOnGestureListener
    {
        public override bool OnDown(MotionEvent e) => true;
        public override bool OnDoubleTap(MotionEvent e)
        {
            image.PivotX = e.GetX();
            image.PivotY = e.GetY();
            var to = image.ScaleX > 1.05f ? 1f : 2.5f;
            image.Animate()!.ScaleX(to)!.ScaleY(to)!.SetDuration(180)!.Start();
            return true;
        }
    }

    private View StickerView(Media media, Line line)
    {
        if (media.Data() is not { } data) { media.Fetch(); return K.Muted("Baixando figurinha…"); }
        if (Sticker.TryRead(data) is not { } sticker) return K.Muted("Figurinha inválida");
        // No celular a figurinha mostra o primeiro quadro (e toca o som dela ao toque).
        var bytes = sticker.Frames[0].Color.ToArray();
        var image = new ImageView(Host) { ContentDescription = line.StickerName.Length > 0 ? "Figurinha: " + line.StickerName : "Figurinha" };
        image.SetImageBitmap(Android.Graphics.BitmapFactory.DecodeByteArray(bytes, 0, bytes.Length));
        image.SetMinimumWidth(K.Dp(150));
        image.SetMinimumHeight(K.Dp(150));
        image.SetScaleType(ImageView.ScaleType.FitCenter);
        if (sticker.Audio is { } audio) image.Click += (_, _) => Play(line.Key, audio);
        return image;
    }

    // ───────────────────────── Voz ─────────────────────────

    private readonly Dictionary<string, WaveView> _waves = [];

    private View VoiceView(Line line, ChatVoice voice, bool mine)
    {
        var row = K.Row();
        var on = _playing == line.Key && !_paused;
        var face = new FrameLayout(Host);
        face.AddView(Photo(line.Author, 44, false), new FrameLayout.LayoutParams(K.Dp(44), K.Dp(44)));
        var mic = K.Icon(Resource.Drawable.ic_mic, K.P.AccentText, 19);
        mic.SetPadding(K.Dp(3), K.Dp(3), K.Dp(3), K.Dp(3));
        mic.Background = K.Box(K.P.SurfaceRaised, 10);
        face.AddView(mic, new FrameLayout.LayoutParams(K.Dp(19), K.Dp(19), GravityFlags.Bottom | (mine ? GravityFlags.End : GravityFlags.Start)));
        var wave = _waves[line.Key] = new WaveView(Host, voice.Waveform, K.P.AccentText, ColorThemes.WithAlpha(K.P.Text, 0x5C)) { Progress = _playing == line.Key ? _progress : 0 };
        var play = K.IconButton(on ? Resource.Drawable.ic_pause : Resource.Drawable.ic_play, on ? "Pausar" : $"Ouvir mensagem de voz, {VoiceNote.Clock(voice.DurationMs)}", () =>
        {
            if (_playing == line.Key) { Pause(); return; }
            if (line.Sound!.Data() is not { } data) { line.Sound.Fetch(); Host.Toast("Baixando o áudio…"); return; }
            if (VoiceNote.TryDecode(data) is { } note) Play(line.Key, note); else Host.Toast("Não deu para abrir o áudio.");
        }, K.P.Text, size: 44);
        play.SetPadding(K.Dp(8), K.Dp(8), K.Dp(8), K.Dp(8));
        var middle = K.Column();
        middle.AddView(wave, new LinearLayout.LayoutParams(K.Dp(146), K.Dp(28)));
        middle.AddView(K.Text(VoiceNote.Clock(voice.DurationMs), 11, K.P.TextMuted), new LinearLayout.LayoutParams(-2, -2) { TopMargin = K.Dp(1) });
        if (mine) row.AddView(face);
        row.AddView(play);
        row.AddView(middle, new LinearLayout.LayoutParams(-2, -2) { RightMargin = K.Dp(mine ? 2 : 10) });
        row.SetPadding(0, K.Dp(4), 0, 0);
        row.SetGravity(GravityFlags.CenterVertical);
        if (!mine) row.AddView(face);
        return row;
    }

    private void Play(string key, VoiceNote note)
    {
        StopSound();
        var mono = VoiceNoteAudio.Decode(note);
        var position = 0;
        (_playing, _paused, _progress) = (key, false, 0);
        var output = _output = new TrackOutput((buffer, offset, count) =>
        {
            if (_paused) return 0;
            var written = 0;
            while (written + 1 < count && position < mono.Length) { buffer[offset + written++] = mono[position]; buffer[offset + written++] = mono[position++]; }
            return written;
        }, voice: false);
        void Follow()
        {
            if (_output != output) return;
            _progress = mono.Length == 0 ? 1 : Math.Min(1, position / (float)mono.Length);
            if (_waves.TryGetValue(key, out var wave)) wave.Progress = _progress;
            if (position < mono.Length) _list.PostDelayed(Follow, 60);
            else _list.PostDelayed(() => { if (_output == output) { StopSound(); Fill(false); } }, 350);
        }
        _list.Post(Follow);
        Fill(false);
    }

    private void Pause() { _paused = !_paused; Fill(false); }

    private void StopSound()
    {
        _output?.Dispose();
        _output = null;
        if (_playing is { } key && _waves.TryGetValue(key, out var wave)) wave.Progress = 0;
        (_playing, _paused, _progress) = (null, false, 0);
    }

    // ───────────────────────── Arquivo, chamada e reações ─────────────────────────

    private View FileView(ChatFile file, Guid author)
    {
        var item = Core.Files.Item(file, author);
        var card = K.Row();
        card.SetPadding(K.Dp(10), K.Dp(10), K.Dp(6), K.Dp(10));
        card.Background = K.Box(ColorThemes.WithAlpha(K.P.Dark ? 0xFF000000 : K.P.SurfaceSunken, K.P.Dark ? (byte)0x33 : (byte)0xA0), 11);
        var tile = K.IconTile(Resource.Drawable.ic_file, file.IsDangerous ? K.P.LiveGradient : K.P.CameraGradient, 40);
        ((LinearLayout.LayoutParams)tile.LayoutParameters!).RightMargin = K.Dp(10);
        card.AddView(tile);
        var about = K.Column();
        var name = K.Text((file.IsDangerous ? "⚠ " : "") + file.Name, 14.5, K.P.Text, "Inter-Medium");
        name.SetMaxLines(2);
        name.Ellipsize = TextUtils.TruncateAt.Middle;
        about.AddView(name);
        about.AddView(K.Muted($"{file.SizeText} · {item.StateText}" + (item.Progress is > 0 and < 1 ? $" · {item.Progress:P0}" : "")));
        card.AddView(about, new LinearLayout.LayoutParams(K.Dp(150), -2));
        if (!item.Mine && item.Path is null)
        {
            var running = item.Download is { State: FileDownloadState.Downloading };
            card.AddView(K.IconButton(running ? Resource.Drawable.ic_pause : Resource.Drawable.ic_download, running ? "Pausar" : "Baixar", async () =>
            {
                if (item.Download is { State: FileDownloadState.Downloading }) { Core.Files.Pause(item); return; }
                if (file.IsDangerous && !await K.Confirm("Arquivo que pode ser perigoso", $"{file.Name} é um programa ou script. Baixe só se confiar em quem mandou.", "Baixar")) return;
                if (Core.Files.Download(item) is { } problem) K.Say("Arquivo", problem);
            }, K.P.AccentText));
        }
        else if (item.Path is { } path && File.Exists(path)) card.AddView(K.IconButton(Resource.Drawable.ic_download, "Salvar uma cópia", () => _ = Host.SaveCopy(path, file.Name), K.P.AccentText));
        return card;
    }

    private View CallView(CallRecord call)
    {
        var row = K.Row();
        row.SetPadding(0, K.Dp(2), K.Dp(18), 0);
        var tile = K.IconTile(Resource.Drawable.ic_call, call.Result == CallResult.Completed ? K.P.AccentGradient : K.P.LiveGradient, 40);
        ((LinearLayout.LayoutParams)tile.LayoutParameters!).RightMargin = K.Dp(11);
        row.AddView(tile);
        var texts = K.Column();
        texts.AddView(K.Bold("Chamada de voz", 14.5));
        texts.AddView(K.Muted(call.Description, 12.5));
        row.AddView(texts, Kit.Wrap());
        row.Click += (_, _) => _ = Host.CallAsync(call.Peer);
        return row;
    }

    private View ReactionChips(Line line)
    {
        var row = K.Row();
        foreach (var (emoji, count, mine) in line.Reactions.Where(r => r.Emoji >= 0 && r.Emoji < ChatReactionSet.Emojis.Count))
        {
            var chip = K.Text(count > 1 ? $"{ChatReactionSet.Emojis[emoji]} {count}" : ChatReactionSet.Emojis[emoji], 13);
            chip.SetPadding(K.Dp(8), K.Dp(3), K.Dp(8), K.Dp(3));
            chip.Background = K.Box(K.P.SurfaceRaised, 13, mine ? K.P.Accent : K.P.BorderStrong);
            chip.Click += (_, _) => { if (line.Source is RoomChatMessage m && _room!.React(m, emoji) is { } problem) Host.Toast(problem); };
            row.AddView(chip, new LinearLayout.LayoutParams(-2, -2) { RightMargin = K.Dp(4) });
        }
        return row;
    }

    private void React(Line line)
    {
        K.Sheet("Reagir", null, (panel, dialog) =>
        {
            for (var start = 0; start < ChatReactionSet.Emojis.Count; start += 6)
            {
                var views = Enumerable.Range(start, 6).Select(i =>
                {
                    if (i >= ChatReactionSet.Emojis.Count) return new View(Host);
                    var text = K.Text(ChatReactionSet.Emojis[i], 28);
                    text.Gravity = GravityFlags.Center;
                    text.SetMinHeight(K.Dp(52));
                    K.Clickable(text, () => { dialog.Dismiss(); if (line.Source is RoomChatMessage m && _room!.React(m, i) is { } problem) Host.Toast(problem); }, 26);
                    return (View)text;
                }).ToArray();
                panel.AddView(K.Even(views), K.Gap(6));
            }
        }).Show();
        Unselect();
    }

    // ───────────────────────── Seleção ─────────────────────────

    private void Select(Line line)
    {
        if (line.Call is not null) return;
        if (!_selected.Remove(line.Key)) _selected.Add(line.Key);
        Fill(false);
        Host.UpdateChrome();
    }

    private void Unselect() { _selected.Clear(); Fill(false); Host.UpdateChrome(); }

    private static bool CanForward(Line line) => line.File is null && line.Sticker is null && (line.Text.Length > 0 || line.Image?.Data() is not null || line.Sound?.Data() is not null);

    private void Forward(List<Line> lines)
    {
        var people = Core.Direct.Conversations().Where(c => c.Peer != _peer).Take(30).ToList();
        if (people.Count == 0) { Host.Toast("Não há outra conversa para encaminhar."); return; }
        K.Sheet("Encaminhar para", null, (panel, dialog) =>
        {
            foreach (var person in people)
                K.Item(panel, K.Avatar(person.Name, person.Avatar is { } id ? Core.Blobs.Get(id) : null, 42, online: person.Online), person.Name, click: () =>
                {
                    dialog.Dismiss();
                    if (Core.Direct.Open(person.Peer, person.Name) is { } closed) { Host.Toast(closed); return; }
                    foreach (var line in lines)
                    {
                        var image = line.Image is { } i && i.Data() is { } picture ? new PreparedImage(picture, i.Width, i.Height) : null;
                        var voice = line.Voice is { } v && line.Sound!.Data() is { } sound ? new RecordedVoiceNote(sound, v.DurationMs, v.Waveform) : null;
                        if (Core.Direct.Send(person.Peer, line.Text, image, voice: voice) is { } problem) { Host.Toast(problem); return; }
                    }
                    Unselect();
                    Host.Toast($"Encaminhada para {person.Name}.");
                });
        }).Show();
    }

    private async Task Delete(List<Line> lines)
    {
        var text = _peer is not null ? "Sai só deste celular; a outra pessoa continua com a dela." : "Some da sala para todo mundo.";
        if (!await K.Confirm(lines.Count == 1 ? "Apagar mensagem?" : $"Apagar {lines.Count} mensagens?", text, "Apagar")) return;
        foreach (var line in lines)
            if (line.Source is DirectRecord record) Core.Direct.DeleteMessage(_peer!.Value, record);
            else if (line.Source is RoomChatMessage message && _room!.Delete(message) is { } problem) Host.Toast(problem);
        Unselect();
    }

    // ───────────────────────── Escrever ─────────────────────────

    private bool HasText => !string.IsNullOrWhiteSpace(_input.Text);
    private View? _photo;

    private void BuildCompose()
    {
        _compose.RemoveAllViews();
        _box = K.Row();
        _box.SetGravity(GravityFlags.Bottom);
        _box.SetMinimumHeight(K.Dp(48));
        _box.Background = new GlassDrawable([ColorThemes.WithAlpha(K.P.SurfaceRaised, 0xF2)], K.P.Edge, [K.Dp(24)], Math.Max(1, K.Dp(1)));
        _compose.AddView(_box, Kit.Weight());
        _round = K.IconButton(Resource.Drawable.ic_mic, "Gravar mensagem de voz", RoundTapped, K.P.OnAccent, size: 48);
        _round.SetPadding(K.Dp(12), K.Dp(12), K.Dp(12), K.Dp(12));
        _round.Background = K.Gradient(K.P.AccentGradient, 24);
        ((LinearLayout.LayoutParams)_round.LayoutParameters!).LeftMargin = K.Dp(6);
        _round.Touch += OnMic;
        _compose.AddView(_round);
        Typing();
    }

    /// <summary>A caixa de texto: emojis, o campo, o clipe e a câmera.</summary>
    private void Typing()
    {
        (_input.Parent as ViewGroup)?.RemoveView(_input);
        _box.RemoveAllViews();
        _box.AddView(K.IconButton(Resource.Drawable.ic_emoji, "Emojis", () => ShowEmojis(_emojis.Visibility != ViewStates.Visible), K.P.TextMuted, size: 48));
        _box.AddView(_input, Kit.Weight());
        _box.AddView(K.IconButton(Resource.Drawable.ic_attach, "Anexar", Attach, K.P.TextMuted, size: 48));
        _photo = K.IconButton(Resource.Drawable.ic_photo, "Câmera", () => _ = TakePhoto(), K.P.TextMuted, size: 48);
        _box.AddView(_photo);
        Buttons();
    }

    /// <summary>O botão redondo: microfone com o campo vazio, enviar quando há texto.</summary>
    private void Buttons()
    {
        if (_round is null) return;
        var send = HasText || _recorder is not null && _locked;
        _round.SetImageResource(send ? Resource.Drawable.ic_send : Resource.Drawable.ic_mic);
        _round.ContentDescription = send ? "Enviar" : "Gravar mensagem de voz";
        if (_photo is not null) _photo.Visibility = HasText ? ViewStates.Gone : ViewStates.Visible;
    }

    private void RoundTapped()
    {
        if (_recorder is not null) SendVoice();
        else if (HasText) Send();
        // Pelo TalkBack não dá para segurar: a gravação já começa travada.
        else _ = Record(true);
    }

    private float _micX, _micY;

    /// <summary>Segurar grava e soltar envia; arrastar para o lado cancela e para cima trava.</summary>
    private void OnMic(object? sender, View.TouchEventArgs e)
    {
        if (HasText || _locked) { e.Handled = false; return; }
        e.Handled = true;
        var touch = e.Event!;
        switch (touch.ActionMasked)
        {
            case MotionEventActions.Down:
                (_micX, _micY) = (touch.RawX, touch.RawY);
                _round.Parent?.RequestDisallowInterceptTouchEvent(true);
                _ = Record(false);
                break;
            case MotionEventActions.Move when _recorder is not null:
                float dx = Math.Min(0, touch.RawX - _micX), dy = Math.Min(0, touch.RawY - _micY);
                if (dx < -K.Dp(110)) { CancelRecording(); _round.PerformHapticFeedback(FeedbackConstants.LongPress); }
                else if (dy < -K.Dp(80)) { _locked = true; _round.PerformHapticFeedback(FeedbackConstants.LongPress); ShowRecording(); }
                else (_round.TranslationX, _round.TranslationY) = (dx * 0.6f, dy * 0.6f);
                break;
            case MotionEventActions.Up when _recorder is { } recorder:
                if (recorder.DurationMs < 700) { CancelRecording(); Host.Toast("Segure para gravar, solte para enviar."); }
                else SendVoice();
                break;
            case MotionEventActions.Cancel: CancelRecording(); break;
        }
    }

    private async Task Record(bool locked)
    {
        if (Host.CheckSelfPermission(Android.Manifest.Permission.RecordAudio) != Android.Content.PM.Permission.Granted)
        {
            if (await Host.Ensure(Android.Manifest.Permission.RecordAudio, "Para gravar a mensagem, o ScreenFlow precisa usar o microfone.")) Host.Toast("Pronto. Segure o microfone para gravar.");
            return;
        }
        StopSound();
        try
        {
            var recorder = _recorder = new VoiceNoteRecorder(new MicrophoneInput(holdFirstMs: 3000), Core.Settings.MicGainDb, Core.Settings.VoiceAutoGain);
            recorder.LimitReached += () => Host.RunOnUiThread(() => { if (_recorder == recorder) SendVoice(); });
            recorder.Start();
        }
        catch (Exception exception) { _recorder?.Dispose(); _recorder = null; Host.Toast(exception.Message); return; }
        _locked = locked;
        _round.PerformHapticFeedback(FeedbackConstants.LongPress);
        ShowEmojis(false);
        ShowRecording();
    }

    private void ShowRecording()
    {
        var recorder = _recorder!;
        _box.RemoveAllViews();
        var row = K.Row();
        if (_locked) row.AddView(K.IconButton(Resource.Drawable.ic_trash, "Cancelar gravação", CancelRecording, K.P.Danger, size: 48));
        var mic = K.Icon(Resource.Drawable.ic_mic, K.P.Live, 20);
        ((LinearLayout.LayoutParams)mic.LayoutParameters!).LeftMargin = K.Dp(_locked ? 0 : 16);
        row.AddView(mic);
        var clock = K.Bold(VoiceNote.Clock(recorder.DurationMs), 15);
        clock.ContentDescription = "Gravando";
        row.AddView(clock, new LinearLayout.LayoutParams(K.Dp(48), -2) { LeftMargin = K.Dp(8) });
        var level = new FrameLayout(Host);
        if (_locked) row.AddView(level, new LinearLayout.LayoutParams(0, K.Dp(28), 1) { RightMargin = K.Dp(16) });
        else
        {
            var hint = K.Muted("‹  arraste para cancelar", 13.5);
            hint.Gravity = GravityFlags.Center;
            row.AddView(hint, Kit.Weight());
        }
        _box.AddView(row, new LinearLayout.LayoutParams(-1, K.Dp(48)));

        if (_lock is not null) { _overlay.RemoveView(_lock); _lock = null; }
        if (_locked) (_round.TranslationX, _round.TranslationY, _round.ScaleX, _round.ScaleY) = (0, 0, 1, 1);
        else
        {
            _round.Animate()!.ScaleX(1.45f)!.ScaleY(1.45f)!.SetDuration(140)!.Start();
            var pill = K.Column();
            pill.SetGravity(GravityFlags.CenterHorizontal);
            pill.SetPadding(0, K.Dp(12), 0, K.Dp(10));
            pill.Background = K.Box(K.P.SurfaceRaised, 22, K.P.BorderStrong);
            pill.AddView(K.Icon(Resource.Drawable.ic_lock, K.P.Text, 19));
            pill.AddView(K.Icon(Resource.Drawable.ic_up, K.P.TextMuted, 20), new LinearLayout.LayoutParams(K.Dp(20), K.Dp(20)) { TopMargin = K.Dp(6) });
            pill.ContentDescription = "Arraste para cima para travar";
            _overlay.AddView(pill, new FrameLayout.LayoutParams(K.Dp(44), -2, GravityFlags.Bottom | GravityFlags.End) { RightMargin = K.Dp(10), BottomMargin = K.Dp(26) });
            _lock = pill;
        }
        Buttons();
        // O relógio e a onda são do microfone de verdade, atualizados enquanto grava.
        void Tick()
        {
            if (_recorder != recorder || !row.IsAttachedToWindow) return;
            clock.Text = VoiceNote.Clock(recorder.DurationMs);
            mic.Alpha = recorder.DurationMs / 500 % 2 == 0 ? 1 : 0.35f;
            if (_locked)
            {
                level.RemoveAllViews();
                level.AddView(new WaveView(Host, recorder.RecentLevels(40, out _).Select(v => (byte)Math.Clamp(v * 255, 0, 255)).ToArray(), K.P.Live, K.P.Live) { Progress = 1 }, new FrameLayout.LayoutParams(-1, -1));
            }
            row.PostDelayed(Tick, 100);
        }
        row.Post(Tick);
    }

    private void StopRecordingView()
    {
        _recorder = null;
        _locked = false;
        if (_lock is not null) { _overlay.RemoveView(_lock); _lock = null; }
        _round.Animate()!.Cancel();
        (_round.TranslationX, _round.TranslationY, _round.ScaleX, _round.ScaleY) = (0, 0, 1, 1);
        Typing();
    }

    private void CancelRecording()
    {
        if (_recorder is not { } recorder) return;
        recorder.Dispose();
        StopRecordingView();
    }

    private void SendVoice()
    {
        var note = _recorder?.Finish();
        StopRecordingView();
        if (note is null) Host.Toast("Gravação curta demais.");
        else Send("", voice: note);
    }

    private void SetReply(Line? line)
    {
        _reply = line;
        _replying.RemoveAllViews();
        _replying.Visibility = line is null ? ViewStates.Gone : ViewStates.Visible;
        if (line is null) return;
        _replying.SetPadding(K.Dp(6), K.Dp(6), 0, K.Dp(6));
        _replying.Background = new GlassDrawable([ColorThemes.WithAlpha(K.P.SurfaceRaised, 0xF2)], K.P.Edge, [K.Dp(16)], Math.Max(1, K.Dp(1)));
        _replying.AddView(QuoteBox(line.Author == Core.Self ? "Você" : line.Name, Snippet(line)), Kit.Weight());
        _replying.AddView(K.IconButton(Resource.Drawable.ic_close, "Cancelar resposta", () => SetReply(null), K.P.TextMuted));
        _input.RequestFocus();
        Keyboard(true);
    }

    private void Keyboard(bool show)
    {
        var manager = (InputMethodManager)Host.GetSystemService(Context.InputMethodService)!;
        if (show) _input.Post(() => manager.ShowSoftInput(_input, ShowFlags.Implicit));
        else manager.HideSoftInputFromWindow(_input.WindowToken, HideSoftInputFlags.None);
    }

    private void ShowEmojis(bool show)
    {
        if (_emojis is null || show == (_emojis.Visibility == ViewStates.Visible)) return;
        if (!show) { _emojis.Visibility = ViewStates.Gone; return; }
        Keyboard(false);
        _emojis.Visibility = ViewStates.Visible;
        Group(0);

        void Group(int index)
        {
            _emojis.RemoveAllViews();
            var groups = Emojis.Groups(Host);
            var panel = K.Column();
            panel.SetBackgroundColor(Kit.C(K.P.Surface));
            var tabs = new HorizontalScrollView(Host) { HorizontalScrollBarEnabled = false, FillViewport = true };
            var strip = K.Row();
            for (var i = 0; i < groups.Count; i++)
            {
                var at = i;
                var tab = K.Text(groups[i].Items[0], 19);
                tab.Gravity = GravityFlags.Center;
                tab.Alpha = i == index ? 1 : 0.5f;
                tab.ContentDescription = groups[i].Name;
                K.Clickable(tab, () => Group(at), 0);
                var cell = K.Column();
                cell.AddView(tab, new LinearLayout.LayoutParams(-1, K.Dp(40)));
                cell.AddView(new View(Host) { Background = K.Box(i == index ? K.P.Accent : 0, 0) }, new LinearLayout.LayoutParams(-1, K.Dp(2)));
                cell.SetMinimumWidth(K.Dp(44));
                strip.AddView(cell, Kit.Weight());
            }
            tabs.AddView(strip);
            panel.AddView(tabs);
            var grid = new GridView(Host) { StretchMode = StretchMode.StretchColumnWidth, VerticalScrollBarEnabled = false };
            grid.SetNumColumns(-1);
            grid.SetColumnWidth(K.Dp(44));
            grid.Adapter = new Emojis.Grid(K, groups[index].Items);
            grid.ItemClick += (_, e) =>
            {
                int from = Math.Max(0, _input.SelectionStart), to = Math.Max(from, _input.SelectionEnd);
                _input.EditableText!.Replace(from, to, groups[index].Items[e.Position]);
            };
            panel.AddView(grid, new LinearLayout.LayoutParams(-1, 0, 1));
            _emojis.AddView(panel, new FrameLayout.LayoutParams(-1, -1));
        }
    }

    private bool Send(string? text = null, PreparedImage? image = null, ChatFile? file = null, RecordedVoiceNote? voice = null)
    {
        var typed = text ?? _input.Text?.Trim() ?? "";
        if (typed.Length == 0 && image is null && file is null && voice is null) return false;
        string? problem;
        if (_room is not null) problem = _room.Send(typed, image, file, _reply?.Source is RoomChatMessage m ? ChatReplies.For(m) : null, voice);
        else
        {
            var body = _reply is { } r ? DirectQuote.Compose(r.Author == Core.Self ? Core.Settings.DeviceName : r.Name, Snippet(r), typed) : typed;
            problem = Core.Direct.Send(_peer!.Value, body, image, file, voice);
        }
        if (problem is not null) { Host.Toast(problem); return false; }
        if (text is null) _input.Text = "";
        _unread = 0;
        if (_reply is not null) SetReply(null);
        Fill(true);
        return true;
    }

    // ───────────────────────── Anexos ─────────────────────────

    private void Attach()
    {
        Keyboard(false);
        K.Sheet(null, null, (panel, dialog) =>
        {
            View Choice(int icon, string text, uint[] colors, Func<Task> action)
            {
                var cell = K.Column();
                cell.SetGravity(GravityFlags.CenterHorizontal);
                cell.SetPadding(0, K.Dp(12), 0, K.Dp(10));
                var round = new FrameLayout(Host) { Background = K.Gradient(colors, 29) };
                round.AddView(K.Icon(icon, 0xFFFFFFFF, 25), new FrameLayout.LayoutParams(K.Dp(25), K.Dp(25), GravityFlags.Center));
                cell.AddView(round, new LinearLayout.LayoutParams(K.Dp(58), K.Dp(58)));
                var label = K.Text(text, 12.5, K.P.TextMuted, "Inter-Medium");
                label.Gravity = GravityFlags.Center;
                cell.AddView(label, K.Gap(8));
                K.Press(cell);
                K.Clickable(cell, () => { dialog.Dismiss(); _ = action(); }, 18);
                return cell;
            }
            panel.AddView(K.Even(
                Choice(Resource.Drawable.ic_file, "Documento", [0xFF6E4DFF, 0xFF8B6CFF], () => AttachFile("*/*")),
                Choice(Resource.Drawable.ic_photo, "Câmera", [0xFFE0336E, 0xFFFF5C7A], TakePhoto),
                Choice(Resource.Drawable.ic_image, "Galeria", [0xFF9C3FE0, 0xFFC45CF2], AttachImage),
                Choice(Resource.Drawable.ic_headset, "Áudio", [0xFFE0641F, 0xFFF59042], () => AttachFile("audio/*"))));
        }).Show();
    }

    private async Task AttachImage()
    {
        if (await Host.PickFile("image/*") is { } uri) await Review(uri);
    }

    private async Task TakePhoto()
    {
        if (!await Host.Ensure(Android.Manifest.Permission.Camera, "Para tirar a foto, o ScreenFlow precisa usar a câmera.")) return;
        File.Delete(PhotoProvider.FileOf(Host));
        var intent = new Intent(Android.Provider.MediaStore.ActionImageCapture).PutExtra(Android.Provider.MediaStore.ExtraOutput, PhotoProvider.Address)!
            .AddFlags(ActivityFlags.GrantWriteUriPermission | ActivityFlags.GrantReadUriPermission);
        intent.ClipData = ClipData.NewRawUri("", PhotoProvider.Address);
        var (result, _) = await Host.ForResult(intent);
        if (result == Result.Ok && File.Exists(PhotoProvider.FileOf(Host))) await Review(PhotoProvider.Address);
        File.Delete(PhotoProvider.FileOf(Host));
    }

    /// <summary>A foto antes de mandar, com espaço para a legenda.</summary>
    private async Task Review(Android.Net.Uri uri)
    {
        PreparedImage? image;
        try { image = await Task.Run(() => Content.PrepareImage(Host, uri)); }
        catch (Exception exception) { Host.Toast(exception.Message); return; }
        if (image is null) { Host.Toast("Não deu para abrir essa imagem."); return; }
        K.Sheet($"Enviar para {Title}", null, (panel, dialog) =>
        {
            var preview = new ImageView(Host) { ContentDescription = "Foto escolhida", Background = K.Box(K.P.SurfaceSunken, 18), ClipToOutline = true };
            preview.SetImageBitmap(Content.Decode(image.Data, 1024));
            preview.SetScaleType(ImageView.ScaleType.FitCenter);
            panel.AddView(preview, new LinearLayout.LayoutParams(-1, K.Dp(Math.Clamp(300.0 * image.Height / image.Width, 170, 380))) { TopMargin = K.Dp(14) });
            var row = K.Row();
            var caption = K.Input("Adicione uma legenda…", "", InputTypes.ClassText | InputTypes.TextFlagCapSentences);
            row.AddView(caption, Kit.Weight());
            var send = K.IconButton(Resource.Drawable.ic_send, "Enviar", () => { if (Send(caption.Text?.Trim() ?? "", image)) dialog.Dismiss(); }, K.P.OnAccent, size: 52);
            send.Background = K.Gradient(K.P.AccentGradient, 26);
            ((LinearLayout.LayoutParams)send.LayoutParameters!).LeftMargin = K.Dp(10);
            row.AddView(send);
            panel.AddView(row, K.Gap(12));
        }).Show();
    }

    private async Task AttachFile(string mime)
    {
        if (await Host.PickFile(mime) is not { } uri) return;
        try
        {
            Host.Toast("Preparando o arquivo…");
            Directory.CreateDirectory(Core.Files.Outgoing);
            var (path, name) = await Content.ImportAsync(Host, uri, Core.Files.Outgoing);
            var (file, problem) = await Core.Files.ShareAsync(path, name, ChatFileKind.File, _peer);
            if (file is null) { Host.Toast(problem ?? "Não deu para compartilhar."); return; }
            Send("", file: file);
        }
        catch (Exception exception) { Host.Toast(exception.Message); }
    }

    // ───────────────────────── Menu ─────────────────────────

    public async Task Search()
    {
        if (await K.Prompt("Buscar na conversa", "O que procurar", ok: "Buscar") is { Length: > 0 } text) { _search = text; Fill(true); }
    }

    private void Options()
    {
        var items = new List<(string, Action)>();
        if (_peer is { } person) items.Add(("Dados do contato", () => Host.Push(new ContactPage(person))));
        items.Add(("Buscar", () => _ = Search()));
        if (_room is not null)
        {
            items.Add(("Mencionar alguém", () => K.Menu("Mencionar", _room.People().Where(p => !p.Me).Select(p => (p.Name, (Action)(() => _input.Append($"@{p.Name} ")))).Prepend(("Todos", () => _input.Append("@todos "))).ToArray())));
            items.Add(("Limpar o histórico neste celular", async () => { if (await K.Confirm("Limpar histórico?", "Só neste celular.", "Limpar")) { _room.ClearHistory(); Fill(true); } }));
        }
        else
            items.Add(("Apagar a conversa neste celular", async () => { if (await K.Confirm("Apagar conversa?", "Só neste celular.", "Apagar")) { Core.Direct.Delete(_peer!.Value); Host.Pop(); } }));
        K.Menu(Title, items.ToArray());
    }
}
