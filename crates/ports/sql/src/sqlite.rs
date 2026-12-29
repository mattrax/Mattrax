//! SQLite backend. By default every connection is owned by a dedicated OS
//! thread that runs the statements sent to it over a channel. With
//! [`SqliteOptions::same_thread`] the connection runs inline on the calling
//! task instead, so a deterministic simulation can own every task and thread
//! of a test world.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::{Assign, ToSql, ValueRef};
use rusqlite::{Connection, ErrorCode, OpenFlags, ffi};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

use crate::{Error, ErrorKind, Executor, Row, Value};

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// Watches the commits of same-thread connections and can refuse further
/// statements, so a simulation can stop a request right after a commit.
pub trait CommitGate: Send + Sync {
    /// Called before each statement. An error refuses it, as if the process
    /// had died.
    fn admit(&self) -> Result<(), String>;
    /// Called after each committed write: an explicit `COMMIT`, or a write
    /// outside a transaction.
    fn committed(&self);
}

#[derive(Clone)]
struct Gate(Arc<dyn CommitGate>);

impl fmt::Debug for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CommitGate")
    }
}

/// How to open a SQLite database and configure each connection.
#[derive(Clone, Debug)]
pub struct SqliteOptions {
    filename: PathBuf,
    in_memory: bool,
    read_only: bool,
    read_write_create: bool,
    shared_cache: bool,
    create_if_missing: bool,
    busy_timeout: Duration,
    pragmas: Vec<(&'static str, String)>,
    statement_cache_capacity: usize,
    max_connections: usize,
    optimize_on_close: bool,
    same_thread: bool,
    gate: Option<Gate>,
}

impl SqliteOptions {
    /// Parses `sqlite://<path>`, `sqlite:<path>` or `sqlite::memory:`, with
    /// the optional `mode` (`ro`, `rw`, `rwc`, `memory`) and `cache`
    /// (`shared`, `private`) query parameters.
    pub fn from_url(url: &str) -> Result<Self, Error> {
        let rest = url
            .strip_prefix("sqlite://")
            .or_else(|| url.strip_prefix("sqlite:"))
            .ok_or_else(|| invalid_url(format!("'{url}' is not a sqlite: URL")))?;
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut options = Self {
            filename: PathBuf::new(),
            in_memory: path == ":memory:",
            read_only: false,
            read_write_create: true,
            shared_cache: false,
            create_if_missing: false,
            busy_timeout: Duration::from_secs(5),
            pragmas: Vec::new(),
            statement_cache_capacity: 100,
            max_connections: 1,
            optimize_on_close: false,
            same_thread: false,
            gate: None,
        };
        if !options.in_memory {
            let decoded = percent_encoding::percent_decode_str(path)
                .decode_utf8()
                .map_err(|error| invalid_url(error.to_string()))?;
            options.filename = PathBuf::from(decoded.as_ref());
        }
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match (key, value) {
                ("mode", "ro") => {
                    options.read_only = true;
                    options.read_write_create = false;
                }
                ("mode", "rw") => options.read_write_create = false,
                ("mode", "rwc") => options.read_write_create = true,
                ("mode", "memory") => options.in_memory = true,
                ("cache", "shared") => options.shared_cache = true,
                ("cache", "private") => options.shared_cache = false,
                _ => {
                    return Err(invalid_url(format!(
                        "unsupported SQLite URL parameter '{pair}'"
                    )));
                }
            }
        }
        Ok(options)
    }

    /// Whether the database lives only in memory.
    pub fn is_memory(&self) -> bool {
        self.in_memory
    }

    /// The database file, or `None` for an in-memory database.
    pub fn filename(&self) -> Option<&Path> {
        (!self.in_memory).then_some(&self.filename)
    }

    pub fn create_if_missing(mut self, create: bool) -> Self {
        self.create_if_missing = create;
        self
    }

    pub fn busy_timeout(mut self, timeout: Duration) -> Self {
        self.busy_timeout = timeout;
        self
    }

    /// Adds a `PRAGMA name = value` run on every new connection, in order.
    pub fn pragma(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.pragmas.push((name, value.into()));
        self
    }

    pub fn statement_cache_capacity(mut self, capacity: usize) -> Self {
        self.statement_cache_capacity = capacity;
        self
    }

    pub fn max_connections(mut self, max: usize) -> Self {
        self.max_connections = max.max(1);
        self
    }

    /// Runs statements inline on the calling task instead of on a dedicated
    /// thread. Every connection then belongs to the task that uses it, so the
    /// pool's permit is the only lock.
    pub fn same_thread(mut self, same_thread: bool) -> Self {
        self.same_thread = same_thread;
        self
    }

    /// Reports commits to `gate` and asks it before each statement. Only
    /// same-thread connections use it.
    pub fn commit_gate(mut self, gate: Arc<dyn CommitGate>) -> Self {
        self.gate = Some(Gate(gate));
        self
    }

    /// Runs `PRAGMA optimize` when a connection closes.
    pub fn optimize_on_close(mut self, optimize: bool) -> Self {
        self.optimize_on_close = optimize;
        self
    }

    fn open(&self) -> Result<Connection, rusqlite::Error> {
        let mut flags = OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        flags |= if self.read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        if self.read_write_create && self.create_if_missing {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        flags |= if self.shared_cache {
            OpenFlags::SQLITE_OPEN_SHARED_CACHE
        } else {
            OpenFlags::SQLITE_OPEN_PRIVATE_CACHE
        };
        let connection = if self.in_memory {
            if self.filename.as_os_str().is_empty() {
                Connection::open_in_memory_with_flags(flags)?
            } else {
                Connection::open_with_flags(&self.filename, flags | OpenFlags::SQLITE_OPEN_MEMORY)?
            }
        } else {
            Connection::open_with_flags(&self.filename, flags)?
        };
        connection.busy_timeout(self.busy_timeout)?;
        connection.create_scalar_function(
            "lower",
            1,
            FunctionFlags::SQLITE_UTF8
                | FunctionFlags::SQLITE_DETERMINISTIC
                | FunctionFlags::SQLITE_INNOCUOUS,
            unicode_lower,
        )?;
        connection.set_prepared_statement_cache_capacity(self.statement_cache_capacity);
        let mut pragmas = String::new();
        for (name, value) in &self.pragmas {
            pragmas.push_str(&format!("PRAGMA {name} = {value};"));
        }
        connection.execute_batch(&pragmas)?;
        Ok(connection)
    }
}

fn unicode_lower(context: &mut Context<'_>) -> Result<Option<String>, rusqlite::Error> {
    Ok(match context.get_raw(0) {
        ValueRef::Null => None,
        ValueRef::Integer(value) => Some(value.to_string()),
        ValueRef::Real(value) => Some(value.to_string()),
        ValueRef::Text(text) | ValueRef::Blob(text) => {
            Some(String::from_utf8_lossy(text).to_lowercase())
        }
    })
}

fn invalid_url(message: String) -> Error {
    Error::new(ErrorKind::Other, message)
}

struct Shared {
    options: SqliteOptions,
    #[expect(
        clippy::disallowed_types,
        reason = "the SQLite worker-thread mode locks the idle list only briefly, never across an await"
    )]
    idle: Mutex<Vec<Worker>>,
    permits: Arc<Semaphore>,
}

/// A pool of SQLite connections, each running on its own thread.
#[derive(Clone)]
pub struct SqlitePool {
    shared: Arc<Shared>,
}

impl fmt::Debug for SqlitePool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqlitePool")
            .field("max_connections", &self.shared.options.max_connections)
            .field("available", &self.shared.permits.available_permits())
            .finish_non_exhaustive()
    }
}

impl SqlitePool {
    /// Opens a pool and checks that a first connection can be opened.
    #[expect(
        clippy::disallowed_types,
        reason = "the SQLite worker-thread mode locks the idle list only briefly, never across an await"
    )]
    pub async fn connect(options: SqliteOptions) -> Result<Self, Error> {
        let pool = Self {
            shared: Arc::new(Shared {
                permits: Arc::new(Semaphore::new(options.max_connections)),
                options,
                idle: Mutex::new(Vec::new()),
            }),
        };
        drop(pool.acquire().await?);
        Ok(pool)
    }

    /// Waits for a free connection, opening a new one if the pool has room.
    pub async fn acquire(&self) -> Result<SqliteConn, Error> {
        let permit = Arc::clone(&self.shared.permits)
            .acquire_owned()
            .await
            .map_err(|_| Error::closed())?;
        let idle = self
            .shared
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let worker = match idle {
            Some(worker) => worker,
            None => Worker::spawn(self.shared.options.clone()).await?,
        };
        Ok(SqliteConn {
            worker: Some(worker),
            shared: Arc::clone(&self.shared),
            _permit: permit,
        })
    }

    /// Starts a transaction with `BEGIN IMMEDIATE`.
    pub async fn begin(&self) -> Result<SqliteTransaction, Error> {
        let conn = self.acquire().await?;
        let mut tx = SqliteTransaction {
            conn,
            finished: false,
        };
        tx.conn
            .run(|connection| {
                connection.prepare_cached("BEGIN IMMEDIATE")?.execute([])?;
                Ok(())
            })
            .await?;
        Ok(tx)
    }
}

enum Backend {
    Thread(mpsc::Sender<Job>),
    Inline(Connection),
}

struct Worker {
    backend: Backend,
    broken: bool,
    gate: Option<Gate>,
    total_changes: u64,
}

impl Worker {
    async fn spawn(options: SqliteOptions) -> Result<Self, Error> {
        if options.same_thread {
            let connection = options.open()?;
            let total_changes = connection.total_changes();
            return Ok(Self {
                backend: Backend::Inline(connection),
                broken: false,
                gate: options.gate.clone(),
                total_changes,
            });
        }
        Self::spawn_thread(options).await
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "SQLite connections run on their own OS thread unless the options ask for the same-thread mode"
    )]
    async fn spawn_thread(options: SqliteOptions) -> Result<Self, Error> {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let (opened, opened_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("mttx-sqlite".to_owned())
            .spawn(move || {
                let mut connection = match options.open() {
                    Ok(connection) => connection,
                    Err(error) => {
                        let _ = opened.send(Err(error));
                        return;
                    }
                };
                if opened.send(Ok(())).is_err() {
                    return;
                }
                while let Ok(job) = receiver.recv() {
                    job(&mut connection);
                }
                if options.optimize_on_close {
                    let _ = connection.execute_batch("PRAGMA optimize;");
                }
            })
            .map_err(|error| Error::new(ErrorKind::Other, error))?;
        match opened_rx.await {
            Ok(Ok(())) => Ok(Self {
                backend: Backend::Thread(jobs),
                broken: false,
                gate: None,
                total_changes: 0,
            }),
            Ok(Err(error)) => Err(error.into()),
            Err(_) => Err(Error::closed()),
        }
    }

    async fn run<R, F>(&mut self, f: F) -> Result<R, Error>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, rusqlite::Error> + Send + 'static,
    {
        let jobs = match &mut self.backend {
            Backend::Inline(connection) => {
                if let Some(Gate(gate)) = &self.gate {
                    gate.admit().map_err(|_| Error::closed())?;
                }
                let outside_transaction = connection.is_autocommit();
                let result = f(connection).map_err(Error::from);
                if let Some(Gate(gate)) = &self.gate
                    && connection.is_autocommit()
                {
                    let total = connection.total_changes();
                    if total != self.total_changes {
                        self.total_changes = total;
                        if outside_transaction {
                            gate.committed();
                        }
                    }
                }
                return result;
            }
            Backend::Thread(jobs) => jobs,
        };
        let (result, result_rx) = oneshot::channel();
        let job: Job = Box::new(move |connection| {
            let _ = result.send(f(connection));
        });
        if jobs.send(job).is_err() {
            self.broken = true;
            return Err(Error::closed());
        }
        match result_rx.await {
            Ok(result) => result.map_err(Error::from),
            Err(_) => {
                self.broken = true;
                Err(Error::closed())
            }
        }
    }

    async fn commit(&mut self) -> Result<(), Error> {
        self.run(|connection| {
            connection.prepare_cached("COMMIT")?.execute([])?;
            Ok(())
        })
        .await?;
        if let Some(Gate(gate)) = &self.gate {
            gate.committed();
        }
        Ok(())
    }

    /// Queues `job` to run before the connection's next statement. Inline
    /// connections run it now.
    fn send(&mut self, job: Job) {
        match &mut self.backend {
            Backend::Inline(connection) => job(connection),
            Backend::Thread(jobs) => {
                let _ = jobs.send(job);
            }
        }
    }
}

/// A connection checked out of a [`SqlitePool`]; it goes back on drop.
pub struct SqliteConn {
    worker: Option<Worker>,
    shared: Arc<Shared>,
    _permit: OwnedSemaphorePermit,
}

impl fmt::Debug for SqliteConn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteConn").finish_non_exhaustive()
    }
}

impl SqliteConn {
    async fn run<R, F>(&mut self, f: F) -> Result<R, Error>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, rusqlite::Error> + Send + 'static,
    {
        match &mut self.worker {
            Some(worker) => worker.run(f).await,
            None => Err(Error::closed()),
        }
    }

    async fn commit(&mut self) -> Result<(), Error> {
        match &mut self.worker {
            Some(worker) => worker.commit().await,
            None => Err(Error::closed()),
        }
    }
}

impl Drop for SqliteConn {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take()
            && !worker.broken
        {
            self.shared
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(worker);
        }
    }
}

/// A transaction on one pooled connection. Dropping it without
/// [`commit`](Self::commit) rolls it back before the connection is reused.
pub struct SqliteTransaction {
    conn: SqliteConn,
    finished: bool,
}

impl fmt::Debug for SqliteTransaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteTransaction").finish_non_exhaustive()
    }
}

impl SqliteTransaction {
    pub async fn commit(mut self) -> Result<(), Error> {
        self.conn.commit().await?;
        self.finished = true;
        Ok(())
    }

    pub async fn rollback(mut self) -> Result<(), Error> {
        self.conn.run(rollback_open_transaction).await?;
        self.finished = true;
        Ok(())
    }
}

fn rollback_open_transaction(connection: &mut Connection) -> Result<(), rusqlite::Error> {
    if !connection.is_autocommit() {
        connection.prepare_cached("ROLLBACK")?.execute([])?;
    }
    Ok(())
}

impl Deref for SqliteTransaction {
    type Target = SqliteConn;

    fn deref(&self) -> &SqliteConn {
        &self.conn
    }
}

impl DerefMut for SqliteTransaction {
    fn deref_mut(&mut self) -> &mut SqliteConn {
        &mut self.conn
    }
}

impl Drop for SqliteTransaction {
    fn drop(&mut self) {
        if !self.finished
            && let Some(worker) = &mut self.conn.worker
        {
            worker.send(Box::new(|connection| {
                let _ = rollback_open_transaction(connection);
            }));
        }
    }
}

impl ToSql for Value {
    fn to_sql(&self, assign: Assign<'_>) -> rusqlite::Result<()> {
        match self {
            Value::Null => ValueRef::Null,
            Value::Int(value) => ValueRef::Integer(*value),
            Value::Real(value) => ValueRef::Real(*value),
            Value::Text(value) => ValueRef::Text(value.as_bytes()),
            Value::Blob(value) => ValueRef::Blob(value),
        }
        .to_sql(assign)
    }
}

fn read_value(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(value) => Value::Int(value),
        ValueRef::Real(value) => Value::Real(value),
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => Value::Text(text.to_owned()),
            Err(_) => Value::Blob(bytes.to_vec()),
        },
        ValueRef::Blob(bytes) => Value::Blob(bytes.to_vec()),
    }
}

fn read_row(row: &rusqlite::Row<'_>, columns: usize) -> Result<Row, rusqlite::Error> {
    let mut values = Vec::with_capacity(columns);
    for index in 0..columns {
        values.push(read_value(row.get_ref(index)?));
    }
    Ok(Row::new(values))
}

fn execute(connection: &Connection, sql: &str, params: &[Value]) -> Result<u64, rusqlite::Error> {
    let mut statement = connection.prepare_cached(sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(params))?;
    while rows.next()?.is_some() {}
    Ok(connection.changes())
}

fn fetch(
    connection: &Connection,
    sql: &str,
    params: &[Value],
    limit: usize,
) -> Result<Vec<Row>, rusqlite::Error> {
    let mut statement = connection.prepare_cached(sql)?;
    let columns = statement.column_count();
    let mut rows = statement.query(rusqlite::params_from_iter(params))?;
    let mut out = Vec::new();
    while out.len() < limit
        && let Some(row) = rows.next()?
    {
        out.push(read_row(row, columns)?);
    }
    Ok(out)
}

impl Executor for &mut SqliteConn {
    async fn execute(self, sql: &str, params: Vec<Value>) -> Result<u64, Error> {
        let sql = sql.to_owned();
        self.run(move |connection| execute(connection, &sql, &params))
            .await
    }

    async fn fetch_all(self, sql: &str, params: Vec<Value>) -> Result<Vec<Row>, Error> {
        let sql = sql.to_owned();
        self.run(move |connection| fetch(connection, &sql, &params, usize::MAX))
            .await
    }

    async fn fetch_optional(self, sql: &str, params: Vec<Value>) -> Result<Option<Row>, Error> {
        let sql = sql.to_owned();
        let rows = self
            .run(move |connection| fetch(connection, &sql, &params, 1))
            .await?;
        Ok(rows.into_iter().next())
    }

    async fn execute_script(self, sql: &str) -> Result<(), Error> {
        let sql = sql.to_owned();
        self.run(move |connection| connection.execute_batch(&sql))
            .await
    }
}

impl Executor for &SqlitePool {
    async fn execute(self, sql: &str, params: Vec<Value>) -> Result<u64, Error> {
        self.acquire().await?.execute(sql, params).await
    }

    async fn fetch_all(self, sql: &str, params: Vec<Value>) -> Result<Vec<Row>, Error> {
        self.acquire().await?.fetch_all(sql, params).await
    }

    async fn fetch_optional(self, sql: &str, params: Vec<Value>) -> Result<Option<Row>, Error> {
        self.acquire().await?.fetch_optional(sql, params).await
    }

    async fn execute_script(self, sql: &str) -> Result<(), Error> {
        self.acquire().await?.execute_script(sql).await
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        let kind = match &error {
            rusqlite::Error::SqliteFailure(failure, _) => match failure.code {
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => ErrorKind::Busy,
                ErrorCode::ConstraintViolation
                    if matches!(
                        failure.extended_code.get(),
                        ffi::SQLITE_CONSTRAINT_UNIQUE | ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                    ) =>
                {
                    ErrorKind::UniqueViolation
                }
                _ => ErrorKind::Other,
            },
            rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::IntegralValueOutOfRange(..)
            | rusqlite::Error::Utf8Error(..)
            | rusqlite::Error::InvalidColumnType(..) => ErrorKind::Decode,
            _ => ErrorKind::Other,
        };
        Error::new(kind, error)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{SqliteOptions, SqlitePool};
    use crate::query;

    #[tokio::test]
    async fn abandoned_transactions_roll_back_before_the_connection_is_reused() {
        let options = SqliteOptions::from_url("sqlite::memory:").expect("parse url");
        abandoned_transactions_roll_back(options).await;
    }

    #[tokio::test]
    async fn abandoned_transactions_roll_back_on_the_calling_task() {
        let options = SqliteOptions::from_url("sqlite::memory:")
            .expect("parse url")
            .same_thread(true);
        abandoned_transactions_roll_back(options).await;
    }

    async fn abandoned_transactions_roll_back(options: SqliteOptions) {
        let pool = SqlitePool::connect(options).await.expect("connect");
        query("CREATE TABLE t (v INTEGER)")
            .execute(&pool)
            .await
            .expect("create table");

        let mut tx = pool.begin().await.expect("begin");
        query("INSERT INTO t VALUES (1)")
            .execute(&mut *tx)
            .await
            .expect("insert");
        drop(tx);

        let cancelled = tokio::time::timeout(Duration::from_millis(50), async {
            let mut tx = pool.begin().await.expect("begin");
            query("INSERT INTO t VALUES (2)")
                .execute(&mut *tx)
                .await
                .expect("insert");
            std::future::pending::<()>().await;
        })
        .await;
        assert!(cancelled.is_err());

        let mut tx = pool
            .begin()
            .await
            .expect("begin after abandoned transactions");
        let (count,): (i64,) = query("SELECT COUNT(*) FROM t")
            .fetch_one::<(i64,)>(&mut *tx)
            .await
            .expect("count");
        tx.commit().await.expect("commit");
        assert_eq!(count, 0);
    }
}
