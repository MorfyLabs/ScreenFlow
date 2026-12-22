//! Confere as regras da governança e as enquetes com a versão em C# (ScreenFlow 1.8.5). O programa em C# roda cenários
//! aleatórios (dono, cargos, membros, expulsões, perfil, emojis, transferências, enquetes de administração e de expulsão,
//! e um segundo PC que recebe os registros fora de ordem e estragados) e escreve cada passo e o estado depois dele. Aqui
//! cada passo é refeito com as mesmas chaves e o estado tem de sair igual, linha por linha.
//!
//! As assinaturas ECDSA mudam a cada vez, então o que este lado assina é comparado sem a assinatura; o segundo PC recebe
//! os bytes exatos do C#. O id de um cargo novo é sorteado: quando o C# criou um, o Rust usa o mesmo id.

mod common;

use common::{hex, unhex};
use screenflow_room::admin::{AdminAction, AdminActionSpec};
use screenflow_room::blob::RoomBlobRef;
use screenflow_room::governance::*;
use screenflow_room::polls::{self, kick, AdminPollBook, AdminPollOutcome, AdminVote};
use screenflow_room::rules::{CharterMerge, PollProofValidator, SpaceGovernance, SpaceGovernanceState};
use screenflow_security::signer::SpaceSigner;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-rules-1.8.5.txt");
/// O C# junta os registros que esperavam com o relógio de verdade (depois de todos os cenários).
const REAL_NOW: i64 = 4_000_000_000_000;

fn n(id: Uuid) -> String {
    id.simple().to_string()
}

fn guid(text: &str) -> Uuid {
    text.parse().unwrap()
}

fn h(text: &str) -> String {
    hex(text.as_bytes())
}

fn text_of(field: &str) -> String {
    String::from_utf8(unhex(field)).unwrap()
}

fn opt_text(field: &str) -> Option<String> {
    (field != "-").then(|| text_of(field))
}

fn problem(result: &Result<impl Sized, String>) -> String {
    result.as_ref().err().map_or("-".into(), |p| h(p))
}

fn sha(data: &[u8]) -> String {
    hex(&Sha256::digest(data))[..16].to_string()
}

fn b(value: bool) -> char {
    if value { '1' } else { '0' }
}

fn validator(tag: &[u8]) -> PollProofValidator {
    let tag = tag.to_vec();
    Box::new(move |entry, sanction, state| kick::validate(&tag, entry, sanction, state))
}

fn dump(label: &str, gov: &SpaceGovernance, when: i64, all: &[Uuid]) -> Vec<String> {
    let s = gov.state();
    let mut out = vec![format!(
        "D\t{label}\t{when}\t{}\t{}\t{}\t{}",
        s.owner().map_or("-".into(), n),
        gov.charters().len(),
        gov.conflict().map_or(0, |c| c.len()),
        gov.entries().len()
    )];
    for r in s.ordered_roles() {
        out.push(format!("role\t{}\t{}\t{}\t{}\t{}", r.id, h(&r.name), r.color, r.permissions, r.position));
    }
    let mut members: Vec<_> = s.members.iter().collect();
    members.sort_by_key(|(id, _)| n(**id));
    for (id, m) in members {
        out.push(format!("member\t{}\t{}\t{}", n(*id), hex(&m.key), m.roles.join(",")));
    }
    let mut sanctions: Vec<_> = s.sanctions.iter().collect();
    sanctions.sort_by_key(|(id, _)| n(**id));
    for (id, x) in sanctions {
        out.push(format!("sanction\t{}\t{}\t{}\t{}", n(*id), x.until, h(&x.reason), sha(&x.proof)));
    }
    out.push(match &s.profile {
        Some(p) => format!(
            "profile\t{}\t{}\t{}\t{}",
            h(&p.name),
            p.icon.as_ref().map_or("-".into(), |i| i.id.clone()),
            p.icon.as_ref().map_or(0, |i| i.size),
            p.color
        ),
        None => "profile\t-".into(),
    });
    for (slot, e) in &s.emojis {
        out.push(format!("emoji\t{slot}\t{}\t{}\t{}", e.name, e.icon.id, e.icon.size));
    }
    let mut decrees: Vec<_> = s.decrees.iter().collect();
    decrees.sort_by_key(|((who, action), _)| (n(*who), *action as u8));
    for ((who, action), (d, version)) in decrees {
        out.push(format!("decree\t{}\t{}\t{}\t{}\t{version}\t{}", n(*who), *action as u8, d.until, h(&d.text), sha(&d.proof)));
    }
    for p in all {
        let flags = |t: i64| {
            [
                s.is_excluded(*p, t),
                s.is_voice_muted(*p, t),
                s.is_voice_banned(*p, t),
                s.is_chat_muted(*p, t),
                s.is_deafened(*p, t),
                s.is_chat_slowed(*p, t),
                s.is_chat_banned(*p, t),
            ]
            .into_iter()
            .map(b)
            .collect::<String>()
        };
        out.push(format!(
            "p\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            n(*p),
            s.permissions_of(*p),
            s.rank_of(*p),
            s.color_of(*p).map_or("-".into(), |c| c.to_string()),
            s.key_of(*p).map_or("-".into(), hex),
            flags(when),
            flags(when + 3 * 3600 * 1000),
            b(SpaceGovernanceState::can_speak_on_stage(Some(s), *p)),
            s.role_ids_of(*p).join(","),
            s.roles_of(*p).iter().map(|r| r.id.as_str()).collect::<Vec<_>>().join(","),
            s.active_sanction(*p, when).map_or("-".into(), |x| x.until.to_string())
        ));
    }
    let mut acts = String::new();
    for a in all {
        for c in all {
            acts.push(b(s.can_act_on(*a, *c, permission::KICK)));
            acts.push(b(s.can_act_on(*a, *c, permission::BAN)));
        }
    }
    out.push(format!("act\t{acts}"));
    out.push(format!(
        "chan\t{}{}{}\t{}\t{}",
        b(s.is_channel_locked(None, when)),
        b(s.is_channel_locked(Some("Jogos Online"), when)),
        b(s.is_channel_locked(Some("jogos-online"), when)),
        s.channel_cleared_at(None).map_or("-".into(), |t| t.to_string()),
        s.channel_cleared_at(Some("Jogos Online")).map_or("-".into(), |t| t.to_string())
    ));
    let mut pins = s.pinned_messages(when);
    pins.sort_by_key(|(author, id, _)| (n(*author), *id));
    for (author, id, until) in pins {
        out.push(format!("pin\t{}\t{id}\t{until}\t{}", n(author), b(s.is_message_pinned(author, id, when))));
    }
    let named: Vec<String> = ["ok", ":ok:", "OK", "gato_feliz", "", "x1"].iter().map(|x| s.emoji_named(Some(x)).map_or("-".into(), |e| e.slot.to_string())).collect();
    out.push(format!("named\t{}", named.join(",")));
    out
}

/// Compara um registro assinado aqui com o do C# (tudo menos a assinatura; o id de cargo novo é o do C#).
fn same_entry(mine: &GovernanceEntry, theirs: &GovernanceEntry) -> bool {
    mine.kind == theirs.kind && mine.key == theirs.key && mine.version == theirs.version && mine.author == theirs.author && mine.payload == theirs.payload
}

fn same_charter(mine: &SpaceCharter, theirs: &SpaceCharter) -> bool {
    mine.owner == theirs.owner && mine.owner_key == theirs.owner_key && mine.created == theirs.created && mine.epoch == theirs.epoch && mine.proof == theirs.proof
}

struct Scenario {
    tag: Vec<u8>,
    people: Vec<Uuid>,
    all: Vec<Uuid>,
    signers: Vec<SpaceSigner>,
    g: SpaceGovernance,
    g2: SpaceGovernance,
    charter_log: Vec<SpaceCharter>,
    foreign: Option<SpaceCharter>,
    admin: AdminPollBook,
    kicks: kick::KickPollBook,
    now: i64,
    actor: usize,
    signer: usize,
    poll: Option<Uuid>,
    kick_poll: Option<Uuid>,
    kick_entry: Option<GovernanceEntry>,
    pending: Option<(String, Result<GovernanceEntry, String>)>,
}

#[test]
fn governance_rules_match_csharp() {
    let all_lines: Vec<&str> = VECTORS.lines().collect();
    let mut sc: Option<Scenario> = None;
    let mut i = 0;
    let mut checked = 0usize;
    while i < all_lines.len() {
        let line = all_lines[i];
        let f: Vec<&str> = line.split('\t').collect();
        let at = format!("linha {}: {}", i + 1, &line[..line.len().min(160)]);
        i += 1;
        if f[0] == "S" {
            let tag = unhex(f[1]);
            let people: Vec<Uuid> = f[2].split(',').map(guid).collect();
            let extras: Vec<Uuid> = f[3].split(',').map(guid).collect();
            let signers = f[4].split(',').map(|k| SpaceSigner::import(&unhex(k)).unwrap()).collect();
            let all = people.iter().chain(&extras).copied().collect();
            sc = Some(Scenario {
                g: SpaceGovernance::new(&tag, None, Some(validator(&tag))).unwrap(),
                g2: SpaceGovernance::new(&tag, None, Some(validator(&tag))).unwrap(),
                tag,
                people,
                all,
                signers,
                charter_log: Vec::new(),
                foreign: None,
                admin: AdminPollBook::default(),
                kicks: kick::KickPollBook::default(),
                now: 0,
                actor: 0,
                signer: 0,
                poll: None,
                kick_poll: None,
                kick_entry: None,
                pending: None,
            });
            continue;
        }
        if f[0] == "E" {
            sc = None;
            continue;
        }
        let s = sc.as_mut().expect("cenário aberto");
        let tag = s.tag.clone();
        let signer = &s.signers[s.signer];
        let actor = s.people[s.actor];
        match f[0] {
            "hint" => s.g.expected_owner = SpaceOwnerHint::parse((f[1] != "-").then_some(f[1])),
            "foreign" => s.foreign = SpaceCharter::read(&unhex(f[1])),
            "step" => {
                s.now = f[2].parse().unwrap();
                s.actor = f[3].parse().unwrap();
                s.signer = f[4].parse().unwrap();
            }
            "D" => {
                let mut theirs = vec![line];
                while !all_lines[i - 1].starts_with("named\t") {
                    theirs.push(all_lines[i]);
                    i += 1;
                }
                let when: i64 = f[2].parse().unwrap();
                let restored;
                let gov = match f[1] {
                    "g" => &s.g,
                    "g2" => &s.g2,
                    _ => {
                        // Como o C# (e o app): a regra das enquetes entra depois de abrir o guardado, então o estado
                        // aberto não conta as expulsões por enquete até a próxima mudança.
                        let mut opened = SpaceGovernance::new(&tag, Some(&s.g.export()), None).unwrap();
                        opened.poll_proof_validator = Some(validator(&tag));
                        restored = opened;
                        &restored
                    }
                };
                let mine = dump(f[1], gov, when, &s.all);
                for (k, (a, b)) in theirs.iter().zip(&mine).enumerate() {
                    assert_eq!(*a, b.as_str(), "{at} (estado, linha {k} do resumo)\nC#: {theirs:#?}\nRS: {mine:#?}");
                }
                assert_eq!(theirs.len(), mine.len(), "{at}\nC#: {theirs:#?}\nRS: {mine:#?}");
                checked += 1;
            }
            "claim" => {
                let result = s.g.claim(signer, actor, s.now);
                assert_eq!(problem(&result), f[1], "{at}");
                if f[2] != "-" {
                    let theirs = SpaceCharter::read(&unhex(f[2])).unwrap();
                    assert!(same_charter(result.as_ref().unwrap(), &theirs), "{at}");
                    s.charter_log.push(theirs);
                }
            }
            "transfer" => {
                let target = guid(f[1]);
                let result = s.g.transfer(signer, actor, target, &unhex(f[2]), s.now);
                assert_eq!(problem(&result), f[3], "{at}");
                if f[4] != "-" {
                    let theirs = SpaceCharter::read(&unhex(f[4])).unwrap();
                    assert!(same_charter(result.as_ref().unwrap(), &theirs), "{at}");
                    s.charter_log.push(theirs);
                }
            }
            "saverole" => {
                let id = (f[1] != "-").then_some(f[1]);
                let role = RoleDefinition {
                    name: text_of(f[2]),
                    color: f[3].parse().unwrap(),
                    permissions: f[4].parse().unwrap(),
                    position: f[5].parse().unwrap(),
                    deleted: f[6] == "1",
                };
                // O id do cargo novo é sorteado: se o C# criou o cargo, usa o mesmo id.
                let next: Vec<&str> = all_lines[i].split('\t').collect();
                let csharp_id = (id.is_none() && next[2] != "-").then(|| GovernanceEntry::from_bytes(&unhex(next[2])).unwrap().key);
                let result = s.g.save_role(signer, actor, csharp_id.as_deref().or(id), &role, s.now);
                s.pending = Some((at.clone(), result));
            }
            "delrole" => s.pending = Some((at.clone(), s.g.delete_role(signer, actor, f[1], s.now))),
            "member" => {
                let key = (f[2] != "-").then(|| unhex(f[2]));
                let roles: Vec<String> = if f[3].is_empty() { Vec::new() } else { f[3].split(',').map(String::from).collect() };
                let result = s.g.set_member_roles(signer, actor, guid(f[1]), key.as_deref(), &roles, s.now, f[4] == "1");
                s.pending = Some((at.clone(), result));
            }
            "sanction" => {
                let duration = (f[2] != "-").then(|| f[2].parse().unwrap());
                let proof = (f[4] != "-").then(|| unhex(f[4]));
                let result = s.g.sanction(signer, actor, guid(f[1]), duration, Some(&text_of(f[3])), s.now, proof);
                s.pending = Some((at.clone(), result));
            }
            "profile" => {
                let icon = (f[2] != "-").then(|| RoomBlobRef { id: f[2].into(), size: f[3].parse().unwrap() });
                let profile = SpaceProfile { name: text_of(f[1]), icon, color: f[4].parse().unwrap() };
                s.pending = Some((at.clone(), s.g.set_profile(signer, actor, &profile, s.now)));
            }
            "emoji" => {
                let slot = (f[1] != "-").then(|| f[1].parse().unwrap());
                let icon = RoomBlobRef { id: f[3].into(), size: f[4].parse().unwrap() };
                s.pending = Some((at.clone(), s.g.set_emoji(signer, actor, slot, &text_of(f[2]), &icon, s.now)));
            }
            "delemoji" => s.pending = Some((at.clone(), s.g.delete_emoji(signer, actor, f[1].parse().unwrap(), s.now))),
            "r" => {
                let (where_, result) = s.pending.take().expect("operação antes do resultado");
                assert_eq!(problem(&result), f[1], "{where_}\n{at}");
                if f[2] != "-" {
                    let theirs = GovernanceEntry::from_bytes(&unhex(f[2])).unwrap();
                    assert!(same_entry(result.as_ref().unwrap(), &theirs), "{where_}\nRS {:?}\nC# {theirs:?}", result.as_ref().unwrap());
                }
            }
            "wait" => {} // O registro que não entrou já está esperando aqui também (o Rust assinou o dele).
            "spec" => {
                let Some(spec) = AdminActionSpec::read(&unhex(f[1])) else {
                    assert_eq!(opt_text(f[4]).as_deref(), Some("Ação desconhecida."), "{at}");
                    continue;
                };
                let text = text_of(f[2]);
                let state = s.g.state();
                let initiator = s.people[f[3].parse::<usize>().unwrap()];
                let flags: String = [
                    polls::needs_duration(spec.action),
                    polls::is_instant(spec.action),
                    polls::is_against_person(spec.action),
                    polls::has_person_target(spec.action),
                    polls::needs_text(spec.action),
                    polls::has_arg(spec.action),
                ]
                .into_iter()
                .map(b)
                .collect();
                let mine = [
                    polls::check_shape(&spec).map_or("-".into(), h),
                    polls::can_start(state, initiator, &spec).map_or("-".into(), h),
                    polls::check_text(state, &spec, Some(&text)).map_or("-".into(), |p| h(&p)),
                    polls::eligible_voter_count(state, &spec).to_string(),
                    b(polls::can_vote(state, initiator, &spec)).to_string(),
                    hex(&spec.subject().to_bytes_le()),
                    flags,
                    polls::decree_seconds(&spec).to_string(),
                    h(&polls::clean_text(spec.action, Some(&text))),
                    hex(&polls::arg_of(spec.action, Some(&text)).to_bytes_le()),
                ];
                assert_eq!(f[4..].to_vec(), mine.iter().map(String::as_str).collect::<Vec<_>>(), "{at}");
                // O resto da enquete usa este pedido.
                s.poll = None;
                let next: Vec<&str> = all_lines[i].split('\t').collect();
                if next[0] == "apstart" {
                    let poll_id = guid(next[1]);
                    let started: i64 = next[2].parse().unwrap();
                    let claimed: i32 = next[3].parse().unwrap();
                    let vote = AdminVote { yes: next[4] == "1", signature: unhex(next[5]) };
                    let verified = polls::verify_start(&tag, state, initiator, poll_id, &spec, started, claimed, &unhex(next[6]), &text);
                    assert_eq!(b(verified).to_string(), next[7], "linha {}", i + 1);
                    let started_line: Vec<&str> = all_lines[i + 1].split('\t').collect();
                    let state = s.g.state().clone();
                    let result = s.admin.start(&state, &tag, initiator, poll_id, spec, started, claimed, vote, s.now, &text).map(|p| p.id);
                    assert_eq!(problem(&result), started_line[1], "linha {}", i + 2);
                    s.poll = result.ok();
                    i += 2;
                }
            }
            "apvote" => {
                let poll_id = s.poll.unwrap();
                let voter = s.all[f[1].parse::<usize>().unwrap()];
                let vote = AdminVote { yes: f[2] == "1", signature: unhex(f[3]) };
                let started = s.admin.find(poll_id).unwrap().started;
                let state = s.g.state().clone();
                let ok = s.admin.vote(&state, &tag, poll_id, voter, started, vote, f[4].parse().unwrap());
                assert_eq!(b(ok).to_string(), f[5], "{at}");
            }
            "apresult" => {
                let poll = s.admin.find(s.poll.unwrap()).unwrap();
                let outcome = |o: AdminPollOutcome| (o as i32).to_string();
                let mine = [
                    poll.yes_points().to_string(),
                    poll.no_points().to_string(),
                    poll.voters().to_string(),
                    b(poll.passed()).to_string(),
                    outcome(poll.outcome_at(s.now)),
                    outcome(poll.outcome_at(s.now + 120_000)),
                    polls::build_proof(poll).map_or("-".into(), |p| hex(&p)),
                ];
                assert_eq!(f[1..].to_vec(), mine.iter().map(String::as_str).collect::<Vec<_>>(), "{at}");
            }
            "aptransfer" => {
                let applier: usize = f[1].parse().unwrap();
                let poll = s.admin.find(s.poll.unwrap()).unwrap().clone();
                let result = s.g.transfer_by_poll(&s.signers[applier], s.people[applier], &poll, f[2].parse().unwrap());
                assert_eq!(problem(&result), f[3], "{at}");
                if f[4] != "-" {
                    let theirs = SpaceCharter::read(&unhex(f[4])).unwrap();
                    assert!(same_charter(result.as_ref().unwrap(), &theirs), "{at}");
                    s.charter_log.push(theirs);
                }
                s.admin.resolve(poll.id);
            }
            "apapply" => {
                let applier: usize = f[1].parse().unwrap();
                let poll = s.admin.find(s.poll.unwrap()).unwrap().clone();
                let result = s.g.apply_poll(&s.signers[applier], s.people[applier], &poll, f[2].parse().unwrap());
                s.pending = Some((at.clone(), result));
                s.admin.resolve(poll.id);
            }
            "kpstart" => {
                let initiator = s.people[f[1].parse::<usize>().unwrap()];
                let target = guid(f[2]);
                let state = s.g.state().clone();
                assert_eq!(kick::eligible_voter_count(&state, target).to_string(), f[6], "{at}");
                assert_eq!(b(kick::can_start(&state, initiator, target)).to_string(), f[7], "{at}");
                let started = s.kicks.start(&state, initiator, guid(f[3]), target, f[4].parse().unwrap(), f[5].parse().unwrap(), s.now).map(|p| p.id);
                assert_eq!(b(started.is_some()).to_string(), f[8], "{at}");
                s.kick_poll = started;
                s.kick_entry = None;
            }
            "kpvote" => {
                let poll_id = s.kick_poll.unwrap();
                let voter = s.all[f[1].parse::<usize>().unwrap()];
                let started = s.kicks.find(poll_id).unwrap().started;
                let state = s.g.state().clone();
                let ok = s.kicks.vote(&state, &tag, poll_id, voter, started, f[2] == "1", &unhex(f[3]), &unhex(f[4]), s.now);
                assert_eq!(b(ok).to_string(), f[5], "{at}");
            }
            "kpresult" => {
                let poll = s.kicks.find(s.kick_poll.unwrap()).unwrap().clone();
                let mine = [
                    poll.yes().to_string(),
                    poll.no().to_string(),
                    poll.required().to_string(),
                    b(poll.passed()).to_string(),
                    kick::build_proof(&poll).map_or("-".into(), |p| hex(&p)),
                ];
                assert_eq!(f[1..6].to_vec(), mine.iter().map(String::as_str).collect::<Vec<_>>(), "{at}");
                let initiator = s.people.iter().position(|p| *p == poll.initiator).unwrap();
                let entry = kick::build_entry(&tag, &s.signers[initiator], &poll, s.now + 5000);
                assert_eq!(entry.is_some(), f[6] != "-", "{at}");
                if let Some(entry) = &entry {
                    assert!(same_entry(entry, &GovernanceEntry::from_bytes(&unhex(f[6])).unwrap()), "{at}");
                }
                s.kick_entry = entry;
                s.kicks.resolve(poll.id);
            }
            "kpmerge" => {
                let entry = s.kick_entry.take().unwrap();
                assert_eq!(s.g.merge(vec![entry], s.now + 5000).to_string(), f[1], "{at}");
            }
            "g2chain" => {
                let plain: Vec<SpaceCharter> = s.charter_log.iter().take_while(|c| c.proof.is_empty()).cloned().collect();
                let take: usize = f[1].parse().unwrap();
                let merged = s.g2.merge_charters(&plain[..take], REAL_NOW) == CharterMerge::Changed;
                assert_eq!(merged, f[2] == "True", "{at}");
            }
            "g2step" => {
                let next = s.charter_log[f[1].parse::<usize>().unwrap()].clone();
                assert_eq!(s.g2.merge_charter_step(next, REAL_NOW), f[2] == "True", "{at}");
            }
            "g2foreign" => {
                let foreign = s.foreign.clone().unwrap();
                assert_eq!(s.g2.merge_charters(&[foreign], REAL_NOW) == CharterMerge::Changed, f[1] == "True", "{at}");
            }
            "g2conflict" => {
                let result = match f[1] {
                    "0" => s.g2.accept_conflict(),
                    "1" => {
                        s.g2.dismiss_conflict();
                        false
                    }
                    _ => false,
                };
                assert_eq!(result, f[2] == "True", "{at}");
            }
            "g2merge" => {
                let entries: Vec<GovernanceEntry> =
                    if f[2].is_empty() { Vec::new() } else { f[2].split(',').map(|e| GovernanceEntry::from_bytes(&unhex(e)).unwrap()).collect() };
                assert_eq!(s.g2.merge(entries, f[1].parse().unwrap()).to_string(), f[3], "{at}");
            }
            "time" => {}
            other => panic!("{at}: linha desconhecida {other}"),
        }
    }
    assert!(checked > 1000, "só {checked} estados conferidos");
}

#[test]
fn stage_without_rules_lets_everyone_speak() {
    let anyone = Uuid::new_v4();
    assert!(SpaceGovernanceState::can_speak_on_stage(None, anyone));
    assert!(SpaceGovernanceState::can_speak_on_stage(Some(&SpaceGovernanceState::unowned()), anyone));
    let owner = Uuid::new_v4();
    let preview = SpaceGovernanceState::preview(owner, &[], &Default::default());
    assert!(SpaceGovernanceState::can_speak_on_stage(Some(&preview), owner));
    assert!(!SpaceGovernanceState::can_speak_on_stage(Some(&preview), anyone));
    let _ = AdminAction::Kick;
}
