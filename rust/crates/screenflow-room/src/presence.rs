//! (1.7.0) A presença, como a versão em C# (`ScreenFlow.Core.Presence`): o nome da atividade ("jogando/usando"), o
//! aviso por canal, os atalhos globais em texto, quando o status vira "Ausente" sozinho e se um evento vira som e aviso.

use uuid::Uuid;

use crate::notifications::NotificationKind;
use crate::status::UserStatus;
use crate::text;

/// O nome que aparece em "jogando/usando" a partir do programa em primeiro plano. Só o nome do programa: nunca o
/// título da janela (que pode ter o nome de um documento, de uma página ou de uma conversa).
pub mod activity_names {
    use crate::text;

    pub const MAX_LENGTH: usize = 40;

    /// Programas do próprio Windows e do ScreenFlow: não são "atividade" (sem extensão, em minúsculas).
    const IGNORED: [&str; 23] = [
        "explorer",
        "searchhost",
        "searchapp",
        "shellexperiencehost",
        "startmenuexperiencehost",
        "lockapp",
        "applicationframehost",
        "textinputhost",
        "dwm",
        "winlogon",
        "logonui",
        "taskmgr",
        "systemsettings",
        "screenflow",
        "screenflow.app",
        "idle",
        "csrss",
        "consent",
        "credentialuibroker",
        "securityhealthsystray",
        "sihost",
        "widgets",
        "runtimebroker",
    ];

    /// true para os programas que não contam como atividade.
    pub fn is_ignored(executable_name: Option<&str>) -> bool {
        let name = stem(executable_name);
        // `OrdinalIgnoreCase` com uma lista ASCII: o .NET não junta letras de fora do ASCII com elas.
        name.is_empty() || IGNORED.iter().any(|i| i.eq_ignore_ascii_case(name))
    }

    /// O nome para mostrar: o nome do produto do programa, depois a descrição do arquivo, depois o nome do executável
    /// sem ".exe". Vazio se o programa é ignorado ou não tem nome que sirva.
    pub fn friendly(executable_name: Option<&str>, product_name: Option<&str>, file_description: Option<&str>) -> String {
        if is_ignored(executable_name) {
            return String::new();
        }
        [product_name, file_description, Some(stem(executable_name))]
            .into_iter()
            .map(clean)
            .find(|c| !c.is_empty())
            .unwrap_or_default()
    }

    /// Tira controles e espaços repetidos, corta em `MAX_LENGTH` letras (unidades UTF-16, sem partir um emoji).
    pub fn clean(value: Option<&str>) -> String {
        let Some(value) = value.filter(|v| !text::is_null_or_white_space(Some(v))) else { return String::new() };
        let kept: String = value
            .chars()
            .filter_map(|c| {
                if text::is_white_space(c) {
                    Some(' ')
                } else if !text::is_control(c) && !text::is_format(c) {
                    Some(c)
                } else {
                    None
                }
            })
            .collect();
        let joined = text::collapse_spaces(&kept);
        if text::utf16_len(&joined) <= MAX_LENGTH {
            return joined;
        }
        text::truncate(&joined, MAX_LENGTH).trim_end_matches(text::is_white_space).to_owned()
    }

    fn stem(executable_name: Option<&str>) -> &str {
        let Some(name) = executable_name.filter(|n| !text::is_null_or_white_space(Some(n))) else { return "" };
        let trimmed = text::trim(name);
        let name = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
        match name.len().checked_sub(4) {
            Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".exe") => &name[..at],
            _ => name,
        }
    }
}

/// Como um canal de texto avisa neste PC. O valor vai nas configurações: não mudar os números.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ChannelNotifyMode {
    /// Toda mensagem nova conta (bolinha, som e aviso).
    #[default]
    All = 0,
    /// Só as mensagens que chamam você (@seu nome ou @todos) contam.
    MentionsOnly = 1,
    /// Nenhuma mensagem conta: sem bolinha, som nem aviso. A conversa continua chegando e dá para ler abrindo o canal.
    Muted = 2,
}

impl ChannelNotifyMode {
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::All),
            1 => Some(Self::MentionsOnly),
            2 => Some(Self::Muted),
            _ => None,
        }
    }
}

/// As escolhas de aviso por canal (só deste PC): a chave, as regras e os textos.
pub mod channel_notifications {
    use super::*;

    pub const MAX_ENTRIES: usize = 512;
    pub const MAX_KEY_LENGTH: usize = 96;

    /// A chave de um canal: o servidor por rede (ou "rede" na sala da rede) e o nome do canal nos pacotes.
    pub fn key(server_id: Option<Uuid>, channel: Option<&str>) -> String {
        let server = match server_id {
            Some(id) if !id.is_nil() => id.simple().to_string(),
            _ => "rede".to_owned(),
        };
        format!("{server}|{}", text::lower_invariant(text::trim(channel.unwrap_or(""))))
    }

    /// A mensagem conta (bolinha de não lida, som e aviso) neste modo.
    pub fn counts(mode: ChannelNotifyMode, mentions_me: bool) -> bool {
        match mode {
            ChannelNotifyMode::Muted => false,
            ChannelNotifyMode::MentionsOnly => mentions_me,
            ChannelNotifyMode::All => true,
        }
    }

    /// O modo guardado para a chave (um número que não existe vale "Tudo").
    pub fn get(choices: Option<&[(String, u8)]>, key: &str) -> ChannelNotifyMode {
        choices
            .and_then(|c| c.iter().find(|(k, _)| k == key))
            .and_then(|(_, v)| ChannelNotifyMode::from_byte(*v))
            .unwrap_or_default()
    }

    /// Guarda só as chaves que fazem sentido e os modos que existem (e não guarda "Tudo", que é o normal), na ordem em
    /// que vieram e até `MAX_ENTRIES`.
    pub fn normalize(choices: Option<&[(String, u8)]>) -> Vec<(String, u8)> {
        let mut clean: Vec<(String, u8)> = Vec::new();
        for (key, value) in choices.unwrap_or_default() {
            if clean.len() >= MAX_ENTRIES {
                break;
            }
            let length = text::utf16_len(key);
            if length == 0 || length > MAX_KEY_LENGTH || !key.contains('|') || *value == 0 || ChannelNotifyMode::from_byte(*value).is_none() {
                continue;
            }
            match clean.iter_mut().find(|(k, _)| k == key) {
                Some(entry) => entry.1 = *value,
                None => clean.push((key.clone(), *value)),
            }
        }
        clean
    }

    pub fn label(mode: ChannelNotifyMode) -> &'static str {
        match mode {
            ChannelNotifyMode::MentionsOnly => "Só menções",
            ChannelNotifyMode::Muted => "Silenciado",
            ChannelNotifyMode::All => "Todas as mensagens",
        }
    }

    pub fn description(mode: ChannelNotifyMode) -> &'static str {
        match mode {
            ChannelNotifyMode::MentionsOnly => "Só avisa quando chamam você (@seu nome ou @todos).",
            ChannelNotifyMode::Muted => "Sem bolinha, som nem aviso deste canal.",
            ChannelNotifyMode::All => "Bolinha, som e aviso a cada mensagem nova.",
        }
    }
}

/// Os modificadores de um atalho (os mesmos bits do C#).
pub mod hotkey_modifiers {
    pub const NONE: u8 = 0;
    pub const ALT: u8 = 1;
    pub const CONTROL: u8 = 2;
    pub const SHIFT: u8 = 4;
    pub const WINDOWS: u8 = 8;
}

/// Um atalho global como texto ("Ctrl+Shift+M"): modificadores e uma tecla. Sempre com pelo menos um modificador,
/// para não tomar uma tecla comum do teclado de todos os apps.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    /// Os bits de `hotkey_modifiers`.
    pub modifiers: u8,
    pub key: String,
}

/// Nomes de tecla aceitos além de letras, números e F1 a F24.
const NAMED_KEYS: [&str; 20] = [
    "Space", "Enter", "Tab", "Insert", "Delete", "Home", "End", "PageUp", "PageDown", "Up", "Down", "Left", "Right", "OemTilde",
    "OemMinus", "OemPlus", "OemComma", "OemPeriod", "Pause", "Scroll",
];

impl HotkeySpec {
    pub const MAX_LENGTH: usize = 40;

    pub fn parse(value: Option<&str>) -> Option<Self> {
        use hotkey_modifiers::*;
        let value = value.filter(|v| !text::is_null_or_white_space(Some(v)) && text::utf16_len(v) <= Self::MAX_LENGTH)?;
        let mut modifiers = NONE;
        let mut key: Option<String> = None;
        for raw in value.split('+').map(text::trim) {
            if raw.is_empty() {
                return None;
            }
            let modifier = match text::lower_invariant(raw).as_str() {
                "ctrl" | "control" => CONTROL,
                "alt" => ALT,
                "shift" => SHIFT,
                "win" | "windows" => WINDOWS,
                _ => NONE,
            };
            if modifier != NONE {
                if modifiers & modifier != 0 {
                    return None;
                }
                modifiers |= modifier;
                continue;
            }
            if key.is_some() || !is_key_name(raw) {
                return None;
            }
            key = Some(normalize_key(raw));
        }
        let key = key?;
        (modifiers != NONE).then_some(Self { modifiers, key })
    }

    /// O texto de um atalho já limpo, ou vazio se não vale.
    pub fn clean(value: Option<&str>) -> String {
        Self::parse(value).map(|s| s.to_string()).unwrap_or_default()
    }
}

/// O texto de volta, sempre na mesma ordem (Ctrl, Alt, Shift, Win, tecla).
impl std::fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use hotkey_modifiers::*;
        let mut parts: Vec<&str> = Vec::with_capacity(5);
        for (bit, name) in [(CONTROL, "Ctrl"), (ALT, "Alt"), (SHIFT, "Shift"), (WINDOWS, "Win")] {
            if self.modifiers & bit != 0 {
                parts.push(name);
            }
        }
        parts.push(&self.key);
        f.write_str(&parts.join("+"))
    }
}

fn is_key_name(name: &str) -> bool {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && !text::is_supplementary(c)
    {
        return c.is_ascii_alphanumeric();
    }
    if NAMED_KEYS.iter().any(|k| k.eq_ignore_ascii_case(name)) {
        return true;
    }
    matches!(name.as_bytes()[0], b'F' | b'f') && text::parse_int(&name[1..]).is_some_and(|n| (1..=24).contains(&n))
}

fn normalize_key(name: &str) -> String {
    if text::utf16_len(name) == 1 {
        return name.to_ascii_uppercase();
    }
    if matches!(name.as_bytes()[0], b'F' | b'f') && text::parse_int(&name[1..]).is_some() {
        return format!("F{}", &name[1..]);
    }
    NAMED_KEYS.iter().find(|k| k.eq_ignore_ascii_case(name)).map(|k| (*k).to_owned()).unwrap_or_default()
}

pub const MIN_IDLE_MINUTES: i32 = 1;
pub const MAX_IDLE_MINUTES: i32 = 240;
pub const DEFAULT_IDLE_MINUTES: i32 = 10;

/// Limita os minutos de inatividade (0 = nunca por inatividade).
pub fn clean_idle_minutes(minutes: i32) -> i32 {
    if minutes <= 0 { 0 } else { minutes.clamp(MIN_IDLE_MINUTES, MAX_IDLE_MINUTES) }
}

/// O status que vale agora (`idle_for` em ticks de 100 ns, como o `TimeSpan`). Só o Disponível vira Ausente sozinho
/// (quem escolheu Não perturbar ou Invisível não é mexido), e não vira enquanto a pessoa está ocupada sem teclado nem
/// mouse (na voz, transmitindo).
pub fn effective_status(chosen: UserStatus, idle_for: i64, idle_minutes: i32, busy: bool) -> UserStatus {
    if chosen != UserStatus::Available {
        return chosen;
    }
    let minutes = clean_idle_minutes(idle_minutes);
    if minutes == 0 || busy {
        return UserStatus::Available;
    }
    if idle_for >= minutes as i64 * 600_000_000 { UserStatus::Idle } else { UserStatus::Available }
}

/// Não perturbar: sem som nem aviso de mensagem neste PC.
pub fn silences_notifications(status: UserStatus) -> bool {
    status == UserStatus::DoNotDisturb
}

/// A atividade que vai para os outros: só com a opção ligada, e nunca com o status Invisível (a pessoa não quer ser
/// vista) nem sem nome.
pub fn published_activity(show_activity: bool, status: UserStatus, detected: Option<&str>) -> Option<&str> {
    detected.filter(|d| show_activity && status != UserStatus::Invisible && !text::is_null_or_white_space(Some(d)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoticeSource {
    DirectMessage,
    ChannelMessage,
    PersonLive,
    Mention,
    FriendRequest,
    FriendAccepted,
    RemoteControl,
    Call,
    MissedCall,
    FileReceived,
}

/// Se um evento da sala vira som e aviso na tela. `quiet` (1.8.0): o aviso aparece de forma discreta (sem som nem
/// destaque); é o caso dos pedidos críticos com Não perturbar ligado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoticeDecision {
    pub sound: bool,
    pub toast: bool,
    pub quiet: bool,
}

impl NoticeDecision {
    pub const NONE: Self = Self { sound: false, toast: false, quiet: false };

    fn new(sound: bool, toast: bool) -> Self {
        Self { sound, toast, quiet: false }
    }
}

/// As preferências de aviso (vêm das configurações) numa coisa só.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotificationPreferences {
    pub direct: bool,
    pub channel: bool,
    pub live: bool,
    pub friends: bool,
    pub message_sounds: bool,
    pub friend_sounds: bool,
    pub critical_sounds: bool,
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self { direct: true, channel: true, live: true, friends: true, message_sounds: true, friend_sounds: true, critical_sounds: true }
    }
}

/// Pedidos que esperam resposta (controle remoto, chamada): passam pelo Não perturbar e nunca são limitados.
pub fn is_critical(source: NoticeSource) -> bool {
    matches!(source, NoticeSource::RemoteControl | NoticeSource::Call)
}

/// Não perturbar corta som e aviso de tudo, MENOS pedido de controle remoto e chamada: esses aparecem sempre, só que
/// de forma discreta (sem som), porque quem pediu espera resposta. Fora do Não perturbar, cada tipo pode ser
/// desligado; uma menção avisa mesmo com "mensagens dos canais" desligado. O aviso sempre vai para a central.
pub fn decide(source: NoticeSource, status: UserStatus, prefs: NotificationPreferences) -> NoticeDecision {
    let dnd = silences_notifications(status);
    if is_critical(source) {
        return if dnd { NoticeDecision { sound: false, toast: true, quiet: true } } else { NoticeDecision::new(prefs.critical_sounds, true) };
    }
    if dnd {
        return NoticeDecision::NONE;
    }
    match source {
        NoticeSource::DirectMessage => NoticeDecision::new(prefs.message_sounds, prefs.direct),
        NoticeSource::ChannelMessage => NoticeDecision::new(prefs.message_sounds, prefs.channel),
        NoticeSource::Mention => NoticeDecision::new(prefs.message_sounds, true),
        NoticeSource::PersonLive => NoticeDecision::new(false, prefs.live),
        NoticeSource::FriendRequest | NoticeSource::FriendAccepted => NoticeDecision::new(prefs.friends && prefs.friend_sounds, prefs.friends),
        NoticeSource::FileReceived | NoticeSource::MissedCall => NoticeDecision::new(false, true),
        NoticeSource::RemoteControl | NoticeSource::Call => NoticeDecision::NONE,
    }
}

/// A forma antiga (1.7.0), sem as preferências novas.
pub fn decide_legacy(source: NoticeSource, status: UserStatus, direct: bool, channel: bool, live: bool, message_sounds: bool) -> NoticeDecision {
    decide(source, status, NotificationPreferences { direct, channel, live, message_sounds, ..NotificationPreferences::default() })
}

/// De onde vem o aviso de cada tipo da central (`None`: só fica na central, sem som nem pop-up: versão, firewall).
pub fn source_of(kind: NotificationKind) -> Option<NoticeSource> {
    Some(match kind {
        NotificationKind::DIRECT_MESSAGE => NoticeSource::DirectMessage,
        NotificationKind::CHANNEL_MESSAGE => NoticeSource::ChannelMessage,
        NotificationKind::MENTION => NoticeSource::Mention,
        NotificationKind::FRIEND_REQUEST => NoticeSource::FriendRequest,
        NotificationKind::FRIEND_ACCEPTED => NoticeSource::FriendAccepted,
        NotificationKind::REMOTE_CONTROL_REQUEST => NoticeSource::RemoteControl,
        NotificationKind::INCOMING_CALL => NoticeSource::Call,
        NotificationKind::MISSED_CALL => NoticeSource::MissedCall,
        NotificationKind::PERSON_LIVE => NoticeSource::PersonLive,
        NotificationKind::FILE_RECEIVED => NoticeSource::FileReceived,
        _ => return None,
    })
}
