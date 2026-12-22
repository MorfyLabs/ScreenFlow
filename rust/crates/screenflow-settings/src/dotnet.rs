//! Pedaços do .NET que as configurações usam e que precisam sair iguais: o número com casas como o `System.Text.Json`
//! escreve, o `Path.IsPathFullyQualified` do Windows, o `Convert.FromBase64String` e o `Environment.MachineName`.

/// Um `double` como o `System.Text.Json` (e o `ToString("R")` do .NET Core 3.0 em diante) escreve: os menos dígitos que
/// voltam ao mesmo número; com expoente (`1E+15`, `1E-05`) quando ele é 15 ou mais, ou menor que -4. `-0` sai como `-0`.
pub fn double(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "∞".into() } else { "-∞".into() };
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    // "{:e}" dá os dígitos mais curtos que voltam ao número: "1.2345e-7".
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let sign = if value < 0.0 { "-" } else { "" };
    if !(-4..15).contains(&exponent) {
        let mut text = String::from(sign);
        text.push_str(&digits[..1]);
        if digits.len() > 1 {
            text.push('.');
            text.push_str(&digits[1..]);
        }
        text.push('E');
        text.push(if exponent < 0 { '-' } else { '+' });
        text.push_str(&format!("{:02}", exponent.unsigned_abs()));
        return text;
    }
    let point = exponent + 1; // quantos dígitos ficam antes da vírgula
    let mut text = String::from(sign);
    if point <= 0 {
        text.push_str("0.");
        for _ in 0..-point {
            text.push('0');
        }
        text.push_str(&digits);
    } else if point as usize >= digits.len() {
        text.push_str(&digits);
        for _ in 0..point as usize - digits.len() {
            text.push('0');
        }
    } else {
        text.push_str(&digits[..point as usize]);
        text.push('.');
        text.push_str(&digits[point as usize..]);
    }
    text
}

/// `Path.IsPathFullyQualified` do Windows: `C:\pasta` ou `C:/pasta`, `\\servidor\pasta` e `\\?\…`. `C:pasta`, `\pasta`
/// e caminhos relativos não valem.
pub fn is_path_fully_qualified_windows(path: &str) -> bool {
    let b = path.as_bytes();
    let separator = |c: u8| c == b'\\' || c == b'/';
    if b.len() < 2 {
        return false;
    }
    if separator(b[0]) {
        // "\\servidor", "\\?\", "\\.\": dois separadores (ou "\?" do caminho de dispositivo).
        return b[1] == b'?' || separator(b[1]);
    }
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && separator(b[2])
}

/// `Path.IsPathFullyQualified` do sistema em que o app roda (no Linux, só os que começam com `/`).
static UNIX_PATHS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Só para os testes: os casos conferidos com a 1.8.5 foram gerados pelo .NET no Linux, que só aceita caminhos com "/".
/// No Windows os testes ligam isto para comparar com as mesmas regras; a regra do Windows tem testes próprios.
#[doc(hidden)]
pub fn use_unix_paths_for_tests(on: bool) {
    UNIX_PATHS.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn is_path_fully_qualified(path: &str) -> bool {
    if cfg!(windows) && !UNIX_PATHS.load(std::sync::atomic::Ordering::Relaxed) {
        is_path_fully_qualified_windows(path)
    } else {
        path.starts_with('/')
    }
}

/// `Convert.FromBase64String`: espaços, tabs e quebras de linha no meio são ignorados; o `=` do fim tem de estar certo.
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let compact: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
    if !compact.len().is_multiple_of(4) {
        return None;
    }
    screenflow_security::b64::decode(&compact)
}

/// `Environment.MachineName`: no Windows o nome NetBIOS do PC (`COMPUTERNAME`); nos outros, o nome do host até o
/// primeiro ponto.
pub fn machine_name() -> String {
    if cfg!(windows)
        && let Ok(name) = std::env::var("COMPUTERNAME")
        && !name.is_empty()
    {
        return name;
    }
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_default();
    let host = host.trim();
    let host = host.split('.').next().unwrap_or(host);
    if host.is_empty() { "localhost".into() } else { host.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_like_dotnet() {
        let cases = [
            (0.8, "0.8"),
            (-1.0, "-1"),
            (1.0, "1"),
            (0.0, "0"),
            (-0.0, "-0"),
            (100000.0, "100000"),
            (0.0001, "0.0001"),
            (0.00001, "1E-05"),
            (1e-7, "1E-07"),
            (1e15, "1E+15"),
            (1e14, "100000000000000"),
            (123456789012345.0, "123456789012345"),
            (1234567890123456.0, "1.234567890123456E+15"),
            (123456789012345680.0, "1.2345678901234568E+17"),
            (f64::MAX, "1.7976931348623157E+308"),
            (5e-324, "5E-324"),
            (0.30000000000000004, "0.30000000000000004"),
            (2.5e-3, "0.0025"),
            (-12.36, "-12.36"),
            (1.5e-5, "1.5E-05"),
            (2.5e300, "2.5E+300"),
        ];
        for (value, expected) in cases {
            assert_eq!(double(value), expected, "{value:e}");
        }
    }

    #[test]
    fn windows_paths() {
        for path in ["C:\\Pasta", "c:/x", "\\\\servidor\\pasta", "\\\\?\\C:\\x", "//srv/x", "\\?\\x"] {
            assert!(is_path_fully_qualified_windows(path), "{path}");
        }
        for path in ["C:pasta", "\\pasta", "relativa\\pasta", "C:", "", "1:\\x", "/x"] {
            assert!(!is_path_fully_qualified_windows(path), "{path}");
        }
    }
}
