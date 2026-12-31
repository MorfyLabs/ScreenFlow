//! O que as telas mostram (as linhas de `RoomRows.cs`, sem WPF): servidores na coluna da esquerda, conversas diretas e o
//! seu cartão. Quem preenche é o app (com os serviços) ou os dados de demonstração das fotos.

use screenflow_room::attachments::ChatFile;
use uuid::Uuid;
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
    /// Os canais de voz com gente: o nome e quem está.
    pub calls: Vec<(String, Vec<VoiceMember>)>,
    /// Quem está transmitindo: id, nome e cor.
    pub live: Vec<(String, String, usize)>,
    pub online: usize,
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
            "SERVIDOR" => "VPS",
            _ => "",
        }
    }
}

/// O texto do contador ("99+" acima de 99).
pub fn unread_text(count: u32) -> String {
    if count > 99 { "99+".into() } else { count.to_string() }
}

/// O texto do selo do sininho ("9+" acima de 9).
pub fn bell_text(count: u32) -> String {
    if count > 9 { "9+".into() } else { count.to_string() }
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
    /// O começo da última mensagem (a dica da linha, e a busca também procura nele).
    pub preview: String,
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
    /// Você está transmitindo agora.
    pub live: bool,
}

impl Default for Me {
    fn default() -> Self {
        Me { name: String::new(), palette: 0, status: Status::Online, status_text: "Disponível".into(), muted: false, deafened: false, live: false }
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
    /// Uma tela por cima do que estava aberto.
    Call,
    Watch,
    Transmit,
}

/// Uma tela que abre no lugar da conversa ou do Início.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Call,
    Watch,
    Transmit,
}

/// Tudo o que a moldura mostra.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub version: String,
    pub me: Me,
    pub servers: Vec<RailServer>,
    pub direct: Vec<DirectRow>,
    pub direct_unread: u32,
    /// Por que o chat privado não abriu (vazio: abriu).
    pub direct_empty: String,
    /// O Início (mensagens diretas) está aberto na coluna.
    pub showing_direct: bool,
    /// A chamada, "Assistir" ou "Transmitir" no centro (nada: a conversa ou o Início).
    pub page: Option<Page>,
    pub call: crate::pages::call::CallView,
    pub watch: crate::pages::watch::WatchView,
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
    /// Os menus das setinhas do microfone e do fone.
    pub device_menu: crate::pages::device_menu::DeviceMenu,
    /// A janela de Configurações (fechada até o botão da engrenagem).
    pub settings: crate::pages::settings::SettingsView,
    pub columns: Columns,
}

impl Model {
    pub fn center(&self) -> Center {
        match self.page {
            Some(Page::Call) => return Center::Call,
            Some(Page::Watch) => return Center::Watch,
            Some(Page::Transmit) => return Center::Transmit,
            None => {}
        }
        match (self.showing_direct, self.direct.iter().any(|row| row.selected)) {
            (false, _) => Center::Channel,
            (true, true) => Center::Direct,
            (true, false) => Center::Home,
        }
    }

    /// O servidor aberto não está funcionando: só o cartão que explica aparece ao lado da lista de servidores.
    pub fn is_blocked(&self) -> bool {
        self.center() == Center::Channel && self.chat.blocked.is_some()
    }
}

/// A conversa aberta (`ConversationCard`) e a coluna dos membros (`PeopleCard`).
#[derive(Clone, Debug, Default)]
pub struct ChatView {
    /// A ligação com o servidor do ScreenFlow (nada: este PC não usa um, e o selo não aparece).
    pub vps: Option<bool>,
    /// Você está transmitindo: o aviso no topo da lista de membros.
    pub live: bool,
    /// Qual conversa é esta (o servidor e o canal, ou a pessoa): trocar de conversa vai para a última mensagem.
    pub key: String,
    /// O nome do canal ("geral") ou da pessoa.
    pub title: String,
    pub topic: String,
    pub messages: Vec<Message>,
    pub composer: String,
    pub search: String,
    /// (2.1.2) Conversa privada: a mensagem em que a busca parou.
    pub search_at: String,
    /// A busca veio do Enter (só então avisa que não achou nada).
    pub search_enter: bool,
    /// A largura da coluna da direita (os membros ou o cartão da pessoa); 0 fechada. Quem decide é [`Columns`].
    pub people_width: f32,
    /// Um cartão para cada pessoa que está ao vivo.
    pub activity: Vec<Activity>,
    pub groups: Vec<MemberGroup>,
    /// A conversa é uma mensagem direta: o topo mostra a pessoa e a coluna da direita vira o cartão dela.
    pub direct: Option<DirectPerson>,
    /// O que aparece no meio de um canal ainda sem mensagens: o título e o texto.
    pub empty: Option<Card>,
    /// A sala não está funcionando: este cartão aparece no lugar dos canais, da conversa e dos membros.
    pub blocked: Option<Blocked>,
    pub banner: Option<KeyBanner>,
    /// As chamadas privadas deste PC (nada: não funcionam, e os botões não aparecem).
    pub call: Option<CallButtons>,
    /// O aviso embaixo da caixa de escrever (quem está numa versão antiga e não vê este canal).
    pub hint: String,
    /// A caixa de escrever está desligada, com este texto no lugar da dica.
    pub closed: Option<String>,
    pub follow: Follow,
    /// Pôr o cursor na caixa de escrever no próximo quadro (abriu outro canal ou outra conversa).
    pub focus: bool,
    /// Onde ficou a caixa de escrever no último quadro (o painel das figurinhas abre em cima dela).
    pub composer_row: Option<egui::Rect>,
    /// O que entra no texto, onde está o cursor (os emojis escolhidos).
    pub insert: String,
    /// "Ana está digitando…" e se alguém está gravando um áudio.
    pub typing: Option<(String, bool)>,
    /// A mensagem que está sendo respondida: "Respondendo a Ana" e um pedaço do texto.
    pub reply: Option<(String, String)>,
    /// Uma imagem pronta para mandar ("1920 × 1080 · 320 KB…").
    pub attachment: Option<String>,
    pub files: Vec<PendingRow>,
    /// Gravando uma mensagem de voz, ou ouvindo antes de mandar.
    pub voice: Option<VoiceBar>,
    pub sticker: Option<StickerDraft>,
    /// As enquetes do servidor (não nas mensagens diretas).
    pub polls: Vec<PollCard>,
    /// Um castigo por enquete: o que aparece em cima da caixa de escrever.
    pub restriction: Option<Restriction>,
    /// Quem dá para chamar com @.
    pub names: Vec<String>,
    /// Os emojis do servidor.
    pub emojis: Vec<EmojiChoice>,
    pub emojis_open: bool,
    pub mention: Mention,
    /// A lista da busca, das fixadas ou das respostas.
    pub info: Option<InfoPanel>,
    /// Rolar até esta mensagem no próximo quadro.
    pub go_to: Option<String>,
    /// Este canal não avisa, e a dica do botão dos avisos.
    pub silent: bool,
    pub notify_tip: String,
    /// O aviso de que as conversas ficam guardadas (nada: não ficam).
    pub archive: Option<ArchivePill>,
    /// A conversa é de um servidor (e não da rede).
    pub space: bool,
}

/// "Guardado no Google Drive", no topo da conversa.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArchivePill {
    pub text: &'static str,
    pub tip: String,
    pub problem: bool,
}

/// Uma enquete do servidor, em cima da caixa de escrever.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollCard {
    pub id: uuid::Uuid,
    /// É a de expulsar alguém (a outra é a de administração).
    pub kick: bool,
    pub title: String,
    pub subtitle: String,
    pub summary: String,
    /// Como acabou (vazio: ainda aberta).
    pub status: String,
    pub can_vote: bool,
}

/// O que uma enquete do servidor tirou de você no chat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restriction {
    pub text: String,
    /// A caixa de escrever está desligada.
    pub closed: bool,
    /// Nem as mensagens aparecem.
    pub hidden: bool,
}

/// Um emoji do servidor: o ":nome:" e o arquivo da imagem.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmojiChoice {
    pub code: String,
    pub blob: String,
}

/// A lista que abre ao digitar "@".
#[derive(Clone, Debug, Default)]
pub struct Mention {
    pub choices: Vec<String>,
    pub selected: usize,
    /// Fechada com Esc: só volta quando o texto muda.
    pub dismissed: bool,
}

/// A lista embaixo do topo da conversa (`InfoPopup`).
#[derive(Clone, Debug, Default)]
pub struct InfoPanel {
    pub title: String,
    pub hint: String,
    pub items: Vec<InfoItem>,
    /// É a busca: fica aberta enquanto a pessoa escreve nela.
    pub search: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InfoItem {
    /// O id da mensagem.
    pub id: String,
    pub author: String,
    pub channel: String,
    pub time_text: String,
    pub snippet: String,
}

impl ChatView {
    /// Troca as mensagens da conversa `key`. Com a última à vista, a conversa continua nela; quem está lendo mais acima
    /// fica onde está e ganha o botão "Mensagens novas".
    pub fn show_messages(&mut self, key: String, messages: Vec<Message>) {
        if self.key != key {
            self.key = key;
            self.follow = Follow::default();
        } else {
            let new = |message: &&Message| !self.messages.iter().rev().any(|old| old.id == message.id);
            // As novas ficam quase sempre no fim da lista: olhar de trás para a frente acha logo.
            let arrived: Vec<&Message> = messages.iter().rev().take_while(new).collect();
            if arrived.iter().any(|message| message.mine) || (self.follow.at_end && !arrived.is_empty()) {
                self.follow.jump = true;
            } else if !arrived.is_empty() {
                self.follow.fresh = true;
            }
        }
        self.messages = messages;
    }
}

/// A pessoa da conversa apareceu com outra chave (`KeyBanner`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyBanner {
    pub title: String,
    pub text: String,
}

/// A cor de um nome pelo cargo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameColor {
    /// Uma chave do tema.
    Key(&'static str),
    /// A cor escolhida para o cargo (RGB).
    Rgb(i32),
}

impl NameColor {
    pub fn ink(self, theme: &crate::theme::Theme) -> egui::Color32 {
        match self {
            Self::Key(key) => crate::ui::widgets::solid(theme, key),
            Self::Rgb(rgb) => crate::ui::paint::color(rgb as u32 | 0xFF00_0000),
        }
    }
}

/// O cartão no lugar de um servidor que não está funcionando, e os botões que resolvem.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blocked {
    pub card: Card,
    pub connect: bool,
    /// O texto do botão que abre "Editar o servidor".
    pub edit: Option<&'static str>,
    pub remove: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub text: String,
}

/// Onde a rolagem da conversa está.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Follow {
    /// A última mensagem está à vista (a até 24 px do fim).
    pub at_end: bool,
    /// Ir para a última mensagem no próximo quadro.
    pub jump: bool,
    /// Chegou mensagem de outra pessoa embaixo do que está à vista.
    pub fresh: bool,
}

impl Default for Follow {
    fn default() -> Self {
        Follow { at_end: true, jump: true, fresh: false }
    }
}

/// O que os botões de chamada da conversa privada mostram.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallButtons {
    /// Você já está numa chamada.
    pub busy: bool,
    /// Você criou a sala privada de agora: o botão convida.
    pub hosting: bool,
}

/// A pessoa de uma mensagem direta (o topo e o `DirectProfileCard`).
#[derive(Clone, Debug, Default)]
pub struct DirectPerson {
    pub id: String,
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
    /// (2.1.2) A pessoa viu.
    Read,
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
    /// A cor do nome pelo cargo.
    pub name_color: Option<NameColor>,
    pub time_text: String,
    /// A linha do dia antes desta mensagem ("18 de dezembro de 2026"); vazio quando é o mesmo dia da anterior.
    pub day_text: String,
    /// A primeira de um grupo (mostra a foto e o nome); as seguintes do mesmo autor ficam só com o texto.
    pub show_header: bool,
    pub body: String,
    /// Veio de outra conversa.
    pub forwarded: bool,
    /// (2.1.2) O texto foi mudado depois de mandado.
    pub edited: bool,
    /// A mensagem respondida: autor e um pedaço do texto.
    pub reply: Option<(String, String)>,
    /// O id da mensagem respondida, para ir até ela.
    pub reply_to: String,
    /// Uma imagem anexada: o tamanho mostrado (o espaço fica reservado enquanto baixa).
    pub image: Option<(f32, f32)>,
    /// O arquivo da imagem e "1920 × 1080 · 320 KB".
    pub image_id: String,
    pub image_info: String,
    /// "segunda-feira, 21/12/2026 às 20:05".
    pub full_time: String,
    /// O texto em pedaços, quando tem links ou emojis do servidor; vazio num texto comum.
    pub parts: Vec<TextPart>,
    /// "Convite para entrar em Clube".
    pub invite: Option<String>,
    pub file: Option<Box<FileCard>>,
    pub voice: Option<Box<VoiceCard>>,
    pub sticker: Option<Box<StickerCard>>,
    /// Um link que toca aqui dentro (YouTube, TikTok…).
    pub embed: Option<Box<EmbedCard>>,
    pub reactions: Vec<Reaction>,
    /// Dá para reagir (só nos canais; responder vale em toda conversa).
    pub can_react: bool,
    pub pinned: bool,
    pub mentions_me: bool,
    /// Só nas minhas mensagens diretas: a linha "Enviada"/"Entregue" embaixo da última.
    pub delivery: Option<Delivery>,
}

/// O primeiro link da mensagem que o app sabe tocar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedCard {
    pub info: screenflow_room::links::EmbedInfo,
    /// Tocando agora: o que dizer enquanto o player não aparece (vazio: já apareceu).
    pub playing: Option<String>,
}

/// Onde está o arquivo de uma mensagem de voz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceState {
    /// Ainda não chegou neste PC.
    #[default]
    Waiting,
    Ready,
    /// Quem mandou saiu da sala, ou a rede falhou: dá para pedir de novo.
    Failed,
    /// Chegou, mas não abre.
    Broken,
}

/// Uma figurinha numa mensagem.
#[derive(Clone, Debug)]
pub struct StickerCard {
    pub sticker: screenflow_room::attachments::ChatSticker,
    pub author: Uuid,
    pub mine: bool,
    /// Acabou de chegar: o som pode tocar sozinho, se a pessoa quis.
    pub fresh: bool,
    pub state: VoiceState,
    /// Anima sempre (senão, só com o mouse em cima ou com o som).
    pub animate: bool,
    pub repeat: bool,
    /// Tocando o som: há quanto tempo, em ms (nada enquanto abre).
    pub playing: Option<Option<i64>>,
    pub sound_problem: &'static str,
}

/// A figurinha pronta para mandar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StickerDraft {
    /// O nome dela entre as figurinhas da tela.
    pub key: String,
    pub title: String,
    pub text: String,
}

/// O player de uma mensagem de voz.
#[derive(Clone, Debug, Default)]
pub struct VoiceCard {
    /// O nome dela entre as mensagens de voz (vazio: o do arquivo).
    pub key: String,
    pub voice: screenflow_room::attachments::ChatVoice,
    pub author: Uuid,
    pub mine: bool,
    /// A gravação que ainda não foi mandada.
    pub preview: bool,
    pub state: VoiceState,
    pub playing: bool,
    pub loading: bool,
    /// Tocando, ou parada no meio.
    pub started: bool,
    pub unplayed: bool,
    pub progress: f32,
    pub time: String,
    pub speed: String,
    pub transcript: Option<Transcript>,
}

/// O texto de uma mensagem de voz transcrita neste PC (ou em que pé está).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transcript {
    Working(String),
    Done(String),
    Failed(String),
}

/// A barra de gravar uma mensagem de voz, no lugar da caixa de escrever.
#[derive(Clone, Debug, Default)]
pub struct VoiceBar {
    /// Parada, para ouvir antes de mandar.
    pub preview: Option<Box<VoiceCard>>,
    pub paused: bool,
    pub clock: String,
    /// Está acabando o tempo.
    pub ending: bool,
    pub levels: Vec<u8>,
    pub hint: String,
    pub hint_warning: bool,
}

/// O cartão de um arquivo do chat: o que ele é e como está neste PC.
#[derive(Clone, Debug, Default)]
pub struct FileCard {
    pub file: ChatFile,
    pub author: Uuid,
    pub author_name: String,
    pub mine: bool,
    pub glyph: &'static str,
    /// "Vídeo · 1,2 GB · 3:25".
    pub summary: String,
    pub duration: String,
    pub video: bool,
    /// Um GIF: aparece animado na conversa.
    pub gif: bool,
    pub dangerous: bool,
    /// Um pacote de figurinhas.
    pub pack: bool,
    pub state_text: String,
    pub state_warning: bool,
    /// De 0 a 1, enquanto baixa.
    pub progress: Option<f32>,
    pub verified: bool,
    pub can_download: bool,
    pub can_pause: bool,
    pub can_resume: bool,
    pub can_cancel: bool,
    pub can_open: bool,
    pub can_show: bool,
    pub can_stop: bool,
    pub can_import: bool,
}

/// Um arquivo anexado, em cima da caixa de escrever.
#[derive(Clone, Debug, Default)]
pub struct PendingRow {
    pub id: u64,
    pub name: String,
    pub glyph: &'static str,
    /// "12,4 MB" / "12,4 MB · conferindo 40%" / o problema.
    pub status: String,
    pub warning: bool,
    pub progress: Option<f32>,
    pub picture: Option<String>,
}

/// Um pedaço do texto de uma mensagem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextPart {
    Text(String),
    /// O texto do link e o endereço de verdade.
    Link(String, String),
    Emoji(EmojiChoice),
}

/// Uma reação e quantas pessoas a usaram.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reaction {
    pub index: i32,
    /// O emoji, ou o ":nome:" de um do servidor.
    pub text: String,
    /// A imagem do emoji do servidor.
    pub blob: Option<String>,
    pub count: usize,
    pub mine: bool,
}

/// Um cartão de atividade no topo da coluna dos membros (quem está transmitindo).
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
    pub name_color: Option<NameColor>,
    /// A coroa do dono.
    pub crown: bool,
    /// Os cargos, para a dica.
    pub role: String,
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
    /// O que o clique faz ("Entrar no canal Geral (2 pessoas)").
    pub hint: String,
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
    /// O arquivo da imagem da transmissão, para o quadro da chamada.
    pub preview: Option<String>,
    pub time_text: String,
    /// A dica ao passar o mouse.
    pub hint: String,
    /// No Palco: o que a pessoa está fazendo nele.
    pub stage: Option<StageSpot>,
    /// No Palco, para quem modera: a pessoa já recebeu a palavra (nada: fala pelo cargo, ou você não modera).
    pub floor: Option<bool>,
}

/// O lugar de alguém no Palco.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageSpot {
    Speaking,
    Hand,
    Listening,
}

/// Você no Palco.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageSelf {
    /// Você pode falar (o dono, quem pode expulsar, ou quem recebeu a palavra).
    pub can_speak: bool,
    /// Dá para pedir a palavra (num servidor com dono).
    pub can_ask: bool,
    pub hand: bool,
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
    /// A supressão de ruído do microfone está ligada.
    pub noise: bool,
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
    /// Mostra um jogo ou programa agora.
    pub doing: bool,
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
        self.is_friend() && self.online && (self.live || self.in_voice || self.doing)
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

    #[test]
    fn a_new_message_only_moves_who_is_at_the_end() {
        let message = |id: &str, mine: bool| Message { id: id.into(), mine, ..Default::default() };
        let mut chat = ChatView::default();
        chat.show_messages("rede/geral".into(), vec![message("a", false)]);
        assert!(chat.follow.jump, "abrir a conversa vai para a última mensagem");
        let read = |at_end| Follow { at_end, jump: false, fresh: false };

        chat.follow = read(true);
        chat.show_messages("rede/geral".into(), vec![message("a", false)]);
        assert_eq!(chat.follow, read(true), "nada novo");
        chat.show_messages("rede/geral".into(), vec![message("a", false), message("b", false)]);
        assert!(chat.follow.jump && !chat.follow.fresh);

        // Lendo mais acima, a de outra pessoa só mostra o botão; a sua leva para o fim.
        chat.follow = read(false);
        chat.show_messages("rede/geral".into(), vec![message("a", false), message("b", false), message("c", false)]);
        assert_eq!(chat.follow, Follow { at_end: false, jump: false, fresh: true });
        chat.show_messages("rede/geral".into(), vec![message("b", false), message("c", false), message("d", true)]);
        assert!(chat.follow.jump);

        // Outro canal começa do fim, sem o botão.
        chat.show_messages("rede/jogos".into(), vec![message("x", false)]);
        assert_eq!(chat.follow, Follow::default());
    }
}
