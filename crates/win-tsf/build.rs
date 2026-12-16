// Passes the module-definition file to the MSVC linker so the x86 build
// exports the undecorated DLL entry points (see win_tsf.def).

fn main() {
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
