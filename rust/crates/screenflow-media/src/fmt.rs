//! Números e contas como o .NET faz, para os textos e os cálculos saírem iguais aos da versão em C#: arredondamento com o
//! meio para o par (`Math.Round`), mínimo e máximo que propagam NaN (`Math.Min`/`Math.Max`) e as formatações em pt-BR.

use screenflow_room::files::format_decimal;
use screenflow_room::text;

/// `char.ToUpperInvariant`: o "ı" fica "ı" (o .NET não junta com o "I"), e uma letra fora do plano básico (meio par no
/// C#) fica como está.
pub fn upper_char(c: char) -> char {
    if c == '\u{131}' || c.len_utf16() == 2 {
        return c;
    }
    text::upper_invariant(c.encode_utf8(&mut [0; 4])).chars().next().unwrap_or(c)
}

/// A chave de comparação do `OrdinalIgnoreCase`: como [`upper_char`], e o "ſ" também não vira "S".
pub fn ordinal_upper(value: &str) -> String {
    value.chars().map(|c| if c == '\u{17F}' { c } else { upper_char(c) }).collect()
}

/// `Math.Round(x)`: o meio vai para o par.
pub fn round(value: f64) -> f64 {
    value.round_ties_even()
}

/// `Math.Round(x, digits)`: multiplica, arredonda (meio para o par) e divide, como o .NET.
pub fn round_to(value: f64, digits: u32) -> f64 {
    if value.abs() >= 1e16 {
        return value;
    }
    let power = 10f64.powi(digits as i32);
    (value * power).round_ties_even() / power
}

/// `Math.Min(a, b)` do .NET: NaN se qualquer um for NaN.
pub fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
}

/// `Math.Max(a, b)` do .NET: NaN se qualquer um for NaN.
pub fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

/// `MathF.Max(a, b)`: NaN se qualquer um for NaN.
pub fn max_f32(a: f32, b: f32) -> f32 {
    if a.is_nan() || b.is_nan() { f32::NAN } else { a.max(b) }
}

/// `Math.Clamp(x, min, max)` do .NET: um valor NaN passa como está (o do Rust também), e limites NaN não derrubam.
pub fn clamp(value: f64, low: f64, high: f64) -> f64 {
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

/// O `(int)x` do C# para um double (o C# trunca; fora da faixa o resultado não importa aqui, então satura).
pub fn to_int(value: f64) -> i32 {
    value as i32
}

/// Formato "0" (inteiro, meio para longe do zero, sobre os 15 dígitos significativos).
pub fn whole(value: f64) -> String {
    format_decimal(value, 0)
}

/// Formato "0.#": uma casa, sem o ",0" quando não tem decimal.
pub fn one_decimal(value: f64) -> String {
    let text = format_decimal(value, 1);
    match text.strip_suffix(",0") {
        Some(rest) => rest.to_string(),
        None => text,
    }
}

/// Formato "P{decimals}" em pt-BR ("2,3%"): o valor vezes 100, arredondado direto do valor binário (meio para o par no
/// dígito, como o Dragon4 do .NET), com separador de milhar.
pub fn percent(value: f64, decimals: usize) -> String {
    let text = format!("{:.*}", decimals + 2, value.abs());
    let (integer, fraction) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let integer = format!("{integer}{}", &fraction[..2]);
    let fraction = &fraction[2..];
    let integer = integer.trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    let mut grouped = String::new();
    for (i, c) in integer.chars().enumerate() {
        if i > 0 && (integer.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(c);
    }
    let negative = value < 0.0 && (integer != "0" || fraction.bytes().any(|b| b != b'0'));
    let sign = if negative { "-" } else { "" };
    if decimals == 0 { format!("{sign}{grouped}%") } else { format!("{sign}{grouped},{fraction}%") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_and_text_follow_dotnet() {
        assert_eq!(round(2.5), 2.0);
        assert_eq!(round(3.5), 4.0);
        assert_eq!(round_to(2.25, 1), 2.2);
        assert_eq!(one_decimal(2.0), "2");
        assert_eq!(one_decimal(2.25), "2,3");
        assert_eq!(whole(134.5), "135");
        assert_eq!(percent(0.023, 1), "2,3%");
        assert_eq!(percent(0.5, 0), "50%");
        assert_eq!(percent(12.5, 1), "1.250,0%");
        assert!(min(1.0, f64::NAN).is_nan());
        assert!(clamp(f64::NAN, 0.0, 1.0).is_nan());
        assert_eq!(clamp(5.0, 0.0, f64::NAN), 5.0);
    }
}
