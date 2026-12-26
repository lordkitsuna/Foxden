//! `run`: one test on its own database, copied from the migrated
//! template, dropped afterwards (also when the test panics).

use std::future::Future;
use std::path::Path;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;
use std::time::Duration;

use sqlx::AssertSqlSafe;
use sqlx::Connection;
use sqlx::Executor;
use sqlx::PgConnection;
use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgConnectOptions;
use sqlx::postgres::PgPoolOptions;
use tokio::runtime::Runtime;
use tokio::sync::OnceCell;

/// foxden-db's migrations, embedded here so this crate needs no foxden-db.
static MIGRATOR: Migrator = sqlx::migrate!("../foxden-db/migrations");
/// The template's name, once it exists.
static TEMPLATE: OnceCell<String> = OnceCell::const_new();
/// Numbers this process's test databases.
static NEXT_DATABASE: AtomicU32 = AtomicU32::new(0);

/// Test databases are `foxden_test_<pid>_<n>`, templates
/// `foxden_test_template_<migrations hash>`.
const DATABASE_PREFIX: &str = "foxden_test_";
const TEMPLATE_PREFIX: &str = "foxden_test_template_";
/// A test's pool, as `#[sqlx::test]` sized it.
const MAX_CONNECTIONS: u32 = 5;

/// Runs `test` (named `test_path`) on a current-thread runtime with a pool
/// on a fresh migrated database, then drops the database.
///
/// # Panics
/// `DATABASE_URL` is unset or the database cannot be made; and when the
/// test panics (its database is dropped as it unwinds).
pub fn run<F, Fut, T>(test_path: &str, test: F) -> T
where
    F: FnOnce(PgPool) -> Fut,
    Fut: Future<Output = T>,
{
    let number = NEXT_DATABASE.fetch_add(1, Ordering::Relaxed);
    let database = TestDatabase {
        name: format!("{DATABASE_PREFIX}{}_{number}", std::process::id()),
        test_path,
        runtime: Some(new_runtime()),
    };
    let runtime = database.runtime.as_ref().expect("set above");
    let options = runtime
        .block_on(create(&database.name))
        .unwrap_or_else(|error| panic!("cannot make the database for {test_path}: {error}"));
    runtime.block_on(async {
        let pool = PgPoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .idle_timeout(Some(Duration::from_secs(1)))
            .connect_lazy_with(options);
        let output = test(pool.clone()).await;
        let _ = tokio::time::timeout(Duration::from_secs(10), pool.close()).await;
        output
    })
}

/// A test's database and runtime; dropping it (also while a failed test
/// unwinds) ends the runtime, then drops the database.
struct TestDatabase<'a> {
    name: String,
    test_path: &'a str,
    runtime: Option<Runtime>,
}

impl Drop for TestDatabase<'_> {
    fn drop(&mut self) {
        // Ends the tasks the test spawned, closing their connections.
        drop(self.runtime.take());
        if let Err(error) = new_runtime().block_on(drop_database(&self.name)) {
            eprintln!(
                "cannot drop the database of {} ({}): {error}",
                self.test_path, self.name
            );
        }
    }
}

fn new_runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a Tokio runtime")
}

/// `DATABASE_URL`'s options (a role that may create databases), with
/// commits that do not wait for their WAL to reach the disk: a test's
/// database is thrown away, and a crash loses at most its last commits,
/// never the cluster. Under a parallel run each wait for a flush queued
/// behind every other test's.
fn server_options() -> Result<PgConnectOptions, sqlx::Error> {
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| sqlx::Error::Configuration("DATABASE_URL is not set".into()))?;
    let options: PgConnectOptions = url.parse()?;
    Ok(options.options([("synchronous_commit", "off")]))
}

/// Copies the template into the new database `name`; its options.
async fn create(name: &str) -> Result<PgConnectOptions, sqlx::Error> {
    let template = TEMPLATE.get_or_try_init(make_template).await?;
    let server = server_options()?;
    let mut admin = PgConnection::connect_with(&server).await?;
    let statement = format!(r#"CREATE DATABASE "{name}" TEMPLATE "{template}""#);
    admin.execute(AssertSqlSafe(statement)).await?;
    admin.close().await?;
    Ok(server.database(name))
}

async fn drop_database(name: &str) -> Result<(), sqlx::Error> {
    let mut admin = PgConnection::connect_with(&server_options()?).await?;
    drop_named(&mut admin, name).await?;
    admin.close().await
}

async fn drop_named(admin: &mut PgConnection, name: &str) -> Result<(), sqlx::Error> {
    let statement = format!(r#"DROP DATABASE IF EXISTS "{name}" WITH (FORCE)"#);
    admin.execute(AssertSqlSafe(statement)).await?;
    Ok(())
}

/// Makes the template for the current migrations unless it exists
/// (under an advisory lock, as other test processes may be at it), and
/// drops stale templates and the databases of test processes that died.
async fn make_template() -> Result<String, sqlx::Error> {
    let template = format!("{TEMPLATE_PREFIX}{:016x}", migrations_hash());
    let server = server_options()?;
    let mut admin = PgConnection::connect_with(&server).await?;
    sqlx::query("SELECT pg_advisory_lock(hashtextextended('foxden-test-database', 0))")
        .execute(&mut admin)
        .await?;
    let made = make_template_locked(&mut admin, &server, &template).await;
    sqlx::query("SELECT pg_advisory_unlock(hashtextextended('foxden-test-database', 0))")
        .execute(&mut admin)
        .await?;
    admin.close().await?;
    made.map(|()| template)
}

async fn make_template_locked(
    admin: &mut PgConnection,
    server: &PgConnectOptions,
    template: &str,
) -> Result<(), sqlx::Error> {
    let names: Vec<String> =
        sqlx::query_scalar(r"SELECT datname FROM pg_database WHERE datname LIKE 'foxden\_test\_%'")
            .fetch_all(&mut *admin)
            .await?;
    for name in &names {
        if name != template && is_stale(name) {
            drop_named(admin, name).await?;
        }
    }
    if names.iter().any(|name| name == template) {
        return Ok(());
    }
    let building = format!("{template}_building");
    drop_named(admin, &building).await?;
    admin
        .execute(AssertSqlSafe(format!(r#"CREATE DATABASE "{building}""#)))
        .await?;
    let mut connection = PgConnection::connect_with(&server.clone().database(&building)).await?;
    MIGRATOR.run(&mut connection).await?;
    connection.close().await?;
    let rename = format!(r#"ALTER DATABASE "{building}" RENAME TO "{template}""#);
    admin.execute(AssertSqlSafe(rename)).await?;
    Ok(())
}

/// Whether `name` (not the current template) can go: an older template,
/// or the database of a test process no longer running on this machine.
fn is_stale(name: &str) -> bool {
    if name.starts_with(TEMPLATE_PREFIX) {
        return true;
    }
    let Some(pid) = name
        .strip_prefix(DATABASE_PREFIX)
        .and_then(|rest| rest.split_once('_'))
        .and_then(|(pid, _)| pid.parse::<u32>().ok())
    else {
        return false;
    };
    let processes = Path::new("/proc");
    pid != std::process::id() && processes.is_dir() && !processes.join(pid.to_string()).exists()
}

/// FNV-1a over the migrations' versions and checksums: a new or changed
/// migration makes a new template.
fn migrations_hash() -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for migration in MIGRATOR.iter() {
        let version = migration.version.to_le_bytes();
        for byte in version.iter().chain(migration.checksum.iter()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}
