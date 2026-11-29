//! The native SQLite backend: the behaviour its connection layout promises (concurrent WAL reads,
//! queued writers, rollback on drop, the single in-memory connection, where
//! statements run, and single-process mode). The connection-layout tests
//! run in every locking mode the host has; single-process mode, and the
//! tests of it, are Unix-only. Parity with the SQLx backend is in
//! `sqlite_parity.rs`.
#![cfg(feature = "sqlite-native")]

use siderite_backends::sqlite::GroupCommit;
use siderite_backends::sqlite::native::{
    Dispatch, JournalMode, NativeSqliteBackend, NativeSqliteOptions,
};
use siderite_orm::{Backend, BackendError, Executor, InsertPlan, OrmError};
use siderite_orm::{QueryError, Value, WritePlan};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

type Out<T> = Result<T, OrmError>;
type Check = Out<()>;

/// Inserts its one parameter into `items`.
const INSERT_N: &str = "INSERT INTO items VALUES (?)";

/// An `items` table holding one row.
const ONE_ITEM: &str = "CREATE TABLE items (n INTEGER); \
                        INSERT INTO items VALUES (1)";

/// Counts `items`, for a plain SQLite connection.
const COUNT_ITEMS: &str = "SELECT COUNT(*) FROM items";

/// A fresh database file under the system temp directory, removed on drop.
struct TempDb(PathBuf);

impl TempDb {
    fn new() -> Self {
        let name = format!("siderite-native-{}.db", uuid::Uuid::new_v4());
        Self(std::env::temp_dir().join(name))
    }

    fn url(&self) -> String {
        format!("sqlite://{}?mode=rwc", self.0.display())
    }

    /// The native backend on this file, opened with `opts`.
    async fn db(&self, opts: NativeSqliteOptions) -> Out<NativeSqliteBackend> {
        Ok(NativeSqliteBackend::connect_with(&self.url(), opts).await?)
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut path = self.0.clone().into_os_string();
            path.push(suffix);
            drop(std::fs::remove_file(path));
        }
    }
}

fn wal() -> NativeSqliteOptions {
    NativeSqliteOptions {
        journal_mode: Some(JournalMode::Wal),
        ..NativeSqliteOptions::default()
    }
}

/// Single-process mode, which needs SQLite's Unix `unix-excl` VFS.
#[cfg(unix)]
fn single_process() -> NativeSqliteOptions {
    NativeSqliteOptions {
        single_process: true,
        ..wal()
    }
}

/// WAL options in every locking mode this host has (single-process mode
/// only exists on Unix), for behaviour that must not depend on the mode.
fn modes() -> Vec<NativeSqliteOptions> {
    vec![
        wal(),
        #[cfg(unix)]
        single_process(),
    ]
}

async fn count(db: &(impl Executor + ?Sized), table: &str) -> Out<Value> {
    let sql = format!("SELECT COUNT(*) AS n FROM {table}");
    let rows = db.fetch_raw(&sql, Vec::new()).await?.rows;
    Ok(rows[0].get("n").cloned().unwrap_or(Value::Null))
}

// ---- connection layout ----

/// With WAL, many reads run at once while a write transaction is open, and
/// see the last committed state.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wal_readers_run_while_a_write_transaction_is_open() -> Check {
    for base in modes() {
        reads_beside_a_write(base).await?;
    }
    Ok(())
}

async fn reads_beside_a_write(base: NativeSqliteOptions) -> Check {
    let file = TempDb::new();
    let options = NativeSqliteOptions { readers: 4, ..base };
    let db = file.db(options).await?;
    db.execute_script(ONE_ITEM).await?;
    let mode = db.fetch_raw("PRAGMA journal_mode", Vec::new()).await?;
    assert_eq!(
        mode.rows[0].get("journal_mode"),
        Some(&Value::Text("wal".into()))
    );
    let tx = db.begin(None).await?;
    tx.execute_raw("INSERT INTO items VALUES (2)", Vec::new())
        .await?;
    let reads: Vec<_> = (0..64)
        .map(|_| {
            let db = db.clone();
            tokio::spawn(async move { count(&db, "items").await })
        })
        .collect();
    let all = futures_util::future::join_all(reads);
    let message = "reads waited for the writer";
    let counts = tokio::time::timeout(Duration::from_secs(5), all)
        .await
        .map_err(|_| BackendError::Database(message.into()))?;
    for read in counts {
        let read = read.map_err(|e| BackendError::Database(e.to_string()))?;
        assert_eq!(read?, Value::Int(1));
    }
    tx.commit().await?;
    assert_eq!(count(&db, "items").await?, Value::Int(2));
    Ok(())
}

/// Every locking mode with every dispatch.
/// Group commit batches concurrent writes on the writer connection with
/// either write dispatch, and every acknowledged row is committed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn group_commit_runs_with_either_write_dispatch() -> Check {
    for writes in [Dispatch::Inline, Dispatch::Blocking] {
        let file = TempDb::new();
        let options = NativeSqliteOptions { writes, ..wal() };
        let db = file.db(options).await?.group_commit(GroupCommit {
            max_batch: 8,
            queue: 4,
        });
        db.execute_script("CREATE TABLE items (n INTEGER UNIQUE)")
            .await?;
        let tasks: Vec<_> = (0..40)
            .chain([3])
            .map(|n| {
                let db = db.clone();
                tokio::spawn(async move { db.execute(&insert_item(n)).await })
            })
            .collect();
        let mut failed = 0;
        for task in tasks {
            let done = task
                .await
                .map_err(|e| BackendError::Database(format!("insert panicked: {e}")))?;
            match done {
                Ok(result) => assert_eq!(result.rows_affected, 1),
                Err(OrmError::Backend(BackendError::Constraint(_))) => {
                    failed += 1;
                }
                Err(other) => return Err(other),
            }
        }
        assert_eq!(failed, 1, "{writes:?}");
        assert_eq!(count(&db, "items").await?, Value::Int(40), "{writes:?}");
    }
    Ok(())
}

/// An insert of `n` into `items`.
fn insert_item(n: i64) -> WritePlan {
    WritePlan::Insert(InsertPlan {
        table: "items".into(),
        columns: vec!["n".into()],
        rows: vec![vec![Value::Int(n)]],
        returning: Vec::new(),
    })
}

fn modes_and_dispatch() -> Vec<(NativeSqliteOptions, Dispatch)> {
    let dispatch = [Dispatch::Inline, Dispatch::Blocking];
    modes()
        .into_iter()
        .flat_map(|base| dispatch.map(|d| (base.clone(), d)))
        .collect()
}

/// Writers queue for the one writer connection instead of meeting SQLite's
/// busy handler: with no busy timeout at all, any lock contention would
/// fail at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writers_queue_instead_of_failing_busy() -> Check {
    for (base, writes) in modes_and_dispatch() {
        let file = TempDb::new();
        let options = NativeSqliteOptions {
            busy_timeout: Duration::ZERO,
            writes,
            ..base
        };
        let db = file.db(options).await?;
        let sql = "DROP TABLE IF EXISTS items; \
                   CREATE TABLE items (n INTEGER UNIQUE)";
        db.execute_script(sql).await?;
        let tasks: Vec<_> = (0..200)
            .map(|n| {
                let db = db.clone();
                tokio::spawn(async move {
                    if n % 10 == 0 {
                        let tx = db.begin(None).await?;
                        tx.execute_raw(INSERT_N, vec![Value::Int(n)]).await?;
                        tx.commit().await.map(|()| 1)
                    } else {
                        db.execute_raw(INSERT_N, vec![Value::Int(n)]).await
                    }
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.await.unwrap()?, 1);
        }
        assert_eq!(count(&db, "items").await?, Value::Int(200));
    }
    Ok(())
}

/// A transaction dropped without commit rolls back and frees the writer,
/// whichever way writes are dispatched.
#[tokio::test]
async fn dropped_transactions_roll_back() -> Check {
    for (base, writes) in modes_and_dispatch() {
        let file = TempDb::new();
        let options = NativeSqliteOptions { writes, ..base };
        let db = file
            .db(options)
            .await?
            .with_write_timeout(Duration::from_secs(2));
        db.execute_script("CREATE TABLE items (n INTEGER)").await?;
        let tx = db.begin(None).await?;
        tx.execute_raw("INSERT INTO items VALUES (1)", Vec::new())
            .await?;
        drop(tx);
        let schema = db.begin_schema(true).await?;
        let sql = "PRAGMA foreign_keys = ON; INSERT INTO items VALUES (2)";
        schema.execute_script(sql).await?;
        drop(schema);
        db.execute_raw("INSERT INTO items VALUES (3)", Vec::new())
            .await?;
        let rows = db.fetch_raw("SELECT n FROM items", Vec::new()).await?;
        assert_eq!(rows.rows.len(), 1, "{writes:?}");
        assert_eq!(rows.rows[0].get("n"), Some(&Value::Int(3)));
        // The dropped schema transaction restored foreign keys.
        let tx = db.begin(None).await?;
        let fk = tx.fetch_raw("PRAGMA foreign_keys", Vec::new()).await?;
        assert_eq!(
            fk.rows[0].column_at(0).map(|(_, v)| v),
            Some(&Value::Int(1))
        );
        tx.rollback().await?;
    }
    Ok(())
}

/// A schema commit that fails on new foreign-key violations has rolled
/// back, restored `PRAGMA foreign_keys` and freed the writer by the time
/// the error is returned, even with writes on the blocking pool: the next
/// writer gets the write slot and SQLite's write lock without waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_schema_commit_frees_the_writer_before_returning() -> Check {
    for (base, writes) in modes_and_dispatch() {
        let file = TempDb::new();
        let options = NativeSqliteOptions {
            busy_timeout: Duration::ZERO,
            writes,
            ..base
        };
        let db = file.db(options).await?.with_write_timeout(Duration::ZERO);
        db.execute_script(
            "CREATE TABLE p (id INTEGER PRIMARY KEY);
             CREATE TABLE c (
                 id INTEGER PRIMARY KEY, p INTEGER REFERENCES p(id))",
        )
        .await?;
        let orphan = "PRAGMA foreign_keys = ON; INSERT INTO c VALUES (1, 404)";
        // Repeated: a reset left to a later task loses this race at times.
        for n in 0..25 {
            let tx = db.begin_schema(true).await?;
            tx.execute_script(orphan).await?;
            let err = tx.commit().await.unwrap_err().to_string();
            assert!(err.contains("missing parent p"), "{err}");
            // No write timeout and no busy timeout: both must be free now.
            let next = db.begin(None).await?;
            next.execute_raw("INSERT INTO p VALUES (?)", vec![Value::Int(n)])
                .await?;
            let fk = next.fetch_raw("PRAGMA foreign_keys", Vec::new()).await?;
            let fk = fk.rows[0].column_at(0).map(|(_, v)| v.clone());
            assert_eq!(fk, Some(Value::Int(1)), "{writes:?}");
            next.commit().await?;
            assert_eq!(count(&db, "c").await?, Value::Int(0), "{writes:?}");
        }
        assert_eq!(count(&db, "p").await?, Value::Int(25));
    }
    Ok(())
}

/// A statement cancelled while it runs on the blocking pool takes the
/// transaction with it: it is rolled back, later calls fail as aborted, and
/// the writer is free again.
#[tokio::test]
async fn cancelled_offloaded_statement_aborts_its_transaction() -> Check {
    let db = NativeSqliteBackend::connect("sqlite::memory:").await?;
    db.execute_script("CREATE TABLE items (n INTEGER)").await?;
    let tx = db.begin(None).await?;
    tx.execute_raw("INSERT INTO items VALUES (1)", Vec::new())
        .await?;
    let slow = tx.execute_raw(SLOW_WRITE, Vec::new());
    assert!(
        tokio::time::timeout(Duration::from_millis(1), slow)
            .await
            .is_err()
    );
    assert!(matches!(
        tx.commit().await,
        Err(OrmError::Query(QueryError::TransactionAborted))
    ));
    assert_eq!(count(&db, "items").await?, Value::Int(0));
    db.execute_raw("INSERT INTO items VALUES (2)", Vec::new())
        .await?;
    assert_eq!(count(&db, "items").await?, Value::Int(1));
    Ok(())
}

/// An in-memory database is one connection: what a write leaves is what
/// every read sees, and a read waits while a transaction holds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_memory_database_is_one_connection() -> Check {
    let db = NativeSqliteBackend::connect("sqlite::memory:").await?;
    db.execute_script("CREATE TABLE items (n INTEGER)").await?;
    db.execute_raw("INSERT INTO items VALUES (1)", Vec::new())
        .await?;
    // A temporary table exists on its own connection only.
    db.execute_script("CREATE TEMP TABLE scratch (n INTEGER)")
        .await?;
    for _ in 0..20 {
        assert_eq!(count(&db, "scratch").await?, Value::Int(0));
    }
    let tx = db.begin(None).await?;
    tx.execute_raw("INSERT INTO items VALUES (2)", Vec::new())
        .await?;
    let read = tokio::spawn({
        let db = db.clone();
        async move { count(&db, "items").await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!read.is_finished(), "a read ran beside the transaction");
    tx.commit().await?;
    assert_eq!(read.await.unwrap()?, Value::Int(2));
    Ok(())
}

/// One million rows: long enough to see whether the runtime kept running.
const SLOW_READ: &str = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL \
    SELECT x + 1 FROM c WHERE x < 1000000) SELECT COUNT(*) AS n FROM c";
const SLOW_WRITE: &str = "INSERT INTO items WITH RECURSIVE c(x) AS (\
    SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 1000000) \
    SELECT x FROM c";

/// How many times a 1 ms ticker on the same current-thread runtime fired
/// while `work` ran.
async fn ticks_during<F: Future<Output = Result<(), OrmError>>>(
    work: F,
) -> Result<usize, OrmError> {
    let ticks = Arc::new(AtomicUsize::new(0));
    let ticker = tokio::spawn({
        let ticks = Arc::clone(&ticks);
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(1)).await;
                ticks.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(5)).await;
    let before = ticks.load(Ordering::SeqCst);
    work.await?;
    let during = ticks.load(Ordering::SeqCst) - before;
    ticker.abort();
    Ok(during)
}

/// Inline statements run on the calling task, so nothing else on a
/// current-thread runtime runs meanwhile; offloaded ones leave it free.
#[tokio::test(flavor = "current_thread")]
async fn inline_blocks_the_runtime_and_blocking_does_not() -> Check {
    for (base, mode) in modes_and_dispatch() {
        let file = TempDb::new();
        let options = NativeSqliteOptions {
            reads: mode,
            writes: mode,
            ..base
        };
        let db = file.db(options).await?;
        let sql = "DROP TABLE IF EXISTS items; CREATE TABLE items (n INTEGER)";
        db.execute_script(sql).await?;
        let read = ticks_during(async {
            let rows = db.fetch_raw(SLOW_READ, Vec::new()).await?;
            assert_eq!(rows.rows[0].get("n"), Some(&Value::Int(1_000_000)));
            Ok(())
        })
        .await?;
        let write = ticks_during(async {
            let changed = db.execute_raw(SLOW_WRITE, Vec::new()).await?;
            assert_eq!(changed, 1_000_000);
            Ok(())
        })
        .await?;
        let ticked = read > 0 && write > 0;
        match mode {
            Dispatch::Inline => assert_eq!((read, write), (0, 0)),
            Dispatch::Blocking => assert!(ticked, "{read} {write}"),
        }
    }
    Ok(())
}

// ---- single-process mode ----

/// Readers see each commit as soon as it is made, whether it came from a
/// single statement or a transaction, and no `-shm` file appears: the WAL
/// index is in memory.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_process_readers_see_every_commit() -> Check {
    let file = TempDb::new();
    let options = NativeSqliteOptions {
        readers: 4,
        ..single_process()
    };
    let db = file.db(options).await?;
    db.execute_script("CREATE TABLE items (n INTEGER)").await?;
    for n in 1..=40 {
        if n % 4 == 0 {
            let tx = db.begin(None).await?;
            tx.execute_raw(INSERT_N, vec![Value::Int(n)]).await?;
            tx.commit().await?;
        } else {
            db.execute_raw(INSERT_N, vec![Value::Int(n)]).await?;
        }
        let reads: Vec<_> = (0..8)
            .map(|_| {
                let db = db.clone();
                tokio::spawn(async move { count(&db, "items").await })
            })
            .collect();
        for read in reads {
            assert_eq!(read.await.unwrap()?, Value::Int(n));
        }
    }
    assert!(file.with_suffix("-wal").exists());
    assert!(!file.with_suffix("-shm").exists());
    Ok(())
}

/// Another process is locked out while the backend has the database open:
/// a plain SQLite read fails with "database is locked" once its busy
/// timeout runs out, and so does a second single-process backend. Once the
/// backend is dropped the other process gets in.
#[cfg(unix)]
#[tokio::test]
async fn single_process_locks_other_processes_out() -> Check {
    let file = TempDb::new();
    let db = file.db(single_process()).await?;
    db.execute_script(ONE_ITEM).await?;
    assert_eq!(probe(&file, "read", "shared")?, "err database is locked");
    let locked = "err database error: error returned from database: \
                  (code: 5) database is locked";
    assert_eq!(probe(&file, "connect", "single")?, locked);
    // Inside the process, a connection of its own still works.
    assert_eq!(probe_in_process(&file), Ok(1));
    drop(db);
    assert_eq!(probe(&file, "read", "shared")?, "ok 1");
    Ok(())
}

/// The other way round: connecting fails, after the busy timeout, while
/// another process is using the database.
#[cfg(unix)]
#[tokio::test]
async fn single_process_connect_fails_while_another_process_reads() -> Check {
    use std::io::{BufRead, BufReader};
    let file = TempDb::new();
    let db = file.db(wal()).await?;
    db.execute_script("CREATE TABLE items (n INTEGER)").await?;
    drop(db);
    let mut child = probe_command(&file, "hold", "shared")?
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(io_error)?;
    let stdout = child.stdout.take().expect("piped stdout");
    let mut reports = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| probe_report(&line).map(str::to_owned));
    assert_eq!(reports.next().as_deref(), Some("ready"));
    let options = NativeSqliteOptions {
        busy_timeout: Duration::from_millis(200),
        ..single_process()
    };
    let url = file.url();
    let connecting = NativeSqliteBackend::connect_with(&url, options.clone());
    let refused = connecting.await.map(drop).map_err(|e| e.to_string());
    let locked = "database connection error: database error: \
                  error returned from database: (code: 5) database is locked";
    assert_eq!(refused, Err(locked.into()));
    drop(child.stdin.take());
    assert_eq!(reports.next().as_deref(), Some("ok 0"));
    assert!(child.wait().is_ok_and(|status| status.success()));
    let db = file.db(options).await?;
    assert_eq!(count(&db, "items").await?, Value::Int(0));
    Ok(())
}

/// A process that dies without closing its connections leaves an
/// unchecked-pointed WAL behind; the next one to open the database finds
/// every committed transaction, in either mode.
#[tokio::test]
async fn reopening_after_a_crash_recovers_committed_data() -> Check {
    for (base, mode) in modes().into_iter().zip(["shared", "single"]) {
        let file = TempDb::new();
        assert_eq!(probe(&file, "crash", mode)?, "committed", "{mode}");
        let wal = std::fs::metadata(file.with_suffix("-wal")).map(|m| m.len());
        assert!(wal.as_ref().is_ok_and(|len| *len > 0), "{mode}: {wal:?}");
        let db = file.db(base).await?;
        assert_eq!(count(&db, "items").await?, Value::Int(100), "{mode}");
        let check = db.fetch_raw("PRAGMA integrity_check", Vec::new()).await?;
        assert_eq!(
            check.rows[0].column_at(0).map(|(_, v)| v),
            Some(&Value::Text("ok".into()))
        );
        db.execute_raw("INSERT INTO items VALUES (101)", Vec::new())
            .await?;
        assert_eq!(count(&db, "items").await?, Value::Int(101), "{mode}");
    }
    Ok(())
}

impl TempDb {
    fn with_suffix(&self, suffix: &str) -> PathBuf {
        let mut path = self.0.clone().into_os_string();
        path.push(suffix);
        PathBuf::from(path)
    }
}

/// Environment for [`child_process_probe`]: the database, what to do, and
/// the locking mode (`shared` or `single`).
const PROBE_DB: &str = "SIDERITE_NATIVE_PROBE_DB";
const PROBE_ACTION: &str = "SIDERITE_NATIVE_PROBE_ACTION";
const PROBE_MODE: &str = "SIDERITE_NATIVE_PROBE_MODE";

/// An I/O failure around a probe process, as a backend error.
fn io_error(e: std::io::Error) -> BackendError {
    BackendError::Connection(e.to_string())
}

/// This test binary, rerun to execute only [`child_process_probe`].
fn probe_command(
    file: &TempDb,
    action: &str,
    mode: &str,
) -> Result<std::process::Command, OrmError> {
    let exe = std::env::current_exe().map_err(io_error)?;
    let mut command = std::process::Command::new(exe);
    command
        .args(["child_process_probe", "--exact", "--nocapture"])
        .args(["--test-threads", "1"])
        .env(PROBE_DB, &file.0)
        .env(PROBE_ACTION, action)
        .env(PROBE_MODE, mode);
    Ok(command)
}

/// Run the probe in a second process and return what it reported.
fn probe(file: &TempDb, action: &str, mode: &str) -> Result<String, OrmError> {
    let output = probe_command(file, action, mode)?
        .output()
        .map_err(io_error)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report = stdout.lines().find_map(probe_report).map(str::to_owned);
    Ok(report.unwrap_or_else(|| {
        format!(
            "no report ({}): {stdout}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
    }))
}

/// What the probe reported on `line`; libtest may print its own text first
/// on the same line.
fn probe_report(line: &str) -> Option<&str> {
    line.split_once("PROBE ").map(|(_, report)| report)
}

/// A plain SQLite connection in this process, outside the backend.
#[cfg(unix)]
fn probe_in_process(file: &TempDb) -> Result<i64, String> {
    let conn = rusqlite::Connection::open(&file.0).map_err(|e| e.to_string())?;
    conn.query_row(COUNT_ITEMS, [], |row| row.get(0))
        .map_err(|e| e.to_string())
}

/// Not a test of its own: the second process the tests above start. Does
/// nothing unless [`PROBE_DB`] is set.
///
/// - `read`: a plain SQLite connection, as a `sqlite3` shell would open it,
///   with no busy timeout, counts `items`.
/// - `connect`: a single-process backend with a 100 ms busy timeout.
/// - `hold`: a plain connection reads, reports `ready`, and keeps the
///   database open until stdin closes.
/// - `crash`: a backend in the given mode commits 100 rows and aborts
///   without closing anything.
#[tokio::test]
async fn child_process_probe() -> Check {
    let Some(path) = std::env::var_os(PROBE_DB).map(PathBuf::from) else {
        return Ok(());
    };
    let action = std::env::var(PROBE_ACTION).unwrap_or_default();
    let base = match std::env::var(PROBE_MODE).as_deref() {
        #[cfg(unix)]
        Ok("single") => single_process(),
        _ => wal(),
    };
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let report = match action.as_str() {
        "read" => {
            let conn = rusqlite::Connection::open(&path).expect("open");
            conn.busy_timeout(Duration::ZERO).expect("busy timeout");
            let read = conn.query_row(COUNT_ITEMS, [], |r| r.get::<_, i64>(0));
            match read {
                Ok(n) => format!("ok {n}"),
                Err(e) => format!("err {e}"),
            }
        }
        "connect" => {
            let options = NativeSqliteOptions {
                busy_timeout: Duration::from_millis(100),
                ..base
            };
            match NativeSqliteBackend::connect_with(&url, options).await {
                Ok(db) => format!("ok {:?}", count(&db, "items").await?),
                Err(BackendError::Connection(e)) => format!("err {e}"),
                Err(e) => format!("err {e}"),
            }
        }
        "hold" => {
            let conn = rusqlite::Connection::open(&path).expect("open");
            let n: i64 = conn
                .query_row(COUNT_ITEMS, [], |row| row.get(0))
                .expect("read");
            println!("PROBE ready");
            let mut rest = Vec::new();
            drop(std::io::Read::read_to_end(&mut std::io::stdin(), &mut rest));
            format!("ok {n}")
        }
        "crash" => {
            let db = NativeSqliteBackend::connect_with(&url, base).await?;
            db.execute_script("CREATE TABLE items (n INTEGER)").await?;
            for n in 0..50 {
                db.execute_raw(INSERT_N, vec![Value::Int(n)]).await?;
            }
            let tx = db.begin(None).await?;
            for n in 50..100 {
                tx.execute_raw(INSERT_N, vec![Value::Int(n)]).await?;
            }
            tx.commit().await?;
            println!("PROBE committed");
            std::process::abort();
        }
        other => format!("unknown action {other}"),
    };
    println!("PROBE {report}");
    Ok(())
}
