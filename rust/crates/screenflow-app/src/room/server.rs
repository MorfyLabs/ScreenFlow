//! Uma sala vista pela tela (`RoomServer.cs`): as pessoas, os canais, as conversas e as não lidas, por cima da sala em
//! funcionamento ([`NetworkRoom`]). Só a thread da tela mexe aqui; o que a rede avisa chega pelo [`super::service`].

use super::rows::{self, ChannelSource, Conversation, Person, VoiceState};
use super::space::{Space, lock};
use crate::model::Connection;
use screenflow_netroom::{NetworkRoom, RoomServerState};
use screenflow_room::channels::{self, RoomChannel, RoomChannelKind};
use screenflow_room::packet::{ChatImage, RoomChatMessage};
use screenflow_room::presence::{ChannelNotifyMode, channel_notifications};
use screenflow_room::net_time::NetTime;
use screenflow_room::room_state::RoomPeer;
use screenflow_room::server::RoomChannelOperation;
use screenflow_room::spaces::SpaceChannel;
use screenflow_server::channel_store;
use screenflow_room::{attachments::{ChatFile, ChatReply, ChatSticker, ChatVoice}, call, log, mentions};
use screenflow_settings::settings::{AppSettings, SettingsStore};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

/// Quantas vezes seguir um canal renomeado (e renomeado de novo).
const MAX_RENAME_HOPS: usize = 8;

/// Um canal de texto e a conversa dele.
#[derive(Clone, Debug)]
pub struct TextRow {
    pub channel: RoomChannel,
    pub talk: Conversation,
    pub unread: u32,
    pub notify: ChannelNotifyMode,
    pub source: ChannelSource,
}

/// Um canal de voz e quem está nele.
#[derive(Clone, Debug)]
pub struct VoiceRow {
    pub channel: RoomChannel,
    pub source: ChannelSource,
    /// Em ordem de nome, você incluído.
    pub members: Vec<VoiceState>,
    /// Você está neste canal.
    pub current: bool,
}

/// Uma mensagem de outra pessoa, num canal que avisa.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrived {
    pub message: RoomChatMessage,
    /// O canal em que ela apareceu (o nome de agora, se ele foi renomeado; num servidor por rede, o id dele).
    pub channel: String,
    /// O nome do canal como aparece.
    pub channel_name: String,
    pub mentions_me: bool,
    /// O canal já está aberto na frente de quem usa.
    pub showing: bool,
}

/// Uma sala: a da rede ou, com [`Space`], um servidor por rede. Nele os canais são de todo mundo e as linhas daqui usam o
/// id do canal no lugar do nome ([`Server::display_name`] diz o nome).
pub struct Server {
    pub(super) self_id: Uuid,
    pub(super) space: Option<Space>,
    /// O número desta abertura da sala: o que chega de uma sala já fechada não conta.
    pub(super) serial: u64,
    pub(super) room: Option<Arc<NetworkRoom>>,
    /// Quem está na sala, em ordem de nome (inclusive quem está Invisível).
    pub(super) peers: Vec<RoomPeer>,
    /// Quem aparece na lista.
    people: Vec<Person>,
    /// Os canais de texto pela chave do nome. Um canal que saiu da lista continua aqui enquanto tiver conversa.
    text: HashMap<String, TextRow>,
    /// Os canais da lista, em ordem.
    listed: Vec<String>,
    voice: Vec<VoiceRow>,
    /// O canal de texto aberto (a chave).
    current: String,
    /// Canais renomeados: a chave do nome antigo e o nome novo. O que ainda chega no nome antigo vai para o novo.
    renamed: HashMap<String, String>,
    /// Os canais de voz com gente (aparecem na lista mesmo que quem criou tenha saído).
    voice_in_use: Vec<String>,
    /// Fora da voz, o canal em que o Entrar põe você.
    suggested: String,
    /// Os canais do servidor ScreenFlow, com a sala indo por ele.
    on_server: Vec<RoomChannel>,
}

/// O volume de alguém só para você (0 = silenciada, 1 = normal, até 2).
pub fn peer_volume(settings: &AppSettings, id: Uuid) -> f64 {
    let key = id.simple().to_string();
    settings.peer_volumes.iter().find(|(peer, _)| *peer == key).map_or(1.0, |(_, volume)| *volume)
}

/// O que vai numa mensagem além do texto.
#[derive(Default)]
pub struct Extras {
    pub image: Option<ChatImage>,
    pub file: Option<ChatFile>,
    pub voice: Option<ChatVoice>,
    pub sticker: Option<ChatSticker>,
}

/// Grava as configurações; o que não deu vai para o registro.
pub(super) fn save(store: &mut SettingsStore, what: &str) {
    if let Err(error) = store.save() {
        log::warn(&format!("Não deu para guardar {what}: {error}"));
    }
}

fn text_key(name: Option<&str>) -> String {
    channels::key(Some(&text_name(name)))
}

/// O nome limpo de um canal de texto; vazio ou nenhum é o #geral.
fn text_name(name: Option<&str>) -> String {
    if channels::is_default_text(name) {
        return channels::DEFAULT_TEXT_NAME.into();
    }
    let clean = channels::clean_name(RoomChannelKind::Text, name);
    if clean.is_empty() { channels::DEFAULT_TEXT_NAME.into() } else { clean }
}

impl Server {
    pub fn new(self_id: Uuid, settings: &AppSettings, space: Option<Space>) -> Self {
        let mut server = Self {
            self_id,
            space,
            serial: 0,
            room: None,
            peers: Vec::new(),
            people: Vec::new(),
            text: HashMap::new(),
            listed: Vec::new(),
            voice: Vec::new(),
            current: text_key(None),
            renamed: HashMap::new(),
            voice_in_use: Vec::new(),
            suggested: channels::DEFAULT_VOICE_NAME.into(),
            on_server: Vec::new(),
        };
        server.text_row(settings, None);
        server.rebuild(settings);
        server
    }

    // ───────────────────────── O que a tela mostra ─────────────────────────

    pub fn room(&self) -> Option<&Arc<NetworkRoom>> {
        self.room.as_ref()
    }

    /// O nome do servidor (nada: a sala da rede).
    pub fn name(&self) -> Option<&str> {
        self.space.as_ref().map(Space::name)
    }

    /// O nome que aparece, com a sala da rede.
    pub fn title(&self) -> &str {
        self.name().unwrap_or("Sala da rede")
    }

    /// O id do servidor (nada: a sala da rede).
    pub fn id(&self) -> Option<Uuid> {
        self.space.as_ref().map(|space| space.info.id)
    }

    pub fn space(&self) -> Option<&Space> {
        self.space.as_ref()
    }

    /// Um servidor sem nenhum canal de texto: não há onde escrever.
    pub fn has_no_text_channel(&self) -> bool {
        self.is_space() && self.current().channel.is_default()
    }

    /// Alguém que está aqui agora.
    pub fn person(&self, id: Uuid) -> Option<&Person> {
        self.people.iter().find(|person| person.id == id)
    }

    pub fn people(&self) -> &[Person] {
        &self.people
    }

    /// Os canais de texto da lista, em ordem.
    pub fn text_channels(&self) -> impl Iterator<Item = &TextRow> {
        self.listed.iter().filter_map(|key| self.text.get(key))
    }

    pub fn voice_channels(&self) -> &[VoiceRow] {
        &self.voice
    }

    /// O canal de texto aberto.
    pub fn current(&self) -> &TextRow {
        &self.text[&self.current]
    }

    /// Um canal de texto pela chave (o id dele na tela).
    pub fn text_by_key(&self, key: &str) -> Option<&TextRow> {
        self.text.get(key)
    }

    pub fn is_current(&self, row: &TextRow) -> bool {
        row.channel.key() == self.current
    }

    /// As mensagens de outras pessoas que chegaram sem ninguém ver, em todos os canais.
    pub fn unread(&self) -> u32 {
        self.text.values().map(|row| row.unread).sum()
    }

    /// A sala vai pelo servidor ScreenFlow (mesmo que ainda esteja entrando nele).
    pub fn via_server(&self) -> bool {
        self.room.as_ref().is_some_and(|room| room.via_server())
    }

    /// A sala está mesmo passando pelo servidor ScreenFlow agora (conectada a ele, e não só configurada).
    pub fn on_screenflow_server(&self) -> bool {
        self.room.as_ref().is_some_and(|room| {
            if self.is_space() { room.relayed_peers() > 0 } else { room.server_status().is_some_and(|status| status.state == RoomServerState::Connected) }
        })
    }

    /// Indo pelo servidor ScreenFlow: conectada a ele agora ou ainda tentando. Nada: não passa por um.
    pub fn server_link(&self) -> Option<bool> {
        let room = self.room.as_ref().filter(|room| room.via_server())?;
        Some(room.server_status().is_some_and(|status| status.state == RoomServerState::Connected))
    }

    /// A sala abriu e está funcionando.
    pub fn is_available(&self) -> bool {
        self.room.as_ref().is_some_and(|room| room.is_running())
    }

    /// Por que a sala não está funcionando; nada quando está.
    pub fn error(&self) -> Option<String> {
        if let Some(space) = &self.space {
            if !space.info.connected {
                return Some("Este servidor está desconectado. Clique com o botão direito nele e escolha Conectar.".into());
            }
            if space.info.secret.is_none() {
                return Some("A chave deste servidor não abriu neste PC. Edite a rede (botão direito no servidor) e digite a senha de novo.".into());
            }
        }
        match &self.room {
            Some(room) if room.is_running() => None,
            room if self.is_space() => Some(room.as_ref().and_then(|r| r.error()).unwrap_or_else(|| "O servidor ainda não abriu.".into())),
            room => Some(room.as_ref().and_then(|r| r.error()).unwrap_or_else(|| "A sala da rede ainda não abriu.".into())),
        }
    }

    pub fn connection(&self) -> Connection {
        let space = self.space.as_ref();
        if space.is_some_and(|s| !s.info.connected) {
            Connection::Disconnected
        } else if space.is_some_and(|s| s.info.secret.is_none()) {
            Connection::NeedsKey
        } else if !self.is_available() {
            Connection::Failed
        } else if space.is_some_and(|s| s.info.manual_peers.is_empty() && !s.has_adapters()) && !self.room.as_ref().is_some_and(|room| room.relayed()) {
            Connection::NoNetwork
        } else if self.people.is_empty() {
            Connection::Searching
        } else {
            Connection::Online
        }
    }

    /// Quantas pessoas estão na sala agora, você incluído.
    pub fn online_count(&self) -> usize {
        self.people.len() + usize::from(self.is_available())
    }

    /// Quantas pessoas estão numa versão sem canais (1.2 ou mais antiga): só veem o #geral.
    pub fn old_version_count(&self) -> usize {
        self.peers.iter().filter(|peer| !peer.presence.supports_channels()).count()
    }

    pub fn in_voice(&self) -> bool {
        self.room.as_ref().is_some_and(|room| room.in_voice())
    }

    /// O canal de voz em que você está.
    pub fn voice_channel(&self) -> Option<String> {
        self.room.as_ref().and_then(|room| room.voice_channel())
    }

    /// O canal em que o Entrar põe você: o que tem mais gente, senão o último em que você esteve.
    pub fn suggested_voice_channel(&self) -> &str {
        &self.suggested
    }

    /// O ping médio até quem está no seu canal de voz; nada fora da voz, sozinho ou sem resposta.
    pub fn voice_ping(&self) -> Option<f64> {
        let room = self.room.as_ref()?;
        let channel = room.voice_channel()?;
        let here = self.peers.iter().filter(|peer| peer.presence.in_voice_channel(Some(&channel)));
        let pings: Vec<f64> = here.filter_map(|peer| room.ping_to(peer.id)).collect();
        (!pings.is_empty()).then(|| pings.iter().sum::<f64>() / pings.len() as f64)
    }

    // ───────────────────────── Ciclo de vida ─────────────────────────

    /// A sala abriu (ou tentou abrir): volta para o canal de texto em que você estava.
    pub fn attach(&mut self, room: Arc<NetworkRoom>, store: &mut SettingsStore) {
        self.room = Some(room);
        let last = match &self.space {
            Some(space) => space.info.last_text_channel.clone(),
            None => store.current.last_text_channel.clone(),
        };
        if let Some(last) = last {
            self.select_text(store, Some(&last), false);
        }
        self.refresh(&store.current);
        self.ensure_text(store);
    }

    /// Mostra as mensagens guardadas deste servidor.
    pub(super) fn show_history(&mut self, settings: &AppSettings, messages: Vec<RoomChatMessage>) {
        for mut message in messages {
            message.history = true;
            self.show_message(settings, message, false);
        }
    }

    /// Tudo o que está nas conversas agora, em ordem.
    pub(super) fn kept_messages(&self) -> Vec<RoomChatMessage> {
        let mut all: Vec<RoomChatMessage> = self.text.values().flat_map(|row| row.talk.messages().iter().cloned()).collect();
        all.sort_by_key(|message| message.time_ms);
        all
    }

    /// Avisa que saiu e fecha a sala. As conversas continuam na tela.
    pub fn stop(&mut self, settings: &AppSettings) {
        if let Some(room) = self.detach(settings) {
            room.stop();
        }
    }

    /// Larga a sala, para quem chamou fechar.
    pub(super) fn detach(&mut self, settings: &AppSettings) -> Option<Arc<NetworkRoom>> {
        let room = self.room.take();
        self.refresh(settings);
        room
    }

    /// Relê quem está na sala e na voz.
    pub fn refresh(&mut self, settings: &AppSettings) {
        let Some(room) = self.room.clone() else {
            self.peers.clear();
            self.people.clear();
            return self.show_voice(settings, Vec::new());
        };
        let before = std::mem::replace(&mut self.peers, room.peers());
        if !self.is_space() && !room.via_server() {
            // Na sala direta, quem criou o canal muda o nome dele: a conversa vai junto.
            let changes: Vec<_> = (self.peers.iter())
                .filter_map(|peer| Some((before.iter().find(|p| p.id == peer.id)?.presence.created_channels(), peer.presence.created_channels())))
                .filter(|(old, new)| old != new)
                .map(|(old, new)| (old.to_vec(), new.to_vec()))
                .collect();
            for (old, new) in changes {
                self.follow_renames(settings, &old, &new);
            }
        }
        self.people = self.peers.iter().filter(|peer| rows::is_shown(peer)).map(|peer| Person::new(peer, |channel| self.voice_name(channel))).collect();
        self.observe_members();

        let mut members: Vec<(String, VoiceState)> = Vec::new();
        for peer in &self.peers {
            if let Some(channel) = peer.presence.current_voice_channel() {
                members.push((channel.to_owned(), VoiceState::of(peer, peer_volume(settings, peer.id), false)));
            }
        }
        if let Some(channel) = room.voice_channel() {
            let me = VoiceState {
                id: self.self_id,
                name: settings.device_name.clone(),
                muted: room.muted() || room.deafened(),
                deafened: room.deafened(),
                me: true,
                live: false,
                party: false,
                volume: 1.0,
                speaking: false,
                preview: None,
            };
            members.push((channel, me));
        }
        self.show_voice(settings, members);
    }

    /// Quem está falando agora no seu canal de voz. Devolve se mudou.
    pub fn update_speaking(&mut self) -> bool {
        let Some(room) = &self.room else { return false };
        let me = room.voice().is_some_and(|voice| voice.is_speaking());
        let others = room.speaking();
        let mut changed = false;
        for row in &mut self.voice {
            for member in &mut row.members {
                let speaking = row.current && if member.me { me } else { others.contains(&member.id) };
                changed |= std::mem::replace(&mut member.speaking, speaking) != speaking;
            }
        }
        changed
    }

    /// Quem está em cada canal de voz e o canal sugerido.
    fn show_voice(&mut self, settings: &AppSettings, mut members: Vec<(String, VoiceState)>) {
        let own = self.voice_channel();
        // O canal de uma chamada privada só aparece para quem está dentro dele.
        members.retain(|(channel, _)| !call::is_call_channel(Some(channel)) || channels::same_name(Some(channel), own.as_deref()));
        self.voice_in_use = members.iter().map(|(channel, _)| channel.clone()).collect();
        self.rebuild(settings);
        for row in &mut self.voice {
            let key = row.channel.key();
            row.members = members.iter().filter(|(channel, _)| channels::key(Some(channel)) == key).map(|(_, state)| state.clone()).collect();
            row.members.sort_by(|a, b| rows::by_name(&a.name, &b.name));
            row.current = own.as_deref().is_some_and(|own| channels::key(Some(own)) == key);
        }
        let counts: Vec<(String, usize)> = self.voice.iter().map(|row| (row.channel.name.clone(), row.members.len())).collect();
        let last = match &self.space {
            Some(space) => space.info.last_voice_channel.as_deref(),
            None => settings.last_voice_channel.as_deref(),
        };
        self.suggested = rows::suggested_voice_channel(&counts, last);
    }

    // ───────────────────────── Canais ─────────────────────────

    /// A linha de um canal de texto, criada na primeira vez.
    fn text_row(&mut self, settings: &AppSettings, name: Option<&str>) -> &mut TextRow {
        let (clean, server) = (text_name(name), self.id());
        self.text.entry(channels::key(Some(&clean))).or_insert_with(|| TextRow {
            notify: channel_notifications::get(Some(&settings.channel_notifications), &channel_notifications::key(server, Some(&clean))),
            channel: RoomChannel::new(RoomChannelKind::Text, clean),
            talk: Conversation::default(),
            unread: 0,
            source: ChannelSource::Unknown,
        })
    }

    /// Monta as listas de canais: os padrão, os seus, os que o pessoal da sala criou, os de texto com conversa (mesmo que
    /// quem criou tenha saído) e os de voz com gente.
    fn rebuild(&mut self, settings: &AppSettings) {
        if let Some((text, voice)) = self.space.as_ref().map(|space| {
            let table = lock(&space.table);
            let rows = |kind| table.visible(kind).into_iter().map(|c| c.id).collect::<Vec<_>>();
            (rows(RoomChannelKind::Text), rows(RoomChannelKind::Voice))
        }) {
            return self.rebuild_space(settings, text, voice);
        }
        let server = self.via_server();
        // Pelo servidor ScreenFlow, os canais são os dele: os de cada pessoa só valem na sala direta.
        let mine: &[RoomChannel] = if server { &[] } else { &settings.my_channels };
        let on_server: &[RoomChannel] = if server { &self.on_server } else { &[] };
        let mut created: Vec<RoomChannel> = Vec::new();
        let mut owners: HashMap<(RoomChannelKind, String), &str> = HashMap::new();
        for channel in mine {
            created.push(channel.clone());
            owners.entry((channel.kind, channel.key())).or_insert(&settings.device_name);
        }
        created.extend_from_slice(on_server);
        if !server {
            for peer in &self.peers {
                for channel in peer.presence.created_channels() {
                    created.push(channel.clone());
                    owners.entry((channel.kind, channel.key())).or_insert(&peer.presence.name);
                }
            }
        }
        for (key, row) in &self.text {
            if !row.talk.is_empty() || *key == self.current {
                created.push(row.channel.clone());
            }
        }
        for name in &self.voice_in_use {
            let clean = channels::clean_name(RoomChannelKind::Voice, Some(name));
            if !clean.is_empty() {
                created.push(RoomChannel::new(RoomChannelKind::Voice, clean));
            }
        }
        let source = |channel: &RoomChannel| {
            if channel.is_default() {
                ChannelSource::Default
            } else if on_server.iter().any(|c| c.same(channel)) {
                ChannelSource::OnServer
            } else if mine.iter().any(|c| c.same(channel)) {
                ChannelSource::Mine
            } else {
                owners.get(&(channel.kind, channel.key())).map_or(ChannelSource::Unknown, |owner| ChannelSource::Owner((*owner).to_owned()))
            }
        };
        let text: Vec<_> = channels::merge(RoomChannelKind::Text, &created).into_iter().map(|c| (source(&c), c)).collect();
        let voice: Vec<_> = channels::merge(RoomChannelKind::Voice, &created).into_iter().map(|c| (source(&c), c)).collect();

        self.show_channels(settings, text, voice);
    }

    /// Os canais de um servidor por rede: os da tabela dele (a voz de uma chamada privada, só enquanto você está nela).
    fn rebuild_space(&mut self, settings: &AppSettings, text: Vec<String>, mut voice: Vec<String>) {
        voice.extend(self.voice_in_use.iter().find(|name| call::is_call_channel(Some(name))).cloned());
        let source = ChannelSource::Space(self.title().to_owned());
        let rows = |kind, ids: Vec<String>| {
            ids.into_iter()
                .map(|id| {
                    let channel = match kind {
                        RoomChannelKind::Text if channels::is_default_text(Some(&id)) => channels::default_text(),
                        RoomChannelKind::Voice if channels::is_default_voice(Some(&id)) => channels::default_voice(),
                        _ => RoomChannel::new(kind, id),
                    };
                    (source.clone(), channel)
                })
                .collect()
        };
        let (text, voice) = (rows(RoomChannelKind::Text, text), rows(RoomChannelKind::Voice, voice));
        self.show_channels(settings, text, voice);
    }

    fn show_channels(&mut self, settings: &AppSettings, text: Vec<(ChannelSource, RoomChannel)>, voice: Vec<(ChannelSource, RoomChannel)>) {
        self.listed = text.iter().map(|(_, channel)| channel.key()).collect();
        for (source, channel) in text {
            self.text_row(settings, Some(&channel.name)).source = source;
        }
        // Um canal que saiu da lista sem conversa nenhuma não precisa ficar na memória.
        let (listed, current) = (&self.listed, &self.current);
        self.text.retain(|key, row| listed.contains(key) || !row.talk.is_empty() || key == current);
        let mut old = std::mem::take(&mut self.voice);
        self.voice = voice
            .into_iter()
            .map(|(source, channel)| match old.iter().position(|row| row.channel.same(&channel)) {
                Some(index) => VoiceRow { source, ..old.swap_remove(index) },
                None => VoiceRow { channel, source, members: Vec::new(), current: false },
            })
            .collect();
    }

    /// Abre um canal de texto (nada: o #geral) e marca como lido se o chat estiver na frente.
    pub fn select_text(&mut self, store: &mut SettingsStore, name: Option<&str>, front: bool) {
        let row = self.text_row(&store.current, name);
        let (key, last) = (row.channel.key(), (!row.channel.is_default()).then(|| row.channel.name.clone()));
        if key != self.current {
            self.current = key;
            self.rebuild(&store.current);
            if let Some(space) = &mut self.space {
                if space.info.last_text_channel != last {
                    space.info.last_text_channel = last;
                    space.mark_dirty();
                }
            } else if store.current.last_text_channel != last {
                store.current.last_text_channel = last;
                save(store, "o canal aberto");
            }
        }
        if front {
            self.mark_read();
        }
    }

    /// Marca como lido o canal aberto (o chat está na frente).
    pub fn mark_read(&mut self) {
        if let Some(row) = self.text.get_mut(&self.current) {
            row.unread = 0;
        }
    }

    /// Marca como lido um canal que não está aberto (o menu dele).
    pub fn mark_channel_read(&mut self, key: &str) {
        if let Some(row) = self.text.get_mut(key) {
            row.unread = 0;
        }
    }

    /// Um servidor por rede (e não a sala da rede).
    pub fn is_space(&self) -> bool {
        self.space.is_some()
    }

    /// O nome do canal como ele aparece.
    pub fn display_name(&self, channel: &RoomChannel) -> String {
        let shown = self.space.as_ref().and_then(|space| lock(&space.table).name_of(channel.kind, Some(&channel.name)));
        shown.unwrap_or_else(|| channel.name.clone())
    }

    /// O nome de um canal de voz como ele aparece.
    pub fn voice_name(&self, channel: &str) -> String {
        self.display_name(&RoomChannel::new(RoomChannelKind::Voice, channel))
    }

    /// Um servidor não tem o #geral: sem um canal aberto que exista, abre o primeiro (ou fica sem nenhum).
    pub(super) fn ensure_text(&mut self, store: &mut SettingsStore) {
        let Some(space) = &self.space else { return };
        let current = &self.current().channel;
        if !current.is_default() && lock(&space.table).name_of(RoomChannelKind::Text, Some(&current.name)).is_some() {
            return;
        }
        let first = self.text_channels().map(|row| &row.channel).find(|channel| !channel.is_default()).map(|channel| channel.name.clone());
        if first.is_some() || !current.is_default() {
            self.select_text(store, first.as_deref(), false);
        }
    }

    /// Os canais do servidor mudaram (aqui ou por alguém): quem estava numa voz apagada volta para a Geral.
    pub(super) fn space_channels_changed(&mut self, store: &mut SettingsStore) {
        let Some(space) = &mut self.space else { return };
        space.mark_dirty();
        if let Some(room) = &self.room
            && let Some(voice) = room.voice_channel().filter(|v| !channels::is_default_voice(Some(v)) && !call::is_call_channel(Some(v)))
            && lock(&space.table).name_of(RoomChannelKind::Voice, Some(&voice)).is_none()
        {
            room.move_voice(None);
        }
        self.refresh(&store.current);
        self.ensure_text(store);
    }

    /// Você mudou um canal do servidor: guarda, manda para todo mundo dele e atualiza a lista.
    fn space_channel_edited(&mut self, store: &mut SettingsStore, changed: SpaceChannel) {
        if let Some(room) = &self.room {
            room.publish_channels(&[changed]);
        }
        self.space_channels_changed(store);
    }

    /// O servidor (ou a sua voz nele) guarda o último canal de voz.
    pub(super) fn remember_voice(&mut self, last: Option<String>) {
        if let Some(space) = &mut self.space
            && space.info.last_voice_channel != last
        {
            space.info.last_voice_channel = last;
            space.mark_dirty();
        }
    }

    /// Dá para mudar o nome do canal e apagá-lo.
    pub fn can_edit(&self, channel: &RoomChannel) -> bool {
        let source = match channel.kind {
            RoomChannelKind::Text => self.text.get(&channel.key()).map(|row| &row.source),
            RoomChannelKind::Voice => self.voice.iter().find(|row| row.channel.same(channel)).map(|row| &row.source),
        };
        matches!(source, Some(ChannelSource::Mine | ChannelSource::OnServer | ChannelSource::Space(_)))
    }

    /// O maior cargo da pessoa neste servidor.
    pub fn role_title(&self, person: Uuid) -> Option<String> {
        let rules = self.rules()?;
        if rules.is_owner(person) {
            return Some("Dono".into());
        }
        let names: Vec<&str> = rules.roles_of(person).iter().map(|role| role.name.as_str()).collect();
        Some(if names.is_empty() { "Membro".into() } else { names.join(", ") })
    }

    /// Marca como lidos todos os canais (o menu do servidor).
    pub fn mark_all_read(&mut self) {
        for row in self.text.values_mut() {
            row.unread = 0;
        }
    }

    /// Como um canal de texto avisa: a escolha é só deste PC.
    pub fn set_channel_notify(&mut self, store: &mut SettingsStore, name: &str, mode: ChannelNotifyMode) {
        let key = channel_notifications::key(self.id(), Some(name));
        let choices = &mut store.current.channel_notifications;
        let known = choices.iter().position(|(channel, _)| *channel == key);
        match (mode, known) {
            (ChannelNotifyMode::All, Some(index)) => {
                choices.remove(index);
            }
            (ChannelNotifyMode::All, None) => {}
            (_, Some(index)) => choices[index].1 = mode as u8,
            (_, None) if choices.len() < channel_notifications::MAX_ENTRIES => choices.push((key, mode as u8)),
            _ => return,
        }
        save(store, "os avisos do canal");
        let row = self.text_row(&store.current, Some(name));
        row.notify = mode;
        // O canal silenciado não deixa a bolinha da mensagem antiga.
        if mode == ChannelNotifyMode::Muted {
            row.unread = 0;
        }
    }

    /// Cria um canal seu: aparece para todo mundo da sala enquanto você estiver nela. Um que já existe só é aberto.
    pub fn create_channel(&mut self, store: &mut SettingsStore, kind: RoomChannelKind, name: &str, front: bool) -> Result<(), String> {
        if let Some(space) = &self.space {
            // No servidor por rede, o canal fica guardado em todos os PCs dele (mesmo com você fora).
            let clean = channels::clean_name(kind, Some(name));
            let mut table = lock(&space.table);
            let same = table.visible(kind).into_iter().find(|c| channels::same_name(Some(&c.name), Some(&clean)));
            let (id, created) = match same {
                Some(same) => (same.id, None),
                None => {
                    let created = table.create(kind, Some(name), self.self_id, NetTime::now().to_unix_ms())?;
                    (created.id.clone(), Some(created))
                }
            };
            drop(table);
            if let Some(created) = created {
                self.space_channel_edited(store, created);
            }
            if kind == RoomChannelKind::Text {
                self.select_text(store, Some(&id), front);
            }
            return Ok(());
        }
        let Some(channel) = channels::create(kind, Some(name)) else { return Err("Escolha um nome com letras ou números.".into()) };
        // Um canal que só aparece pela conversa (o servidor já não tem) é criado de novo nele.
        let known = self.has_channel(&channel) && (!self.via_server() || channel.is_default() || self.on_server.iter().any(|c| c.same(&channel)));
        if !known && self.via_server() {
            self.renamed.remove(&channel.key());
            self.change_on_server(RoomChannelOperation::Create, &channel, None)?;
        } else if !known {
            if store.current.my_channels.len() >= channels::MAX_PER_PERSON {
                let max = channels::MAX_PER_PERSON;
                return Err(format!("Cada PC cria até {max} canais. Apague um dos seus (botão direito no canal) para criar outro."));
            }
            self.renamed.remove(&channel.key());
            store.current.my_channels.push(channel.clone());
            self.publish_mine(store);
        }
        if kind == RoomChannelKind::Text {
            self.select_text(store, Some(&channel.name), front);
        }
        Ok(())
    }

    /// Muda o nome de um canal seu. A conversa vai junto, e quem está na voz continua nele.
    pub fn rename_channel(&mut self, store: &mut SettingsStore, channel: &RoomChannel, name: &str) -> Result<(), String> {
        if let Some(space) = &self.space {
            // Só o nome que aparece muda: o canal, a conversa e quem está na voz continuam.
            let edited = lock(&space.table).rename(channel.kind, Some(&channel.name), Some(name), self.self_id, NetTime::now().to_unix_ms())?;
            self.space_channel_edited(store, edited);
            return Ok(());
        }
        if channel.is_default() {
            return Err("O #geral e a voz Geral não mudam de nome.".into());
        }
        let Some(renamed) = channels::create(channel.kind, Some(name)) else { return Err("Escolha um nome com letras ou números.".into()) };
        if renamed.same(channel) {
            if renamed.name == channel.name {
                return Ok(());
            }
        } else if renamed.is_default() || self.has_channel(&renamed) {
            return Err("Já existe um canal com esse nome.".into());
        }
        if self.via_server() {
            return self.change_on_server(RoomChannelOperation::Rename, channel, Some(&renamed));
        }
        let Some(index) = store.current.my_channels.iter().position(|c| c.same(channel)) else {
            return Err("Só quem criou o canal pode mudar o nome dele.".into());
        };
        store.current.my_channels[index] = renamed.clone();
        self.apply_rename(&store.current, channel, &renamed);
        self.follow_last_channels(store, channel, &renamed);
        self.publish_mine(store);
        Ok(())
    }

    /// Apaga um canal seu. Quem já conversou nele continua vendo a conversa até fechar o ScreenFlow.
    pub fn delete_channel(&mut self, store: &mut SettingsStore, channel: &RoomChannel, front: bool) -> Result<(), String> {
        if let Some(space) = &self.space {
            let deleted = lock(&space.table).delete(channel.kind, Some(&channel.name), self.self_id, NetTime::now().to_unix_ms())?;
            self.space_channel_edited(store, deleted);
            return Ok(());
        }
        if self.via_server() {
            return self.change_on_server(RoomChannelOperation::Delete, channel, None);
        }
        let before = store.current.my_channels.len();
        store.current.my_channels.retain(|c| !c.same(channel));
        if store.current.my_channels.len() == before {
            return Ok(());
        }
        let open = channel.kind == RoomChannelKind::Text && self.current().channel.same(channel);
        self.publish_mine(store);
        if open && self.current().talk.is_empty() {
            self.select_text(store, None, front);
        }
        Ok(())
    }

    /// Confere com as regras do servidor ScreenFlow e manda a mudança: os canais ficam guardados nele. A lista muda quando
    /// ele responde.
    fn change_on_server(&self, operation: RoomChannelOperation, channel: &RoomChannel, renamed: Option<&RoomChannel>) -> Result<(), String> {
        let connected = |room: &&Arc<NetworkRoom>| room.server_status().is_some_and(|status| status.state == RoomServerState::Connected);
        let Some(room) = self.room.as_ref().filter(connected) else {
            return Err("A sala ainda não entrou no servidor. Espere conectar para mexer nos canais.".into());
        };
        if let Some(problem) = channel_store::problem(&self.on_server, operation, channel, renamed) {
            return Err(problem);
        }
        if room.change_server_channel(operation, channel.kind, &channel.name, renamed.map(|c| c.name.as_str())) {
            Ok(())
        } else {
            Err("A sala ainda não entrou no servidor.".into())
        }
    }

    fn has_channel(&self, channel: &RoomChannel) -> bool {
        match channel.kind {
            RoomChannelKind::Text => self.listed.contains(&channel.key()),
            RoomChannelKind::Voice => self.voice.iter().any(|row| row.channel.same(channel)),
        }
    }

    /// Guarda os seus canais e conta para a sala.
    fn publish_mine(&mut self, store: &mut SettingsStore) {
        save(store, "os seus canais");
        if let Some(room) = &self.room {
            room.set_created_channels(&store.current.my_channels);
        }
        self.rebuild(&store.current);
    }

    /// Um canal que some junto com um que aparece, do mesmo tipo, é um canal renomeado.
    fn follow_renames(&mut self, settings: &AppSettings, before: &[RoomChannel], after: &[RoomChannel]) {
        for kind in [RoomChannelKind::Text, RoomChannelKind::Voice] {
            let only = |from: &[RoomChannel], other: &[RoomChannel]| -> Vec<RoomChannel> {
                from.iter().filter(|c| c.kind == kind && !other.iter().any(|o| o.same(c))).cloned().collect()
            };
            let (gone, added) = (only(before, after), only(after, before));
            match (gone.as_slice(), added.as_slice()) {
                ([old], [new]) => self.apply_rename(settings, old, new),
                // Um canal novo com o nome antigo de outro é outro canal: a conversa nova fica nele.
                _ => {
                    for channel in &added {
                        self.renamed.remove(&channel.key());
                    }
                }
            }
        }
    }

    fn apply_rename(&mut self, settings: &AppSettings, old: &RoomChannel, new: &RoomChannel) {
        if old.kind == RoomChannelKind::Voice {
            if let Some(room) = &self.room
                && let Some(current) = room.voice_channel()
                && channels::same_name(Some(&current), Some(&old.name))
            {
                room.move_voice(Some(&new.name));
            }
            return;
        }
        let (from, to) = (old.key(), new.key());
        self.renamed.remove(&to);
        if from == to {
            // Só a grafia mudou ("musica" para "música"): é o mesmo canal.
            if let Some(row) = self.text.get_mut(&from) {
                row.channel = new.clone();
            }
            return;
        }
        self.renamed.insert(from.clone(), new.name.clone());
        let Some(row) = self.text.remove(&from) else { return };
        let target = self.text_row(settings, Some(&new.name));
        target.unread += row.unread;
        target.talk.absorb(row.talk);
        if self.current == from {
            self.current = to;
        }
    }

    /// O último canal de texto e o de voz guardados seguem o nome novo.
    fn follow_last_channels(&self, store: &mut SettingsStore, old: &RoomChannel, new: &RoomChannel) {
        let last = match old.kind {
            RoomChannelKind::Text => &mut store.current.last_text_channel,
            RoomChannelKind::Voice => &mut store.current.last_voice_channel,
        };
        if last.as_deref().is_some_and(|name| channels::same_name(Some(name), Some(&old.name))) {
            *last = Some(new.name.clone());
        }
    }

    /// O servidor ScreenFlow entrou, saiu ou mudou os canais.
    pub fn server_changed(&mut self, settings: &AppSettings) {
        let Some(room) = self.room.clone() else { return };
        let channels = room.server_channels();
        let before = std::mem::replace(&mut self.on_server, channels.clone());
        if room.via_server() {
            self.follow_renames(settings, &before, &channels);
        }
        self.refresh(settings);
    }

    // ───────────────────────── Chat ─────────────────────────

    /// Manda no canal aberto. O texto só sai da caixa de escrever se isto der certo.
    pub fn send(&self, text: &str, image: Option<ChatImage>, reply: Option<ChatReply>) -> Result<(), String> {
        self.send_with(text, Extras { image, ..Default::default() }, reply)
    }

    /// O mesmo, com um arquivo, um áudio ou uma figurinha.
    pub fn send_with(&self, text: &str, extras: Extras, reply: Option<ChatReply>) -> Result<(), String> {
        if self.has_no_text_channel() {
            return Err("Crie um canal de texto no servidor para conversar.".into());
        }
        let refused = || self.error().unwrap_or_else(|| "A mensagem não foi enviada.".into());
        let room = self.room.as_ref().filter(|room| room.is_running()).ok_or_else(refused)?;
        let channel = &self.current().channel;
        let name = (!channel.is_default()).then_some(channel.name.as_str());
        room.send_chat(text, extras.image, name, extras.file, extras.voice, extras.sticker, reply).map(|_| ()).ok_or_else(refused)
    }

    /// Encaminhar: manda num canal de texto que não precisa ser o aberto.
    pub fn forward(&self, channel_key: &str, text: &str, extras: Extras) -> Result<(), String> {
        let row = self.text.get(channel_key).ok_or("esse canal não existe mais.")?;
        let room = self.room.as_ref().filter(|room| room.is_running()).ok_or("o servidor não está conectado.")?;
        let name = (!row.channel.is_default()).then_some(row.channel.name.as_str());
        room.send_chat_marked(text, extras.image, name, extras.file, extras.voice, extras.sticker, None, true)
            .map(|_| ())
            .ok_or_else(|| "o canal não aceitou (travado, modo lento ou sua escrita está bloqueada).".into())
    }

    /// Chegou uma mensagem (inclusive as suas e as antigas de antes de você entrar). Devolve a que conta como nova.
    pub fn receive(&mut self, settings: &AppSettings, message: RoomChatMessage, front: bool) -> Option<Arrived> {
        let known = self.find_message(message.author_id, message.message_id).is_some();
        if let Some(space) = self.space.as_ref().filter(|_| !known && !message.in_default_channel()) {
            space.append_history(&message);
        }
        self.show_message(settings, message, front)
    }

    fn show_message(&mut self, settings: &AppSettings, message: RoomChatMessage, front: bool) -> Option<Arrived> {
        // Os servidores não têm o "geral".
        if self.is_space() && message.in_default_channel() {
            return None;
        }
        let name = self.channel_of(&message);
        let mine = message.author_id == self.self_id;
        let mentions_me = !mine && mentions::mentions(Some(message.caption()), Some(&settings.device_name));
        let (row, copy) = (self.text_row(settings, Some(&name)), message.clone());
        let (key, channel, notify) = (row.channel.key(), row.channel.name.clone(), row.notify);
        if !row.talk.insert(message) {
            return None;
        }
        // Um canal que não estava na lista (quem criou já saiu) aparece com a conversa.
        if !self.listed.contains(&key) {
            self.rebuild(settings);
        }
        if mine || copy.history || !channel_notifications::counts(notify, mentions_me) {
            return None;
        }
        let showing = front && key == self.current;
        if !showing && let Some(row) = self.text.get_mut(&key) {
            row.unread += 1;
        }
        let channel_name = self.display_name(&RoomChannel::new(RoomChannelKind::Text, channel.as_str()));
        Some(Arrived { message: copy, channel, channel_name, mentions_me, showing })
    }

    /// O canal em que a mensagem aparece, seguindo os renomeados.
    fn channel_of(&self, message: &RoomChatMessage) -> String {
        let mut name = message.channel_name().to_owned();
        for _ in 0..MAX_RENAME_HOPS {
            match self.renamed.get(&channels::key(Some(&name))) {
                Some(next) => name = next.clone(),
                None => break,
            }
        }
        name
    }

    /// Alguém excluiu uma mensagem.
    /// (2.1.2) O texto de uma mensagem mudou.
    pub fn replace_message(&mut self, message: &RoomChatMessage) {
        if let Some(space) = &self.space {
            space.replace_in_history(message);
        }
        for row in self.text.values_mut() {
            row.talk.replace(message);
        }
    }

    pub fn remove_message(&mut self, author: Uuid, message_id: u64) {
        if let Some(space) = &self.space {
            space.remove_from_history(author, message_id);
        }
        for row in self.text.values_mut() {
            row.talk.remove(author, message_id);
        }
    }

    /// As mensagens de todos os canais.
    pub fn messages(&self) -> impl Iterator<Item = &RoomChatMessage> {
        self.text.values().flat_map(|row| row.talk.messages())
    }

    /// O canal em que a mensagem está.
    pub fn text_of(&self, message: &RoomChatMessage) -> Option<&TextRow> {
        self.text.get(&channels::key(Some(&self.channel_of(message))))
    }

    /// Uma mensagem de qualquer canal.
    pub fn find_message(&self, author: Uuid, message_id: u64) -> Option<&RoomChatMessage> {
        self.text.values().find_map(|row| row.talk.find(author, message_id))
    }
}
