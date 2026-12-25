//! Picks the default hash of `HyperLogLog::add_object` from the compiler channel.
//!
//! simple_hll 0.0.5 left `add_object` hashing to `ahash` 0.8.12, which takes integer (and owned
//! `String` / `Vec<u8>`) shortcuts on nightly compilers only. `FrozenAHash` keeps that split so
//! sketches written by 0.0.5 stay comparable on the same compiler channel: it takes the
//! shortcuts on a nightly or dev compiler and the generic path otherwise. It does not depend on
//! the `ahash` version or on the target features.
//!
//! The decision mirrors `ahash` 0.8.12's build script, which enables its shortcuts when
//! `version_check::supports_feature("specialize")` holds: the compiler channel is nightly or
//! dev, and `-Zallow-features` does not exclude `specialize`.

use std::env;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC");
    println!("cargo:rerun-if-env-changed=RUSTFLAGS");
    println!("cargo:rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    println!("cargo:rustc-check-cfg=cfg(simple_hll_nightly)");

    if nightly_with_specialization() {
        println!("cargo:rustc-cfg=simple_hll_nightly");
    }
}

fn nightly_with_specialization() -> bool {
    if !nightly_channel() {
        return false;
    }
    match allow_features() {
        Some(list) => list
            .split(',')
            .any(|feature| feature.trim() == "specialize"),
        None => true,
    }
}

fn nightly_channel() -> bool {
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(&rustc)
        .arg("--verbose")
        .arg("--version")
        .output()
        .unwrap_or_else(|err| panic!("failed to run {}: {err}", rustc.to_string_lossy()));
    assert!(
        output.status.success(),
        "{} --verbose --version failed: {}",
        rustc.to_string_lossy(),
        String::from_utf8_lossy(&output.stderr)
    );
    let info = String::from_utf8_lossy(&output.stdout);
    let release = info
        .lines()
        .find_map(|line| line.strip_prefix("release: "))
        .unwrap_or_else(|| panic!("no release line in rustc version output: {info}"));
    release.contains("-nightly") || release.contains("-dev")
}

/// The `-Zallow-features=...` value in the flags, if any, read as `version_check` 0.9.5 does.
fn allow_features() -> Option<String> {
    let (flags, delim) = match env::var_os("CARGO_ENCODED_RUSTFLAGS") {
        Some(flags) => (flags, '\x1f'),
        None => (env::var_os("RUSTFLAGS")?, ' '),
    };
    let flags = flags.to_string_lossy().into_owned();
    flags
        .split(delim)
        .map(|flag| flag.strip_prefix("-Z").unwrap_or(flag).trim())
        .filter_map(|flag| flag.strip_prefix("allow-features="))
        .next_back()
        .map(str::to_owned)
}
