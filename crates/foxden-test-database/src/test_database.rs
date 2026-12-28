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
/// How long a template of other migrations stays after a run last used
/// it: a run on another branch may still be copying it. A run whose
/// template went all the same makes it again (`create`).
const TEMPLATE_IDLE_LIMIT_SECONDS: i64 = 24 * 60 * 60;
/// The start of the comment recording when a template was last made or
/// used (the server's Unix time follows): `pg_database` keeps no times.
const LAST_USED_NOTE: &str = "foxden-test-database: last used at ";
/// How old the mark may get before a process renews it. Not on every
/// start: `COMMENT ON DATABASE` waits for the copies being made from the
/// template, and the copies queued behind it would wait in turn.
const MARK_RENEWAL_SECONDS: i64 = 60 * 60;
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

/// Copies the template into the new database `name`; its options. A
/// template that is gone (a run on other migrations found it unused for
/// `TEMPLATE_IDLE_LIMIT_SECONDS`) is made again.
async fn create(name: &str) -> Result<PgConnectOptions, sqlx::Error> {
    let template = TEMPLATE.get_or_try_init(make_template).await?;
    let server = server_options()?;
    let mut admin = PgConnection::connect_with(&server).await?;
    let statement = format!(r#"CREATE DATABASE "{name}" TEMPLATE "{template}""#);
    let copied = admin.execute(AssertSqlSafe(statement.as_str())).await;
    if copied.as_ref().is_err_and(is_undefined_database) {
        make_template().await?;
        admin.execute(AssertSqlSafe(statement)).await?;
    } else {
        copied?;
    }
    admin.close().await?;
    Ok(server.database(name))
}

/// Whether `error` is PostgreSQL's `undefined_database` (3D000), which
/// `CREATE DATABASE` gives for a template that does not exist.
fn is_undefined_database(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|error| error.code())
        .is_some_and(|code| code == "3D000")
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
/// (under an advisory lock, as other test processes may be at it), marks
/// it used, and drops stale templates and the databases of test processes
/// that died.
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
    // The server's clock, the one every test process shares.
    let now: i64 = sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint")
        .fetch_one(&mut *admin)
        .await?;
    let databases: Vec<(String, Option<String>)> = sqlx::query_as(
        r"SELECT datname, shobj_description(oid, 'pg_database') FROM pg_database
          WHERE datname LIKE 'foxden\_test\_%'",
    )
    .fetch_all(&mut *admin)
    .await?;
    // `None`: the template does not exist; `Some(None)`: it has no mark.
    let mut current: Option<Option<i64>> = None;
    for (name, note) in &databases {
        if name == template {
            current = Some(last_used(note.as_deref()));
        } else if is_stale(name, note.as_deref(), now) {
            drop_named(admin, name).await?;
        }
    }
    let marked = match current {
        None => {
            build_template(admin, server, template).await?;
            None
        }
        Some(marked) => marked,
    };
    if marked.is_none_or(|marked| now.saturating_sub(marked) > MARK_RENEWAL_SECONDS) {
        let mark = format!(r#"COMMENT ON DATABASE "{template}" IS '{LAST_USED_NOTE}{now}'"#);
        admin.execute(AssertSqlSafe(mark)).await?;
    }
    Ok(())
}

/// When a template was last made or used, by its comment `note`.
fn last_used(note: Option<&str>) -> Option<i64> {
    note.and_then(|note| note.strip_prefix(LAST_USED_NOTE))
        .and_then(|seconds| seconds.parse::<i64>().ok())
}

/// Migrates a new database under a working name, then renames it to
/// `template`, so that a run killed halfway leaves no template behind.
async fn build_template(
    admin: &mut PgConnection,
    server: &PgConnectOptions,
    template: &str,
) -> Result<(), sqlx::Error> {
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

/// Whether `name` (not the current template) can go: a template of other
/// migrations that no run has used for `TEMPLATE_IDLE_LIMIT_SECONDS`
/// (`note` is its comment, `now` the server's time), or the database of a
/// test process no longer running on this machine.
fn is_stale(name: &str, note: Option<&str>, now: i64) -> bool {
    if name.starts_with(TEMPLATE_PREFIX) {
        // No mark: left by a killed build (`_building`) or by an older
        // version of this crate.
        return last_used(note)
            .is_none_or(|last_used| now.saturating_sub(last_used) > TEMPLATE_IDLE_LIMIT_SECONDS);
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

#[cfg(test)]
mod tests {
    use sqlx::Connection;
    use sqlx::PgConnection;

    use super::DATABASE_PREFIX;
    use super::LAST_USED_NOTE;
    use super::TEMPLATE;
    use super::TEMPLATE_IDLE_LIMIT_SECONDS;
    use super::TEMPLATE_PREFIX;

    const NOW: i64 = 1_800_000_000;

    fn template() -> String {
        format!("{TEMPLATE_PREFIX}0123456789abcdef")
    }

    #[test]
    fn a_template_used_lately_stays() {
        let note = format!("{LAST_USED_NOTE}{}", NOW - TEMPLATE_IDLE_LIMIT_SECONDS);
        assert!(
            !super::is_stale(&template(), Some(&note), NOW),
            "used {TEMPLATE_IDLE_LIMIT_SECONDS} s ago: another run may still copy it"
        );
    }

    #[test]
    fn an_idle_or_unmarked_template_goes() {
        let note = format!("{LAST_USED_NOTE}{}", NOW - TEMPLATE_IDLE_LIMIT_SECONDS - 1);
        assert!(
            super::is_stale(&template(), Some(&note), NOW),
            "idle too long"
        );
        assert!(super::is_stale(&template(), None, NOW), "no mark");
        assert!(
            super::is_stale(&template(), Some("a comment of someone else"), NOW),
            "no mark of ours"
        );
        let building = format!("{}_building", template());
        assert!(super::is_stale(&building, None, NOW), "a killed build");
    }

    #[test]
    fn this_process_databases_stay() {
        let name = format!("{DATABASE_PREFIX}{}_0", std::process::id());
        assert!(!super::is_stale(&name, None, NOW), "this process is alive");
    }

    /// A run on other migrations dropped the template after it was
    /// resolved: the next copy makes it again instead of failing.
    #[test]
    fn a_dropped_template_is_made_again() {
        super::run(
            "foxden_test_database::a_dropped_template_is_made_again",
            |_pool| async move {
                let template = TEMPLATE.get().expect("run made the template");
                let server = super::server_options().expect("DATABASE_URL is set");
                let mut admin = PgConnection::connect_with(&server)
                    .await
                    .expect("connect to the server");
                super::drop_named(&mut admin, template)
                    .await
                    .expect("drop the template");
                admin.close().await.expect("close the connection");
                let name = format!("{DATABASE_PREFIX}{}_remade", std::process::id());
                let options = super::create(&name)
                    .await
                    .expect("create makes the template again");
                let mut copy = PgConnection::connect_with(&options)
                    .await
                    .expect("connect to the copy");
                let applied: i64 = sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations")
                    .fetch_one(&mut copy)
                    .await
                    .expect("the copy is migrated");
                copy.close().await.expect("close the copy");
                super::drop_database(&name).await.expect("drop the copy");
                assert!(applied > 0, "the remade template has the migrations");
            },
        );
    }
}
