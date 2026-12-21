//! O que as telas mostram (as linhas de `RoomRows.cs`, sem WPF): servidores na coluna da esquerda, conversas diretas e o
//! seu cartão. Quem preenche é o app (com os serviços) ou os dados de demonstração das fotos.

use crate::ui::avatar::{self, Status};
use screenflow_settings::chat_columns;

/// Como está a conexão de um servidor (`ServerConnection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Connection {
    #[default]
    Online,
    Searching,
    NoNetwork,
    Disconnected,
    NeedsKey,
    Failed,
}

impl Connection {
    pub fn is_offline(self) -> bool {
        matches!(self, Connection::Disconnected | Connection::NoNetwork | Connection::NeedsKey | Connection::Failed)
    }
}

/// Um servidor na coluna da esquerda (`ServerRailRow`).
#[derive(Clone, Debug, Default)]
pub struct RailServer {
    pub id: String,
    pub name: String,
    /// A cor escolhida pelo dono (`Space.Color`); a sala da rede não tem.
    pub color: i32,
    /// A sala da rede (Radmin/Tailscale), e não um servidor de verdade.
    pub network_room: bool,
    /// "RADMIN", "TAILSCALE", "REDE LOCAL" ou vazio.
    pub network_label: String,
    pub unread: u32,
    pub selected: bool,
    pub in_voice: bool,
    pub connection: Connection,
    pub hint: String,
}

impl RailServer {
    /// As iniciais: a primeira letra das duas primeiras palavras que começam com letra ou número.
    pub fn initials(&self) -> String {
        let words: Vec<&str> = self.name.split(' ').filter(|w| w.chars().next().is_some_and(char::is_alphanumeric)).collect();
        let Some(first) = words.first() else { return avatar::initial(&self.name) };
        let upper = |w: &str| w.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
        if words.len() > 1 { upper(first) + &upper(words[1]) } else { upper(first) }
    }

    /// A cor da paleta (`SpaceColors`: o mesmo índice da paleta dos avatares).
    pub fn palette(&self) -> usize {
        (self.color.unsigned_abs() as usize) % avatar::PALETTE.len()
    }

    /// O selo da rede no ícone.
    pub fn network_badge(&self) -> &'static str {
        match self.network_label.as_str() {
            "RADMIN" => "RD",
            "TAILSCALE" => "TS",
            "REDE LOCAL" => "LAN",
            _ => "",
        }
    }
}

/// O texto do contador ("99+" acima de 99).
pub fn unread_text(count: u32) -> String {
    if count > 99 { "99+".into() } else { count.to_string() }
}

/// Uma conversa direta na lista do Início.
#[derive(Clone, Debug, Default)]
pub struct DirectRow {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub online: bool,
    pub status_text: String,
    pub unread: u32,
    pub selected: bool,
    pub key_changed: bool,
}

/// Você: o cartão embaixo da coluna.
#[derive(Clone, Debug)]
pub struct Me {
    pub name: String,
    pub palette: usize,
    pub status: Status,
    pub status_text: String,
    pub muted: bool,
    pub deafened: bool,
}

impl Default for Me {
    fn default() -> Self {
        Me { name: String::new(), palette: 0, status: Status::Online, status_text: "Disponível".into(), muted: false, deafened: false }
    }
}

/// O que está aberto no Início (os botões do topo da coluna).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HomeSection {
    #[default]
    Friends,
    Streams,
    Stickers,
}

/// As larguras das colunas do chat (`ChatPage.UpdateColumns`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Columns {
    /// A largura que a pessoa escolheu arrastando a divisa (`None`: a automática).
    pub channels: Option<f64>,
    pub members: Option<f64>,
    /// Mostrar os membros: `None` segue a largura da janela; o botão das pessoas escolhe.
    pub people: Option<bool>,
}

impl Columns {
    /// A coluna da direita aparece numa página de `page` de largura? Numa mensagem direta ela só abre pelo botão.
    pub fn shows_people(&self, page: f32, direct: bool) -> bool {
        self.people.unwrap_or(page >= 1040.0 && !direct)
    }

    /// A largura dos canais e a dos membros (0 com a coluna fechada). A conversa no meio nunca fica estreita demais.
    pub fn widths(&self, page: f32, people: bool) -> (f32, f32) {
        let auto = |wide: f64, normal: f64, narrow: f64| if page >= 1400.0 { wide } else if page >= 1040.0 { normal } else { narrow };
        let channels = chat_columns::clean_channels(self.channels).unwrap_or_else(|| auto(248.0, 236.0, 216.0));
        let members = if people { chat_columns::clean_members(self.members).unwrap_or_else(|| auto(260.0, 240.0, 240.0)) } else { 0.0 };
        let (channels, members) = chat_columns::fit(f64::from(page - crate::shell::RAIL_WIDTH), channels, members);
        (channels as f32, members as f32)
    }
}

/// O que está aberto no centro da janela.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Center {
    /// O Início (amigos, pedidos e transmissões).
    Home,
    /// Uma mensagem direta.
    Direct,
    /// Um canal do servidor aberto.
    Channel,
}

/// Tudo o que a moldura mostra.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub version: String,
    pub me: Me,
    pub servers: Vec<RailServer>,
    pub direct: Vec<DirectRow>,
    pub direct_unread: u32,
    /// O Início (mensagens diretas) está aberto na coluna.
    pub showing_direct: bool,
    pub home_section: HomeSection,
    pub direct_search: String,
    pub notifications_unread: u32,
    pub home: Home,
    /// O servidor aberto (a coluna dos canais), quando o Início não está aberto.
    pub server: ServerView,
    /// Você está numa voz (o painel "Voz conectada" em cima do seu cartão).
    pub voice: Option<VoiceDock>,
    /// A conversa aberta no centro (canal ou mensagem direta) e a coluna dos membros.
    pub chat: ChatView,
    /// A mensagem direta aberta (no lugar do Início, quando há uma pessoa escolhida na coluna).
    pub direct_chat: ChatView,
    /// O painel das figurinhas (fechado até o botão da caixa de escrever ou "Pacotes de figurinhas").
    pub stickers: crate::pages::stickers::StickerPanel,
    /// A central de notificações do sininho.
    pub notices: crate::pages::notices::NoticesPanel,
    /// O mixer rápido do botão embaixo da coluna.
    pub quick_mixer: crate::pages::quick_mixer::QuickMixer,
    /// A janela de Configurações (fechada até o botão da engrenagem).
    pub settings: crate::pages::settings::SettingsView,
    pub columns: Columns,
}

impl Model {
    pub fn center(&self) -> Center {
        match (self.showing_direct, self.direct.iter().any(|row| row.selected)) {
            (false, _) => Center::Channel,
            (true, true) => Center::Direct,
            (true, false) => Center::Home,
        }
    }
}

/// A conversa aberta (`ConversationCard`) e a coluna dos membros (`PeopleCard`).
#[derive(Clone, Debug, Default)]
pub struct ChatView {
    /// O nome do canal ("geral") ou da pessoa.
    pub title: String,
    pub topic: String,
    pub messages: Vec<Message>,
    pub composer: String,
    pub search: String,
    /// A largura da coluna da direita (os membros ou o cartão da pessoa); 0 fechada. Quem decide é [`Columns`].
    pub people_width: f32,
    pub activity: Option<Activity>,
    pub groups: Vec<MemberGroup>,
    /// A conversa é uma mensagem direta: o topo mostra a pessoa e a coluna da direita vira o cartão dela.
    pub direct: Option<DirectPerson>,
    /// Onde ficou a caixa de escrever no último quadro (o painel das figurinhas abre em cima dela).
    pub composer_row: Option<egui::Rect>,
}

/// A pessoa de uma mensagem direta (o topo e o `DirectProfileCard`).
#[derive(Clone, Debug, Default)]
pub struct DirectPerson {
    pub name: String,
    pub palette: usize,
    pub online: bool,
    /// "Online em Amigos do CS", "Offline · a mensagem vai quando ela aparecer".
    pub status_text: String,
    /// A conversa tem a chave das duas pessoas (é cifrada).
    pub has_key: bool,
    /// O código de segurança para conferir com a pessoa; vazio enquanto não há chave.
    pub safety_code: String,
}

/// Onde está a minha mensagem direta (`DeliveryState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Pending,
    Sent,
    Delivered,
}

/// Uma mensagem do chat (`ChatMessageRow`).
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub id: String,
    pub author: String,
    pub palette: usize,
    pub mine: bool,
    /// O selo do cargo ao lado do nome (DONO, ADMIN, MODERADOR); vazio sem cargo.
    pub role_tag: String,
    /// A cor do nome pelo cargo (uma chave do tema), quando o cargo tem cor.
    pub name_color: Option<&'static str>,
    pub time_text: String,
    /// A linha do dia antes desta mensagem ("18 de dezembro de 2026"); vazio quando é o mesmo dia da anterior.
    pub day_text: String,
    /// A primeira de um grupo (mostra a foto e o nome); as seguintes do mesmo autor ficam só com o texto.
    pub show_header: bool,
    pub body: String,
    /// A mensagem respondida: autor e um pedaço do texto.
    pub reply: Option<(String, String)>,
    /// Uma imagem anexada: o tamanho mostrado (o espaço fica reservado enquanto baixa).
    pub image: Option<(f32, f32)>,
    pub pinned: bool,
    pub mentions_me: bool,
    /// Só nas minhas mensagens diretas: a linha "Enviada"/"Entregue" embaixo da última.
    pub delivery: Option<Delivery>,
}

/// O cartão de atividade no topo da coluna dos membros (quem está transmitindo).
#[derive(Clone, Debug, Default)]
pub struct Activity {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub status: Status,
    /// "Transmitindo tela e áudio · 2 assistindo" ou "Festa de música · 1 ouvindo".
    pub text: String,
    /// "Assistir" ou "Ouvir".
    pub button: String,
    /// É uma festa de música: a onda do som no lugar do botão.
    pub party: bool,
}

/// Um grupo da coluna dos membros ("DONO — 1", "ONLINE — 5", "OFFLINE — 2").
#[derive(Clone, Debug, Default)]
pub struct MemberGroup {
    pub title: String,
    pub members: Vec<MemberRow>,
}

/// Alguém da coluna dos membros (`MemberItem`).
#[derive(Clone, Debug, Default)]
pub struct MemberRow {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub status: Status,
    pub subtitle: String,
    /// "Ao vivo · …" fica na cor do destaque.
    pub subtitle_accent: bool,
    pub name_color: Option<&'static str>,
    pub offline: bool,
    pub can_message: bool,
}

/// Os canais do servidor aberto (`ChannelsCard`).
#[derive(Clone, Debug, Default)]
pub struct ServerView {
    pub name: String,
    /// "RADMIN", "TAILSCALE" ou vazio (o selo ao lado do nome).
    pub network_label: String,
    pub text: Vec<TextChannel>,
    pub voice: Vec<VoiceChannel>,
    pub text_collapsed: bool,
    pub voice_collapsed: bool,
}

/// Um canal de texto da lista.
#[derive(Clone, Debug, Default)]
pub struct TextChannel {
    pub id: String,
    pub name: String,
    pub topic: String,
    pub unread: u32,
    pub selected: bool,
    pub announcements: bool,
    /// O aviso do canal (🔕 silenciado, @ só menções), vazio no padrão.
    pub notify_badge: String,
}

/// Um canal de voz com quem está nele.
#[derive(Clone, Debug, Default)]
pub struct VoiceChannel {
    pub id: String,
    pub name: String,
    pub members: Vec<VoiceMember>,
    /// Você está neste canal.
    pub current: bool,
    /// O tempo desde que você entrou ("0:12:05"); vazio fora dele.
    pub time_text: String,
}

impl VoiceChannel {
    /// O ícone do canal (`VoiceChannelRow.Glyph`): Palco 🎙, música 🎵, afk 💤, os outros 🔊.
    pub fn glyph(&self) -> &'static str {
        let name = self.name.to_lowercase();
        let any = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
        if screenflow_room::stage::is_stage(Some(&self.name)) {
            "\u{E720}"
        } else if any(&["músic", "music", "rádio", "radio", "festa"]) {
            "\u{E8D6}"
        } else if any(&["afk", "ausente"]) {
            "\u{E708}"
        } else {
            "\u{E767}"
        }
    }

    /// O número de pessoas ao lado do nome (vazio sem ninguém).
    pub fn count_text(&self) -> String {
        if self.members.is_empty() { String::new() } else { self.members.len().to_string() }
    }
}

/// Alguém num canal de voz (`VoiceMemberRow`).
#[derive(Clone, Debug, Default)]
pub struct VoiceMember {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub speaking: bool,
    /// Mostra o microfone cortado (com o fone cortado, só o fone aparece).
    pub muted: bool,
    pub deafened: bool,
    /// Você tirou o som desta pessoa só para você.
    pub locally_muted: bool,
    /// Você mudou o volume desta pessoa.
    pub volume_changed: bool,
    pub live: bool,
    pub party: bool,
    pub time_text: String,
    /// A dica ao passar o mouse.
    pub hint: String,
}

/// O painel da voz conectada.
#[derive(Clone, Debug, Default)]
pub struct VoiceDock {
    pub connecting: bool,
    /// "Geral · Sala da rede".
    pub text: String,
    /// O ping médio até quem está na voz.
    pub ping: Option<f64>,
    pub screen_live: bool,
    pub camera_live: bool,
    pub party_live: bool,
    pub can_remote: bool,
}

/// O estado de uma amizade (`FriendState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FriendState {
    #[default]
    Friend,
    Incoming,
    Outgoing,
    Blocked,
}

/// Alguém da lista de amigos (`FriendRow`).
#[derive(Clone, Debug, Default)]
pub struct FriendRow {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub state: FriendState,
    pub online: bool,
    /// O que a pessoa está fazendo ("Jogando…", "Online · sala"); vazio: nada.
    pub activity: String,
    pub live: bool,
    /// Transmite só som (festa de música).
    pub party: bool,
    pub in_voice: bool,
    /// "Assistir", "Ouvir"... (`ActionText` da pessoa).
    pub action_text: String,
    pub network_label: String,
    pub name_warning: String,
    /// Quem está no mesmo canal de voz (nome e cor).
    pub voice_mates: Vec<(String, usize)>,
}

impl FriendRow {
    pub fn is_friend(&self) -> bool {
        self.state == FriendState::Friend
    }

    /// O texto embaixo do nome.
    pub fn status_text(&self) -> String {
        match self.state {
            FriendState::Incoming => "Quer ser seu amigo".into(),
            FriendState::Outgoing => "Pedido enviado".into(),
            FriendState::Blocked => "Pedidos bloqueados".into(),
            FriendState::Friend if !self.online => "Offline".into(),
            FriendState::Friend if !self.activity.is_empty() => self.activity.clone(),
            FriendState::Friend => "Online".into(),
        }
    }

    /// Aparece em "Ativo agora": amigo online transmitindo, na voz ou fazendo algo.
    pub fn is_active(&self) -> bool {
        self.is_friend() && self.online && (self.live || self.in_voice || !self.activity.is_empty())
    }

    pub fn is_screen_live(&self) -> bool {
        self.live && !self.party
    }

    pub fn show_voice_mates(&self) -> bool {
        self.in_voice && !self.live && !self.voice_mates.is_empty()
    }

    pub fn has_name_warning(&self) -> bool {
        !self.name_warning.is_empty() && self.state == FriendState::Incoming
    }
}

/// As abas do Início (`HomeTab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HomeTab {
    #[default]
    Available,
    All,
    Pending,
    Streams,
    Add,
}

/// Uma transmissão encontrada na rede (`HomeStreamRow`).
#[derive(Clone, Debug, Default)]
pub struct StreamRow {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub detail: String,
    pub action_text: String,
    pub network_label: String,
    pub is_friend: bool,
}

/// Alguém das suas salas que dá para pedir amizade.
#[derive(Clone, Debug, Default)]
pub struct Suggestion {
    pub id: String,
    pub name: String,
    pub palette: usize,
    pub status_text: String,
}

/// O Início (`HomePage`).
#[derive(Clone, Debug, Default)]
pub struct Home {
    pub tab: HomeTab,
    pub search: String,
    pub friends: Vec<FriendRow>,
    pub streams: Vec<StreamRow>,
    pub suggestions: Vec<Suggestion>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_follow_the_window_like_in_1_8_5() {
        let auto = Columns::default();
        assert_eq!(auto.widths(1320.0, true), (236.0, 240.0));
        assert_eq!(auto.widths(1920.0, true), (248.0, 260.0));
        assert_eq!(auto.widths(1000.0, false), (216.0, 0.0));
        assert!(auto.shows_people(1320.0, false) && !auto.shows_people(1000.0, false) && !auto.shows_people(1320.0, true));
        let chosen = Columns { channels: Some(420.0), members: Some(440.0), people: Some(true) };
        assert!(chosen.shows_people(1000.0, true));
        assert_eq!(chosen.widths(1920.0, true), (420.0, 440.0));
        // Sem espaço, encolhem primeiro os membros e depois os canais; a conversa fica com pelo menos 380.
        assert_eq!(chosen.widths(1000.0, true), (348.0, 200.0));
    }
}
