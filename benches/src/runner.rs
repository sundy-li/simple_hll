//! Fixed work and rotating peer order, following apache/datasketches-rust's
//! benchmarks/harness.rs. Fixtures are prepared by the caller before timing.
use std::hint::black_box;
use std::time::Instant;

pub struct Runner {
    repeat: usize,
    smoke: bool,
    filter: String,
}

impl Runner {
    pub fn new() -> Self {
        // Only cargo bench passes --bench; cargo test should never time debug code.
        let smoke =
            !std::env::args().any(|a| a == "--bench") || std::env::args().any(|a| a == "--test");
        let repeat = std::env::var("REPEAT").map_or(5, |n| n.parse().expect("invalid REPEAT"));
        assert!(repeat > 0 && repeat % 2 == 1, "use an odd positive REPEAT");
        Self {
            repeat,
            smoke,
            filter: std::env::var("FILTER").unwrap_or_default(),
        }
    }

    pub fn compare(
        &self,
        name: &str,
        rounds: usize,
        expected: u64,
        ds: impl Fn() -> f64,
        simple: impl Fn() -> f64,
    ) {
        if !name.contains(&self.filter) {
            return;
        }
        // One untimed warmup per peer. Catch empty or otherwise broken workloads.
        for estimate in [ds(), simple()] {
            assert!(
                (estimate - expected as f64).abs() < expected as f64 * 0.06,
                "{name}: estimate {estimate}, expected about {expected}"
            );
        }
        if self.smoke {
            println!("{name}: ok");
            return;
        }
        let mut times = [Vec::new(), Vec::new()];
        for i in 0..self.repeat {
            for peer in [i % 2, 1 - i % 2] {
                times[peer].push(if peer == 0 {
                    time(rounds, &ds)
                } else {
                    time(rounds, &simple)
                });
            }
        }
        let [reference, elapsed] = times.map(|mut t| {
            t.sort_unstable();
            t[self.repeat / 2].as_secs_f64() * 1e6 / rounds as f64
        });
        println!(
            "{name:32} {rounds:7} {reference:12.3} {elapsed:12.3} {:8.2}x",
            elapsed / reference
        );
    }
}

fn time(rounds: usize, f: impl Fn() -> f64) -> std::time::Duration {
    let start = Instant::now();
    for _ in 0..rounds {
        black_box(f());
    }
    start.elapsed()
}
