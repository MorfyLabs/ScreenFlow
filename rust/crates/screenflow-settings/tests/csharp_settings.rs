//! O `settings.json` lido, ajustado e gravado como a versão 1.8.5 em C# faz. Os vetores vêm de um programa em C# que
//! grava cada arquivo, abre com o `SettingsStore` e salva de novo (`tests/data/csharp-settings-1.8.5.txt`): uma linha
//! por caso com o arquivo de entrada e o que o C# gravou (o texto inteiro ou só o hash), ou `INVALID` quando o C#
//! desistiu do arquivo. Metade dos casos tem um protetor de segredos de teste registrado (o esquema "test", que guarda
//! os bytes como estão), para conferir os campos cifrados.

use std::sync::Arc;

use screenflow_security::secret::{self, SecretProtector};
use screenflow_settings::settings::{AppSettings, CURRENT_SETTINGS_VERSION};

struct TestProtector;

impl SecretProtector for TestProtector {
    fn scheme(&self) -> &str {
        "test"
    }
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.to_vec())
    }
    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.to_vec())
    }
}

const ID: &str = "0123456789abcdef0123456789abcdef";

fn b64(text: &str) -> String {
    String::from_utf8(screenflow_security::b64::decode(text).expect("base64")).expect("utf-8")
}

fn fnv(bytes: &[u8]) -> String {
    let mut h: u64 = 14695981039346656037;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
}

/// O id gerado na hora é aleatório: quando ele não estava no arquivo de entrada, vira "*" (o gerador faz o mesmo).
fn mask_new_id(saved: &str, input: &str) -> String {
    let marker = "\"InstanceId\": \"";
    let Some(start) = saved.find(marker).map(|i| i + marker.len()) else { return saved.to_string() };
    let end = start + saved[start..].find('"').unwrap();
    let id = &saved[start..end];
    if input.contains(id) { saved.to_string() } else { format!("{}*{}", &saved[..start], &saved[end..]) }
}

/// No Linux o C# grava com "\n"; no Windows, com "\r\n" (os dois lados usam a quebra do sistema).
fn unix(text: &str) -> String {
    text.replace("\r\n", "\n")
}

#[test]
fn settings_match_csharp() {
    // Os casos vêm do .NET no Linux, onde "C:\\pasta" não é um caminho completo.
    screenflow_settings::dotnet::use_unix_paths_for_tests(true);
    let data = include_str!("data/csharp-settings-1.8.5.txt");
    let mut machine = String::new();
    let (mut full, mut hashed, mut invalid) = (0, 0, 0);
    for (number, line) in data.lines().enumerate() {
        let p: Vec<&str> = line.split('\t').collect();
        let at = format!("linha {}", number + 1);
        match p[0] {
            "machine" => machine = p[1].to_string(),
            "fresh" => {
                secret::register(if p[1] == "test" { Some(Arc::new(TestProtector)) } else { None });
                let mut s = AppSettings::with_machine_name(&machine);
                s.settings_version = CURRENT_SETTINGS_VERSION;
                s.normalize_with(&machine);
                s.device_name = "PC".into();
                s.instance_id = Some(ID.into());
                s.normalize_with(&machine);
                assert_eq!(unix(&s.to_json()), b64(p[2]), "{at}");
            }
            "case" => {
                secret::register(if p[1] == "test" { Some(Arc::new(TestProtector)) } else { None });
                let input = b64(p[2]);
                let expected = p[3];
                match AppSettings::from_json_with(&input, &machine) {
                    Err(error) => {
                        assert!(expected.starts_with("INVALID"), "{at}: o Rust recusou ({error}) e o C# leu\n{input}");
                        invalid += 1;
                    }
                    Ok(mut s) => {
                        assert!(!expected.starts_with("INVALID"), "{at}: o C# recusou ({}) e o Rust leu\n{input}", p.get(4).unwrap_or(&""));
                        s.migrate();
                        s.normalize_with(&machine);
                        // (2.1.2) O teto de pessoas subiu de 64 para 1000; o resto continua igual ao C#.
                        s.max_viewers = s.max_viewers.min(64);
                        let saved = mask_new_id(&unix(&s.to_json()), &input);
                        if let Some(hash) = expected.strip_prefix("fnv:") {
                            assert_eq!(fnv(saved.as_bytes()), hash, "{at}\nentrada: {input}\nRust gravou:\n{saved}");
                            hashed += 1;
                        } else {
                            let expected = b64(expected);
                            if saved != expected {
                                let line = saved.lines().zip(expected.lines()).find(|(a, b)| a != b);
                                panic!("{at}: primeira linha diferente (Rust, C#): {line:?}\nentrada: {input}");
                            }
                            full += 1;
                        }
                    }
                }
            }
            other => panic!("{at}: linha desconhecida {other}"),
        }
    }
    secret::register(None);
    assert!(full >= 70 && hashed >= 400 && invalid >= 140, "{full} {hashed} {invalid}");
}
