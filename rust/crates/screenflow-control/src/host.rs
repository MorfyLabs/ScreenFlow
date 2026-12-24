//! O lado de quem transmite do controle remoto (1.6.0, `RemoteControlHost.cs`): guarda quem está liberado e para quê,
//! passa a entrada pela [`RemoteInputGate`] e só então executa no Windows. Nada é liberado por padrão e nada vem de quem
//! assiste: só [`RemoteControlHost::grant`] e [`RemoteControlHost::set_gamepad`], chamados pelo host, ligam.
//! [`RemoteControlHost::revoke`] e [`RemoteControlHost::revoke_all`] (tecla de pânico) cortam na hora e soltam tudo.
//!
//! (Segurança) Mouse, teclado e controle de jogo são aprovados um a um. Uma liberação pode ter prazo, conferido em
//! [`RemoteControlHost::tick`] e a cada pacote. O mouse não usa o ponteiro de quem transmite: cada pessoa tem uma seta
//! ([`RemoteControlHost::pointers`]); o ponteiro real só vai até a seta durante um clique ou uma rolagem e volta para
//! onde estava. Só uma pessoa segura um botão por vez. A área ([`RemoteInputArea`]) diz onde o mouse pode andar; sem
//! ela agora (janela minimizada, câmera, festa), o movimento é descartado. Sem função de área (só nos testes), a
//! posição passa como veio.

use crate::area::RemoteInputArea;
use crate::event::{GamepadState, RemoteInputEvent, RemoteInputKind};
use crate::gate::{RemoteControlScope, RemoteInputGate};
use crate::palette;
use screenflow_room::log;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Instant;
use uuid::Uuid;
use crate::clipboard::{Assembler, Clip};

/// Executa no Windows os eventos que a porta deixou passar.
pub trait InputInjector: Send + Sync {
    fn inject(&self, e: &RemoteInputEvent) -> Result<(), String>;

    /// (1.7.5) Onde está o ponteiro real do PC, na escala do movimento com `virtual_desk` (0 a 65535 sobre a área de
    /// trabalho inteira). `None` quando não dá para saber (nos testes): aí o ponteiro não volta.
    fn cursor_position(&self) -> Result<Option<(u16, u16)>, String> {
        Ok(None)
    }

    /// (2.1.1) Sabe clicar sem levar o ponteiro real: cada pessoa fica com um mouse só dela.
    fn separate_mice(&self) -> bool {
        false
    }

    /// (2.1.1) O mouse à parte de `pointer`, em `at` (a mesma escala de [`Self::cursor_position`]). Só é chamado com
    /// [`Self::separate_mice`] verdadeiro.
    fn virtual_mouse(&self, _pointer: Uuid, _at: (u16, u16), _action: VirtualMouse) -> Result<(), String> {
        Ok(())
    }

    /// (2.1.2) O teclado à parte de `pointer`: as teclas vão para a janela em que ele clicou por último. Só é chamado com
    /// [`Self::separate_mice`] verdadeiro.
    fn virtual_key(&self, _pointer: Uuid, e: &RemoteInputEvent) -> Result<(), String> {
        self.inject(e)
    }

    /// (2.1.2) Põe na área de transferência o que `pointer` copiou no PC dele e cola onde ele está.
    fn paste(&self, _pointer: Uuid, _clip: Clip) -> Result<(), String> {
        Ok(())
    }
}

/// O que o mouse à parte de uma pessoa faz. Botões como no [`RemoteInputEvent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualMouse {
    /// Andou com algum botão apertado (arrastar).
    Move,
    Button { button: u8, down: bool },
    Wheel { delta: i16, horizontal: bool },
}

/// Um controle virtual de Xbox 360 no PC do host. Sai do Windows quando é solto (`Drop`).
pub trait VirtualPad: Send {
    fn submit(&mut self, state: GamepadState) -> Result<(), String>;

    /// (2.0.3) Avisa a vibração que o jogo pedir (motor pesado e motor leve), de outra thread, nunca de dentro do
    /// [`Self::submit`].
    fn on_rumble(&mut self, _rumble: RumbleSink) {}
}

/// Recebe a vibração de um controle virtual.
pub type RumbleSink = Box<dyn FnMut(u8, u8) + Send>;
/// Para onde vai a vibração: de quem é o controle, motor pesado e motor leve.
pub type RumbleListener = Arc<dyn Fn(Uuid, u8, u8) + Send + Sync>;

/// Cria controles virtuais (precisa do ViGEmBus instalado).
pub trait VirtualPadFactory: Send + Sync {
    /// O driver está instalado e responde.
    fn driver_available(&self) -> bool;

    /// Cria um controle novo (o jogo o vê chegar). `None` se o driver não responde ou o limite foi atingido.
    fn create(&self) -> Option<Box<dyn VirtualPad>>;
}

/// Os cargos do servidor: se esta pessoa pode pedir controle remoto (`SpacePermission.RequestRemoteControl`). Ter a
/// permissão nunca liga nada: quem libera é sempre quem transmite.
pub trait RemoteControlAuthority: Send + Sync {
    /// `member`: o id da pessoa no servidor (`None` quando a transmissão não é só para membros).
    fn may_request_remote_control(&self, member: Option<Uuid>) -> bool;
}

/// Fora de transmissões só para membros: qualquer um pode pedir.
pub struct HostOnlyAuthority;

impl RemoteControlAuthority for HostOnlyAuthority {
    fn may_request_remote_control(&self, _member: Option<Uuid>) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GrantOutcome {
    Granted,
    /// Liberou o mouse e o teclado, mas o controle virtual não: falta o driver de gamepad virtual.
    GrantedWithoutGamepad,
    /// A permissão "liberar controle remoto" (cargos do servidor) não deixa.
    NotAllowed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlGrantInfo {
    pub viewer_id: Uuid,
    pub name: String,
    pub scope: RemoteControlScope,
}

/// (1.7.5) A seta de uma pessoa que controla o mouse: cor própria e o nome, desenhada por cima da tela. X e Y na área
/// de trabalho inteira (0 a 65535).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemotePointer {
    pub viewer_id: Uuid,
    pub name: String,
    pub color: u32,
    pub x: u16,
    pub y: u16,
    pub holding: bool,
}

/// (Segurança, 1.7.5) Quantos controles virtuais podem existir juntos para quem só tem o controle de jogo.
pub const MAX_VIRTUAL_PADS: usize = 4;
/// (Segurança) Espera mínima entre criar um controle virtual e outro.
pub const PAD_CREATE_SPACING_MS: i64 = 1_000;
/// (Segurança) Quem segura um botão sem mandar nada há este tempo perde a vez quando outra pessoa clica.
pub const STALE_HOLD_MS: i64 = 10_000;
/// (1.7.6) Ninguém fica com o ponteiro real de quem transmite por mais que isto.
pub const MAX_HOLD_MS: i64 = 30_000;
/// (1.7.6) Quanto o ponteiro real pode ter andado desde que a seta o levou até lá e ainda ser devolvido.
pub const PARKED_TOLERANCE_UNITS: i32 = 160;
/// (Segurança) Botões que só valem com mouse ou teclado também liberados: o botão Xbox (Guide) e o 0x0800.
pub const UNSOLICITED_BLOCKED_BUTTONS: u16 = 0x0400 | 0x0800;

pub type AreaSource = Box<dyn Fn() -> Option<RemoteInputArea> + Send + Sync>;
type Listener = Arc<dyn Fn() + Send + Sync>;

struct Entry {
    id: Uuid,
    name: String,
    gate: RemoteInputGate,
    color: u32,
    pad: Option<Box<dyn VirtualPad>>,
    expires_at_ms: Option<i64>,
    /// O controle de jogo foi ligado à parte: cortar mouse e teclado não o leva.
    gamepad_on_its_own: bool,
    next_pad_try: i64,
    last_input_ms: i64,
    has_pointer: bool,
    /// (2.0.3) Está no modo de jogo: mexe o ponteiro real a partir de onde ele está; cliques não o levam a lugar nenhum.
    relative: bool,
    pointer_x: u16,
    pointer_y: u16,
    /// (2.1.1) Os botões apertados no mouse à parte dela (um bit por botão). Não disputa com os das outras pessoas.
    virtual_held: u32,
    /// (2.1.2) O colar que está chegando.
    paste: Assembler,
}

impl Entry {
    fn new(id: Uuid, name: &str, scope: RemoteControlScope, color: u32) -> Self {
        Entry {
            id,
            name: name.to_string(),
            gate: RemoteInputGate::new(scope),
            color,
            pad: None,
            expires_at_ms: None,
            gamepad_on_its_own: false,
            next_pad_try: 0,
            last_input_ms: 0,
            has_pointer: false,
            relative: false,
            pointer_x: 0,
            pointer_y: 0,
            virtual_held: 0,
            paste: Assembler::default(),
        }
    }

    fn info(&self) -> ControlGrantInfo {
        ControlGrantInfo { viewer_id: self.id, name: self.name.clone(), scope: self.gate.scope() }
    }
}

/// Um dicionário na ordem do `Dictionary` do .NET: os lugares vagos são reaproveitados, o último vago primeiro. A
/// ordem importa para soltar as teclas e cortar as liberações vencidas na mesma ordem da versão em C#. O valor fica
/// fora do lugar (`None`) enquanto a entrada é executada.
struct Slots {
    items: Vec<Option<(Uuid, Option<Entry>)>>,
    free: Vec<usize>,
}

impl Slots {
    fn index(&self, id: Uuid) -> Option<usize> {
        self.items.iter().position(|s| s.as_ref().is_some_and(|(k, _)| *k == id))
    }

    fn get_mut(&mut self, id: Uuid) -> Option<&mut Entry> {
        let i = self.index(id)?;
        self.items[i].as_mut().and_then(|(_, e)| e.as_mut())
    }

    fn contains(&self, id: Uuid) -> bool {
        self.index(id).is_some()
    }

    fn insert(&mut self, id: Uuid, entry: Entry) {
        match self.index(id) {
            Some(i) => self.items[i] = Some((id, Some(entry))),
            None => match self.free.pop() {
                Some(i) => self.items[i] = Some((id, Some(entry))),
                None => self.items.push(Some((id, Some(entry)))),
            },
        }
    }

    fn remove(&mut self, id: Uuid) -> Option<Entry> {
        let i = self.index(id)?;
        let (_, entry) = self.items[i].take()?;
        self.free.push(i);
        entry
    }

    fn take(&mut self, id: Uuid) -> Option<Entry> {
        let i = self.index(id)?;
        self.items[i].as_mut().and_then(|(_, e)| e.take())
    }

    fn put_back(&mut self, entry: Entry) {
        if let Some(i) = self.index(entry.id)
            && let Some((_, slot)) = self.items[i].as_mut()
        {
            *slot = Some(entry);
        }
    }

    fn values(&self) -> impl Iterator<Item = &Entry> {
        self.items.iter().filter_map(|s| s.as_ref().and_then(|(_, e)| e.as_ref()))
    }

    fn ids(&self) -> Vec<Uuid> {
        self.items.iter().filter_map(|s| s.as_ref().map(|(k, _)| *k)).collect()
    }

    fn clear(&mut self) -> Vec<Entry> {
        self.free.clear();
        self.items.drain(..).filter_map(|s| s.and_then(|(_, e)| e)).collect()
    }
}

struct State {
    entries: Slots,
    holder: Option<Uuid>,
    host_cursor: Option<(u16, u16)>,
    last_parked: Option<(u16, u16)>,
    hold_started_ms: i64,
    now: i64,
    held_buttons: u32,
    next_pad_create: i64,
}

/// O que as contas do estado usam de fora dele.
struct Ctx<'a> {
    injector: &'a dyn InputInjector,
    pads: &'a dyn VirtualPadFactory,
    area: Option<&'a AreaSource>,
    version: &'a AtomicI64,
    clock: &'a (dyn Fn() -> i64 + Send + Sync),
    rumble: &'a Arc<Mutex<Option<RumbleListener>>>,
    /// Cada pessoa com o seu mouse, sem o ponteiro real.
    separate: bool,
}

impl Ctx<'_> {
    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    fn inject(&self, e: &RemoteInputEvent) {
        if let Err(message) = self.injector.inject(e) {
            log::warn(&format!("Controle remoto: {message}"));
        }
    }

    fn virtual_mouse(&self, entry: &Entry, action: VirtualMouse) {
        if let Err(message) = self.injector.virtual_mouse(entry.id, (entry.pointer_x, entry.pointer_y), action) {
            log::warn(&format!("Controle remoto: {message}"));
        }
    }

    /// Sem área transmitida agora (ou vazia): clique e rolagem não valem.
    fn no_area_now(&self) -> bool {
        match self.area {
            None => false,
            Some(area) => area().is_none_or(|a| a.allowed().is_empty()),
        }
    }
}

fn drop_pad(entry: &mut Entry) {
    if let Some(mut pad) = entry.pad.take()
        && let Err(message) = pad.submit(GamepadState::NEUTRAL)
    {
        log::warn(&format!("Controle remoto: {message}"));
    }
}

impl State {
    /// Solta tudo que a pessoa tinha pressionado.
    fn release(&mut self, ctx: &Ctx, entry: &mut Entry) {
        for e in entry.gate.release_all() {
            self.execute(ctx, entry, &e);
        }
        Self::release_virtual(ctx, entry);
    }

    /// Termina a posse do mouse: solta os botões e devolve o ponteiro real ao lugar de antes.
    fn end_hold(&mut self, ctx: &Ctx) {
        // (Segurança) Nenhum botão fica preso no PC de quem transmite.
        for b in 0..32u8 {
            if self.held_buttons == 0 {
                break;
            }
            if self.held_buttons & (1 << b) != 0 {
                ctx.inject(&RemoteInputEvent::mouse_button(b, false));
            }
        }
        self.held_buttons = 0;
        self.holder = None;
        if let Some((x, y)) = self.host_cursor
            && self.should_give_cursor_back(ctx)
        {
            ctx.inject(&RemoteInputEvent::desk_move(x, y));
        }
        self.host_cursor = None;
        self.last_parked = None;
    }

    /// (1.7.6) O ponteiro real só volta se ainda estiver onde a seta o deixou.
    fn should_give_cursor_back(&self, ctx: &Ctx) -> bool {
        let Some(parked) = self.last_parked else { return true };
        match ctx.injector.cursor_position() {
            Err(message) => {
                log::warn(&format!("Controle remoto: {message}"));
                true
            }
            Ok(None) => true,
            Ok(Some(at)) => {
                (at.0 as i32 - parked.0 as i32).abs() <= PARKED_TOLERANCE_UNITS && (at.1 as i32 - parked.1 as i32).abs() <= PARKED_TOLERANCE_UNITS
            }
        }
    }

    /// Cria o controle virtual desta pessoa, dentro dos limites.
    fn try_create_pad(&mut self, ctx: &Ctx, entry: &mut Entry) {
        let now = (ctx.clock)();
        if now < entry.next_pad_try || now < self.next_pad_create {
            return;
        }
        let granted = entry.gate.scope().any(RemoteControlScope::POINTER_OR_KEYS);
        if !granted && self.entries.values().filter(|x| x.pad.is_some()).count() >= MAX_VIRTUAL_PADS {
            entry.next_pad_try = now + 5_000;
            return;
        }
        self.next_pad_create = now + PAD_CREATE_SPACING_MS;
        entry.pad = ctx.pads.create();
        if let Some(pad) = entry.pad.as_mut() {
            let (id, listener) = (entry.id, ctx.rumble.clone());
            let mut last = (0, 0);
            pad.on_rumble(Box::new(move |large, small| {
                if (large, small) != last {
                    last = (large, small);
                    let to = listener.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                    if let Some(to) = to {
                        to(id, large, small);
                    }
                }
            }));
        }
        if entry.pad.is_none() {
            entry.next_pad_try = now + 5_000;
        }
    }

    /// Quem segura um botão não manda nada há [`STALE_HOLD_MS`]: os botões dele são soltos e a vez fica livre.
    fn take_stale_hold(&mut self, ctx: &Ctx, holder: Uuid) -> bool {
        let now = self.now;
        let Some(held) = self.entries.get_mut(holder) else {
            self.end_hold(ctx);
            return true;
        };
        if now.wrapping_sub(held.last_input_ms) < STALE_HOLD_MS {
            return false;
        }
        log::warn(&format!("Controle remoto: {} segurava um botão sem mandar nada há {} s; o botão foi solto.", held.name, STALE_HOLD_MS / 1000));
        held.gate.release_buttons();
        self.end_hold(ctx);
        true
    }

    /// O ponteiro real vai até a seta desta pessoa (guardando onde ele estava, uma vez só por posse).
    fn move_real_cursor_to(&mut self, ctx: &Ctx, entry: &Entry) -> Result<(), String> {
        if self.host_cursor.is_none()
            && let Some(at) = ctx.injector.cursor_position()?
        {
            self.host_cursor = Some(at);
        }
        self.last_parked = Some((entry.pointer_x, entry.pointer_y));
        ctx.inject(&RemoteInputEvent::desk_move(entry.pointer_x, entry.pointer_y));
        Ok(())
    }

    /// Os cantos de onde o ponteiro pode andar (nada: a área de trabalho inteira).
    fn bounds(ctx: &Ctx) -> Option<((u16, u16), (u16, u16))> {
        let area = ctx.area?()?;
        Some((area.map(0, 0)?, area.map(u16::MAX, u16::MAX)?))
    }

    /// O ponto mais perto de `at` dentro da área transmitida. A folga (uns dois pixels) é do arredondamento.
    fn clamped(ctx: &Ctx, at: (u16, u16)) -> (u16, u16) {
        const SLACK: u16 = 64;
        let Some((from, to)) = Self::bounds(ctx) else { return at };
        let clamp = |v: u16, low: u16, high: u16| if v < low.saturating_sub(SLACK) { low } else if v > high.saturating_add(SLACK) { high } else { v };
        (clamp(at.0, from.0, to.0), clamp(at.1, from.1, to.1))
    }

    fn cursor_inside(&self, ctx: &Ctx) -> Result<bool, String> {
        Ok(ctx.injector.cursor_position()?.is_none_or(|at| Self::clamped(ctx, at) == at))
    }

    /// (2.0.3) O movimento relativo não passa por [`RemoteInputArea::map`]: se levou o ponteiro para fora do que é
    /// transmitido, volta para a beirada.
    fn keep_inside(&self, ctx: &Ctx) -> Result<(), String> {
        if let Some(at) = ctx.injector.cursor_position()? {
            let back = Self::clamped(ctx, at);
            if back != at {
                ctx.inject(&RemoteInputEvent::desk_move(back.0, back.1));
            }
        }
        Ok(())
    }

    fn execute(&mut self, ctx: &Ctx, entry: &mut Entry, e: &RemoteInputEvent) {
        if let Err(message) = self.execute_core(ctx, entry, e) {
            log::warn(&format!("Controle remoto: {message}"));
        }
    }

    /// O mouse à parte: nada aqui mexe no ponteiro real nem tira a vez de ninguém.
    fn execute_separate(&mut self, ctx: &Ctx, entry: &mut Entry, e: &RemoteInputEvent) -> bool {
        // No modo de jogo (movimento relativo) não há como separar: os jogos só leem o mouse de verdade.
        if entry.relative && e.kind != RemoteInputKind::MouseMove {
            return false;
        }
        match e.kind {
            RemoteInputKind::MouseMove => {
                let point = match ctx.area {
                    Some(area) => match area().and_then(|a| a.map(e.x, e.y)) {
                        Some(point) => point,
                        None => return true,
                    },
                    None => (e.x, e.y),
                };
                (entry.pointer_x, entry.pointer_y) = point;
                entry.has_pointer = true;
                entry.relative = false;
                ctx.bump();
                if entry.virtual_held != 0 {
                    ctx.virtual_mouse(entry, VirtualMouse::Move);
                }
            }
            RemoteInputKind::MouseButton => {
                let bit = 1u32 << (e.button & 31);
                if e.down {
                    if !entry.has_pointer || ctx.no_area_now() {
                        return true;
                    }
                    entry.virtual_held |= bit;
                } else {
                    // Apertado antes de ligar os mouses separados: segue pelo caminho do ponteiro real.
                    if entry.virtual_held & bit == 0 {
                        return false;
                    }
                    entry.virtual_held &= !bit;
                }
                ctx.virtual_mouse(entry, VirtualMouse::Button { button: e.button, down: e.down });
                ctx.bump();
            }
            RemoteInputKind::Wheel => {
                if entry.has_pointer && !ctx.no_area_now() {
                    ctx.virtual_mouse(entry, VirtualMouse::Wheel { delta: e.delta, horizontal: e.horizontal });
                }
            }
            RemoteInputKind::Key => {
                if let Err(message) = ctx.injector.virtual_key(entry.id, e) {
                    log::warn(&format!("Controle remoto: {message}"));
                }
            }
            _ => return false,
        }
        true
    }

    /// Solta os botões apertados no mouse à parte desta pessoa.
    fn release_virtual(ctx: &Ctx, entry: &mut Entry) {
        for button in 0..32u8 {
            if entry.virtual_held & (1 << button) != 0 {
                entry.virtual_held &= !(1 << button);
                ctx.virtual_mouse(entry, VirtualMouse::Button { button, down: false });
            }
        }
    }

    fn execute_core(&mut self, ctx: &Ctx, entry: &mut Entry, e: &RemoteInputEvent) -> Result<(), String> {
        if ctx.separate && self.execute_separate(ctx, entry, e) {
            return Ok(());
        }
        match e.kind {
            RemoteInputKind::Gamepad => {
                let mut state = e.pad;
                // (Segurança) Só com o controle de jogo liberado, o botão Xbox não passa.
                if !entry.gate.scope().any(RemoteControlScope::POINTER_OR_KEYS) {
                    state.buttons &= !UNSOLICITED_BLOCKED_BUTTONS;
                }
                if entry.pad.is_none() && !state.is_neutral() {
                    self.try_create_pad(ctx, entry);
                }
                if let Some(pad) = entry.pad.as_mut() {
                    pad.submit(state)?;
                }
            }
            RemoteInputKind::MouseMove => {
                // Fora da área transmitida o mouse não anda: sem área agora, o movimento é descartado.
                let point = match ctx.area {
                    Some(area) => match area().and_then(|a| a.map(e.x, e.y)) {
                        Some(point) => point,
                        None => return Ok(()),
                    },
                    None => (e.x, e.y),
                };
                (entry.pointer_x, entry.pointer_y) = point;
                entry.has_pointer = true;
                entry.relative = false;
                ctx.bump();
                // Só quem está segurando um botão (arrastando) leva o ponteiro real junto.
                if self.holder == Some(entry.id) {
                    self.last_parked = Some(point);
                    ctx.inject(&RemoteInputEvent::desk_move(point.0, point.1));
                }
            }
            RemoteInputKind::MouseDelta => {
                Self::release_virtual(ctx, entry);
                if ctx.no_area_now() || self.holder.is_some_and(|busy| busy != entry.id && !self.take_stale_hold(ctx, busy)) {
                    return Ok(());
                }
                if !entry.relative {
                    entry.relative = true;
                    // Quem estava arrastando passa a girar a câmera: o ponteiro não volta para onde estava antes.
                    self.host_cursor = None;
                    self.last_parked = None;
                }
                ctx.inject(e);
                self.keep_inside(ctx)?;
            }
            RemoteInputKind::MouseButton => {
                let bit = 1u32 << (e.button & 31);
                if e.down {
                    // Sem seta ainda, sem área transmitida ou com outra pessoa segurando um botão: o clique não vale.
                    if !(entry.has_pointer || entry.relative) || ctx.no_area_now() || (entry.relative && !self.cursor_inside(ctx)?) {
                        return Ok(());
                    }
                    if let Some(other) = self.holder
                        && other != entry.id
                        && !self.take_stale_hold(ctx, other)
                    {
                        return Ok(());
                    }
                    if self.holder.is_none() {
                        if !entry.relative {
                            self.move_real_cursor_to(ctx, entry)?;
                        }
                        self.hold_started_ms = self.now;
                    }
                    self.holder = Some(entry.id);
                    ctx.inject(e);
                    self.held_buttons |= bit;
                    ctx.bump();
                } else {
                    // Soltar sempre vale (só de quem segurou, e só o que foi pressionado aqui).
                    if self.holder != Some(entry.id) || self.held_buttons & bit == 0 {
                        return Ok(());
                    }
                    ctx.inject(e);
                    self.held_buttons &= !bit;
                    if self.held_buttons == 0 {
                        self.end_hold(ctx);
                        ctx.bump();
                    }
                }
            }
            RemoteInputKind::Wheel => {
                if !(entry.has_pointer || entry.relative) || ctx.no_area_now() {
                    return Ok(());
                }
                if self.holder.is_some_and(|busy| busy != entry.id) {
                    return Ok(());
                }
                if entry.relative {
                    if self.cursor_inside(ctx)? {
                        ctx.inject(e);
                    }
                } else if self.holder.is_none() {
                    self.move_real_cursor_to(ctx, entry)?;
                    ctx.inject(e);
                    self.end_hold(ctx);
                } else {
                    ctx.inject(e);
                }
            }
            _ => ctx.injector.inject(e)?,
        }
        Ok(())
    }
}

fn monotonic_ms() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    // Como o `Environment.TickCount64`: começa longe do zero, então "agora" nunca fica antes de um prazo zerado.
    START.get_or_init(Instant::now).elapsed().as_millis() as i64 + 1_000_000
}

pub struct RemoteControlHost {
    injector: Box<dyn InputInjector>,
    pads: Box<dyn VirtualPadFactory>,
    authority: Box<dyn RemoteControlAuthority>,
    area: Option<AreaSource>,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
    pick: Mutex<Box<dyn FnMut(usize) -> usize + Send>>,
    state: Mutex<State>,
    pointer_version: AtomicI64,
    separate_mice: AtomicBool,
    changed: Mutex<Option<Listener>>,
    rumble: Arc<Mutex<Option<RumbleListener>>>,
}

impl RemoteControlHost {
    pub fn new(
        injector: Box<dyn InputInjector>,
        pads: Box<dyn VirtualPadFactory>,
        authority: Option<Box<dyn RemoteControlAuthority>>,
        area: Option<AreaSource>,
    ) -> Self {
        RemoteControlHost {
            injector,
            pads,
            authority: authority.unwrap_or_else(|| Box::new(HostOnlyAuthority)),
            area,
            clock: Box::new(monotonic_ms),
            pick: Mutex::new(Box::new(palette::random_below)),
            state: Mutex::new(State {
                entries: Slots { items: Vec::new(), free: Vec::new() },
                holder: None,
                host_cursor: None,
                last_parked: None,
                hold_started_ms: 0,
                now: 0,
                held_buttons: 0,
                next_pad_create: 0,
            }),
            pointer_version: AtomicI64::new(0),
            separate_mice: AtomicBool::new(true),
            changed: Mutex::new(None),
            rumble: Arc::default(),
        }
    }

    /// Troca o relógio da criação de controles virtuais (milissegundos que só crescem; os testes passam o deles).
    pub fn with_clock(mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Troca o sorteio das cores das setas (os testes passam um com semente).
    pub fn with_color_picker(self, pick: impl FnMut(usize) -> usize + Send + 'static) -> Self {
        *self.pick.lock().unwrap_or_else(|e| e.into_inner()) = Box::new(pick);
        self
    }

    /// Mudou quem está liberado. Chamado fora da thread da interface (e fora da trava do host).
    pub fn on_changed(&self, listener: impl Fn() + Send + Sync + 'static) {
        *self.changed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(listener));
    }

    /// (2.0.3) Quem recebe a vibração dos controles virtuais.
    pub fn on_rumble(&self, listener: impl Fn(Uuid, u8, u8) + Send + Sync + 'static) {
        *self.rumble.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(listener));
    }

    fn notify(&self) {
        let listener = self.changed.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(listener) = listener {
            listener();
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx { injector: &*self.injector, pads: &*self.pads, area: self.area.as_ref(), version: &self.pointer_version, clock: &*self.clock, rumble: &self.rumble, separate: self.separate_mice.load(Ordering::SeqCst) && self.injector.separate_mice() }
    }

    /// (2.1.1) Cada pessoa com o seu mouse (o padrão, quando o injetor sabe) ou o jeito antigo, pelo ponteiro real.
    pub fn set_separate_mice(&self, on: bool) {
        if self.separate_mice.load(Ordering::SeqCst) == on {
            return;
        }
        let ctx = self.ctx();
        let mut state = self.lock();
        // Antes de trocar, ninguém fica com botão apertado, nem de um jeito nem do outro.
        for id in state.entries.ids() {
            if let Some(mut entry) = state.entries.take(id) {
                entry.gate.release_buttons();
                State::release_virtual(&ctx, &mut entry);
                state.entries.put_back(entry);
            }
        }
        state.end_hold(&ctx);
        self.separate_mice.store(on, Ordering::SeqCst);
        ctx.bump();
    }

    pub fn gamepad_driver_available(&self) -> bool {
        self.pads.driver_available()
    }

    /// Quem está controlando o mouse ou o teclado.
    pub fn grants(&self) -> Vec<ControlGrantInfo> {
        self.lock().entries.values().filter(|e| e.gate.scope().any(RemoteControlScope::POINTER_OR_KEYS)).map(Entry::info).collect()
    }

    /// Todo mundo com alguma coisa liberada, inclusive quem só tem o controle de jogo.
    pub fn all_grants(&self) -> Vec<ControlGrantInfo> {
        self.lock().entries.values().filter(|e| !e.gate.scope().is_none()).map(Entry::info).collect()
    }

    /// Quando a liberação desta pessoa vence (no relógio de [`Self::tick`]), ou `None` sem prazo.
    pub fn expires_at(&self, viewer_id: Uuid) -> Option<i64> {
        self.lock().entries.get_mut(viewer_id).and_then(|e| e.expires_at_ms)
    }

    /// Muda toda vez que uma seta anda, aparece ou some.
    pub fn pointer_version(&self) -> i64 {
        self.pointer_version.load(Ordering::SeqCst)
    }

    /// As setas de quem controla o mouse agora (só quem já mexeu o mouse).
    pub fn pointers(&self) -> Vec<RemotePointer> {
        let state = self.lock();
        state
            .entries
            .values()
            .filter(|e| e.has_pointer && e.gate.scope().has(RemoteControlScope::MOUSE))
            .map(|e| RemotePointer { viewer_id: e.id, name: e.name.clone(), color: e.color, x: e.pointer_x, y: e.pointer_y, holding: state.holder == Some(e.id) || e.virtual_held != 0 })
            .collect()
    }

    /// Os cargos deixam esta pessoa pedir controle remoto (quem transmite ainda decide se libera).
    pub fn may_request(&self, member: Option<Uuid>) -> bool {
        self.authority.may_request_remote_control(member)
    }

    pub fn scope_of(&self, viewer_id: Uuid) -> RemoteControlScope {
        self.lock().entries.get_mut(viewer_id).map_or(RemoteControlScope::NONE, |e| e.gate.scope())
    }

    /// A pessoa saiu: tira tudo dela (solta o que estava pressionado) de vez, mesmo o controle de jogo.
    pub fn forget(&self, viewer_id: Uuid) {
        let ctx = self.ctx();
        let scope = {
            let mut state = self.lock();
            let Some(mut entry) = state.entries.remove(viewer_id) else { return };
            state.release(&ctx, &mut entry);
            entry.pad = None;
            if state.holder == Some(viewer_id) {
                state.end_hold(&ctx);
            }
            ctx.bump();
            entry.gate.scope()
        };
        if scope.any(RemoteControlScope::POINTER_OR_KEYS) {
            self.notify();
        }
    }

    fn pick_color(&self, state: &State) -> u32 {
        let used: HashSet<u32> = state.entries.values().map(|e| e.color).collect();
        let mut pick = self.pick.lock().unwrap_or_else(|e| e.into_inner());
        palette::pick(&used, &mut *pick)
    }

    /// Quem transmite libera (ou muda o que está liberado para) uma pessoa: vale exatamente `scope`. `scope` vazio é o
    /// mesmo que cortar tudo. `expires_at_ms`: quando vence, no relógio de [`Self::tick`].
    pub fn grant(&self, viewer_id: Uuid, name: &str, scope: RemoteControlScope, member: Option<Uuid>, expires_at_ms: Option<i64>) -> GrantOutcome {
        let scope = scope & RemoteControlScope::ALL;
        if scope.is_none() {
            self.revoke(viewer_id, true);
            return GrantOutcome::Granted;
        }
        if !self.authority.may_request_remote_control(member) {
            return GrantOutcome::NotAllowed;
        }
        let outcome = if scope.has(RemoteControlScope::GAMEPAD) && !self.pads.driver_available() {
            GrantOutcome::GrantedWithoutGamepad
        } else {
            GrantOutcome::Granted
        };
        let ctx = self.ctx();
        {
            let mut state = self.lock();
            match state.entries.take(viewer_id) {
                Some(mut existing) => {
                    // Mudou o que vale: solta o que estava pressionado antes de valer o novo.
                    state.release(&ctx, &mut existing);
                    if state.holder == Some(viewer_id) && !scope.has(RemoteControlScope::MOUSE) {
                        state.end_hold(&ctx);
                    }
                    if !scope.has(RemoteControlScope::GAMEPAD) {
                        drop_pad(&mut existing);
                        existing.gamepad_on_its_own = false;
                    }
                    if !scope.has(RemoteControlScope::MOUSE) {
                        existing.has_pointer = false;
                    }
                    existing.gate.set_scope(scope);
                    existing.expires_at_ms = expires_at_ms;
                    state.entries.put_back(existing);
                }
                None => {
                    let color = self.pick_color(&state);
                    let mut entry = Entry::new(viewer_id, name, scope, color);
                    entry.expires_at_ms = expires_at_ms;
                    state.entries.insert(viewer_id, entry);
                }
            }
            ctx.bump();
        }
        log::info(&format!("Controle remoto: {name} liberado ({}{}).", scope.name(), if expires_at_ms.is_none() { "" } else { ", com prazo" }));
        self.notify();
        outcome
    }

    /// (1.7.7) Quem transmite liga ou desliga só o controle de jogo de uma pessoa; mouse e teclado não mudam.
    pub fn set_gamepad(&self, viewer_id: Uuid, name: &str, enabled: bool, member: Option<Uuid>) -> GrantOutcome {
        if !enabled {
            let only_gamepad = {
                let mut state = self.lock();
                let Some(entry) = state.entries.get_mut(viewer_id) else { return GrantOutcome::Granted };
                let rest = entry.gate.scope() & RemoteControlScope::POINTER_OR_KEYS;
                if rest.is_none() {
                    true
                } else {
                    drop_pad(entry);
                    entry.gamepad_on_its_own = false;
                    entry.gate.set_scope(rest);
                    false
                }
            };
            if only_gamepad {
                self.revoke(viewer_id, true);
            } else {
                log::info(&format!("Controle remoto: controle de jogo de {name} desligado."));
                self.notify();
            }
            return GrantOutcome::Granted;
        }
        if !self.authority.may_request_remote_control(member) {
            return GrantOutcome::NotAllowed;
        }
        let outcome = if self.pads.driver_available() { GrantOutcome::Granted } else { GrantOutcome::GrantedWithoutGamepad };
        {
            let mut state = self.lock();
            if let Some(existing) = state.entries.get_mut(viewer_id) {
                let scope = existing.gate.scope() | RemoteControlScope::GAMEPAD;
                existing.gate.set_scope(scope);
                existing.gamepad_on_its_own = true;
            } else {
                let color = self.pick_color(&state);
                let mut entry = Entry::new(viewer_id, name, RemoteControlScope::GAMEPAD, color);
                entry.gamepad_on_its_own = true;
                state.entries.insert(viewer_id, entry);
            }
        }
        log::info(&format!("Controle remoto: controle de jogo de {name} ligado."));
        self.notify();
        outcome
    }

    /// Corta o que [`Self::grant`] liberou para uma pessoa (solta tudo). O controle de jogo ligado à parte continua; com
    /// `include_gamepad` (o botão "Cortar"), ele também sai.
    pub fn revoke(&self, viewer_id: Uuid, include_gamepad: bool) {
        let ctx = self.ctx();
        let name = {
            let mut state = self.lock();
            let Some(mut entry) = state.entries.take(viewer_id) else { return };
            state.release(&ctx, &mut entry);
            if state.holder == Some(viewer_id) {
                state.end_hold(&ctx);
            }
            ctx.bump();
            let name = entry.name.clone();
            if !include_gamepad && entry.gamepad_on_its_own && entry.gate.scope().has(RemoteControlScope::GAMEPAD) {
                let had = entry.gate.scope().any(RemoteControlScope::POINTER_OR_KEYS);
                entry.gate.set_scope(RemoteControlScope::GAMEPAD);
                entry.has_pointer = false;
                state.entries.put_back(entry);
                if !had {
                    return;
                }
            } else {
                state.entries.remove(viewer_id);
                drop(entry);
            }
            name
        };
        log::info(&format!("Controle remoto: {name} cortado{}.", if include_gamepad { " (até o controle de jogo)" } else { "" }));
        self.notify();
    }

    /// Tecla de pânico, "Cortar tudo agora", fim da transmissão: corta tudo de todo mundo, até o controle de jogo.
    /// (Segurança) Nada volta sozinho.
    pub fn revoke_all(&self) {
        let ctx = self.ctx();
        let cut = {
            let mut state = self.lock();
            let mut cut = false;
            for id in state.entries.ids() {
                if let Some(mut entry) = state.entries.take(id) {
                    state.release(&ctx, &mut entry);
                    entry.pad = None;
                    state.entries.put_back(entry);
                    cut = true;
                }
            }
            state.entries.clear();
            state.end_hold(&ctx);
            ctx.bump();
            cut
        };
        if !cut {
            return;
        }
        log::info("Controle remoto: todo o controle foi cortado (até o controle de jogo).");
        self.notify();
    }

    /// Entrada de uma pessoa (já aberta e conferida pelo canal de controle). Sem liberação, não faz nada. (Segurança) A
    /// permissão do cargo é conferida de novo a cada pacote.
    pub fn apply(&self, viewer_id: Uuid, events: &[RemoteInputEvent], now_ms: i64, member: Option<Uuid>) -> usize {
        if !self.authority.may_request_remote_control(member) {
            self.forget(viewer_id);
            return 0;
        }
        let ctx = self.ctx();
        let mut state = self.lock();
        let Some(mut entry) = state.entries.take(viewer_id) else { return 0 };
        // (Revisão 1.8.0) O prazo vale aqui também, não só no tick.
        if entry.expires_at_ms.is_some_and(|until| now_ms >= until) {
            state.entries.put_back(entry);
            return 0;
        }
        state.now = now_ms;
        entry.last_input_ms = now_ms;
        let accepted = entry.gate.filter(events, now_ms);
        for e in &accepted {
            state.execute(&ctx, &mut entry, e);
        }
        state.entries.put_back(entry);
        accepted.len()
    }

    /// (2.1.2) Um pedaço do que esta pessoa vai colar. Só com o teclado liberado.
    pub fn clipboard(&self, viewer_id: Uuid, chunk: &[u8], now_ms: i64, member: Option<Uuid>) {
        if !self.authority.may_request_remote_control(member) {
            self.forget(viewer_id);
            return;
        }
        let clip = {
            let mut state = self.lock();
            let Some(entry) = state.entries.get_mut(viewer_id) else { return };
            if !entry.gate.scope().has(RemoteControlScope::KEYBOARD) || entry.expires_at_ms.is_some_and(|until| now_ms >= until) {
                entry.paste = Assembler::default();
                return;
            }
            entry.last_input_ms = now_ms;
            entry.paste.push(chunk)
        };
        if let Some(clip) = clip
            && let Err(message) = self.injector.paste(viewer_id, clip)
        {
            log::warn(&format!("Controle remoto: {message}"));
        }
    }

    /// (1.7.6) Chamado a cada segundo: devolve o ponteiro real de quem ficou com ele sem motivo e corta, por inteiro, as
    /// liberações com prazo vencido (devolve quem foi cortado por isso).
    pub fn tick(&self, now_ms: i64) -> Vec<ControlGrantInfo> {
        let ctx = self.ctx();
        let expired: Vec<ControlGrantInfo> = {
            let mut state = self.lock();
            let expired = state.entries.values().filter(|e| e.expires_at_ms.is_some_and(|until| now_ms >= until)).map(Entry::info).collect();
            // (Segurança) Botão do mouse à parte parado há tempo demais (conexão caiu no meio do arraste): solta.
            for id in state.entries.ids() {
                if let Some(mut entry) = state.entries.take(id) {
                    if entry.virtual_held != 0 && now_ms.wrapping_sub(entry.last_input_ms) >= STALE_HOLD_MS {
                        entry.gate.release_buttons();
                        State::release_virtual(&ctx, &mut entry);
                        ctx.bump();
                    }
                    state.entries.put_back(entry);
                }
            }
            if let Some(holder) = state.holder {
                state.now = now_ms;
                let changed = if !state.entries.contains(holder) {
                    state.end_hold(&ctx);
                    true
                } else if now_ms.wrapping_sub(state.hold_started_ms) >= MAX_HOLD_MS {
                    if let Some(held) = state.entries.get_mut(holder) {
                        log::warn(&format!("Controle remoto: {} segurava um botão há {} s; o botão foi solto.", held.name, MAX_HOLD_MS / 1000));
                        held.gate.release_buttons();
                    }
                    state.end_hold(&ctx);
                    true
                } else {
                    state.take_stale_hold(&ctx, holder)
                };
                if changed {
                    ctx.bump();
                }
            }
            expired
        };
        for grant in &expired {
            log::info(&format!("Controle remoto: o prazo da liberação de {} acabou.", grant.name));
            self.revoke(grant.viewer_id, true);
        }
        expired
    }
}

impl Drop for RemoteControlHost {
    fn drop(&mut self) {
        self.revoke_all();
    }
}
