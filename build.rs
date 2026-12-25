use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=RUSTC");
    println!("cargo:rustc-check-cfg=cfg(simple_hll_nightly)");

    // Preserve each channel's usual 0.0.5 hash. The frozen implementation needs
    // no specialization, so compiler feature allowlists must not change the hash.
    let output = Command::new(env::var_os("RUSTC").expect("Cargo sets RUSTC"))
        .arg("--version")
        .output()
        .expect("failed to query rustc version");
    assert!(output.status.success(), "rustc --version failed");
    let version = std::str::from_utf8(&output.stdout)
        .expect("invalid rustc version")
        .split_whitespace()
        .nth(1)
        .expect("missing rustc version");
    if version.contains("-nightly") || version.contains("-dev") {
        println!("cargo:rustc-cfg=simple_hll_nightly");
    }
}
