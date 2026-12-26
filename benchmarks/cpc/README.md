# High-cardinality HLL and CPC comparison

How much CPU does a smaller serialized sketch cost? This standalone package compares simple_hll with [Apache DataSketches Rust](https://github.com/apache/datasketches-rust) on the same distinct `u64` values. Run here with stable Rust 1.86+:

```sh
cargo tree --locked -e features --depth 1
cargo run --release --locked -- check     # validate estimates and report sizes
cargo run --release --locked -- bench     # sizes and median timings
cargo run --release --locked -- accuracy  # post-union relative RMSE
```

Both libraries are dependencies of one release binary (ThinLTO, one codegen unit). Default features are disabled for both. DataSketches 0.7.1 enables only `hll` and `cpc`; simple_hll enables `serde_borsh` for wire operations. There are no per-library CPU flags. The benchmark's dependencies and Rust requirement do not apply to the library.

## Workload

- `simple14` and `HLL8-14` have 16,384 byte-wide dense registers. `CPC14` has the same K, **not** the same memory budget. `CPC13` targets similar post-union accuracy: asymptotic RSE is about `ln(2)/sqrt(8192)` (0.77%) vs `1.04/sqrt(16384)` (0.81%) for simple14.
- Update creates one sketch, hashes one million consecutive integers via each library's scalar API, estimates once and drops the sketch. Encode serializes a prebuilt sketch into a new byte vector. Sizes refer to this single sketch, not the union. Heap is the dense register length or DataSketches' `estimated_size()`, excluding object headers, allocator overhead and union scratch space. Wire is the actual byte length before any external compression.
- Both merge cases start with a fresh destination, combine eight disjoint 125,000-row partials and return one estimate. Fixtures are built outside timing. Wire merge includes decoding each library's own format: `merge_borsh_reader` or `deserialize` followed by union. CPC needs `to_sketch()` to estimate its union; that cost is included. We check that memory and wire estimates agree and are within 6% of the known count before timing.
- Following the upstream fixed-work approach, each of seven repetitions rotates the starting implementation. Each sample times 5 updates of one million rows, 500 encodes, 250 memory merges or 100 wire merges. We report the median time per operation, not the sum.
- Accuracy uses 256 disjoint ranges of one million consecutive integers per implementation. For each range we union eight in-memory partials. Relative RMSE is `100 * sqrt(mean((estimate / 1_000_000 - 1)^2))`. These are deterministic input ranges, not independent hash seeds or a guarantee for other distributions.

## Example results

Intel Core i9-12900KF, Linux x86_64, rustc 1.99.1 stable, simple_hll 0.0.6. Timed with `RUSTFLAGS='' taskset -c 4 cargo run --release --locked -- bench`. Times in microseconds; sizes in bytes.

| Sketch | Update | Encode | Memory merge | Wire merge | Heap | Wire | Union RMSE |
|---|---:|---:|---:|---:|---:|---:|---:|
| simple14 | 1293.42 | 5.04 | 8.45 | 10.41 | 16384 | 16389 | 0.7474% |
| HLL8-14 | 3875.74 | 0.12 | 13.11 | 15.45 | 16384 | 16424 | 0.7965% |
| CPC13 | 7857.55 | 11.45 | 51.00 | 224.02 | 10240 | 4932 | 0.7995% |
| CPC14 | 12744.95 | 25.64 | 71.90 | 411.88 | 20480 | 9816 | 0.5854% |

CPC13 used about 30% of simple14's wire bytes at similar observed error, but took about 21.5 times as long to decode and merge. CPC14 had the lowest observed error. HLL8-14 encoded fastest. These results measure CPU time on resident data, not network or disk latency.
