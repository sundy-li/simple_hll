mod sketch;

use sketch::{Cpc, Hll, Simple, Sketch};
use std::{hint::black_box, time::Instant};

const ROWS: usize = 1_000_000;
const PART: usize = ROWS / 8;
const REPEATS: usize = 7;
const TRIALS: usize = 256;

fn merge<S: Sketch>(parts: &[S]) -> f64 {
    let mut dst = S::union();
    for part in parts {
        S::merge(&mut dst, part);
    }
    S::finish(dst)
}

fn decode_merge<S: Sketch>(parts: &[Vec<u8>]) -> f64 {
    let mut dst = S::union();
    for bytes in parts {
        S::decode_merge(&mut dst, bytes);
    }
    S::finish(dst)
}

fn measure<T>(rounds: usize, mut f: impl FnMut() -> T) -> f64 {
    let start = Instant::now();
    for _ in 0..rounds {
        black_box(f());
    }
    start.elapsed().as_secs_f64() * 1e6 / rounds as f64
}

// Build both representations outside the timer, and validate the actual
// estimate (not just the serialized length) before collecting samples.
fn workload<'a, S: Sketch + 'a>(name: &str, values: &'a [u64]) -> impl Fn() -> [f64; 4] + 'a {
    let full = S::build(values);
    let parts: Vec<_> = values.chunks(PART).map(S::build).collect();
    let bytes: Vec<_> = parts.iter().map(S::encode).collect();
    let estimate = merge(&parts);
    assert!((estimate - decode_merge::<S>(&bytes)).abs() < 1e-6);
    for n in [estimate, full.estimate()] {
        assert!(
            (n / ROWS as f64 - 1.).abs() < 0.06,
            "unexpected estimate {n}"
        );
    }
    println!("{name:<10} {:>10} {:>10}", full.heap(), full.encode().len());
    move || {
        [
            measure(5, || S::build(black_box(values)).estimate()),
            measure(500, || black_box(&full).encode()),
            measure(250, || merge(black_box(&parts))),
            measure(100, || decode_merge::<S>(black_box(&bytes))),
        ]
    }
}

fn union_rmse<S: Sketch>() -> f64 {
    let mut squared = 0.;
    for trial in 0..TRIALS {
        let start = (trial * ROWS) as u64;
        let values: Vec<_> = (start..start + ROWS as u64).collect();
        let parts: Vec<_> = values.chunks(PART).map(S::build).collect();
        squared += (merge(&parts) / ROWS as f64 - 1.).powi(2);
    }
    (squared / TRIALS as f64).sqrt() * 100.
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "bench".into());
    assert!(
        matches!(mode.as_str(), "bench" | "check" | "accuracy"),
        "expected bench, check or accuracy"
    );
    let names = ["simple14", "HLL8-14", "CPC13", "CPC14"];
    if mode == "accuracy" {
        println!("Union relative RMSE over {TRIALS} trials of {ROWS} distinct u64 values:");
        let tests = [
            union_rmse::<Simple>,
            union_rmse::<Hll>,
            union_rmse::<Cpc<13>>,
            union_rmse::<Cpc<14>>,
        ];
        for (name, test) in names.iter().zip(tests) {
            println!("{name}: {:.4}%", test());
        }
        return;
    }
    let values: Vec<_> = (0..ROWS as u64).collect();
    println!("{:<10} {:>10} {:>10} (bytes)", "sketch", "heap", "wire");
    let jobs: [&dyn Fn() -> [f64; 4]; 4] = [
        &workload::<Simple>(names[0], &values),
        &workload::<Hll>(names[1], &values),
        &workload::<Cpc<13>>(names[2], &values),
        &workload::<Cpc<14>>(names[3], &values),
    ];
    if mode == "check" {
        return;
    }
    let mut samples = [[[0.; REPEATS]; 4]; 4];
    for rep in 0..REPEATS {
        for offset in 0..jobs.len() {
            let i = (rep + offset) % jobs.len();
            for (column, value) in samples[i].iter_mut().zip(jobs[i]()) {
                column[rep] = value;
            }
        }
    }
    println!("Median us/round: update+estimate, encode, merge+estimate, decode+merge+estimate");
    for (name, row) in names.iter().zip(samples) {
        print!("{name:<10}");
        for mut times in row {
            times.sort_unstable_by(f64::total_cmp);
            print!(" {:10.2}", times[REPEATS / 2]);
        }
        println!();
    }
}
