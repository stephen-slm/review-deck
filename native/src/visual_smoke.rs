#![deny(clippy::disallowed_methods)]

#[cfg(target_os = "macos")]
#[path = "visual_smoke/macos.rs"]
mod macos;

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = args
        .next()
        .map_or_else(|| "target/visual-smoke".into(), std::path::PathBuf::from);
    anyhow::ensure!(
        args.next().is_none(),
        "usage: review-deck-visual-smoke [output-directory]"
    );
    macos::run(output)
}

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("native visual smoke requires macOS with an AppKit session and Metal")
}
