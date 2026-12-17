// Passes the module-definition file to the MSVC linker so the x86 build
// exports the undecorated DLL entry points (see win_tsf.def).
//
// Also stamps HUKIIME_BUILD_TAG (git sha) into the binary: TSF DLLs live in
// locked, system-loaded locations, so "which build is actually installed"
// must be answerable from the runtime log alone.

fn main() {
    let ci_sha = std::env::var("HUKIIME_CI_SHA")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(10).collect());
    let local_sha = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty());
    let tag = ci_sha.or(local_sha).unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=HUKIIME_BUILD_TAG={tag}");
    println!("cargo:rerun-if-env-changed=HUKIIME_CI_SHA");

    let target = std::env::var("TARGET").unwrap_or_default();
    if target.contains("windows") && target.contains("msvc") {
        // Absolute path: the linker runs with the workspace root as cwd, so a
        // path relative to this crate directory would not resolve.
        let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!("cargo:rustc-link-arg=/DEF:{}/win_tsf.def", manifest.replace('/', "\\"));
    }
    println!("cargo:rerun-if-changed=win_tsf.def");
    println!("cargo:rerun-if-changed=build.rs");
}
