//! Uma hora como o `DateTimeOffset` do .NET a guarda e o `System.Text.Json` a escreve: ticks de 100 ns desde 0001-01-01
//! (UTC) e o fuso em minutos. As conversas privadas gravadas pela versão em C# têm a hora com essa precisão; manter os
//! ticks e o fuso faz o arquivo regravado sair igual.

use std::cmp::Ordering;

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Timelike};

pub const TICKS_PER_MS: i64 = 10_000;
pub const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
/// Os ticks de 1970-01-01.
pub const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
/// O último tick de 9999-12-31.
pub const MAX_TICKS: i64 = 3_155_378_975_999_999_999;

/// A hora (comparada pelo instante, como o `DateTimeOffset`: o fuso não muda a ordem).
#[derive(Clone, Copy, Debug, Default)]
pub struct NetTime {
    /// Ticks em UTC desde 0001-01-01.
    pub utc_ticks: i64,
    /// O fuso (de -840 a 840 minutos).
    pub offset_minutes: i16,
}

impl PartialEq for NetTime {
    fn eq(&self, other: &Self) -> bool {
        self.utc_ticks == other.utc_ticks
    }
}

impl Eq for NetTime {}

impl PartialOrd for NetTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NetTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.utc_ticks.cmp(&other.utc_ticks)
    }
}

impl NetTime {
    /// `DateTimeOffset.MinValue`.
    pub const MIN: NetTime = NetTime { utc_ticks: 0, offset_minutes: 0 };

    /// `DateTimeOffset.FromUnixTimeMilliseconds` (em UTC).
    pub fn from_unix_ms(ms: i64) -> Self {
        Self { utc_ticks: (UNIX_EPOCH_TICKS + ms.saturating_mul(TICKS_PER_MS)).clamp(0, MAX_TICKS), offset_minutes: 0 }
    }

    /// A hora atual, em UTC (`DateTimeOffset.UtcNow`).
    pub fn now() -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        Self { utc_ticks: UNIX_EPOCH_TICKS + (now.as_nanos() / 100) as i64, offset_minutes: 0 }
    }

    /// A hora atual com o fuso deste PC (`DateTimeOffset.Now`).
    pub fn now_local() -> Self {
        let offset = chrono::Local::now().offset().local_minus_utc() / 60;
        NetTime { offset_minutes: offset as i16, ..Self::now() }
    }

    /// `ToUnixTimeMilliseconds` (arredonda para baixo, como o .NET).
    pub fn to_unix_ms(self) -> i64 {
        (self.utc_ticks - UNIX_EPOCH_TICKS).div_euclid(TICKS_PER_MS)
    }

    pub fn add_ticks(self, ticks: i64) -> Self {
        Self { utc_ticks: self.utc_ticks.saturating_add(ticks).clamp(0, MAX_TICKS), ..self }
    }

    pub fn add_ms(self, ms: i64) -> Self {
        self.add_ticks(ms.saturating_mul(TICKS_PER_MS))
    }

    fn local_ticks(self) -> i64 {
        self.utc_ticks + self.offset_minutes as i64 * TICKS_PER_MINUTE
    }

    /// Como o `System.Text.Json` escreve: `2026-10-26T07:33:20.1234567+00:00`, sem os zeros do fim da fração.
    pub fn to_json(self) -> String {
        let local = self.local_ticks();
        let date = NaiveDate::from_ymd_opt(1, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap()
            + Duration::seconds(local.div_euclid(TICKS_PER_SECOND));
        let fraction = local.rem_euclid(TICKS_PER_SECOND);
        let mut text = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            date.year(),
            date.month(),
            date.day(),
            date.hour(),
            date.minute(),
            date.second()
        );
        if fraction != 0 {
            text.push('.');
            text.push_str(format!("{fraction:07}").trim_end_matches('0'));
        }
        let sign = if self.offset_minutes < 0 { '-' } else { '+' };
        let offset = self.offset_minutes.unsigned_abs();
        text.push_str(&format!("{sign}{:02}:{:02}", offset / 60, offset % 60));
        text
    }

    /// Lê a hora no formato ISO 8601 que o `System.Text.Json` aceita (`yyyy-MM-dd`, com `THH:mm`, `:ss`, a fração e o
    /// fuso `Z` ou `±HH:mm`). Sem fuso, vale UTC (os arquivos do ScreenFlow sempre têm o fuso).
    pub fn parse_json(text: &str) -> Option<Self> {
        let b = text.as_bytes();
        let digits = |range: std::ops::Range<usize>| -> Option<u32> {
            let part = b.get(range)?;
            part.iter().all(u8::is_ascii_digit).then(|| part.iter().fold(0, |n, d| n * 10 + (d - b'0') as u32))
        };
        let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
        if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') {
            return None;
        }
        let date = NaiveDate::from_ymd_opt(year as i32, month, day)?;
        let mut at = 10;
        let (mut hour, mut minute, mut second, mut fraction) = (0, 0, 0, 0i64);
        if b.get(at) == Some(&b'T') {
            hour = digits(11..13)?;
            if b.get(13) != Some(&b':') {
                return None;
            }
            minute = digits(14..16)?;
            at = 16;
            if b.get(at) == Some(&b':') {
                second = digits(17..19)?;
                at = 19;
                if b.get(at) == Some(&b'.') {
                    let start = at + 1;
                    let mut end = start;
                    while b.get(end).is_some_and(u8::is_ascii_digit) {
                        end += 1;
                    }
                    if end == start {
                        return None;
                    }
                    // Mais de 7 casas: o resto é descartado (o .NET guarda até o tick).
                    let kept = &text[start..end.min(start + 7)];
                    fraction = format!("{kept:0<7}").parse().ok()?;
                    at = end;
                }
            }
        }
        let offset_minutes: i16 = match b.get(at) {
            None => 0,
            Some(b'Z') if at + 1 == b.len() => 0,
            Some(&sign @ (b'+' | b'-')) => {
                if b.len() != at + 6 || b[at + 3] != b':' {
                    return None;
                }
                let (h, m) = (digits(at + 1..at + 3)?, digits(at + 4..at + 6)?);
                if h > 14 || m > 59 || h * 60 + m > 840 {
                    return None;
                }
                let minutes = (h * 60 + m) as i16;
                if sign == b'-' { -minutes } else { minutes }
            }
            _ => return None,
        };
        let time = date.and_hms_opt(hour, minute, second)?;
        let local = ticks_of(time) + fraction;
        let utc = local - offset_minutes as i64 * TICKS_PER_MINUTE;
        (0..=MAX_TICKS).contains(&utc).then_some(Self { utc_ticks: utc, offset_minutes })
    }
}

fn ticks_of(time: NaiveDateTime) -> i64 {
    let start = NaiveDate::from_ymd_opt(1, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
    (time - start).num_seconds() * TICKS_PER_SECOND
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_like_system_text_json() {
        let t = NetTime::from_unix_ms(1_793_000_000_123);
        assert_eq!(t.to_json(), "2026-10-26T07:33:20.123+00:00");
        let t = NetTime { offset_minutes: -180, ..NetTime::from_unix_ms(1_793_000_000_000) };
        assert_eq!(t.to_json(), "2026-10-26T04:33:20-03:00");
        assert_eq!(NetTime::MIN.to_json(), "0001-01-01T00:00:00+00:00");
        let t = NetTime::from_unix_ms(1_793_000_000_000).add_ticks(1_234_567);
        assert_eq!(t.to_json(), "2026-10-26T07:33:20.1234567+00:00");
        for text in ["2026-10-26T07:33:20.123+00:00", "2026-10-26T04:33:20-03:00", "0001-01-01T00:00:00+00:00", "2026-10-26T07:33:20.1234567+05:30"] {
            assert_eq!(NetTime::parse_json(text).unwrap().to_json(), text);
        }
        assert_eq!(NetTime::parse_json("2026-10-26T07:33:20Z").unwrap(), NetTime::from_unix_ms(1_793_000_000_000));
        assert!(NetTime::parse_json("2026-13-26T07:33:20Z").is_none());
    }
}
