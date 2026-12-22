//! Os cargos de um servidor por rede no chat e na voz, em 127.0.0.1, com cinco PCs: a enquete de administração
//! (proibir de escrever) e a de expulsão passam com os votos assinados e valem em todos, apagar a mensagem dos outros só
//! com a permissão, e (com o Opus de verdade) o Palco: só toca a voz de quem modera ou recebeu a palavra, e a mão
//! levantada chega a quem está no canal (a de quem não confere com a chave fixada, não).

use screenflow_netroom::{NetworkRoom, PinnedMemberKey, RoomEvent, RoomLocalState, RoomOptions, SpaceOptions};
use screenflow_room::admin::AdminAction;
use screenflow_room::channels::RoomChannelKind;
use screenflow_room::packet::{self, RoomChatMessage};
use screenflow_room::polls::{self, kick};
use screenflow_room::control::{self, ChatControlMessage};
use screenflow_room::private_room::{self, RoomKeyring};
use screenflow_room::rules::SpaceGovernance;
use screenflow_room::spaces::{SpaceChannel, SpaceChannelTable};
use screenflow_security::signer::SpaceSigner;
use screenflow_session::media::NoticeSink;
use screenflow_session::stream_audio::{OutputOpener, PlaybackSource, SpeakerOutput};
use screenflow_session::voice_engine::{FrameSink, ToneVoiceInput, VoiceInput};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const LOCALHOST: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const SECRET: [u8; 32] = [7; 32];
const STAGE: &str = "fedcba987654";

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

fn ffmpeg_ready() -> bool {
    if std::env::var_os("SCREENFLOW_FFMPEG_DIR").is_none() {
        assert!(std::env::var_os("CI").is_none(), "SCREENFLOW_FFMPEG_DIR não definido no CI");
        eprintln!("SCREENFLOW_FFMPEG_DIR não definido: teste pulado.");
        return false;
    }
    screenflow_ffmpeg::ensure_loaded().expect("FFmpeg carregado");
    true
}

#[derive(Clone, Default)]
struct ManualInput(Arc<Mutex<Option<FrameSink>>>);

impl VoiceInput for ManualInput {
    fn description(&self) -> String {
        "microfone de teste".into()
    }

    fn start(&mut self, frames: FrameSink) {
        *self.0.lock().unwrap() = Some(frames);
    }
}

struct FakeSpeaker;

impl SpeakerOutput for FakeSpeaker {
    fn set_speaker(&mut self, _: Option<&str>) {}
}

struct Member {
    room: NetworkRoom,
    events: Arc<Mutex<Vec<RoomEvent>>>,
    channels: Arc<Mutex<SpaceChannelTable>>,
    governance: Arc<Mutex<SpaceGovernance>>,
    signer: Arc<SpaceSigner>,
    mic: ManualInput,
}

impl Member {
    fn open(name: &str, pinned: Option<PinnedMemberKey>) -> Member {
        let events = Arc::new(Mutex::new(Vec::new()));
        let channels: Arc<Mutex<SpaceChannelTable>> = Arc::default();
        let tag = private_room::room_tag(&SECRET);
        let validator_tag = tag;
        let validator: screenflow_room::rules::PollProofValidator = Box::new(move |entry, sanction, state| kick::validate(&validator_tag, entry, sanction, state));
        let governance = Arc::new(Mutex::new(SpaceGovernance::new(&tag, None, Some(validator)).unwrap()));
        let signer = Arc::new(SpaceSigner::create());
        let mut options = RoomOptions::new(Uuid::new_v4(), 0);
        options.broadcast_targets = Arc::new(Vec::new);
        options.is_local_network = Arc::new(|_| true);
        options.signing_key = Some(signer.public_key_text());
        options.space = Some(SpaceOptions {
            channels: channels.clone(),
            tag: tag.iter().map(|b| format!("{b:02x}")).collect(),
            governance: Some(governance.clone()),
            pinned_member_key: pinned,
        });
        let keep = events.clone();
        options.events = Some(Arc::new(move |event| keep.lock().unwrap().push(event)));
        let opener: OutputOpener = Arc::new(|_: PlaybackSource, _: Option<&str>, _: NoticeSink| Ok(Box::new(FakeSpeaker) as Box<dyn SpeakerOutput>));
        options.voice_output = Some(opener);
        let room = NetworkRoom::new(options, RoomLocalState::new(name));
        room.set_control_signer(Some(signer.clone()));
        room.set_poll_signer(Some(signer.clone()));
        room.use_space_key(&SECRET);
        room.start();
        Member { room, events, channels, governance, signer, mic: ManualInput::default() }
    }

    fn id(&self) -> Uuid {
        self.room.self_id()
    }

    fn sees(&self, other: &Member) -> bool {
        self.room.peers().iter().any(|p| p.id == other.id())
    }

    fn count(&self, pick: impl Fn(&RoomEvent) -> bool) -> usize {
        self.events.lock().unwrap().iter().filter(|e| pick(e)).count()
    }

    fn join(&self, channel: &str) {
        self.room.join_voice(Some(Box::new(self.mic.clone())), Some(channel)).unwrap();
    }

    fn decoded(&self) -> i64 {
        self.room.voice().map_or(0, |v| v.frames_decoded())
    }

    fn talk(&self, frames: i64) {
        let mut frame = vec![0f32; 960];
        for i in 0..frames {
            ToneVoiceInput::frame_at(0.25, i * 960, &mut frame);
            if let Some(sink) = self.mic.0.lock().unwrap().as_mut() {
                sink(&frame);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn wait_until(what: &str, timeout: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !done() {
        assert!(Instant::now() < deadline, "esperando {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Todos se acham pela Ana, ela vira a dona e cadastra a chave de cada um (sem cargo: as permissões de `@todos`).
fn server(names: &[&str], pinned_for: impl Fn(usize) -> Option<PinnedMemberKey>) -> Vec<Member> {
    let members: Vec<Member> = names.iter().enumerate().map(|(i, name)| Member::open(name, pinned_for(i))).collect();
    for member in &members[1..] {
        member.room.add_manual_peer(LOCALHOST, Some(members[0].room.port()));
    }
    wait_until("todos se verem", Duration::from_secs(10), || {
        members.iter().all(|a| members.iter().all(|b| a.id() == b.id() || a.sees(b)))
    });
    let ana = &members[0];
    let mut entries = Vec::new();
    {
        let mut governance = ana.governance.lock().unwrap();
        governance.claim(&ana.signer, ana.id(), now_ms()).unwrap();
        for member in &members[1..] {
            entries.push(governance.set_member_roles(&ana.signer, ana.id(), member.id(), Some(&member.signer.public_key()[..]), &[], now_ms(), true).unwrap());
        }
    }
    ana.room.publish_charters();
    ana.room.publish_governance(&entries);
    wait_until("os cadastros", Duration::from_secs(5), || {
        members.iter().all(|m| members.iter().all(|other| m.governance.lock().unwrap().state().key_of(other.id()) == Some(&other.signer.public_key()[..])))
    });
    members
}

/// Manda um pacote lacrado com a chave do servidor em nome de `sender`, de outra porta (como alguém que forja).
fn send_sealed(data: &[u8], sender: Uuid, to: &[&Member]) {
    let keys = RoomKeyring::new();
    keys.use_secret(Some(&SECRET), 0, Instant::now(), false);
    let sealed = keys.seal(data, sender).unwrap();
    let socket = UdpSocket::bind((LOCALHOST, 0)).unwrap();
    for member in to {
        for _ in 0..3 {
            socket.send_to(&sealed, (LOCALHOST, member.room.port())).unwrap();
        }
    }
}

#[test]
fn polls_pass_with_signed_votes_and_count_everywhere() {
    let members = server(&["Ana", "Bia", "Caio", "Duda", "Edu"], |_| Some(Arc::new(|_| None) as PinnedMemberKey));
    let [ana, bia, caio, duda, edu] = &members[..] else { unreachable!() };

    // Enquete de administração: proibir o Edu de escrever por um minuto.
    let spec = polls::make(AdminAction::MuteChat, edu.id(), 60, None, 0);
    assert_eq!(bia.room.admin_eligible(&spec), 4);
    assert_eq!(bia.room.start_admin_poll(spec, ""), None);
    wait_until("a enquete chegar", Duration::from_secs(5), || members.iter().all(|m| m.room.admin_polls().len() == 1));
    let poll = caio.room.admin_polls()[0].id;
    assert_eq!(bia.room.vote_admin_poll(poll, true).as_deref(), Some("Você já votou."));
    assert_eq!(edu.room.vote_admin_poll(poll, false).as_deref(), Some("Você não pode votar nesta enquete."));
    assert_eq!(caio.room.vote_admin_poll(poll, true), None);
    assert!(!ana.room.is_chat_muted(edu.id()), "dois de cinco pontos ainda não passam");
    assert_eq!(duda.room.vote_admin_poll(poll, true), None);
    wait_until("o castigo valer em todos", Duration::from_secs(5), || members.iter().all(|m| m.room.is_chat_muted(edu.id())));
    assert!(members.iter().all(|m| m.count(|e| matches!(e, RoomEvent::PollsChanged)) > 0));
    assert!(edu.room.send_chat("posso falar?", None, None, None, None, None, None).is_none());
    // Mesmo que o Edu mande assim mesmo (lacrado com a chave do servidor), ninguém mostra.
    let forged = RoomChatMessage::new(edu.id(), "Edu", 999, now_ms(), "forjada");
    send_sealed(&packet::chat(edu.id(), &forged), edu.id(), &[ana, caio]);
    std::thread::sleep(Duration::from_millis(400));
    assert!([ana, caio].iter().all(|m| m.count(|e| matches!(e, RoomEvent::MessageReceived(c) if c.author_id == edu.id())) == 0));

    // Enquete de expulsão contra o Edu: a Bia abre (e vota sim), o Caio e a Duda completam a maioria.
    assert_eq!(bia.room.poll_eligible(edu.id()), 4);
    assert_eq!(bia.room.start_kick_poll(edu.id()), None);
    wait_until("a enquete de expulsão chegar", Duration::from_secs(5), || [ana, caio, duda].iter().all(|m| m.room.kick_polls().len() == 1));
    let poll = caio.room.kick_polls()[0].id;
    assert_eq!(edu.room.vote_poll(poll, false).as_deref(), Some("Você não pode votar nesta enquete."));
    assert_eq!(caio.room.vote_poll(poll, true), None);
    assert!(!ana.room.is_excluded(edu.id()), "dois votos de três ainda não passam");
    assert_eq!(duda.room.vote_poll(poll, true), None);
    wait_until("a expulsão valer em todos", Duration::from_secs(5), || [ana, bia, caio, duda].iter().all(|m| m.room.is_excluded(edu.id())));
    assert!(bia.room.kick_poll(poll).is_some_and(|p| p.resolved));
    for member in [ana, bia, caio, duda] {
        member.room.apply_exclusions();
        assert!(!member.sees(edu));
    }

    // A dona apaga a mensagem da Bia para todos; a Bia não apaga a da dona.
    bia.room.send_chat("mensagem da Bia", None, None, None, None, None, None);
    let from_bia = |m: &Member| m.room.chat_messages().iter().find(|c| c.author_id == bia.id()).map(|c| c.message_id);
    wait_until("a mensagem chegar", Duration::from_secs(5), || from_bia(caio).is_some() && from_bia(ana).is_some());
    let id = from_bia(ana).unwrap();
    assert!(!bia.room.can_delete(bia.id(), ana.id()) && !bia.room.can_delete(bia.id(), caio.id()) && ana.room.can_delete(ana.id(), bia.id()));
    assert_eq!(ana.room.delete_message(bia.id(), id), None);
    wait_until("a exclusão chegar", Duration::from_secs(5), || from_bia(caio).is_none() && from_bia(duda).is_none());
}

#[test]
fn only_moderators_and_granted_members_are_heard_on_stage() {
    if !ffmpeg_ready() {
        return;
    }
    // O Caio fixou para a Duda uma chave que não é a dela: o que ela assina não vale para ele.
    let wrong = SpaceSigner::create().public_key().to_vec();
    let duda_id = Arc::new(Mutex::new(Uuid::nil()));
    let pinned_duda = duda_id.clone();
    let members = server(&["Ana", "Bia", "Caio", "Duda"], move |i| {
        let pinned_duda = pinned_duda.clone();
        let wrong = wrong.clone();
        Some(Arc::new(move |member: Uuid| (i == 2 && member == *pinned_duda.lock().unwrap()).then(|| wrong.clone())) as PinnedMemberKey)
    });
    let [ana, bia, caio, duda] = &members[..] else { unreachable!() };
    *duda_id.lock().unwrap() = duda.id();

    let palco = SpaceChannel { id: STAGE.into(), kind: RoomChannelKind::Voice, name: "Palco".into(), version: now_ms(), author: ana.id(), deleted: false };
    ana.channels.lock().unwrap().merge(&palco, now_ms());
    ana.room.publish_channels(&[palco]);
    wait_until("o canal Palco", Duration::from_secs(5), || members.iter().all(|m| m.channels.lock().unwrap().name_of(RoomChannelKind::Voice, Some(STAGE)).is_some()));
    for member in &members {
        member.join(STAGE);
    }
    wait_until("todos no Palco", Duration::from_secs(5), || {
        members.iter().all(|m| m.room.peers().iter().filter(|p| p.presence.in_voice_channel(Some(STAGE))).count() == 3)
    });
    assert!(caio.room.in_stage());
    assert!(caio.room.can_be_heard(ana.id()) && !caio.room.can_be_heard(bia.id()));
    assert!(ana.room.can_give_stage_floor() && !bia.room.can_give_stage_floor());
    assert!(bia.room.grant_floor(caio.id(), true).is_some());

    // A Bia forja o aviso de que ela mesma recebeu a palavra (assinado com a chave dela, lacrado com a do servidor): não
    // vale, porque ela não modera.
    let time = now_ms();
    let signature = bia.signer.sign(&control::stage_grant_statement(bia.id(), bia.id(), STAGE, true, time)).to_vec();
    let grant = ChatControlMessage::StageGrant { speaker: bia.id(), channel: STAGE.into(), allowed: true, time, signature };
    send_sealed(&control::chat_control(bia.id(), &grant).unwrap(), bia.id(), &[caio]);
    std::thread::sleep(Duration::from_millis(400));
    assert!(!caio.room.has_stage_floor(bia.id()) && !caio.room.can_be_heard(bia.id()));

    // Quem não modera fala e não toca; a dona fala e toca.
    bia.talk(25);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(caio.decoded(), 0, "a voz da Bia não toca no Palco");
    ana.talk(25);
    wait_until("a voz da dona tocar", Duration::from_secs(3), || caio.decoded() > 0);

    // A Bia levanta a mão: chega a todos. A da Duda não chega ao Caio (chave fixada diferente).
    assert_eq!(bia.room.set_hand(true), None);
    assert_eq!(duda.room.set_hand(true), None);
    wait_until("as mãos", Duration::from_secs(5), || {
        ana.room.stage_hands().contains(&bia.id()) && ana.room.stage_hands().contains(&duda.id()) && caio.room.stage_hands().contains(&bia.id())
    });
    std::thread::sleep(Duration::from_millis(500));
    assert!(!caio.room.stage_hands().contains(&duda.id()));
    assert!(bia.room.hand_raised() && caio.count(|e| matches!(e, RoomEvent::StageChanged)) > 0);

    // A dona dá a palavra à Bia: a mão baixa sozinha e a voz dela passa a tocar.
    assert_eq!(ana.room.grant_floor(bia.id(), true), None);
    wait_until("a palavra chegar", Duration::from_secs(5), || caio.room.can_be_heard(bia.id()) && caio.room.has_stage_floor(bia.id()));
    wait_until("a mão baixar", Duration::from_secs(3), || !bia.room.hand_raised());
    let before = caio.decoded();
    bia.talk(25);
    wait_until("a voz da Bia tocar", Duration::from_secs(3), || caio.decoded() > before);

    // Tirar a palavra volta a calar.
    assert_eq!(ana.room.grant_floor(bia.id(), false), None);
    wait_until("a palavra sair", Duration::from_secs(5), || !caio.room.can_be_heard(bia.id()));
    std::thread::sleep(Duration::from_millis(300));
    let before = caio.decoded();
    bia.talk(25);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(caio.decoded(), before);
}
