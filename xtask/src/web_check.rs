//! `cargo xtask web-check [name...]`: the web client's browser checks
//! (`crates/foxden-web/checks/`, all of them or the ones named) against
//! a server of their own. This command builds the debug server and the
//! web client, makes a fresh database on `DATABASE_URL`'s server (its
//! role must be allowed to create databases), starts the server on a free
//! port with its folders below `target/web-check/`, and runs the checks
//! with node; the checks make their media with jellyfin-ffmpeg and drive
//! headless Chromium. The database is dropped afterwards.

use std::fs;
use std::net::TcpListener;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;

use anyhow::Context;
use url::Url;

use crate::web_build;

/// The database the checks' server uses, made afresh for each run.
const DATABASE: &str = "foxden_web_check";

pub fn run(names: &[String]) -> anyhow::Result<i32> {
    let root = web_build::workspace_root();
    let admin_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let mut server_url = Url::parse(&admin_url).context("DATABASE_URL is not a URL")?;
    server_url.set_path(&format!("/{DATABASE}"));
    build(&root)?;
    let work = root.join("target/web-check");
    if work.exists() {
        fs::remove_dir_all(&work).with_context(|| format!("removing {}", work.display()))?;
    }
    fs::create_dir_all(&work)?;
    recreate_database(&admin_url)?;
    let port = free_port()?;
    let address = format!("127.0.0.1:{port}");
    let ffmpeg = ffmpeg_program();
    let log = fs::File::create(work.join("server.log"))?;
    let server = Command::new(root.join("target/debug/foxden"))
        .arg("--database-url")
        .arg(server_url.as_str())
        .arg("--datadir")
        .arg(work.join("data"))
        .arg("--bind")
        .arg(&address)
        .arg("--webdir")
        .arg(root.join("crates/foxden-web/site"))
        .arg("--ffmpeg")
        .arg(&ffmpeg)
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
        .context("starting target/debug/foxden")?;
    let mut server = RunningServer { child: server };
    let status = Command::new("node")
        .arg(root.join("crates/foxden-web/checks/run.mjs"))
        .args(names)
        .env("FOXDEN_CHECK_URL", format!("http://{address}"))
        .env("FOXDEN_CHECK_WORK", &work)
        .env("FFMPEG", &ffmpeg)
        .status()
        .context("starting node (22 or newer)")?;
    server.stop();
    drop_database(&admin_url)?;
    println!("server log: {}", work.join("server.log").display());
    Ok(status.code().unwrap_or(1))
}

/// The server killed when the run ends, also on an error.
struct RunningServer {
    child: Child,
}

impl RunningServer {
    fn stop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Builds the debug server and the web client (a dev build).
fn build(root: &Path) -> anyhow::Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let status = Command::new(cargo)
        .current_dir(root)
        .args(["build", "-p", "foxden-server"])
        .status()?;
    anyhow::ensure!(status.success(), "building foxden-server failed");
    let code = web_build::run(web_build::Profile::Dev)?;
    anyhow::ensure!(code == 0, "building the web client failed");
    Ok(())
}

/// jellyfin-ffmpeg: `JELLYFIN_FFMPEG_DIR`'s, else `ffmpeg` on `$PATH`.
fn ffmpeg_program() -> PathBuf {
    std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("ffmpeg"),
        |dir| PathBuf::from(dir).join("ffmpeg"),
    )
}

fn free_port() -> anyhow::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn recreate_database(admin_url: &str) -> anyhow::Result<()> {
    on_server(
        admin_url,
        &[
            format!(r#"DROP DATABASE IF EXISTS "{DATABASE}" WITH (FORCE)"#),
            format!(r#"CREATE DATABASE "{DATABASE}""#),
        ],
    )
}

fn drop_database(admin_url: &str) -> anyhow::Result<()> {
    on_server(
        admin_url,
        &[format!(
            r#"DROP DATABASE IF EXISTS "{DATABASE}" WITH (FORCE)"#
        )],
    )
}

/// Runs `statements` on `admin_url`'s database, one by one.
fn on_server(admin_url: &str, statements: &[String]) -> anyhow::Result<()> {
    use sqlx::Connection;
    use sqlx::Executor;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut connection = sqlx::PgConnection::connect(admin_url)
            .await
            .context("connecting to DATABASE_URL")?;
        for statement in statements {
            connection
                .execute(sqlx::AssertSqlSafe(statement.clone()))
                .await
                .with_context(|| statement.clone())?;
        }
        connection.close().await?;
        Ok(())
    })
}
