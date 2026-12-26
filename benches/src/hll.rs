//! Paired workloads inspired by github.com/apache/datasketches-rust/tree/main/benchmarks/hll.
mod runner;

use std::hint::black_box;

use datasketches::hll::{Coupon, HllSketch, HllType, HllUnion};
use runner::Runner;
use simple_hll::HyperLogLog;

const P: usize = 14;
type Simple = HyperLogLog<P>;

fn sketch() -> HllSketch {
    HllSketch::new(P as u8, HllType::Hll8).unwrap()
}

fn main() {
    let runner = Runner::new();
    println!(
        "{:<32} {:>7} {:>12} {:>12} {:>9}",
        "scenario (us/round)", "rounds", "DS HLL_8", "simple_hll", "simple/DS"
    );
    for (n, rounds) in [
        (100, 50_000),
        (2000, 3000),
        (10_000, 2_000),
        (1_000_000, 25),
    ] {
        let values: Vec<_> = (0..n).collect();
        runner.compare(
            &format!("update/u64/{n}"),
            rounds,
            n,
            || {
                let mut s = sketch();
                for &v in black_box(&values) {
                    s.update(v);
                }
                s.estimate()
            },
            || {
                let mut s = Simple::new();
                for v in black_box(&values) {
                    s.add_object(v);
                }
                s.estimate()
            },
        );
    }
    let values: Vec<_> = (0..400_000u64).collect();
    runner.compare(
        "update/batches/400000",
        50,
        values.len() as u64,
        || {
            let mut s = sketch();
            for block in black_box(&values).chunks(8192) {
                // Include Murmur hashing, not a precomputed coupon stream.
                s.update_with_coupons(block.iter().copied().map(Coupon::from_value));
            }
            s.estimate()
        },
        || {
            let mut s = Simple::new();
            for block in black_box(&values).chunks(8192) {
                for v in block {
                    s.add_object(v);
                }
            }
            s.estimate()
        },
    );
    let strings: Vec<_> = (0..100_000).map(|i| format!("user-{i:012}")).collect();
    runner.compare(
        "update/str/100000",
        100,
        strings.len() as u64,
        || {
            let mut s = sketch();
            for v in black_box(&strings) {
                s.update(v.as_str());
            }
            s.estimate()
        },
        || {
            let mut s = Simple::new();
            for v in black_box(&strings) {
                s.add_object(v.as_str());
            }
            s.estimate()
        },
    );
    post_union(&runner);
    many_small(&runner);
    for (rows, rounds) in [(100, 1500), (100_000, 800)] {
        partials(&runner, rows, rounds);
    }
}

fn post_union(runner: &Runner) {
    use simple_hll::{FrozenAHash, Hasher};
    let mut ds = HllUnion::new(P as u8).unwrap();
    let mut simple = Simple::new();
    for range in [0..3000u64, 3000..6000] {
        let mut d = sketch();
        let mut s = Simple::new();
        for v in range {
            d.update(v);
            s.add_object(&v);
        }
        ds.update(&d);
        simple.merge(&s);
    }
    let ds = ds.to_sketch(HllType::Hll8);
    let values: Vec<_> = (10000..110000u64).collect();
    let coupons: Vec<_> = values.iter().copied().map(Coupon::from_value).collect();
    let hashes: Vec<_> = values.iter().map(FrozenAHash::hll_hash).collect();
    runner.compare(
        "post_union/precomputed",
        500,
        106000,
        || {
            let mut d = ds.clone();
            d.update_with_coupons(black_box(&coupons).iter().copied());
            d.estimate()
        },
        || {
            let mut s = simple.clone();
            for &h in black_box(&hashes) {
                s.add_hash(h);
            }
            s.estimate()
        },
    );
    runner.compare(
        "post_union/values",
        250,
        106000,
        || {
            let mut d = ds.clone();
            d.update_with_coupons(black_box(&values).iter().copied().map(Coupon::from_value));
            d.estimate()
        },
        || {
            let mut s = simple.clone();
            for v in black_box(&values) {
                s.add_object(v);
            }
            s.estimate()
        },
    );
}

fn many_small(runner: &Runner) {
    const GROUPS: usize = 50_000;
    // Fixed pseudo-random group IDs, one distinct value per row.
    let mut seed = 7u64;
    let inputs: Vec<_> = (0..400_000u64)
        .map(|v| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (v, (seed >> 32) as usize % GROUPS)
        })
        .collect();
    runner.compare(
        "aggregation/many_small/50000",
        10,
        inputs.len() as u64,
        || {
            let mut groups = vec![sketch(); GROUPS];
            for &(v, g) in black_box(&inputs) {
                groups[g].update(v);
            }
            groups.iter().map(HllSketch::estimate).sum()
        },
        || {
            let mut groups = vec![Simple::new(); GROUPS];
            for &(v, g) in black_box(&inputs) {
                groups[g].add_object(&v);
            }
            groups.iter().map(Simple::estimate).sum()
        },
    );
}

fn partials(runner: &Runner, rows: u64, rounds: usize) {
    const COUNT: u64 = 64;
    let mut ds = Vec::new();
    let mut simple = Vec::new();
    for p in 0..COUNT {
        let mut d = sketch();
        let mut s = Simple::new();
        for value in p * rows..(p + 1) * rows {
            d.update(value);
            s.add_object(&value);
        }
        ds.push(d);
        simple.push(s);
    }
    runner.compare(
        &format!("merge/memory/64x{rows}"),
        rounds,
        COUNT * rows,
        || {
            let mut union = HllUnion::new(P as u8).unwrap();
            for s in black_box(&ds) {
                union.update(s);
            }
            union.estimate()
        },
        || {
            let mut union = Simple::new();
            for s in black_box(&simple) {
                union.merge(s);
            }
            union.estimate()
        },
    );
    let ds_bytes: Vec<_> = ds.iter().map(HllSketch::serialize).collect();
    let simple_bytes: Vec<_> = simple.iter().map(|s| borsh::to_vec(s).unwrap()).collect();
    runner.compare(
        &format!("merge/serialized/64x{rows}"),
        rounds,
        COUNT * rows,
        || {
            let mut union = HllUnion::new(P as u8).unwrap();
            for bytes in black_box(&ds_bytes) {
                union.update(&HllSketch::deserialize(bytes).unwrap());
            }
            union.estimate()
        },
        || {
            let mut union = Simple::new();
            for bytes in black_box(&simple_bytes) {
                union.merge_borsh_reader(&mut bytes.as_slice()).unwrap();
            }
            union.estimate()
        },
    );
    runner.compare(
        &format!("estimate/{rows}"),
        10_000,
        rows,
        || black_box(&ds[0]).estimate(),
        || black_box(&simple[0]).estimate(),
    );
}
