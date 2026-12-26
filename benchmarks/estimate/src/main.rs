use std::hint::black_box;
use std::time::Instant;

fn sketches<const P: usize>(seed: u64, n: u64) -> (old::HyperLogLog<P>, new::HyperLogLog<P>) {
    let mut old = old::HyperLogLog::new();
    let mut new = new::HyperLogLog::new();
    for i in 0..n {
        // SplitMix64 finalizer on distinct inputs within and across trials.
        let mut h = (seed << 32 | i).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^= h >> 31;
        old.add_hash(h);
        new.add_hash(h);
    }
    (old, new)
}

fn time(iterations: usize, mut estimate: impl FnMut() -> f64) -> f64 {
    let start = Instant::now();
    for _ in 0..iterations {
        black_box(estimate());
    }
    start.elapsed().as_nanos() as f64 / iterations as f64
}

fn speed<const P: usize>(n: u64) {
    let (old, new) = sketches::<P>(7, n);
    assert_eq!(old.estimate().to_bits(), new.estimate().to_bits());
    let mut times = [[0.0f64; 3]; 9];
    let iterations = if new.is_sparse() {
        100_000
    } else {
        (80_000_000 >> P).max(1_000)
    };
    for (round, samples) in times.iter_mut().enumerate() {
        for j in 0..3 {
            let case = (j + round) % 3;
            samples[case] = match case {
                0 => time(iterations, || black_box(&old).estimate()),
                1 => time(iterations, || black_box(&new).estimate()),
                _ => time(iterations, || black_box(&new).estimate_mle()),
            };
        }
    }
    let median = |case: usize| {
        let mut samples = times.map(|round| round[case]);
        samples.sort_by(f64::total_cmp);
        samples[4]
    };
    let [old, raw, mle] = [0, 1, 2].map(median);
    let repr = if new.is_sparse() { "sparse" } else { "dense" };
    println!(
        "P={P:2} n={n:7} {repr:6} old={old:8.1} raw={raw:8.1} mle={mle:8.1} ns speedup={:.2}x",
        old / raw
    );
}

fn accuracy<const P: usize>(n: u64) {
    const TRIALS: u64 = 256;
    let mut bias = [0.0; 2];
    let mut rmse = [0.0; 2];
    for seed in 0..TRIALS {
        let (old, hll) = sketches::<P>(seed, n);
        let raw = hll.estimate();
        assert_eq!(old.estimate().to_bits(), raw.to_bits());
        for (i, guess) in [raw, hll.estimate_mle()].into_iter().enumerate() {
            let error = guess / n as f64 - 1.0;
            bias[i] += error;
            rmse[i] += error * error;
        }
    }
    let [raw_bias, mle_bias] = bias.map(|sum| 100.0 * sum / TRIALS as f64);
    let [raw_rmse, mle_rmse] = rmse.map(|sum| 100.0 * (sum / TRIALS as f64).sqrt());
    println!("P={P:2} n={n:7} bias raw={raw_bias:+.4}% mle={mle_bias:+.4}% RMSE raw={raw_rmse:.4}% mle={mle_rmse:.4}%");
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("accuracy") {
        for n in [100, 1000, 4096, 16384, 100000, 1000000] {
            accuracy::<12>(n);
            accuracy::<14>(n);
        }
    } else {
        speed::<4>(100);
        speed::<8>(1000);
        speed::<10>(5000);
        speed::<12>(1000);
        speed::<12>(100000);
        for n in [0, 100, 2000, 100000, 1000000] {
            speed::<14>(n);
        }
        speed::<18>(1000000);
    }
}
