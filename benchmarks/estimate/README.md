# Estimator comparison

```sh
CARGO_PROFILE_RELEASE_OPT_LEVEL=s cargo run --manifest-path benchmarks/estimate/Cargo.toml --release
cargo run --manifest-path benchmarks/estimate/Cargo.toml --release -- accuracy
```

The timing run compares the published `simple_hll` 0.0.6 estimator, this checkout's default estimator, and `estimate_mle()`. It reports median nanoseconds per estimate across nine rounds, rotating order and excluding sketch creation. It measures a hot sketch, not end-to-end aggregation or a working set of many groups. `opt-level=s` mirrors Databend's release setting; omit the override to test the usual `opt-level=3`.

The accuracy run reports relative bias and RMSE over 256 deterministic trials per `(P, cardinality)`. Both builds ingest the same hashes, and both runs check that the default estimate is bit-identical to 0.0.6 for every sampled sketch. The results do not imply universal accuracy gains from switching to MLE.
