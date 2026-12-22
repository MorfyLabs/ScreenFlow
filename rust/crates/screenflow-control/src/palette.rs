//! As cores das setas de quem controla o mouse (1.7.5, `PointerPalette.cs`): cada pessoa ganha uma cor sorteada, sem
//! repetir enquanto sobrar cor.

use std::collections::HashSet;

/// Cores opacas (0xFFRRGGBB).
pub const COLORS: [u32; 12] = [
    0xFFFF4D6D, 0xFFFF9F1C, 0xFFFFD60A, 0xFF2EC4B6, 0xFF2D9CFF, 0xFFA855F7, 0xFFFF5CC8, 0xFF22C55E, 0xFF00D1FF, 0xFFFF6B35, 0xFF9B8CFF,
    0xFF8AC926,
];

/// Sorteia uma cor que ninguém está usando (se todas estão em uso, qualquer uma). `next(n)` sorteia de 0 a n-1, como o
/// `Random.Next(n)` do .NET.
pub fn pick(used: &HashSet<u32>, mut next: impl FnMut(usize) -> usize) -> u32 {
    let free: Vec<u32> = COLORS.iter().copied().filter(|c| !used.contains(c)).collect();
    if free.is_empty() { COLORS[next(COLORS.len())] } else { free[next(free.len())] }
}

/// Um sorteio de 0 a n-1 com o gerador do sistema (para o host).
pub fn random_below(n: usize) -> usize {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    let value = u64::from_le_bytes(bytes[..8].try_into().unwrap_or_default());
    (value % n.max(1) as u64) as usize
}
