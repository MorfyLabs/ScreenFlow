//! A chamada no centro da janela (`CallView.xaml`): um quadro para cada transmissão e para cada pessoa na voz, os botões
//! da chamada embaixo e, se aberto, o chat ao lado. O quadro de uma transmissão quem desenha é o player.

use crate::i18n::ResponseTr as _;
use crate::i18n::PainterTr as _;
use crate::channels::DockAction;
use crate::model::{Message, Model, StageSelf, StageSpot, VoiceChannel, VoiceDock, VoiceMember};
use crate::theme::Theme;
use crate::ui::avatar::{self, Avatar};
use crate::ui::fonts::{Weight, font, icon};
use crate::ui::paint::{Gradients, Look as Picture, color};
use crate::ui::widgets::{self, BoxStyle, Lines, Wrap, glyph, solid};
use egui::{Align2, Color32, Key, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};
use screenflow_media::layout::fit_cells;

const HEADER: f32 = 56.0;
const DOCK: f32 = 69.0;
const CHAT: f32 = 320.0;
const GAP: f32 = 8.0;
/// Quantas mensagens o chat ao lado mostra.
const MESSAGES: usize = 100;

/// O que é da tela da chamada.
#[derive(Clone, Debug, Default)]
pub struct CallView {
    pub chat_open: bool,
    /// O quadro grande (a chave da transmissão ou o id da pessoa); nada: todos do mesmo tamanho.
    pub focus: Option<String>,
    pub draft: String,
    /// "0:12:05", desde que você entrou.
    pub time_text: String,
    /// O canal em que o botão "Entrar" põe você.
    pub suggested: String,
    /// Você está na voz.
    pub in_voice: bool,
    /// O canal de voz em que você está, com quem está nele.
    pub channel: Option<VoiceChannel>,
    /// Você, quando o canal é o Palco.
    pub stage: Option<StageSelf>,
    /// O efeito da câmera está ligado.
    pub camera_effect: bool,
}

/// Uma transmissão na chamada.
#[derive(Clone, Debug)]
pub struct Stream {
    pub key: String,
    /// De quem é (o quadro da pessoa na voz sai, porque é este).
    pub person: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CallAction {
    Watch(String),
    /// Ver a sua própria transmissão.
    WatchSelf,
    MemberMenu(String),
    ToggleMute,
    ToggleDeafen,
    Dock(DockAction),
    Join(String),
    /// Levantar ou baixar a mão no Palco.
    Hand,
    /// Dar ou tirar a palavra de alguém.
    Floor(String),
    /// O menu dos efeitos da câmera.
    Effects,
    Send(String),
    Focus(Option<String>),
}

enum Tile<'a> {
    Stream(usize),
    Voice(&'a VoiceMember),
}

impl Tile<'_> {
    fn key<'a>(&'a self, streams: &'a [Stream]) -> &'a str {
        match self {
            Tile::Stream(index) => &streams[*index].key,
            Tile::Voice(member) => &member.id,
        }
    }
}

/// Desenha a chamada. `me` é o seu id, e `stream` desenha a transmissão daquele número na caixa.
pub fn show(
    ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, model: &mut Model, me: &str, streams: &[Stream], stream: &mut dyn FnMut(&mut Ui, usize, Rect),
) -> Vec<CallAction> {
    let mut actions = Vec::new();
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0.0, solid(theme, "ChatGlass"));
    let channel = model.call.channel.as_ref().or_else(|| model.server.voice.iter().find(|channel| channel.current)).filter(|_| model.call.in_voice);
    let stage_self = model.call.stage;
    let members: &[VoiceMember] = channel.map_or(&[], |channel| &channel.members);
    let mut tiles: Vec<Tile> = (0..streams.len()).map(Tile::Stream).collect();
    tiles.extend(members.iter().filter(|m| !streams.iter().any(|s| s.person.as_deref() == Some(&m.id))).map(Tile::Voice));

    // O topo: o canal, quem está nele, e os botões do foco e do chat.
    let header = Rect::from_min_size(full.min, vec2(full.width(), HEADER));
    let cy = header.center().y;
    ui.painter().label(pos2(header.min.x + 27.0, cy), Align2::CENTER_CENTER, glyph::VOLUME, icon(18.0), solid(theme, "Success"));
    let title = if stage_self.is_some() { "Palco" } else { channel.map_or("Chamada", |channel| channel.name.as_str()) };
    let name = widgets::text(ui, pos2(header.min.x + 46.0, cy), Align2::LEFT_CENTER, title, font(16.0, Weight::SemiBold), solid(theme, "Text"));
    let count = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
    let mut info = Vec::new();
    if stage_self.is_some() {
        let speaking = members.iter().filter(|m| m.stage == Some(StageSpot::Speaking)).count();
        info.push(if speaking == 0 { "ninguém no palco".to_owned() } else { format!("{speaking} no palco") });
        info.push(format!("{} ouvindo", members.len() - speaking));
    } else if model.call.in_voice {
        info.push(count(members.len(), "pessoa na sala", "pessoas na sala"));
    }
    if !streams.is_empty() && stage_self.is_none() {
        info.push(count(streams.len(), "transmissão", "transmissões"));
    }
    if model.call.in_voice && !model.call.time_text.is_empty() {
        info.push(format!("conectado há {}", model.call.time_text));
    }
    let chat_button = Rect::from_center_size(pos2(header.max.x - 12.0 - 19.0, cy), vec2(38.0, 38.0));
    let focus_button = chat_button.translate(vec2(-42.0, 0.0));
    widgets::text_trimmed(ui, pos2(name.max.x + 12.0, cy - 8.0), &info.join(" · "), font(12.0, Weight::Regular), solid(theme, "TextSubtle"), focus_button.min.x - name.max.x - 24.0);
    let lit = |on: bool| on.then(|| solid(theme, "AccentText"));
    if model.call.focus.as_ref().is_some_and(|key| !tiles.iter().any(|tile| tile.key(streams) == key)) {
        model.call.focus = None;
    }
    if stage_self.is_some() {
        focus_speaker(&mut model.call.focus, members, streams);
    }
    let focused = model.call.focus.is_some();
    if tiles.len() > 1 {
        let tip = if focused { "Voltar para a grade (todos do mesmo tamanho)" } else { "Focar uma transmissão (ela fica grande e os outros ao lado)" };
        if widgets::icon_button_ink(ui, theme, focus_button, "\u{E740}", 15.0, tip, lit(focused)).clicked() {
            actions.push(CallAction::Focus(if focused { None } else { tiles.first().map(|tile| tile.key(streams).to_owned()) }));
        }
    }
    let chat_open = model.call.chat_open;
    if widgets::icon_button_ink(ui, theme, chat_button, "\u{E8BD}", 15.0, "Mostrar o chat ao lado da chamada", lit(chat_open)).clicked() {
        model.call.chat_open = !chat_open;
    }
    widgets::divider(ui, theme, Rect::from_min_size(pos2(header.min.x, header.max.y - 1.0), vec2(header.width(), 1.0)));

    let body = Rect::from_min_max(pos2(full.min.x, header.max.y), full.max);
    let (stage, chat) = if chat_open && body.width() > CHAT * 1.8 { body.split_left_right_at_x(body.max.x - CHAT) } else { (body, Rect::NOTHING) };
    let dock = Rect::from_min_max(pos2(stage.min.x, stage.max.y - DOCK), stage.max);
    let pane = Rect::from_min_max(stage.min, pos2(stage.max.x, dock.min.y)).shrink(6.0);

    if tiles.is_empty() {
        empty(ui, theme, gradients, pane, &model.call.suggested, &mut actions);
    }
    let picked = model.call.focus.as_ref().and_then(|key| tiles.iter().position(|tile| tile.key(streams) == key));
    for (tile, rect) in tiles.iter().zip(places(&tiles, picked, pane)) {
        if rect.width() < 2.0 || rect.height() < 2.0 {
            continue;
        }
        match tile {
            Tile::Stream(index) => stream(ui, *index, rect),
            Tile::Voice(member) => {
                let big = picked.is_some_and(|i| tiles[i].key(streams) == member.id);
                let look = Look { me: member.id == me, big, alone: tiles.len() < 2 };
                if member.stage == Some(StageSpot::Listening) {
                    let mut quiet = ui.new_child(UiBuilder::new().id_salt(("ouvindo", &member.id)).max_rect(rect));
                    quiet.set_opacity(0.7);
                    voice_tile(&mut quiet, theme, gradients, rect, member, look, &mut actions);
                } else {
                    voice_tile(ui, theme, gradients, rect, member, look, &mut actions);
                }
            }
        }
    }
    widgets::divider(ui, theme, Rect::from_min_size(dock.min, vec2(dock.width(), 1.0)));
    if model.call.in_voice || !streams.is_empty() {
        let own = Own { muted: model.me.muted, deafened: model.me.deafened, stage: stage_self, effect: model.call.camera_effect };
        buttons(ui, theme, dock, model.voice.as_ref(), &own, &mut actions);
    }
    if chat.width() > 0.0 {
        ui.painter().rect_filled(Rect::from_min_size(chat.min, vec2(1.0, chat.height())), 0.0, solid(theme, "Divider"));
        let chat = Rect::from_min_max(pos2(chat.min.x + 1.0, chat.min.y), chat.max);
        side_chat(ui, theme, gradients, chat, model, &mut actions);
    }
    actions
}

/// No Palco quem fala vai para o quadro grande, a não ser que você tenha escolhido uma transmissão.
fn focus_speaker(focus: &mut Option<String>, members: &[VoiceMember], streams: &[Stream]) {
    if focus.as_ref().is_some_and(|key| streams.iter().any(|stream| &stream.key == key)) {
        return;
    }
    let on_stage = |m: &&VoiceMember| m.stage == Some(StageSpot::Speaking) && !streams.iter().any(|s| s.person.as_deref() == Some(&m.id));
    let Some(speaker) = members.iter().filter(on_stage).find(|m| m.speaking).or_else(|| members.iter().find(on_stage)) else { return };
    let current = focus.as_ref().and_then(|key| members.iter().find(|m| &m.id == key));
    if speaker.speaking || current.is_none_or(|m| m.muted || m.deafened) {
        *focus = Some(speaker.id.clone());
    }
}

/// Onde fica cada quadro (`PlayerPane`): o focado grande com os outros empilhados à direita, um sozinho na caixa toda, ou
/// a grade em 16:9.
fn places(tiles: &[Tile], focused: Option<usize>, area: Rect) -> Vec<Rect> {
    let (count, w, h) = (tiles.len(), area.width() as i32, area.height() as i32);
    if count == 1 {
        return vec![area];
    }
    if let Some(focused) = focused {
        let mut strip = (area.width() * 0.2).floor().clamp(130.0, 240.0);
        if area.width() < strip * 2.2 {
            strip = (area.width() / 3.0).floor();
        }
        let each = (area.height() / (count - 1) as f32).floor();
        let mut next = area.min.y;
        return (0..count)
            .map(|i| {
                if i == focused {
                    return Rect::from_min_max(area.min, pos2(area.max.x - strip - GAP / 2.0, area.max.y));
                }
                let r = Rect::from_min_size(pos2(area.max.x - strip + GAP / 2.0, next), vec2(strip - GAP / 2.0, each));
                next += each;
                if each > 32.0 { r.shrink2(vec2(0.0, GAP / 2.0)) } else { r }
            })
            .collect();
    }
    fit_cells(count as i32, w, h, GAP as i32)
        .into_iter()
        .map(|cell| Rect::from_min_size(area.min + vec2(cell.x as f32, cell.y as f32), vec2(cell.width as f32, cell.height as f32)))
        .collect()
}

fn empty(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, channel: &str, actions: &mut Vec<CallAction>) {
    let center = rect.center();
    ui.painter().label(center - vec2(0.0, 90.0), Align2::CENTER_CENTER, glyph::VOLUME, icon(34.0), solid(theme, "TextSubtle"));
    widgets::text(ui, center - vec2(0.0, 45.0), Align2::CENTER_CENTER, "Você não está numa chamada", font(18.0, Weight::SemiBold), solid(theme, "Text"));
    let text = "Entre num canal de voz para falar, mostrar a sua tela e assistir quem está ao vivo, tudo nesta tela.";
    let width = rect.width().min(420.0);
    let lines = Lines::new(ui, text, Wrap { width, font: font(14.0, Weight::Regular), fill: solid(theme, "TextMuted"), center: true, line_height: Some(21.0) });
    let height = lines.height();
    lines.paint(ui.painter(), pos2(center.x - width / 2.0, center.y - 24.0));
    if channel.is_empty() {
        return;
    }
    let label = format!("Entrar em {channel}");
    let w = widgets::button_width(ui, &label, 14.0, 22.0).min(rect.width() - 20.0);
    let button = Rect::from_center_size(pos2(center.x, center.y - 24.0 + height + 38.0), vec2(w, 42.0));
    if widgets::primary_button(ui, theme, gradients, button, &label, 14.0).clicked() {
        actions.push(CallAction::Join(channel.to_owned()));
    }
}

struct Look {
    me: bool,
    big: bool,
    alone: bool,
}

/// A prévia da transmissão no fundo do quadro. Enquanto a nova abre, fica a anterior. `false`: não tem.
fn live_picture(ui: &Ui, gradients: &mut Gradients, rect: Rect, member: &VoiceMember) -> bool {
    let Some(preview) = member.preview.as_ref().filter(|_| member.live) else { return false };
    let last = ui.scope_id().with(("prévia", &member.id));
    let mut look = gradients.picture(preview);
    if matches!(look, Picture::Ready(..)) {
        ui.data_mut(|data| data.insert_temp(last, preview.clone()));
    } else if let Some(before) = ui.data(|data| data.get_temp::<String>(last)) {
        look = gradients.known_picture(&before);
    }
    let Picture::Ready(texture, size) = look else { return false };
    let inner = rect.shrink(2.0);
    Gradients::cover(ui.painter(), texture, size, inner, 10.0);
    // Um véu, para o nome e o botão aparecerem em cima de qualquer imagem.
    ui.painter().rect_filled(inner, 10.0, Color32::from_black_alpha(0x4C));
    true
}

fn voice_tile(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, member: &VoiceMember, look: Look, actions: &mut Vec<CallAction>) {
    let response = ui.interact(rect, ui.scope_id().with(("quadro", &member.id)), Sense::click());
    let border = if member.speaking { "Success" } else { "Border" };
    ui.painter().rect(rect, 12.0, solid(theme, "Surface"), Stroke::new(2.0, solid(theme, border)), StrokeKind::Inside);
    if !live_picture(ui, gradients, rect, member) {
        let size = (rect.height() * 0.4).clamp(32.0, if look.big { 140.0 } else { 84.0 });
        let face = Rect::from_center_size(rect.center(), vec2(size, size));
        let photo = gradients.photo(&member.id);
        avatar::paint(ui.painter(), gradients, face, &Avatar { name: &member.name, palette: member.palette, photo, font_size: size * 0.35 });
    }
    if member.live {
        let f = font(10.5, Weight::Bold);
        let tag = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(widgets::text_width(ui, "AO VIVO", f.clone()) + 14.0, 20.0));
        ui.painter().rect_filled(tag, 5.0, solid(theme, "Danger"));
        ui.painter().label(tag.center(), Align2::CENTER_CENTER, "AO VIVO", f, Color32::WHITE);
    }

    let f = font(12.5, Weight::SemiBold);
    let off = member.muted || member.deafened;
    let text_w = widgets::text_width(ui, &member.name, f.clone()).min(rect.width() - 56.0).max(0.0);
    let badge = Rect::from_min_size(pos2(rect.min.x + 10.0, rect.max.y - 34.0), vec2(text_w + 16.0 + if off { 19.0 } else { 0.0 }, 24.0));
    ui.painter().rect_filled(badge, 6.0, color(0xA0000000));
    widgets::text_trimmed(ui, badge.min + vec2(8.0, 4.0), &member.name, f, Color32::WHITE, text_w);
    if off {
        let mark = if member.deafened { glyph::HEADPHONES } else { glyph::MIC_OFF };
        ui.painter().label(pos2(badge.max.x - 14.0, badge.center().y), Align2::CENTER_CENTER, mark, icon(12.0), solid(theme, "Danger"));
    }

    if let Some(spot) = member.stage {
        let (label, ink) = match spot {
            StageSpot::Speaking => ("NO PALCO", "AccentText"),
            StageSpot::Hand => ("✋ QUER FALAR", "TextSubtle"),
            StageSpot::Listening => ("OUVINDO", "TextSubtle"),
        };
        widgets::text(ui, pos2(rect.max.x - 12.0, rect.min.y + 12.0), Align2::RIGHT_TOP, label, font(11.0, Weight::Bold), solid(theme, ink));
    }
    let mut lift = 0.0;
    if member.live || member.party {
        let label = match (look.me, member.party) {
            (true, false) => "Ver a minha tela",
            (true, true) => "",
            (false, true) => "Ouvir",
            (false, false) => "Assistir",
        };
        if !label.is_empty() {
            let compact = rect.height() < 130.0;
            let (height, padding, bottom) = if compact { (24.0, 10.0, 5.0) } else { (32.0, 16.0, 12.0) };
            let width = widgets::button_width(ui, label, 13.0, padding);
            let button = Rect::from_min_size(pos2(rect.center().x - width / 2.0, rect.max.y - bottom - height), vec2(width, height));
            if widgets::primary_button(ui, theme, gradients, button, label, 13.0).clicked() {
                actions.push(if look.me { CallAction::WatchSelf } else { CallAction::Watch(member.id.clone()) });
            }
            lift = height + 6.0;
        }
    }
    // Quem modera aceita o pedido (ou tira do palco quem recebeu a palavra) no próprio quadro.
    if let Some(granted) = member.floor.filter(|granted| *granted || member.stage == Some(StageSpot::Hand)) {
        let label = if granted { "Tirar do palco" } else { "Dar a palavra" };
        let width = widgets::button_width(ui, label, 13.0, 16.0);
        let button = Rect::from_min_size(pos2(rect.center().x - width / 2.0, rect.max.y - 12.0 - 32.0 - lift), vec2(width, 32.0));
        if widgets::primary_button(ui, theme, gradients, button, label, 13.0).clicked() {
            actions.push(CallAction::Floor(member.id.clone()));
        }
    }
    if response.clicked() && !look.alone {
        actions.push(CallAction::Focus((!look.big).then(|| member.id.clone())));
    }
    if response.secondary_clicked() && !look.me {
        actions.push(CallAction::MemberMenu(member.id.clone()));
    }
    if !member.hint.is_empty() && !look.me {
        response.hint(&member.hint);
    }
}

/// Você na chamada, para os botões.
struct Own {
    muted: bool,
    deafened: bool,
    stage: Option<StageSelf>,
    /// A câmera está com um efeito ligado.
    effect: bool,
}

/// Os botões redondos de baixo.
fn buttons(ui: &Ui, theme: &Theme, rect: Rect, dock: Option<&VoiceDock>, own: &Own, actions: &mut Vec<CallAction>) {
    struct Button {
        glyph: &'static str,
        tip: &'static str,
        fill: Option<&'static str>,
        enabled: bool,
        width: f32,
        action: CallAction,
    }
    let (muted, deafened) = (own.muted, own.deafened);
    let listener = own.stage.is_some_and(|stage| !stage.can_speak);
    let blank = VoiceDock::default();
    let voice = dock.is_some();
    let dock = dock.unwrap_or(&blank);
    let on = |lit: bool| lit.then_some("Accent");
    let button = |glyph, tip, fill, action| Button { glyph, tip, fill, enabled: true, width: 48.0, action };
    let (mic_glyph, mut mic_tip) = match (muted, deafened) {
        (_, true) => ("\u{E74F}", "Ligar o som e o microfone"),
        (true, _) => ("\u{E74F}", "Ligar o microfone"),
        _ => (glyph::MIC, "Desligar o microfone"),
    };
    if listener {
        mic_tip = "No Palco deste servidor só fala quem modera (o dono, ou quem tem um cargo que pode expulsar)";
    } else if own.stage.is_some() {
        mic_tip = if muted || deafened { "Subir ao palco (ligar o microfone)" } else { "Descer do palco (desligar o microfone)" };
    }
    let camera_tip = match (dock.screen_live, dock.camera_live) {
        (true, true) => "Tirar a câmera de junto da tela",
        (true, false) => "Mandar a câmera junto da tela",
        (false, true) => "Desligar a câmera",
        (false, false) => "Ligar a câmera",
    };
    let mut row = Vec::new();
    if voice {
        let action = if deafened { CallAction::ToggleDeafen } else { CallAction::ToggleMute };
        let off = muted || deafened;
        row.push(Button { enabled: !(listener && off), ..button(mic_glyph, mic_tip, off.then_some("Danger"), action) });
        if let Some(stage) = own.stage.filter(|stage| stage.can_ask) {
            let (label, tip) = if stage.hand {
                ("✋ Baixar a mão", "Você pediu a palavra: quem modera o Palco vê a sua mão levantada. Clique para baixar a mão.")
            } else {
                ("✋ Pedir para falar", "Levantar a mão: o dono ou quem pode expulsar neste servidor aceita e você passa a falar")
            };
            let width = (widgets::text_width(ui, label, font(13.0, Weight::Regular)) + 28.0).max(64.0);
            row.push(Button { width, ..button(label, tip, on(stage.hand), CallAction::Hand) });
        }
        row.push(button(glyph::CAMERA, camera_tip, on(dock.camera_live), CallAction::Dock(DockAction::Camera)));
        let tip = if dock.screen_live { "Parar de transmitir a tela" } else { "Transmitir a tela" };
        row.push(button(glyph::SCREEN, tip, on(dock.screen_live), CallAction::Dock(DockAction::Screen)));
        let tip = if dock.party_live { "Parar a festa de música" } else { "Começar uma festa de música" };
        row.push(button(glyph::MUSIC, tip, on(dock.party_live), CallAction::Dock(DockAction::Party)));
        row.push(button("✨", "Efeitos e fundo da câmera", on(own.effect), CallAction::Effects));
    }
    let tip = if dock.can_remote {
        "Pedir, usar ou largar o controle remoto desta transmissão"
    } else {
        "Controle remoto: assista a uma tela de alguém que libere o controle"
    };
    row.push(Button { enabled: dock.can_remote, ..button(glyph::GAMEPAD, tip, None, CallAction::Dock(DockAction::Remote)) });
    if voice {
        row.push(Button { width: 64.0, ..button(glyph::LEAVE_CALL, "Sair da voz", Some("Danger"), CallAction::Dock(DockAction::Leave)) });
    }
    let total = row.iter().map(|b| b.width + 10.0).sum::<f32>() - 10.0;
    let mut x = rect.center().x - total / 2.0;
    for b in row {
        let r = Rect::from_min_size(pos2(x, rect.center().y - 23.5), vec2(b.width, 48.0));
        x += b.width + 10.0;
        let response = widgets::hit(ui, r).hint(b.tip);
        let hovered = response.hovered() && b.enabled;
        let fill = solid(theme, b.fill.unwrap_or(if hovered { "SurfaceHover" } else { "SurfaceRaised" }));
        let ink = if b.fill.is_some() { solid(theme, "OnAccent") } else { solid(theme, "Text") };
        let dim = if b.enabled { 1.0 } else { 0.45 };
        ui.painter().rect_filled(r, 24.0, fill.gamma_multiply(dim));
        let face = match b.action {
            CallAction::Hand => font(13.0, Weight::Regular),
            CallAction::Effects => font(17.0, Weight::Regular),
            _ => icon(18.0),
        };
        widgets::text(ui, r.center(), Align2::CENTER_CENTER, b.glyph, face, ink.gamma_multiply(dim));
        if b.enabled && response.clicked() {
            actions.push(b.action);
        }
    }
}

/// O texto curto de uma mensagem no chat ao lado.
fn short(message: &Message) -> &str {
    if !message.body.is_empty() {
        &message.body
    } else if message.image.is_some() {
        "🖼 Imagem"
    } else {
        "📎 Anexo"
    }
}

fn side_chat(ui: &mut Ui, theme: &Theme, gradients: &mut Gradients, rect: Rect, model: &mut Model, actions: &mut Vec<CallAction>) {
    let title = format!("# {}", model.chat.title);
    widgets::text_trimmed(ui, rect.min + vec2(16.0, 12.0), &title, font(14.5, Weight::SemiBold), solid(theme, "Text"), rect.width() - 32.0);
    widgets::text_trimmed(ui, rect.min + vec2(16.0, 33.0), &model.server.name, font(12.0, Weight::Regular), solid(theme, "TextSubtle"), rect.width() - 32.0);
    let write = Rect::from_min_max(pos2(rect.min.x + 12.0, rect.max.y - 12.0 - 42.0), pos2(rect.max.x - 12.0, rect.max.y - 12.0));
    let list = Rect::from_min_max(pos2(rect.min.x, rect.min.y + 58.0), pos2(rect.max.x, write.min.y - 10.0));
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
        ui.set_clip_rect(list);
        widgets::scroll(ui, "chat da chamada").stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let messages = &model.chat.messages;
            for message in &messages[messages.len().saturating_sub(MESSAGES)..] {
                let width = list.width() - 32.0 - 40.0;
                let text = Lines::new(ui, short(message), Wrap::left(width, font(13.0, Weight::Regular), solid(theme, "Text"), 18.0));
                let (row, _) = ui.allocate_exact_size(vec2(list.width(), 20.0 + text.height() + 14.0), Sense::hover());
                if !ui.is_rect_visible(row) {
                    continue;
                }
                let face = Rect::from_min_size(row.min + vec2(16.0, 2.0), vec2(30.0, 30.0));
                avatar::paint(ui.painter(), gradients, face, &Avatar { name: &message.author, palette: message.palette, photo: None, font_size: 11.0 });
                let ink = message.name_color.map_or(solid(theme, "Text"), |color| color.ink(theme));
                let name = widgets::text_trimmed(ui, row.min + vec2(56.0, 0.0), &message.author, font(13.0, Weight::SemiBold), ink, width - 46.0);
                widgets::text(ui, pos2(name.max.x + 8.0, name.max.y - 2.0), Align2::LEFT_BOTTOM, &message.time_text, font(11.0, Weight::Regular), solid(theme, "TextSubtle"));
                text.paint(ui.painter(), row.min + vec2(56.0, 19.0));
            }
        });
    });
    let send = Rect::from_min_max(pos2(write.max.x - 42.0, write.min.y + 1.0), pos2(write.max.x, write.max.y - 1.0));
    let field = Rect::from_min_max(write.min, pos2(send.min.x - 8.0, write.max.y));
    let hint = format!("Mensagem para #{}", model.chat.title);
    let style = BoxStyle { placeholder: &hint, font: font(13.0, Weight::Regular), padding: vec2(12.0, 0.0), password: false };
    let response = widgets::text_box_styled(ui, theme, field, &mut model.call.draft, &style);
    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let clicked = widgets::primary_button(ui, theme, gradients, send, "", 14.0).clicked();
    ui.painter().label(send.center(), Align2::CENTER_CENTER, "\u{E724}", icon(15.0), solid(theme, "OnAccent"));
    if (enter || clicked) && !model.call.draft.trim().is_empty() {
        actions.push(CallAction::Send(model.call.draft.trim().to_owned()));
        response.request_focus();
    }
}
