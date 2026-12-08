//! `web-build`: the web client's WASM package (ADR 0032):
//! `crates/jf-web/site/pkg/jf_web.js` and `jf_web_bg.wasm`.
//!
//! `cargo rustc --crate-type cdylib` builds jf-web with `hydrate` for
//! `wasm32-unknown-unknown` (profile `wasm-release`: size first, LTO,
//! abort on panic; host builds never make a cdylib),
//! `wasm-bindgen --target web` writes the loader, and `wasm-opt -Oz` shrinks
//! the module when it is on `PATH`. `--dev` skips the release profile and
//! `wasm-opt`.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use anyhow::Context;
use anyhow::bail;

const TARGET: &str = "wasm32-unknown-unknown";
const OUTPUT_NAME: &str = "jf_web";

/// How to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Release,
    Dev,
}

/// Builds the package; the exit code.
pub fn run(profile: Profile) -> anyhow::Result<i32> {
    let root = workspace_root();
    let mut cargo = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()));
    cargo
        .current_dir(&root)
        .args(["rustc", "-p", "jf-web", "--lib", "--target", TARGET])
        .args(["--features", "hydrate", "--crate-type", "cdylib"]);
    if profile == Profile::Release {
        cargo.args(["--profile", "wasm-release"]);
    }
    run_tool(&mut cargo, "cargo rustc")?;
    let profile_dir = if profile == Profile::Release {
        "wasm-release"
    } else {
        "debug"
    };
    let module = root
        .join("target")
        .join(TARGET)
        .join(profile_dir)
        .join(format!("{OUTPUT_NAME}.wasm"));
    let package = root.join("crates/jf-web/site/pkg");
    let mut bindgen = Command::new("wasm-bindgen");
    bindgen
        .arg(&module)
        .args([
            "--target",
            "web",
            "--no-typescript",
            "--out-name",
            OUTPUT_NAME,
        ])
        .arg("--out-dir")
        .arg(&package);
    run_tool(
        &mut bindgen,
        "wasm-bindgen (wasm-bindgen-cli at Cargo.lock's version)",
    )?;
    if profile == Profile::Release {
        optimize(&package.join(format!("{OUTPUT_NAME}_bg.wasm")))?;
    }
    println!("web package written to {}", package.display());
    Ok(0)
}

/// `wasm-opt -Oz` in place, when installed.
fn optimize(module: &Path) -> anyhow::Result<()> {
    let probe = Command::new("wasm-opt").arg("--version").output();
    if probe.is_err() {
        println!("wasm-opt not found: the module is not shrunk further");
        return Ok(());
    }
    let mut optimizer = Command::new("wasm-opt");
    optimizer
        .arg("-Oz")
        .arg("--enable-bulk-memory")
        .arg("--enable-nontrapping-float-to-int")
        .arg(module)
        .arg("-o")
        .arg(module);
    run_tool(&mut optimizer, "wasm-opt")
}

fn run_tool(command: &mut Command, name: &str) -> anyhow::Result<()> {
    let status = command
        .status()
        .with_context(|| format!("cannot run {name}"))?;
    if !status.success() {
        bail!("{name} failed ({status})");
    }
    Ok(())
}

fn workspace_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .map_or(manifest.clone(), Path::to_path_buf)
}
