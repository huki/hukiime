#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    hukiime_wayland::run()
}

#[cfg(windows)]
fn main() {
    eprintln!("hukiime-wayland is not available on Windows");
}
