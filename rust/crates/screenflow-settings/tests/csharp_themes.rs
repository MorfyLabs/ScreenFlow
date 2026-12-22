//! Os temas de cor conferidos com vetores gerados pela versão em C# 1.8.5.

use screenflow_settings::color_themes::{self as themes, ColorTheme};
use std::collections::BTreeMap;

fn hex(text: &str) -> u32 {
    u32::from_str_radix(text, 16).unwrap()
}

fn double(text: &str) -> f64 {
    f64::from_bits(u64::from_str_radix(text, 16).unwrap())
}

/// O mesmo número, a menos do arredondamento da última casa: o `pow` vem da biblioteca do C, e a que vai dentro do
/// ScreenFlow.exe (crt-static) não é a mesma que o .NET usa. As cores que saem das contas são comparadas exatas.
fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()) || (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
}

fn theme(accent: u32) -> ColorTheme {
    themes::ALL.iter().copied().find(|t| t.accent == accent).unwrap_or(ColorTheme { id: "x", name: "X", accent })
}

#[test]
fn matches_csharp() {
    let data = include_str!("data/csharp-themes-1.8.5.txt");
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut seen_keys = BTreeMap::<(u32, bool), usize>::new();
    for (number, line) in data.lines().enumerate() {
        let f: Vec<&str> = line.split('\t').collect();
        let fail = |got: String| panic!("linha {}: {line}\n  rust: {got}", number + 1);
        *counts.entry(f[0]).or_default() += 1;
        match f[0] {
            "solid" | "grad" => {
                let accent = hex(f[1]);
                let dark = f[2] == "True";
                let palette = themes::palette(theme(accent), dark);
                *seen_keys.entry((accent, dark)).or_default() += 1;
                if f[0] == "solid" {
                    let got = palette.solid(f[3]);
                    if got != Some(hex(f[4])) {
                        fail(format!("{got:X?}"));
                    }
                } else {
                    let want: Vec<u32> = f[4].split(',').map(hex).collect();
                    let got = palette.gradient(f[3]);
                    if got != Some(want.as_slice()) {
                        fail(format!("{got:X?}"));
                    }
                }
            }
            "find" => {
                let id = if f[1] == "<null>" { None } else { Some(f[1]) };
                let found = themes::find(id).map(|t| t.id).unwrap_or("<none>");
                let resolved = themes::resolve(id).id;
                if found != f[2] || resolved != f[3] {
                    fail(format!("{found} {resolved}"));
                }
            }
            "lum" => {
                let got = themes::luminance(hex(f[1]));
                if !same(got, double(f[2])) {
                    fail(format!("{got:?}"));
                }
            }
            "con" => {
                let got = themes::contrast(hex(f[1]), hex(f[2]));
                if !same(got, double(f[3])) {
                    fail(format!("{got:?}"));
                }
            }
            "hsl" => {
                let a = hex(f[1]);
                let (h, s, l) = themes::to_hsl(a);
                let light = themes::lightness(a);
                if !same(h, double(f[2])) || !same(s, double(f[3])) || !same(l, double(f[4])) || !same(light, double(f[5])) {
                    fail(format!("{h:?} {s:?} {l:?} {light:?}"));
                }
            }
            "fhsl" => {
                let got = themes::from_hsl(double(f[1]), double(f[2]), double(f[3]));
                if got != hex(f[4]) {
                    fail(format!("{got:08X}"));
                }
            }
            "shift" => {
                let got = themes::shift(hex(f[1]), double(f[2]));
                if got != hex(f[3]) {
                    fail(format!("{got:08X}"));
                }
            }
            "alpha" => {
                let got = themes::with_alpha(hex(f[1]), f[2].parse().unwrap());
                if got != hex(f[3]) {
                    fail(format!("{got:08X}"));
                }
            }
            "ens" => {
                let got = themes::ensure_contrast(hex(f[1]), hex(f[2]), double(f[3]), f[4] == "True");
                if got != hex(f[5]) {
                    fail(format!("{got:08X}"));
                }
            }
            other => panic!("tipo desconhecido: {other}"),
        }
    }
    for (kind, minimum) in [("solid", 590), ("grad", 180), ("find", 17), ("lum", 3000), ("con", 3000), ("hsl", 3000), ("fhsl", 3000), ("shift", 3000), ("alpha", 3000), ("ens", 3000)] {
        assert!(counts.get(kind).copied().unwrap_or(0) >= minimum, "{kind}: {counts:?}");
    }
    // Cada paleta (todos os temas, mais três de fora da lista, nos dois modos) traz o mesmo número de cores que a do C#.
    for ((accent, dark), count) in seen_keys {
        let palette = themes::palette(theme(accent), dark);
        assert_eq!(palette.solids.len() + palette.gradients.len(), count, "{accent:08X} {dark}");
    }
}
