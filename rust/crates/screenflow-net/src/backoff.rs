//! Backoff exponencial com jitter para reconexão automática (`Backoff.cs`).

use std::time::Duration;

/// O `System.Random` do .NET com semente (o algoritmo subtrativo de Knuth que o .NET usa quando recebe uma semente).
#[derive(Clone, Debug)]
pub struct DotnetRandom {
    seeds: [i32; 56],
    next: usize,
    next_p: usize,
}

impl DotnetRandom {
    pub fn new(seed: i32) -> Self {
        const MSEED: i32 = 161_803_398;
        let mut seeds = [0i32; 56];
        let subtraction = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = MSEED - subtraction;
        seeds[55] = mj;
        let mut mk = 1;
        let mut ii = 0;
        for _ in 1..55 {
            ii += 21;
            if ii >= 55 {
                ii -= 55;
            }
            seeds[ii] = mk;
            mk = mj - mk;
            if mk < 0 {
                mk += i32::MAX;
            }
            mj = seeds[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let mut n = i + 30;
                if n >= 55 {
                    n -= 55;
                }
                seeds[i] = seeds[i].wrapping_sub(seeds[1 + n]);
                if seeds[i] < 0 {
                    seeds[i] += i32::MAX;
                }
            }
        }
        Self { seeds, next: 0, next_p: 21 }
    }

    fn sample(&mut self) -> i32 {
        let mut next = self.next + 1;
        if next >= 56 {
            next = 1;
        }
        let mut next_p = self.next_p + 1;
        if next_p >= 56 {
            next_p = 1;
        }
        let mut value = self.seeds[next].wrapping_sub(self.seeds[next_p]);
        if value == i32::MAX {
            value -= 1;
        }
        if value < 0 {
            value += i32::MAX;
        }
        self.seeds[next] = value;
        self.next = next;
        self.next_p = next_p;
        value
    }

    /// `Random.NextDouble`: em [0, 1).
    pub fn next_double(&mut self) -> f64 {
        f64::from(self.sample()) * (1.0 / f64::from(i32::MAX))
    }
}

/// Uma semente diferente a cada backoff sem semente (o C# usa um `Random` novo).
fn time_seed() -> i32 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let extra = COUNTER.fetch_add(0x9E37_79B9, std::sync::atomic::Ordering::Relaxed);
    ((nanos as u32) ^ ((nanos >> 32) as u32) ^ extra) as i32 & i32::MAX
}

/// `TimeSpan.FromMilliseconds(double)`: os ticks de 100 ns truncados.
fn from_milliseconds(ms: f64) -> Duration {
    let ticks = (ms * 10_000.0) as i64;
    Duration::from_nanos(ticks.max(0) as u64 * 100)
}

#[derive(Clone, Debug)]
pub struct Backoff {
    initial_ms: f64,
    maximum_ms: f64,
    random: DotnetRandom,
    attempt: i32,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new(None, None, None)
    }
}

impl Backoff {
    /// Começa em 500 ms e para em 15 s, se não disser outra coisa.
    pub fn new(initial: Option<Duration>, maximum: Option<Duration>, seed: Option<i32>) -> Self {
        Self {
            initial_ms: initial.unwrap_or(Duration::from_millis(500)).as_secs_f64() * 1000.0,
            maximum_ms: maximum.unwrap_or(Duration::from_secs(15)).as_secs_f64() * 1000.0,
            random: DotnetRandom::new(seed.unwrap_or_else(time_seed)),
            attempt: 0,
        }
    }

    pub fn attempt(&self) -> i32 {
        self.attempt
    }

    /// A próxima espera: dobra a cada tentativa (até 2^10), com ±20% de variação, sem passar do máximo.
    pub fn next_delay(&mut self) -> Duration {
        let exponent = self.attempt.min(10);
        self.attempt += 1;
        let base = self.maximum_ms.min(self.initial_ms * 2f64.powi(exponent));
        let jitter = 0.8 + self.random.next_double() * 0.4;
        from_milliseconds(self.maximum_ms.min(base * jitter))
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}
