# HLL comparison

Run from this directory with Rust 1.86+ (required by `datasketches`). This is a separate, unpublished package so the benchmark does not change the library's MSRV or dependencies. Both implementations are normal dependencies of the **same binary**. `Cargo.lock` pins the comparison.

```sh
cargo tree --locked -e features --depth 1
cargo test --locked --bench hll                   # check estimates, no timing
cargo bench --locked --bench hll                  # five repetitions
FILTER=merge REPEAT=7 cargo bench --locked --bench hll
```

`FILTER` is a substring of the scenario name. `REPEAT` must be positive and odd. The last column is elapsed time for simple_hll divided by DataSketches time; **below 1 means simple_hll was faster**.

## Pinned upstream comparison

The default manifest uses crates.io 0.7.1. To measure the same cases against [upstream b603db5](https://github.com/apache/datasketches-rust/commit/b603db5e3e70f71e322d34980ea6d6b3a43c4b75), which also reports 0.7.1, use the separate lockfile:

```sh
cargo bench --manifest-path upstream/Cargo.toml --locked --bench hll
```

Use the same flags and CPU for both runs. To refresh, change `rev` to a full commit ID and run `cargo update --manifest-path upstream/Cargo.toml -p datasketches`; review the lockfile and feature tree before reporting results.

## What is compared

- `simple_hll::HyperLogLog<14>` vs `datasketches::hll::HllSketch` with `lg_k = 14` and `HllType::Hll8`. Both have 16,384 one-byte dense registers. HLL_4 and HLL_6 trade update work for compression; this is not a comparison against those formats or a claim of identical accuracy.
- Both crates disable default features (empty in both versions). DataSketches 0.7.1 enables `hll` only; there is no separate SIMD, HIP or batch Cargo feature. simple_hll enables `serde_borsh` for the wire benchmark. No dependency-specific optimization flags. Both use the bench profile with ThinLTO and one codegen unit.
- Following the [upstream fixed-work runner](https://github.com/apache/datasketches-rust/blob/5fb4ffd8a6d37279b84e9c7bcb619f868aa742d4/benchmarks/harness.rs), each pair runs the same number of rounds, alternating who goes first. We build fixtures outside the timer and warm up each peer once, checking the estimate against the known cardinality (6% tolerance, a smoke check, not an accuracy study). Results include output destruction.
- Updates include creating a fresh sketch, hashing the same distinct inputs with each library's public API, and one unrounded `estimate()`. These are end-to-end timings, not register-only throughput. The batch case uses 8,192-row slices and DataSketches `update_with_coupons` with `Coupon::from_value` **inside** the timer. Strings are borrowed 17-byte `&str` values. The grouped case scatters 400,000 rows over 50,000 groups using the same deterministic IDs and sums the estimates.
- Merges start with a fresh `HllUnion` or `HyperLogLog`, combine 64 disjoint partials, and estimate once. Memory cases borrow prebuilt sketches. Wire cases include decoding each library's own format (`HllSketch::deserialize` + `HllUnion::update` vs `merge_borsh_reader`); producing the bytes is excluded. These formats differ in size and are not interchangeable.
- Estimate-only cases repeatedly query one prebuilt, unmerged sketch. DataSketches can read a maintained HIP estimate when dense; simple_hll builds a histogram on demand. The fastest queries are a few nanoseconds, close to loop overhead. Do not extrapolate those ratios to ingestion or union.

- The 2,000-row case crosses the P14 sparse threshold. Both post-union cases clone a merged 6,000-value base, append 100,000 new values and estimate. `values` includes hashing; `precomputed` excludes it and reads 32-bit coupons vs 64-bit hashes, so it does not measure equivalent memory traffic.

## Example results (original release workloads)

Intel Core i9-12900KF, Linux x86_64, rustc 1.99.1 stable, simple_hll 0.0.6 vs datasketches 0.7.1. Median microseconds per round across seven repetitions, pinned to logical CPU 4. Same flags for both peers in each run:

```sh
RUSTFLAGS='' REPEAT=7 taskset -c 4 cargo bench --locked --bench hll
RUSTFLAGS='-C target-cpu=native' REPEAT=7 taskset -c 4 cargo bench --locked --bench hll
```

| Scenario | DS default | simple default | DS native | simple native |
|---|---:|---:|---:|---:|
| update/u64/100 | 0.743 | 0.904 | 0.748 | 0.897 |
| update/u64/10000 | 70.168 | 32.203 | 70.274 | 32.833 |
| update/u64/1000000 | 3911.468 | 1316.991 | 3850.615 | 1310.434 |
| update/batches/400000 | 1408.692 | 477.952 | 1372.110 | 478.042 |
| update/str/100000 | 1004.492 | 291.598 | 981.380 | 316.586 |
| aggregation/many_small/50000 | 8373.598 | 15095.603 | 8463.114 | 14942.436 |
| merge/memory/64x100 | 54.589 | 64.183 | 55.557 | 71.253 |
| merge/serialized/64x100 | 74.336 | 32.531 | 74.517 | 34.052 |
| estimate/100 | 0.006 | 0.180 | 0.008 | 0.179 |
| merge/memory/64x100000 | 29.036 | 23.559 | 25.634 | 22.565 |
| merge/serialized/64x100000 | 42.934 | 36.151 | 35.628 | 34.901 |
| estimate/100000 | 0.002 | 6.346 | 0.002 | 6.368 |
