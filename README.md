# simple_hll &emsp; [![Build Status]][actions] [![Latest Version]][crates.io]

[Build Status]: https://img.shields.io/github/actions/workflow/status/sundy-li/simple_hll/ci.yml
[actions]: https://github.com/sundy-li/simple_hll/actions?query=branch%3Amain
[Latest Version]: https://img.shields.io/crates/v/simple_hll.svg
[crates.io]: https://crates.io/crates/simple_hll

`simple_hll` is a simple HyperLogLog implementation in rust. It is designed to be simple to use and less bytes to store (with Sparse HyperLogLog).

## Quick Start

```rust
use simple_hll::HyperLogLog;

let mut hll = HyperLogLog::<14>::new();
hll.add_object("hello");
hll.add_object("world");
hll.add_object("simple_hll");

println!("cardinality: {}", hll.count());
```


## Sparse and dense representation

A new `HyperLogLog` stores up to seven non-zero registers inline before allocating a hash table of 4-byte entries. Small precisions may switch to dense sooner. It switches to the dense `2^P`-byte register array once the table would take more than half of that: at `P = 14`, 10 non-zero registers use 64 heap bytes, 1,000 use 8 KiB, and dense sketches use 16 KiB. All forms hold the same registers, so the representation never changes `count()`, equality or the serialized bytes; it only saves memory and time when many sketches stay small, as in `GROUP BY` with many groups.

## Cardinality estimates

`estimate()` is the unrounded `count()`. Both use Ertl's improved raw estimator. `lower_bound(k)` and `upper_bound(k)` give the range `k` standard errors (`error_rate()`, `1.04 / sqrt(2^P)`) around it, so `k = 2.0` covers about 95% of cases. The lower bound is never below the number of non-zero registers.

`estimate_mle()` opts into Ertl's maximum likelihood estimator. It uses the same register histogram and works on merged sketches without changing updates, merges, or serialized state. It can modestly improve accuracy, but requires an iterative solve; benchmark it for your workload before switching. The default estimate and error bounds are unchanged.

## Merging precisions

Use `merge(&other)` for equal precisions, as in 0.0.5. `merge_from` also accepts a higher precision and folds its registers down, giving the same sketch as hashing the values at the lower precision:

```rust
use simple_hll::HyperLogLog;
let mut fine = HyperLogLog::<16>::new();
fine.add_object("a");
let mut coarse = HyperLogLog::<14>::new();
coarse.merge_from(&fine);
```

Merging a lower precision into a higher one does not compile.

## Serde
`simple_hll` supports serde and borsh with feature `serde_borsh` enabled, so you can serialize and deserialize the HyperLogLog instance.

```rust
   let val = serde_json::to_vec(hll)?;
```

Notice that in order to reduce the serialized size, we introduce a sparse intermediate struct for the HyperLogLog instance. When the non-zero registers are less than a threshold, we will use the sparse mode to serialize the HyperLogLog instance.

``` rust
enum HyperLogLogVariant<const P: usize> {
    Empty,
    Sparse { data: Vec<(u16, u8)> },
    Full(Vec<u8>),
    // P > 16 only: register indexes do not fit in u16.
    SparseWide { data: Vec<(u32, u8)> },
}
```

For `P <= 16` the bytes are the same as in 0.0.5. Before `SparseWide`, sparse sketches with `P = 17` or `18` truncated their register indexes to `u16`; such data cannot be repaired. Deserialization and `merge_borsh_reader` return an error, instead of panicking, for a register index, register value or register count out of range for `P`. `merge_borsh_reader` checks a sparse input before applying it, so the sketch is unchanged on that error. A full input has its register count checked first, but its register values only while it is merged, so after a value error the sketch may hold invalid registers and should be discarded.

## Hash stability

Up to 0.0.5, `add_object` called `ahash` with fixed seeds. Its output depended on the build: the AES algorithm replaced the fallback one when the target had the `aes` feature (for example `-C target-cpu=native`), nightly compilers hashed integers and owned `String` / `Vec<u8>` through shortcuts, and 0.8 patch releases changed string hashes. Registers built by different builds were not comparable, and merging them silently overcounted.

From 0.0.6, `add_object` uses `FrozenAHash`. On 64-bit little-endian targets it matches 0.0.5 built with `ahash` 0.8.12, no AES and the same compiler channel under default flags. Neither CPU features nor `-Zallow-features` select the algorithm anymore. Old nightly builds that excluded `specialize` used the stable hash, not the default nightly hash.

**Do not mix stable and nightly integer sketches, even within the same release.** The wire format identifies neither the hash nor the compiler channel. For older builds using AES or other `ahash` releases, verify compatibility before merging or rebuild from source values. Rust's `Hash` input encoding can also vary. For full control use a consistent encoding and hash and pass the result to `add_hash`.

## None-Fixed type

Different from other hyperloglog implementation, we don't use fixed type `HyperLogLog<T>` for the HyperLogLog instance, but we use a const generic parameter to specify the precision. The precision `P` is the number of bits to use for the register index. The number of registers is `2^P`. The precision `P` is a trade-off between the accuracy and the memory usage. The default precision is 14, which means the memory usage is about 16KB.

The reason is that in databend or other dbms, we will store the `HyperLogLog` inside the metadata. We don't want to use `HyperLogLog<Datum>` for simplicity and less overhead to hash the enum.

## Benchmarks

Compare `HyperLogLog<14>` with Apache DataSketches HLL_8 (`lg_k = 14`) in one binary:

```sh
cargo bench --manifest-path benches/Cargo.toml --locked --bench hll
```

See [workloads, feature selection and measurements](benches/README.md). The benchmark package requires Rust 1.86 or newer; the library still targets Rust 1.80.

See [the estimator comparison](benchmarks/estimate/README.md) for finalization time and estimation error against 0.0.6, and [the CPC comparison](benchmarks/cpc/README.md) for wire size and union accuracy.

## Contributing

Check out the [CONTRIBUTING.md](./CONTRIBUTING.md) guide for more details on getting started with contributing to this project.

## Acknowledgements

Some codes and tests are borrowed and inspired from:
- [redis](https://github.com/redis/redis/blob/4930d19e70c391750479951022e207e19111eb55/src/hyperloglog.c)
- [datafusion](https://github.com/apache/arrow-datafusion/blob/f203d863f5c8bc9f133f6dd9b2e34e57ac3cdddc/datafusion/physical-expr/src/aggregate/hyperloglog.rs)
- [pdatastructs](https://github.com/crepererum/pdatastructs.rs/blob/3997ed50f6b6871c9e53c4c5e0f48f431405fc63/src/hyperloglog.rs)

Reference papers:
- [New cardinality estimation algorithms for HyperLogLog sketches](https://arxiv.org/abs/1702.01284)


Thanks for the great work of the authors and contributors.

#### License

<sup>
Licensed under <a href="./LICENSE">Apache License, Version 2.0</a>.
</sup>