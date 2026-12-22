using ScreenFlow.Core.Diagnostics;

namespace ScreenFlow.Core.Control;

public enum GrantOutcome
{
    Granted,
    /// <summary>Liberou o mouse e o teclado, mas o controle virtual não: falta o driver de gamepad virtual.</summary>
    GrantedWithoutGamepad,
    /// <summary>A permissão "liberar controle remoto" (cargos do servidor) não deixa.</summary>
    NotAllowed,
}

public sealed record ControlGrantInfo(Guid ViewerId, string Name, RemoteControlScope Scope);

/// <summary>
/// (1.7.5) A seta de uma pessoa que controla o mouse: no lugar de mexer no ponteiro real do host, cada pessoa ganha a sua seta
/// (cor própria e o nome), desenhada por cima da tela. X e Y são a posição na área de trabalho inteira (0 a 65535, como o
/// <c>SendInput</c> com <c>MOUSEEVENTF_VIRTUALDESK</c>).
/// </summary>
public sealed record RemotePointer(Guid ViewerId, string Name, uint Color, ushort X, ushort Y, bool Holding);

/// <summary>
/// O lado de quem transmite do controle remoto (1.6.0): guarda quem está liberado e para quê, passa a entrada pela
/// <see cref="RemoteInputGate"/> e só então executa no Windows. Nada é liberado por padrão e nada vem de quem assiste:
/// só <see cref="Grant"/> e <see cref="SetGamepad"/>, chamados pelo host, ligam. <see cref="Revoke"/> e <see cref="RevokeAll"/>
/// (tecla de pânico) cortam na hora e soltam tudo que estava pressionado.
/// </summary>
/// <remarks>
/// (Segurança) Mouse, teclado e controle de jogo são aprovados um a um por quem transmite: o controle de jogo não liga mais
/// sozinho para quem assiste (de 1.7.5 a 1.7.8 ligava), e <see cref="Grant"/> libera exatamente o que foi escolhido. Uma
/// liberação pode ter prazo (<c>expiresAtMs</c>), conferido em <see cref="Tick"/>. O mouse não usa o ponteiro de quem
/// transmite: cada pessoa tem uma seta (<see cref="Pointers"/>); o ponteiro real só vai até a seta durante um clique ou uma
/// rolagem e volta para onde estava. Só uma pessoa segura um botão por vez: enquanto isso, os cliques das outras esperam
/// (ficam descartados).
/// </remarks>
/// <remarks>
/// (Segurança) <paramref name="area"/> diz onde o mouse pode andar (a área transmitida, <see cref="RemoteInputArea"/>): o
/// movimento é levado para lá e preso dentro dela; quando ela não existe (janela minimizada, câmera, festa), o movimento
/// é descartado. Sem <paramref name="area"/> (só nos testes), a posição passa como veio.
/// </remarks>
public sealed class RemoteControlHost(IInputInjector injector, IVirtualPadFactory pads, IRemoteControlAuthority? authority = null,
    Func<RemoteInputArea?>? area = null) : IDisposable
{
    private readonly object _gate = new();
    private readonly Dictionary<Guid, Entry> _entries = [];
    private readonly IRemoteControlAuthority _authority = authority ?? new HostOnlyAuthority();
    private Guid? _holder;
    private (ushort X, ushort Y)? _hostCursor;
    private (ushort X, ushort Y)? _lastParked;
    private long _holdStartedMs;
    private long _pointerVersion;
    private long _now;
    private int _heldButtons;
    private long _nextPadCreate;

    /// <summary>
    /// (Segurança, 1.7.5) Quantos controles virtuais podem existir juntos no PC de quem transmite para quem só tem o controle
    /// de jogo. O XInput só enxerga 4: sem limite, o PC de quem transmite se encheria de dispositivos.
    /// </summary>
    public const int MaxVirtualPads = 4;

    /// <summary>(Segurança) Espera mínima entre criar um controle virtual e outro (cada um é um dispositivo novo no Windows, com som).</summary>
    public const int PadCreateSpacingMs = 1_000;

    /// <summary>
    /// (Segurança) Quem segura um botão do mouse sem mandar nada há este tempo perde a vez quando outra pessoa clica: a conexão
    /// dela pode ter travado, e o botão preso no PC de quem transmite bloquearia o clique de todo mundo.
    /// </summary>
    public const int StaleHoldMs = 10_000;

    /// <summary>
    /// (1.7.6) Mesmo mexendo o mouse, ninguém fica com o ponteiro real de quem transmite por mais que isto: se o "soltar" de um clique se
    /// perdesse (a conexão engasgou, o app de quem assiste travou), o ponteiro de quem transmite ficaria preso na seta da outra pessoa
    /// enquanto ela mexesse o mouse. Passado o tempo, o botão é solto e o ponteiro volta.
    /// </summary>
    public const int MaxHoldMs = 30_000;

    /// <summary>
    /// (1.7.6) Quanto o ponteiro real pode ter andado, de 0 a 65535, desde que a seta o levou até lá, e ainda ser devolvido ao lugar
    /// de antes. Mais que isto quer dizer que quem transmite mexeu o próprio mouse no meio do clique: ele fica onde está.
    /// </summary>
    public const int ParkedToleranceUnits = 160;

    /// <summary>
    /// (Segurança) Botões que só valem com mouse ou teclado também liberados: o botão Xbox (Guide, 0x0400) abre a Xbox Game Bar
    /// e o Steam Big Picture, que com o controle chegam a abrir programas e a mexer no mouse; 0x0800 não existe no XInput.
    /// </summary>
    public const ushort UnsolicitedBlockedButtons = 0x0400 | 0x0800;

    /// <summary>Mudou quem está liberado. Chamado fora da thread da interface.</summary>
    public event Action? Changed;

    public bool GamepadDriverAvailable => pads.DriverAvailable;

    /// <summary>Quem está controlando o mouse ou o teclado. Quem só tem o controle de jogo está em <see cref="AllGrants"/>.</summary>
    public IReadOnlyList<ControlGrantInfo> Grants
    {
        get
        {
            lock (_gate)
                return [.. _entries.Where(p => (p.Value.Gate.Scope & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard)) != 0)
                    .Select(p => new ControlGrantInfo(p.Key, p.Value.Name, p.Value.Gate.Scope))];
        }
    }

    /// <summary>Todo mundo com alguma coisa liberada, inclusive quem só tem o controle de jogo.</summary>
    public IReadOnlyList<ControlGrantInfo> AllGrants
    {
        get
        {
            lock (_gate)
                return [.. _entries.Where(p => p.Value.Gate.Scope != RemoteControlScope.None)
                    .Select(p => new ControlGrantInfo(p.Key, p.Value.Name, p.Value.Gate.Scope))];
        }
    }

    /// <summary>Quando a liberação desta pessoa vence (no relógio de <see cref="Tick"/>), ou null sem prazo.</summary>
    public long? ExpiresAt(Guid viewerId)
    {
        lock (_gate) return _entries.TryGetValue(viewerId, out var entry) ? entry.ExpiresAtMs : null;
    }

    /// <summary>Muda toda vez que uma seta anda, aparece ou some (a tela confere isso a cada quadro, sem receber um aviso por movimento).</summary>
    public long PointerVersion => Interlocked.Read(ref _pointerVersion);

    /// <summary>As setas de quem controla o mouse agora (só quem já mexeu o mouse).</summary>
    public IReadOnlyList<RemotePointer> Pointers
    {
        get
        {
            lock (_gate)
                return [.. _entries.Where(p => p.Value.HasPointer && p.Value.Gate.Scope.HasFlag(RemoteControlScope.Mouse))
                    .Select(p => new RemotePointer(p.Key, p.Value.Name, p.Value.Color, p.Value.PointerX, p.Value.PointerY, _holder == p.Key))];
        }
    }

    /// <summary>A pessoa saiu: tira tudo dela (solta o que estava pressionado) de vez, mesmo o controle de jogo.</summary>
    public void Forget(Guid viewerId)
    {
        Entry? entry;
        lock (_gate)
        {
            if (!_entries.Remove(viewerId, out entry)) return;
            Release(entry);
            entry.Pad?.Dispose();
            if (_holder == viewerId) EndHold();
            Interlocked.Increment(ref _pointerVersion);
        }
        if ((entry.Gate.Scope & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard)) != 0) Changed?.Invoke();
    }

    private uint PickColor()
    {
        var used = _entries.Values.Select(e => e.Color).ToHashSet();
        return PointerPalette.Pick(used, Random.Shared);
    }

    /// <summary>Os cargos deixam esta pessoa pedir controle remoto (quem transmite ainda decide se libera).</summary>
    public bool MayRequest(Guid? member) => _authority.MayRequestRemoteControl(member);

    public RemoteControlScope ScopeOf(Guid viewerId)
    {
        lock (_gate) return _entries.TryGetValue(viewerId, out var entry) ? entry.Gate.Scope : RemoteControlScope.None;
    }

    /// <summary>
    /// Quem transmite libera (ou muda o que está liberado para) uma pessoa: vale exatamente <paramref name="scope"/> (mouse,
    /// teclado e controle de jogo, cada um escolhido à parte). <paramref name="scope"/> vazio é o mesmo que cortar tudo.
    /// <paramref name="expiresAtMs"/>: quando a liberação vence, no mesmo relógio de <see cref="Tick"/> (null: sem prazo).
    /// <see cref="GrantOutcome.GrantedWithoutGamepad"/> avisa quando o controle de jogo foi liberado e o driver do controle
    /// virtual não responde.
    /// </summary>
    public GrantOutcome Grant(Guid viewerId, string name, RemoteControlScope scope, Guid? member = null, long? expiresAtMs = null)
    {
        scope &= RemoteControlScope.All;
        if (scope == RemoteControlScope.None)
        {
            Revoke(viewerId, includeGamepad: true);
            return GrantOutcome.Granted;
        }
        if (!_authority.MayRequestRemoteControl(member)) return GrantOutcome.NotAllowed;
        var outcome = scope.HasFlag(RemoteControlScope.Gamepad) && !pads.DriverAvailable ? GrantOutcome.GrantedWithoutGamepad : GrantOutcome.Granted;
        lock (_gate)
        {
            if (_entries.TryGetValue(viewerId, out var existing))
            {
                // Mudou o que vale: solta o que estava pressionado antes de valer o novo.
                Release(existing);
                if (_holder == viewerId && !scope.HasFlag(RemoteControlScope.Mouse)) EndHold();
                if (!scope.HasFlag(RemoteControlScope.Gamepad))
                {
                    DropPad(existing);
                    existing.GamepadOnItsOwn = false;
                }
                if (!scope.HasFlag(RemoteControlScope.Mouse)) existing.HasPointer = false;
                existing.Gate.SetScope(scope);
                existing.ExpiresAtMs = expiresAtMs;
            }
            else _entries[viewerId] = new Entry(name, new RemoteInputGate(scope), PickColor()) { Id = viewerId, ExpiresAtMs = expiresAtMs };
            Interlocked.Increment(ref _pointerVersion);
        }
        Log.Info($"Controle remoto: {name} liberado ({scope}{(expiresAtMs is null ? string.Empty : ", com prazo")}).");
        Changed?.Invoke();
        return outcome;
    }

    /// <summary>
    /// (1.7.7) Quem transmite liga ou desliga só o controle de jogo de uma pessoa; mouse e teclado não mudam. Desligado, o
    /// controle virtual dela sai e só volta se quem transmite ligar de novo (nada liga sozinho).
    /// </summary>
    public GrantOutcome SetGamepad(Guid viewerId, string name, bool enabled, Guid? member = null)
    {
        if (!enabled)
        {
            var onlyGamepad = false;
            lock (_gate)
            {
                if (!_entries.TryGetValue(viewerId, out var entry)) return GrantOutcome.Granted;
                var rest = entry.Gate.Scope & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard);
                if (rest == RemoteControlScope.None) onlyGamepad = true;
                else
                {
                    DropPad(entry);
                    entry.GamepadOnItsOwn = false;
                    entry.Gate.SetScope(rest);
                }
            }
            if (onlyGamepad) Revoke(viewerId, includeGamepad: true);
            else
            {
                Log.Info($"Controle remoto: controle de jogo de {name} desligado.");
                Changed?.Invoke();
            }
            return GrantOutcome.Granted;
        }
        if (!_authority.MayRequestRemoteControl(member)) return GrantOutcome.NotAllowed;
        var outcome = pads.DriverAvailable ? GrantOutcome.Granted : GrantOutcome.GrantedWithoutGamepad;
        lock (_gate)
        {
            if (_entries.TryGetValue(viewerId, out var existing))
            {
                existing.Gate.SetScope(existing.Gate.Scope | RemoteControlScope.Gamepad);
                existing.GamepadOnItsOwn = true;
            }
            else _entries[viewerId] = new Entry(name, new RemoteInputGate(RemoteControlScope.Gamepad), PickColor()) { Id = viewerId, GamepadOnItsOwn = true };
        }
        Log.Info($"Controle remoto: controle de jogo de {name} ligado.");
        Changed?.Invoke();
        return outcome;
    }

    /// <summary>Tira o controle virtual da pessoa (solto e parado antes de sair).</summary>
    private static void DropPad(Entry entry)
    {
        entry.Pad?.Submit(GamepadState.Neutral);
        entry.Pad?.Dispose();
        entry.Pad = null;
    }

    /// <summary>
    /// Corta o que <see cref="Grant"/> liberou para uma pessoa (solta tudo que estava pressionado). O controle de jogo ligado à
    /// parte (<see cref="SetGamepad"/>) continua; com <paramref name="includeGamepad"/> (o botão "Cortar"), ele também sai e a
    /// pessoa sai do registro.
    /// </summary>
    public void Revoke(Guid viewerId, bool includeGamepad = false)
    {
        Entry? entry;
        lock (_gate)
        {
            if (!_entries.TryGetValue(viewerId, out entry)) return;
            Release(entry);
            if (_holder == viewerId) EndHold();
            Interlocked.Increment(ref _pointerVersion);
            if (!includeGamepad && entry.GamepadOnItsOwn && entry.Gate.Scope.HasFlag(RemoteControlScope.Gamepad))
            {
                var had = (entry.Gate.Scope & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard)) != 0;
                entry.Gate.SetScope(RemoteControlScope.Gamepad);
                entry.HasPointer = false;
                if (!had) return;
            }
            else
            {
                _entries.Remove(viewerId);
                entry.Pad?.Dispose();
            }
        }
        Log.Info($"Controle remoto: {entry.Name} cortado{(includeGamepad ? " (até o controle de jogo)" : "")}.");
        Changed?.Invoke();
    }

    /// <summary>
    /// Tecla de pânico, "Cortar tudo agora", fim da transmissão: corta tudo de todo mundo, até o controle de jogo, e solta
    /// tudo. (Segurança) Nada volta sozinho: só uma nova liberação de quem transmite, pessoa por pessoa.
    /// </summary>
    public void RevokeAll()
    {
        var cut = false;
        lock (_gate)
        {
            foreach (var entry in _entries.Values)
            {
                Release(entry);
                entry.Pad?.Dispose();
                cut = true;
            }
            _entries.Clear();
            EndHold();
            Interlocked.Increment(ref _pointerVersion);
        }
        if (!cut) return;
        Log.Info("Controle remoto: todo o controle foi cortado (até o controle de jogo).");
        Changed?.Invoke();
    }

    /// <summary>
    /// Entrada de uma pessoa (já aberta e conferida pelo canal de controle). Sem liberação, não faz nada.
    /// <paramref name="member"/>: quem é a pessoa no servidor (transmissões só para membros). (Segurança) A permissão do
    /// cargo é conferida de novo a cada pacote: quem perde "Pedir controle remoto" (ou é expulso) perde o controle na hora.
    /// </summary>
    public int Apply(Guid viewerId, IReadOnlyList<RemoteInputEvent> events, long nowMs, Guid? member = null)
    {
        if (!_authority.MayRequestRemoteControl(member))
        {
            Forget(viewerId);
            return 0;
        }
        lock (_gate)
        {
            if (!_entries.TryGetValue(viewerId, out var entry)) return 0;
            // (Revisão 1.8.0) O prazo vale aqui também, não só no Tick de 1 s (que depende da thread da interface estar livre).
            if (entry.ExpiresAtMs is { } until && nowMs >= until) return 0;
            _now = nowMs;
            entry.LastInputMs = nowMs;
            var accepted = entry.Gate.Filter(events, nowMs);
            foreach (var e in accepted) Execute(entry, e);
            return accepted.Count;
        }
    }

    /// <summary>
    /// (1.7.6) Chamado de tempos em tempos (a cada segundo) por quem usa o host: confere se alguém ficou com o ponteiro real de
    /// quem transmite sem motivo (botão que nunca foi solto, ver <see cref="StaleHoldMs"/> e <see cref="MaxHoldMs"/>) e o devolve.
    /// Antes isso só era conferido quando outra pessoa clicava: sozinha, a pessoa com o "soltar" perdido arrastava o ponteiro real
    /// de quem transmite junto com o dela até a transmissão acabar. (Segurança) Também corta, por inteiro, as liberações com
    /// prazo vencido, e devolve quem foi cortado por isso (quem usa o host avisa a pessoa).
    /// </summary>
    public IReadOnlyList<ControlGrantInfo> Tick(long nowMs)
    {
        var changed = false;
        List<ControlGrantInfo>? expired = null;
        lock (_gate)
        {
            foreach (var (id, entry) in _entries)
                if (entry.ExpiresAtMs is { } until && nowMs >= until) (expired ??= []).Add(new ControlGrantInfo(id, entry.Name, entry.Gate.Scope));
            if (_holder is { } holder)
            {
                _now = nowMs;
                if (!_entries.TryGetValue(holder, out var held))
                {
                    EndHold();
                    changed = true;
                }
                else if (nowMs - _holdStartedMs >= MaxHoldMs)
                {
                    Log.Warn($"Controle remoto: {held.Name} segurava um botão há {MaxHoldMs / 1000} s; o botão foi solto.");
                    held.Gate.ReleaseButtons();
                    EndHold();
                    changed = true;
                }
                else if (TakeStaleHold(holder)) changed = true;
                if (changed) Interlocked.Increment(ref _pointerVersion);
            }
        }
        if (expired is null) return [];
        foreach (var grant in expired)
        {
            Log.Info($"Controle remoto: o prazo da liberação de {grant.Name} acabou.");
            Revoke(grant.ViewerId, includeGamepad: true);
        }
        return expired;
    }

    private void Release(Entry entry)
    {
        foreach (var e in entry.Gate.ReleaseAll()) Execute(entry, e);
    }

    /// <summary>Termina a posse do mouse (quem segurava um botão foi cortado ou saiu): devolve o ponteiro real ao lugar de antes.</summary>
    private void EndHold()
    {
        // (Segurança) Nenhum botão fica preso no PC de quem transmite: o que foi pressionado por quem tinha a vez é solto aqui.
        for (var b = 0; _heldButtons != 0 && b < 32; b++)
            if ((_heldButtons & (1 << b)) != 0) Inject(RemoteInputEvent.MouseButtonEvent(b, false));
        _heldButtons = 0;
        _holder = null;
        if (_hostCursor is { } back && ShouldGiveCursorBack()) Inject(RemoteInputEvent.Move(back.X, back.Y) with { VirtualDesk = true });
        _hostCursor = null;
        _lastParked = null;
    }

    /// <summary>
    /// (1.7.6) O ponteiro real só volta ao lugar de antes se ainda estiver onde a seta o deixou. Se quem transmite mexeu o próprio mouse
    /// enquanto o clique durava, devolver o ponteiro seria puxá-lo de volta contra a mão dele (era o "meu mouse entrou dentro do dela").
    /// </summary>
    private bool ShouldGiveCursorBack()
    {
        if (_lastParked is not { } parked) return true;
        (ushort X, ushort Y)? now;
        try { now = injector.CursorPosition(); }
        catch (Exception exception)
        {
            Log.Warn($"Controle remoto: {exception.Message}");
            return true;
        }
        if (now is not { } at) return true;
        return Math.Abs(at.X - parked.X) <= ParkedToleranceUnits && Math.Abs(at.Y - parked.Y) <= ParkedToleranceUnits;
    }

    private void Inject(RemoteInputEvent e)
    {
        try { injector.Inject(e); }
        catch (Exception exception) { Log.Warn($"Controle remoto: {exception.Message}"); }
    }

    /// <summary>
    /// Cria o controle virtual desta pessoa, dentro dos limites: no máximo <see cref="MaxVirtualPads"/> juntos e um por vez a
    /// cada <see cref="PadCreateSpacingMs"/>. Quem também tem mouse ou teclado passa na frente do limite de quantidade.
    /// </summary>
    private void TryCreatePad(Entry entry)
    {
        var now = Environment.TickCount64;
        if (now < entry.NextPadTry || now < _nextPadCreate) return;
        var granted = (entry.Gate.Scope & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard)) != 0;
        if (!granted && _entries.Values.Count(x => x.Pad is not null) >= MaxVirtualPads)
        {
            entry.NextPadTry = now + 5_000;
            return;
        }
        _nextPadCreate = now + PadCreateSpacingMs;
        entry.Pad = pads.Create();
        if (entry.Pad is null) entry.NextPadTry = now + 5_000;
    }

    /// <summary>
    /// Quem segura um botão não manda nada há <see cref="StaleHoldMs"/>: os botões dele são soltos e a vez fica livre.
    /// Verdadeiro se a vez ficou livre.
    /// </summary>
    private bool TakeStaleHold(Guid holder)
    {
        if (!_entries.TryGetValue(holder, out var held))
        {
            EndHold();
            return true;
        }
        if (_now - held.LastInputMs < StaleHoldMs) return false;
        Log.Warn($"Controle remoto: {held.Name} segurava um botão sem mandar nada há {StaleHoldMs / 1000} s; o botão foi solto.");
        // O "soltar" que ainda chegar dessa pessoa vira ruído (o botão já foi solto aqui).
        held.Gate.ReleaseButtons();
        EndHold();
        return true;
    }

    /// <summary>O ponteiro real vai até a seta desta pessoa (guardando onde ele estava, uma vez só por posse).</summary>
    private void MoveRealCursorTo(Entry entry)
    {
        if (_hostCursor is null && injector.CursorPosition() is { } at) _hostCursor = at;
        _lastParked = (entry.PointerX, entry.PointerY);
        Inject(RemoteInputEvent.Move(entry.PointerX, entry.PointerY) with { VirtualDesk = true });
    }

    private void Execute(Entry entry, RemoteInputEvent e)
    {
        try
        {
            switch (e.Kind)
            {
                case RemoteInputKind.Gamepad:
                {
                    var state = e.Pad;
                    // (Segurança) Só com o controle de jogo liberado (sem mouse nem teclado), o botão Xbox não passa: ele abre a Game
                    // Bar e o Steam, que deixam o controle abrir programas e mexer no mouse.
                    if ((entry.Gate.Scope & (RemoteControlScope.Mouse | RemoteControlScope.Keyboard)) == 0)
                        state = state with { Buttons = (ushort)(state.Buttons & ~UnsolicitedBlockedButtons) };
                    if (entry.Pad is null && !state.IsNeutral) TryCreatePad(entry);
                    entry.Pad?.Submit(state);
                    break;
                }
                case RemoteInputKind.MouseMove:
                    // Fora da área transmitida o mouse não anda: sem área agora, o movimento é descartado.
                    if (area is not null)
                    {
                        if (area() is not { } where || where.Map(e.X, e.Y) is not { } point) break;
                        entry.PointerX = point.X;
                        entry.PointerY = point.Y;
                        entry.HasPointer = true;
                        Interlocked.Increment(ref _pointerVersion);
                    }
                    else
                    {
                        entry.PointerX = e.X;
                        entry.PointerY = e.Y;
                        entry.HasPointer = true;
                        Interlocked.Increment(ref _pointerVersion);
                    }
                    // Só quem está segurando um botão (arrastando) leva o ponteiro real junto; os outros só mexem a própria seta.
                    if (_holder == entry.Id)
                    {
                        _lastParked = (entry.PointerX, entry.PointerY);
                        Inject(RemoteInputEvent.Move(entry.PointerX, entry.PointerY) with { VirtualDesk = true });
                    }
                    break;
                case RemoteInputKind.MouseButton:
                    if (e.Down)
                    {
                        // Sem seta ainda, sem área transmitida (janela minimizada) ou com outra pessoa segurando um botão: o clique não vale.
                        if (!entry.HasPointer || (area is not null && (area() is not { } now || now.Allowed.IsEmpty))) break;
                        if (_holder is { } other && other != entry.Id && !TakeStaleHold(other)) break;
                        if (_holder is null)
                        {
                            MoveRealCursorTo(entry);
                            _holdStartedMs = _now;
                        }
                        _holder = entry.Id;
                        Inject(e);
                        _heldButtons |= 1 << e.Button;
                        Interlocked.Increment(ref _pointerVersion);
                    }
                    else
                    {
                        // Soltar um botão sempre vale (só de quem segurou, e só o que foi pressionado aqui). A conta é feita aqui, não
                        // na porta de entrada: ao cortar alguém que segurava dois botões, a porta já zerou tudo antes do primeiro
                        // "soltar", e o segundo botão ficaria preso.
                        var bit = 1 << e.Button;
                        if (_holder != entry.Id || (_heldButtons & bit) == 0) break;
                        Inject(e);
                        _heldButtons &= ~bit;
                        if (_heldButtons == 0)
                        {
                            EndHold();
                            Interlocked.Increment(ref _pointerVersion);
                        }
                    }
                    break;
                case RemoteInputKind.Wheel:
                    if (!entry.HasPointer || (area is not null && (area() is not { } live || live.Allowed.IsEmpty))) break;
                    if (_holder is { } busy && busy != entry.Id) break;
                    if (_holder is null)
                    {
                        MoveRealCursorTo(entry);
                        Inject(e);
                        EndHold();
                    }
                    else Inject(e);
                    break;
                default:
                    injector.Inject(e);
                    break;
            }
        }
        catch (Exception exception) { Log.Warn($"Controle remoto: {exception.Message}"); }
    }

    public void Dispose()
    {
        RevokeAll();
        pads.Dispose();
    }

    private sealed class Entry(string name, RemoteInputGate gate, uint color)
    {
        public Guid Id { get; set; }
        public string Name { get; } = name;
        public RemoteInputGate Gate { get; } = gate;
        public uint Color { get; } = color;
        public IVirtualPad? Pad { get; set; }
        public long? ExpiresAtMs { get; set; }
        /// <summary>O controle de jogo foi ligado à parte (<see cref="SetGamepad"/>): cortar mouse e teclado não o leva.</summary>
        public bool GamepadOnItsOwn { get; set; }
        public long NextPadTry { get; set; }
        public long LastInputMs { get; set; }
        public bool HasPointer { get; set; }
        public ushort PointerX { get; set; }
        public ushort PointerY { get; set; }
    }
}
