//! Builds the in-guest reader (`reader/`, package
//! `mobipilot-simulator-reader`, binary `simulator-reader`) for
//! `aarch64-apple-ios-sim`, so the crate can embed it: the driver writes it
//! to the host's cache and spawns it into each booted Simulator (design D6).
//! Nothing is built on the machine that runs the driver.
//!
//! The reader is built by a nested cargo in release mode, in a target
//! directory of its own under the outer one, so an unchanged reader costs a
//! fingerprint check. `MOBIPILOT_READER` names a prebuilt reader to embed
//! instead. Without the `reader` feature, or when the host cannot build it
//! (not macOS, the target's standard library missing, or no `reader/` in the
//! crate's directory, as in its package from crates.io, which leaves out the
//! reader's package), the crate embeds nothing and tree reads use the host
//! translator, the degraded fallback; a host that cannot build it prints a
//! warning. A reader that fails to compile fails the build.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "aarch64-apple-ios-sim";
const PACKAGE: &str = "mobipilot-simulator-reader";
const BINARY: &str = "simulator-reader";

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    for path in [
        "build.rs",
        "reader/Cargo.toml",
        "reader/src",
        "../protocol/Cargo.toml",
        "../protocol/src",
        "../../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=MOBIPILOT_READER");

    let macos = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    let wanted = env::var_os("CARGO_FEATURE_READER").is_some();
    let outcome = if !wanted {
        Err("it was built without the `reader` feature".to_owned())
    } else if !macos {
        Err("the Simulator driver runs only on macOS".to_owned())
    } else if let Some(prebuilt) = env::var_os("MOBIPILOT_READER") {
        Ok(PathBuf::from(prebuilt))
    } else {
        build(&manifest_dir, &out_dir)
    };

    let binary = out_dir.join(BINARY);
    let missing = out_dir.join(format!("{BINARY}-missing.txt"));
    match outcome {
        Ok(built) => {
            fs::copy(&built, &binary)
                .unwrap_or_else(|e| panic!("copying the reader from {}: {e}", built.display()));
            fs::write(&missing, "").expect("OUT_DIR is writable");
        }
        Err(why) => {
            if macos && wanted {
                println!(
                    "cargo:warning=the Simulator reader is not built into this binary, so tree reads will use the host translator: {why}"
                );
            }
            fs::write(&binary, []).expect("OUT_DIR is writable");
            fs::write(&missing, &why).expect("OUT_DIR is writable");
        }
    }
    println!(
        "cargo:rustc-env=SIMULATOR_READER_BINARY={}",
        binary.display()
    );
    println!(
        "cargo:rustc-env=SIMULATOR_READER_MISSING={}",
        missing.display()
    );
}

/// Builds the reader and returns the path of the binary.
fn build(manifest_dir: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    if !manifest_dir.join("reader/Cargo.toml").is_file() {
        return Err(format!(
            "the reader's sources, reader/, are not in the crate's directory, as in its package \
             from crates.io; build from a checkout of the repository, or set \
             MOBIPILOT_READER to a {BINARY} built there for {TARGET}"
        ));
    }
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let sysroot = Command::new(&rustc)
        .args(["--print", "sysroot"])
        .output()
        .map_err(|e| format!("running rustc: {e}"))?;
    let sysroot = PathBuf::from(String::from_utf8_lossy(&sysroot.stdout).trim());
    if !sysroot.join("lib/rustlib").join(TARGET).is_dir() {
        return Err(format!(
            "the {TARGET} standard library is not installed; run `rustup target add {TARGET}`"
        ));
    }

    // OUT_DIR is under <target>/<profile>/build, at a depth that depends on
    // Cargo's version; the reader gets
    // <target>/<profile>/simulator-reader-target, shared by every build of
    // this profile. (<profile>/simulator-reader is its host binary.)
    let target_dir = out_dir
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .map(|profile| profile.join(format!("{BINARY}-target")))
        .unwrap_or_else(|| out_dir.join("reader-target"));
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["build", "--release", "--offline", "--locked"])
        .args(["--package", PACKAGE, "--bin", BINARY, "--target", TARGET])
        .arg("--manifest-path")
        .arg(manifest_dir.join("reader/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        // The outer build's wrappers and flags are for the host: clippy's
        // driver under `cargo clippy`, and host rustflags.
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET")
        .output()
        .map_err(|e| format!("running cargo: {e}"))?;
    if !output.status.success() {
        panic!(
            "building the Simulator reader for {TARGET} failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(target_dir.join(TARGET).join("release").join(BINARY))
}
