// Embeds ../app.manifest (DPI awareness, asInvoker) with the MSVC linker itself, and hands the app its version.

use std::env;
use std::path::Path;

fn main() {
    // The tag is the version, as build.cmd's argument is for the C# app; without one this is a dev build.
    let version = env::var("HDRSWITCH_VERSION").unwrap_or_default();
    let version = if version.trim().is_empty() { "0.0.0" } else { version.trim() };
    println!("cargo:rustc-env=HDRSWITCH_VERSION={version}");
    println!("cargo:rerun-if-env-changed=HDRSWITCH_VERSION");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("..").join("app.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let msvc = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if msvc {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
        // app.manifest has its own requestedExecutionLevel: the linker's default one beside it would be a duplicate.
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    }
}
