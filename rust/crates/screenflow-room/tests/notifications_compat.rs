//! A central de notificações em Rust contra a da versão em C# 1.8.5 (vetores de `csharp-notifications-1.8.5.txt`).

mod common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use common::{b, hex, lines, s, text_of, unhex};
use screenflow_room::notifications::{
    self, NotificationCenter, NotificationRecord, NotificationStore, NotificationTarget, NotificationTargetType, PopupChannel,
    PopupLimiter,
};
use screenflow_security::encrypted_log::EncryptedLog;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-notifications-1.8.5.txt");

fn sha(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

fn record(field: &str) -> NotificationRecord {
    let json = text_of(field).unwrap();
    NotificationRecord::parse_json(json.as_bytes(), 0).unwrap_or_else(|| panic!("não leu {json}"))
}

fn records(field: &str) -> Vec<NotificationRecord> {
    field.split(',').filter(|p| !p.is_empty()).map(record).collect()
}

fn state(c: &NotificationCenter) -> String {
    let text: Vec<String> = c.snapshot().iter().map(NotificationRecord::to_json).collect();
    format!("{}\t{}\t{}\t{}", sha(&text.join("\n")), c.len(), unread(c.unread_count()), c.unread_entries())
}

/// O C# estoura (`OverflowException`) quando a soma passa de `int.MaxValue`; o Rust satura.
fn unread(n: i32) -> String {
    n.to_string()
}

fn same_unread(expected: &str, got: i32) -> bool {
    if expected == "ovf" { got == i32::MAX } else { expected == got.to_string() }
}

#[test]
fn json_igual_ao_do_csharp() {
    for v in lines(VECTORS, "json") {
        let json = text_of(v[0]).unwrap();
        assert_eq!(record(v[0]).to_json(), json);
    }
}

#[test]
fn leitura_igual_a_do_csharp() {
    for v in lines(VECTORS, "read") {
        let input = text_of(v[0]).unwrap();
        // Sem "Time", o C# põe a hora de agora: o teste usa a que ele pôs.
        let now = match v[1] {
            "bad" | "null" => 0,
            out => {
                let out = text_of(out).unwrap();
                let at = out.find("\"Time\":\"").unwrap() + 8;
                notifications::parse_datetime(&out[at..at + out[at..].find('"').unwrap()]).unwrap()
            }
        };
        let got = NotificationRecord::parse_json(input.as_bytes(), now);
        match v[1] {
            "bad" | "null" => assert!(got.is_none(), "{input} leu {got:?}"),
            out => assert_eq!(got.map(|r| r.to_json()).as_deref(), text_of(out).as_deref(), "{input}"),
        }
    }
}

fn big_record(i: usize) -> NotificationRecord {
    let base = notifications::parse_datetime("2026-12-01T12:00:00Z").unwrap();
    NotificationRecord {
        id: format!("id{}", i * 7919 % 3000),
        kind: screenflow_room::notifications::NotificationKind((i % 12) as i32),
        title: format!("t{}", i % 3),
        body: format!("b{}", i % 4),
        time: base + (i % 997) as i64 * 10_000_000,
        read: i.is_multiple_of(3),
        group_key: i.is_multiple_of(5).then(|| format!("g{}", i % 2)),
        resolved: i.is_multiple_of(7),
        count: 1 + (i % 2) as i32,
        ..NotificationRecord::default()
    }
}

fn target_of(field: &str) -> NotificationTarget {
    let p: Vec<&str> = field.split(':').collect();
    let guid = |t: &str| (t != "-").then(|| Uuid::parse_str(t).unwrap());
    NotificationTarget { kind: NotificationTargetType(p[0].parse().unwrap()), peer_id: guid(p[1]), server_id: guid(p[2]), channel: text_of(p[3]) }
}

#[test]
fn central_igual_a_do_csharp() {
    let mut centers: HashMap<&str, (NotificationCenter, Arc<AtomicUsize>)> = HashMap::new();
    let mut big_step: HashMap<&str, usize> = HashMap::new();
    for line in VECTORS.lines() {
        let v: Vec<&str> = line.split('\t').collect();
        match v[0] {
            "cnew" => {
                let max: usize = v[2].parse().unwrap();
                // O gerador também cria centrais com 0 e -5 (viram 1).
                let center = NotificationCenter::new(max);
                assert_eq!(center.max_entries(), max);
                let changes = Arc::new(AtomicUsize::new(0));
                let counter = changes.clone();
                center.subscribe(move || {
                    counter.fetch_add(1, Ordering::SeqCst);
                });
                centers.insert(v[1], (center, changes));
                big_step.insert(v[1], 0);
            }
            "cop" => {
                let (c, changes) = &centers[v[1]];
                changes.store(0, Ordering::SeqCst);
                let (op, args, expected) = (v[2], v[3], v[4]);
                let got = match op {
                    "post" => match c.post(record(args)) {
                        Ok(p) => format!(
                            "{:?}:{}:{}",
                            p.outcome,
                            p.record.as_ref().map_or("-".into(), |r| sha(&r.to_json())),
                            b(p.is_new())
                        ),
                        Err(_) => "noid".into(),
                    },
                    "bigpost" => {
                        // As sequências grandes só viram linha a cada 100 publicações, sempre com os mesmos avisos.
                        let until: usize = args.parse().unwrap();
                        let from = big_step[v[1]];
                        let mut last = String::new();
                        for i in from..=until {
                            changes.store(0, Ordering::SeqCst);
                            let p = c.post(big_record(i)).unwrap();
                            last = format!("{:?}:{}:{}", p.outcome, p.record.as_ref().map_or("-".into(), |r| sha(&r.to_json())), b(p.is_new()));
                        }
                        big_step.insert(v[1], until + 1);
                        last
                    }
                    "markread" => b(c.mark_read(&text_of(args).unwrap())).into(),
                    "bytarget" => {
                        let t = target_of(args);
                        let unread_for = c.unread_for(&t);
                        let n = c.mark_read_by_target(&t);
                        let (want_unread, _) = expected.split_once(':').unwrap();
                        assert!(same_unread(want_unread, unread_for), "{line}");
                        format!("{want_unread}:{n}")
                    }
                    "allread" => c.mark_all_read().to_string(),
                    "remove" => b(c.remove(&text_of(args).unwrap())).into(),
                    "clear" => c.clear(args == "1").to_string(),
                    "resolve" => {
                        let (id, body) = args.split_once(':').unwrap();
                        b(c.resolve(&text_of(id).unwrap(), text_of(body).as_deref())).into()
                    }
                    "get" => {
                        let id = text_of(args).unwrap();
                        format!("{}:{}", c.get(&id).map_or("-".into(), |r| sha(&r.to_json())), b(c.contains(&id)))
                    }
                    "load" => {
                        c.load(records(args));
                        "-".into()
                    }
                    other => panic!("{other}"),
                };
                assert_eq!(got, expected, "{line}");
                let want: Vec<&str> = v[6..].to_vec();
                let mine = state(c);
                let mine: Vec<&str> = mine.split('\t').collect();
                assert_eq!((mine[0], mine[1], mine[3]), (want[0], want[1], want[3]), "{op} {}", &line[..line.len().min(300)]);
                assert!(same_unread(want[2], mine[2].parse().unwrap()), "{line}");
                assert_eq!(v[5], changes.load(Ordering::SeqCst).to_string(), "avisos de mudança ({op})");
            }
            _ => {}
        }
    }
    assert!(centers.len() >= 80);
}

#[test]
fn arquivo_cifrado_abre_nas_duas_versoes() {
    let dir = std::env::temp_dir().join(format!("sf-notif-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (i, v) in lines(VECTORS, "store").into_iter().enumerate() {
        let key = unhex(v[0]);
        let saved = records(v[1]);
        let expected: Vec<String> = records(v[3]).iter().map(NotificationRecord::to_json).collect();
        // O arquivo do C# abre aqui.
        let path = dir.join(format!("{i}.history"));
        std::fs::write(&path, unhex(v[2])).unwrap();
        let store = NotificationStore::new(&path, &key).unwrap();
        let loaded: Vec<String> = store.load().iter().map(NotificationRecord::to_json).collect();
        assert_eq!(loaded, expected);
        // O que o Rust grava tem os mesmos registros (o sorteio da cifra muda os bytes).
        let mine = dir.join(format!("{i}-rust.history"));
        NotificationStore::new(&mine, &key).unwrap().save(&saved);
        let csharp = EncryptedLog::new(&path, &key).unwrap().read_all(1000).unwrap();
        let rust = EncryptedLog::new(&mine, &key).unwrap().read_all(1000).unwrap();
        assert_eq!(rust, csharp);
    }
    for v in lines(VECTORS, "storeraw") {
        let path = dir.join("raw.history");
        std::fs::write(&path, unhex(v[1])).unwrap();
        let loaded: Vec<String> = NotificationStore::new(&path, &unhex(v[0])).unwrap().load().iter().map(NotificationRecord::to_json).collect();
        let expected: Vec<String> = records(v[2]).iter().map(NotificationRecord::to_json).collect();
        assert_eq!(loaded, expected);
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn previa_igual_a_do_csharp() {
    for v in lines(VECTORS, "preview") {
        let text = text_of(v[0]);
        let max: usize = v[1].parse().unwrap();
        assert_eq!(s(Some(&notifications::preview(text.as_deref(), max))), v[2], "{text:?} {max}");
        assert_eq!(s(Some(&notifications::body(text.as_deref(), true, 110))), v[3]);
        assert_eq!(s(Some(&notifications::body(text.as_deref(), false, 110))), v[4]);
    }
}

#[test]
fn hora_relativa_igual_a_do_csharp() {
    // O gerador rodou em UTC; aqui a hora local também é UTC.
    for v in lines(VECTORS, "relative") {
        let (at, now): (i64, i64) = (v[0].parse().unwrap(), v[1].parse().unwrap());
        assert_eq!(s(Some(&notifications::relative_with(at, now, |t| t))), v[2], "{at} {now}");
    }
}

#[test]
fn limite_igual_ao_do_csharp() {
    for v in lines(VECTORS, "limiter") {
        let second = 10_000_000i64;
        let limiter = if v[0] == "-" {
            PopupLimiter::default()
        } else {
            let g: Vec<i64> = v[0].split(':').map(|x| x.parse::<i64>().unwrap() * second).collect();
            PopupLimiter::new(Some(g[0]), Some(g[1]), Some(g[2]))
        };
        for step in v[1].split(',') {
            let p: Vec<&str> = step.split(':').collect();
            let channel = [PopupChannel::Sound, PopupChannel::InApp, PopupChannel::Native][p[0].parse::<usize>().unwrap()];
            assert_eq!(b(limiter.allow(channel, p[1] == "1", p[2].parse().unwrap())), p[3], "{step}");
        }
    }
}

#[test]
fn persistencia_grava_depois_da_ultima_mudanca_e_ao_fechar() {
    use screenflow_room::notifications::{NotificationKind, NotificationPersistence};
    use std::time::Duration;
    let dir = std::env::temp_dir().join(format!("sf-notif-p-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(NotificationStore::FILE_NAME);
    let key = [7u8; 32];
    let saved = || NotificationStore::new(&path, &key).unwrap().load();
    let center = Arc::new(NotificationCenter::default());
    let mut persistence = NotificationPersistence::with_delay(center.clone(), NotificationStore::new(&path, &key).unwrap(), Duration::from_millis(300));
    let post = |id: &str, kind: NotificationKind| {
        center.post(NotificationRecord { id: id.into(), kind, title: "t".into(), ..NotificationRecord::default() }).unwrap();
    };
    post("a", NotificationKind::DIRECT_MESSAGE);
    std::thread::sleep(Duration::from_millis(150));
    post("b", NotificationKind::UPDATE);
    post("c", NotificationKind::INCOMING_CALL);
    std::thread::sleep(Duration::from_millis(200));
    // Ainda dentro do intervalo depois da última mudança: nada gravado.
    assert!(saved().is_empty());
    // Grava logo depois do intervalo (no CI do Windows a thread pode acordar um pouco depois: espera até 3 s).
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while saved().is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let ids: Vec<String> = saved().into_iter().map(|n| n.id).collect();
    assert_eq!(ids, ["a", "c"], "do mais antigo para o mais novo, sem a versão nova");
    post("d", NotificationKind::MENTION);
    persistence.close();
    assert_eq!(saved().len(), 3, "fechar grava na hora");
    // Depois de fechar, mudanças não gravam mais.
    post("e", NotificationKind::MENTION);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(saved().len(), 3);
    // Ao abrir de novo, a chamada que estava tocando volta resolvida e lida.
    let again = Arc::new(NotificationCenter::default());
    let _p = NotificationPersistence::new(again.clone(), NotificationStore::new(&path, &key).unwrap());
    let call = again.get("c").unwrap();
    assert!(call.critical && call.resolved && call.read);
    assert_eq!(again.snapshot().iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["d", "c", "a"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn soma_de_nao_lidas_satura_em_vez_de_derrubar() {
    let c = NotificationCenter::default();
    for id in ["a", "b", "c"] {
        c.post(NotificationRecord { id: id.into(), count: i32::MAX, ..NotificationRecord::default() }).unwrap();
    }
    assert_eq!(c.unread_count(), i32::MAX);
}

/// Casos que os vetores aleatórios quase não sorteiam (regras lidas do `NotificationCenter.cs` da 1.8.5).
#[test]
fn casos_raros_da_central() {
    use screenflow_room::notifications::NotificationPostOutcome as Out;
    let rec = |id: &str| NotificationRecord { id: id.into(), title: "t".into(), body: "b".into(), ..NotificationRecord::default() };
    // Mesmo Id e mesmo texto, mas agora resolvido: é atualização, não repetido.
    let c = NotificationCenter::default();
    c.post(rec("a")).unwrap();
    assert_eq!(c.post(NotificationRecord { resolved: true, ..rec("a") }).unwrap().outcome, Out::Updated);
    // A chave do grupo é cortada em 200 unidades com "…".
    let key = "k".repeat(201);
    let r = c.post(NotificationRecord { group_key: Some(key.clone()), ..rec("g") }).unwrap().record.unwrap();
    assert_eq!(r.group_key.unwrap(), format!("{}…", &key[..200]));
    let r = c.post(NotificationRecord { group_key: Some("k".repeat(200)), ..rec("h") }).unwrap().record.unwrap();
    assert_eq!(r.group_key.unwrap().len(), 200);
    // Destino "None" nunca é o mesmo lugar.
    assert!(!NotificationTarget::none().same_destination(&NotificationTarget::none()));
    c.post(rec("n")).unwrap();
    assert_eq!(c.mark_read_by_target(&NotificationTarget::none()), 0);
    // Lembra os últimos 2000 Ids: um aviso agrupado continua repetido até sair dessa memória.
    let c = NotificationCenter::default();
    let grouped = |id: String| NotificationRecord { id, group_key: Some("g".into()), ..rec("") };
    c.post(grouped("base".into())).unwrap();
    for i in 0..2000 {
        assert_eq!(c.post(grouped(format!("x{i}"))).unwrap().outcome, Out::Grouped);
    }
    assert_eq!(c.post(grouped("x0".into())).unwrap().outcome, Out::Duplicate);
    c.post(grouped("x2000".into())).unwrap();
    assert_eq!(c.post(grouped("x0".into())).unwrap().outcome, Out::Grouped);
    assert_eq!(c.post(grouped("x2".into())).unwrap().outcome, Out::Duplicate);
}
