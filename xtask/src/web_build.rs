//! `web-build`: the web client's WASM package (ADR 0032):
//! `crates/foxden-web/site/pkg/foxden_web.js`, `foxden_web_bg.wasm`, and the lazy
//! islands' chunks with their loader `__wasm_split.js` (ADR 0034's
//! P15.10f note).
//!
//! `cargo rustc --crate-type cdylib` builds foxden-web with `hydrate` for
//! `wasm32-unknown-unknown` (profile `wasm-release`: size first, LTO,
//! abort on panic; host builds never make a cdylib), linked with
//! `--emit-relocs` so that `wasm-split-cli` (crate
//! `wasm_split_cli_support`, as cargo-leptos's `--split`) can cut the
//! `#[island(lazy)]` code out into chunks. `wasm-bindgen --target web`
//! writes the loader for the main module, and `wasm-opt -Oz` shrinks every
//! module when it is on `PATH`. `--dev` skips the release profile and
//! `wasm-opt`. Every file then gets a Brotli (`.br`) and a gzip (`.gz`)
//! copy beside it, which the server sends as they are (`WasmPackage` in
//! foxden-web): compressed once, at the strongest levels, instead of on
//! every request. A release or package ships the whole `pkg` folder.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use anyhow::Context;
use anyhow::bail;
use brotli::CompressorWriter;
use flate2::Compression;
use flate2::write::GzEncoder;

const TARGET: &str = "wasm32-unknown-unknown";
const OUTPUT_NAME: &str = "foxden_web";
/// The splitter's command, from the crate `wasm_split_cli_support`.
const SPLITTER: &str = "wasm-split-cli";
/// Brotli's strongest level and its largest standard window (4 MiB).
const BROTLI_QUALITY: u32 = 11;
const BROTLI_WINDOW_BITS: u32 = 22;

/// How to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Release,
    Dev,
}

/// Builds the package; the exit code.
pub fn run(profile: Profile) -> anyhow::Result<i32> {
    let root = workspace_root();
    let module = compile(&root, profile)?;
    let package = root.join("crates/foxden-web/site/pkg");
    if package.exists() {
        std::fs::remove_dir_all(&package)
            .with_context(|| format!("cannot empty {}", package.display()))?;
    }
    std::fs::create_dir_all(&package)
        .with_context(|| format!("cannot create {}", package.display()))?;
    split(&module, &package)?;
    let modules = wasm_modules(&package)?;
    if profile == Profile::Release {
        for module in &modules {
            optimize(module)?;
        }
    }
    for module in &modules {
        let size = std::fs::metadata(module)
            .with_context(|| format!("cannot read {}", module.display()))?
            .len();
        println!("{}: {size} bytes", module.display());
    }
    compress_all(&package)?;
    println!("web package written to {}", package.display());
    Ok(0)
}

/// Builds foxden-web's cdylib; the module's path.
fn compile(root: &Path, profile: Profile) -> anyhow::Result<PathBuf> {
    let mut cargo = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()));
    cargo
        .current_dir(root)
        .args(["rustc", "-p", "foxden-web", "--lib", "--target", TARGET])
        .args(["--features", "hydrate", "--crate-type", "cdylib"]);
    if profile == Profile::Release {
        cargo.args(["--profile", "wasm-release"]);
    }
    // Relocations tell the splitter which code each lazy function reaches.
    cargo.args(["--", "-C", "link-args=--emit-relocs"]);
    run_tool(&mut cargo, "cargo rustc")?;
    let profile_dir = if profile == Profile::Release {
        "wasm-release"
    } else {
        "debug"
    };
    Ok(root
        .join("target")
        .join(TARGET)
        .join(profile_dir)
        .join(format!("{OUTPUT_NAME}.wasm")))
}

/// Splits `module` into `package` (the main module, the chunks and their
/// loader), then writes the main module's JS loader with wasm-bindgen.
fn split(module: &Path, package: &Path) -> anyhow::Result<()> {
    let mut splitter = Command::new(SPLITTER);
    splitter
        .arg(module)
        .arg(package)
        .args(["--target", "web", "--out-name", OUTPUT_NAME]);
    run_tool(
        &mut splitter,
        "wasm-split-cli (cargo install --locked wasm_split_cli_support@0.2.5 --features build-binary)",
    )?;
    // The splitter's main module, which wasm-bindgen turns into
    // `foxden_web_bg.wasm` and `foxden_web.js`.
    let main_module = package.join(format!("{OUTPUT_NAME}.wasm"));
    let mut bindgen = Command::new("wasm-bindgen");
    bindgen
        .arg(&main_module)
        .args([
            "--target",
            "web",
            "--no-typescript",
            "--keep-lld-exports",
            "--no-demangle",
            "--out-name",
            OUTPUT_NAME,
        ])
        .arg("--out-dir")
        .arg(package);
    run_tool(
        &mut bindgen,
        "wasm-bindgen (wasm-bindgen-cli at Cargo.lock's version)",
    )?;
    std::fs::remove_file(&main_module)
        .with_context(|| format!("cannot remove {}", main_module.display()))
}

/// The package's WASM modules: the main one and the chunks, sorted.
fn wasm_modules(package: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut modules = Vec::new();
    let entries =
        std::fs::read_dir(package).with_context(|| format!("cannot list {}", package.display()))?;
    for entry in entries {
        let path = entry
            .with_context(|| format!("cannot list {}", package.display()))?
            .path();
        if path
            .extension()
            .is_some_and(|extension| extension == "wasm")
        {
            modules.push(path);
        }
    }
    modules.sort();
    Ok(modules)
}

/// Writes `name.br` and `name.gz` beside every file in `package`.
fn compress_all(package: &Path) -> anyhow::Result<()> {
    let entries =
        fs::read_dir(package).with_context(|| format!("cannot list {}", package.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .with_context(|| format!("cannot list {}", package.display()))?
            .path();
        if path.is_file() {
            files.push(path);
        }
    }
    for file in files {
        let bytes = fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?;
        let brotli = compressed_brotli(&bytes);
        let gzip = compressed_gzip(&bytes)
            .with_context(|| format!("cannot compress {}", file.display()))?;
        for (extension, compressed) in [("br", brotli), ("gz", gzip)] {
            let mut name = file.clone().into_os_string();
            name.push(format!(".{extension}"));
            let target = PathBuf::from(name);
            fs::write(&target, compressed)
                .with_context(|| format!("cannot write {}", target.display()))?;
        }
    }
    Ok(())
}

fn compressed_brotli(bytes: &[u8]) -> Vec<u8> {
    let mut writer = CompressorWriter::new(Vec::new(), 4096, BROTLI_QUALITY, BROTLI_WINDOW_BITS);
    writer
        .write_all(bytes)
        .expect("writing into a Vec does not fail");
    writer.into_inner()
}

fn compressed_gzip(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(bytes)?;
    Ok(encoder.finish()?)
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

pub fn workspace_root() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .map_or(manifest.clone(), Path::to_path_buf)
}
