//! Compara a cifra da voz das chamadas com a versão em C# 1.8.5: três pessoas lacram quadros (o Rust tem de dar os mesmos
//! bytes, com as mesmas épocas) e abrem quadros repetidos, mexidos, fora de ordem e de época velha.

mod common;

use std::collections::VecDeque;

use common::{hex, unhex};
use screenflow_room::call_media::CallMediaCipher;
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-call-media-1.8.5.txt");

#[test]
fn call_media_matches_csharp() {
    let rows: Vec<Vec<&str>> = VECTORS.lines().map(|l| l.split('\t').collect()).collect();
    let starts: Vec<usize> = (0..rows.len()).filter(|&i| rows[i][0] == "scenario").collect();
    let (mut seals, mut opens) = (0, 0);
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(rows.len());
        let head = &rows[start];
        let call = Uuid::parse_str(head[1]).unwrap();
        let secret = unhex(head[2]);
        let other = unhex(head[3]);
        let outsider = head[4] == "1";
        let people: Vec<Uuid> = head[5].split(',').map(|p| Uuid::parse_str(p).unwrap()).collect();
        let ciphers: Vec<CallMediaCipher> = (0..3)
            .map(|who| {
                // As épocas que essa pessoa usou no C#, na ordem (a primeira é a sorteada ao criar a cifra).
                let mut epochs: VecDeque<u32> = rows[start..end]
                    .iter()
                    .filter(|r| r[0] == "epoch" && r[1] == who.to_string())
                    .map(|r| r[2].parse().unwrap())
                    .collect();
                let key = if who == 2 && outsider { &other } else { &secret };
                CallMediaCipher::with_epochs(key, call, people[who], move || epochs.pop_front().unwrap_or(0)).unwrap()
            })
            .collect();
        for row in &rows[start + 1..end] {
            match row[0] {
                "seal" => {
                    let who: usize = row[1].parse().unwrap();
                    let got = ciphers[who]
                        .seal(row[2].parse().unwrap(), &unhex(row[3]), &unhex(row[4]))
                        .map_or("err".to_string(), |s| hex(&s));
                    assert_eq!(got, row[5], "{}", row.join(" "));
                    seals += 1;
                }
                "open" => {
                    let reader: usize = row[1].parse().unwrap();
                    let got = ciphers[reader].open(Uuid::parse_str(row[2]).unwrap(), row[3].parse().unwrap(), &unhex(row[4]));
                    let got = match got {
                        Some((current, previous)) => format!("1\t{}\t{}", hex(&current), hex(&previous)),
                        None => "0\t\t".into(),
                    };
                    assert_eq!(got, row[5..].join("\t"), "{}", row.join(" "));
                    opens += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!(starts.len(), 41);
    assert_eq!((seals, opens), (2521, 3533));
}

#[test]
fn rejects_wrong_secret_size() {
    assert!(CallMediaCipher::new(&[0; 31], Uuid::nil(), Uuid::nil()).is_none());
    assert!(CallMediaCipher::new(&[0; 32], Uuid::nil(), Uuid::nil()).is_some());
}
