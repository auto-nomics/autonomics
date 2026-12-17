//! The database thread behind [`super::ConfigStore`].
//!
//! turso is async only, while the store is called from synchronous code
//! (the CLI, `RuntimeConfig` parsing) and from inside tokio (the gateway
//! daemon), where blocking on the calling thread is not an option. So the
//! store keeps its synchronous API and owns one thread that runs a
//! current-thread tokio runtime and executes the jobs it is handed, one at
//! a time — the same serialization the connection mutex used to give.
//!
//! Every job opens its own connection. A connection pins an MVCC snapshot
//! on its first read, so a connection kept between jobs would stop seeing
//! what another process (the CLI, the TUI) writes to the same file. The
//! exception is `:memory:`, where turso gives every connection a private
//! database: there the one connection is handed from job to job instead.

use std::future::Future;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc;
use std::task::{Context, Poll};

use turso::Connection;

use super::{ConfigError, Result};

/// How long a statement waits for another process's lock before giving up.
const BUSY_TIMEOUT_MS: i64 = 5000;

/// A unit of work as the worker receives it: a closure that takes the
/// handle and returns the future to run.
type Job = Box<dyn FnOnce(DbHandle) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

/// A shared, cheap-to-clone handle on the database, handed to every job.
///
/// It carries no connection: call [`DbHandle::connect`] once per unit of
/// work and let the connection go with it.
#[derive(Clone)]
pub struct DbHandle {
    inner: Arc<Handle>,
}

enum Handle {
    Memory {
        _database: Arc<turso::Database>,
        conn: Arc<tokio::sync::Mutex<Connection>>,
    },
    File(Arc<turso::Database>),
}

impl DbHandle {
    /// Open a connection for one unit of work.
    ///
    /// On `:memory:` this is the store's only connection, held until the
    /// returned [`DbConn`] is dropped: connect once at a time, never
    /// nested.
    pub async fn connect(&self) -> turso::Result<DbConn> {
        match &*self.inner {
            Handle::Memory { conn, .. } => {
                let conn = conn.clone().lock_owned().await;
                Ok(DbConn {
                    kind: Kind::Memory(conn),
                })
            }
            Handle::File(database) => {
                let conn = database.connect()?;
                conn.pragma_update("busy_timeout", BUSY_TIMEOUT_MS).await?;
                conn.pragma_update("foreign_keys", "ON").await?;
                Ok(DbConn {
                    kind: Kind::File(conn),
                })
            }
        }
    }
}

impl std::fmt::Debug for DbHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbHandle").finish_non_exhaustive()
    }
}

/// A connection open for one job. Dereferences to [`turso::Connection`].
pub struct DbConn {
    kind: Kind,
}

enum Kind {
    Memory(tokio::sync::OwnedMutexGuard<Connection>),
    File(Connection),
}

impl Deref for DbConn {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match &self.kind {
            Kind::Memory(conn) => conn,
            Kind::File(conn) => conn,
        }
    }
}

impl DerefMut for DbConn {
    fn deref_mut(&mut self) -> &mut Connection {
        match &mut self.kind {
            Kind::Memory(conn) => conn,
            Kind::File(conn) => conn,
        }
    }
}

impl std::fmt::Debug for DbConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbConn").finish_non_exhaustive()
    }
}

/// Fold the WAL back into the database file so it stays small between runs.
/// Best effort: a reader in another process can make the engine decline.
async fn compact_wal(handle: &DbHandle) {
    let Ok(conn) = handle.connect().await else {
        return;
    };
    let Ok(mut rows) = conn.query("PRAGMA wal_checkpoint(PASSIVE)", ()).await else {
        return;
    };
    // Step the statement to completion before the connection is reused.
    while rows.next().await.map(|row| row.is_some()).unwrap_or(false) {}
}

/// The worker: the thread's mailbox.
pub(crate) struct Db {
    jobs: mpsc::Sender<Job>,
}

impl Db {
    /// Start the worker for the database at `path` (created if missing;
    /// `:memory:` for a private in-memory database) and wait until it is
    /// open. The thread lives as long as this value does.
    pub(crate) fn spawn(path: &Path) -> Result<Self> {
        let path = path.to_path_buf();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (jobs_tx, jobs_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("config-db".to_string())
            .spawn(move || worker(path, ready_tx, jobs_rx))
            .map_err(|e| ConfigError::Io {
                path: PathBuf::from("<config-db thread>"),
                source: e,
            })?;
        let _handle = ready_rx.recv().map_err(|_| thread_gone())??;
        Ok(Self { jobs: jobs_tx })
    }

    /// Run `f` on the worker and block the calling thread until it is done.
    /// May be called from any thread, including from inside a runtime.
    /// `f` must not call back into the store. `E` is the error type of the
    /// job; a broken worker is reported through the same conversion.
    pub(crate) fn run<T, E, F, Fut>(&self, f: F) -> std::result::Result<T, E>
    where
        E: Send + 'static,
        ConfigError: Into<E>,
        F: FnOnce(DbHandle) -> Fut + Send + 'static,
        Fut: Future<Output = std::result::Result<T, E>> + Send + 'static,
        T: Send + 'static,
    {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let job: Job = Box::new(move |handle: DbHandle| {
            Box::pin(async move {
                let result = match UnwindSafe(f(handle)).await {
                    Ok(result) => result,
                    Err(_) => {
                        let failure: E = ConfigError::Db(turso::Error::Misuse(
                            "a config database operation panicked".to_string(),
                        ))
                        .into();
                        Err(failure)
                    }
                };
                let _ = done_tx.send(result);
            })
        });
        self.jobs.send(job).map_err(|_| thread_gone().into())?;
        done_rx.recv().map_err(|_| thread_gone().into())?
    }
}

fn thread_gone() -> ConfigError {
    ConfigError::Db(turso::Error::Misuse(
        "the config database thread is gone".to_string(),
    ))
}

/// The thread body: open the database, report the handle, then run jobs
/// until the mailbox closes.
fn worker(path: PathBuf, ready: mpsc::SyncSender<Result<DbHandle>>, jobs: mpsc::Receiver<Job>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        let _ = ready.send(Err(ConfigError::Db(turso::Error::Misuse(
            "cannot start the config database runtime".to_string(),
        ))));
        return;
    };
    let handle = match runtime.block_on(open(&path)) {
        Ok(handle) => handle,
        Err(error) => {
            let _ = ready.send(Err(ConfigError::Db(error)));
            return;
        }
    };
    if ready.send(Ok(handle.clone())).is_err() {
        return;
    }
    let file = matches!(&*handle.inner, Handle::File(_));
    for job in jobs {
        runtime.block_on(job(handle.clone()));
        if file {
            runtime.block_on(compact_wal(&handle));
        }
    }
}

async fn open(path: &Path) -> turso::Result<DbHandle> {
    let mut builder = turso::Builder::new_local(&path.to_string_lossy());
    let memory = path == Path::new(":memory:");
    if !memory {
        builder = builder.experimental_multiprocess_wal(true);
    }
    let database = Arc::new(builder.build().await?);
    if memory {
        let conn = database.connect()?;
        Ok(DbHandle {
            inner: Arc::new(Handle::Memory {
                conn: Arc::new(tokio::sync::Mutex::new(conn)),
                _database: database,
            }),
        })
    } else {
        Ok(DbHandle {
            inner: Arc::new(Handle::File(database)),
        })
    }
}

/// A future that hands back a panic instead of unwinding, so one failing
/// job ends the job and not the thread every other job runs on.
struct UnwindSafe<F>(F);

impl<F: Future> Future for UnwindSafe<F> {
    type Output = std::result::Result<F::Output, Box<dyn std::any::Any + Send>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: `self` is pinned, and only the wrapped future is projected
        // out of it; the panic payload carries no borrow of it.
        let inner = unsafe { self.map_unchecked_mut(|this| &mut this.0) };
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inner.poll(cx))) {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(payload)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_inside_a_job_is_reported_and_the_worker_survives() {
        let db = Db::spawn(Path::new(":memory:")).unwrap();
        let boom: Result<()> = db.run::<(), ConfigError, _, _>(|_| async { panic!("job failed") });
        assert!(boom.unwrap_err().to_string().contains("panicked"));
        let after: Result<i64> = db.run(|handle| async move {
            Ok(handle
                .connect()
                .await?
                .query("SELECT 1", ())
                .await?
                .next()
                .await?
                .unwrap()
                .get::<i64>(0)?)
        });
        assert_eq!(after.unwrap(), 1);
    }

    #[test]
    fn a_file_job_is_seen_by_the_next_job() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::spawn(&dir.path().join("config.db")).unwrap();
        db.run(|handle| async move {
            handle
                .connect()
                .await?
                .execute("CREATE TABLE marker (id INTEGER PRIMARY KEY, v TEXT)", ())
                .await?;
            Ok::<(), ConfigError>(())
        })
        .unwrap();
        let count: Result<i64> = db.run(|handle| async move {
            let mut conn = handle.connect().await?;
            let tx = conn.transaction().await?;
            tx.execute("INSERT INTO marker (v) VALUES ('written')", ())
                .await?;
            tx.commit().await?;
            drop(conn);
            let mut rows = handle
                .connect()
                .await?
                .query("SELECT COUNT(*) FROM marker", ())
                .await?;
            Ok(rows.next().await?.unwrap().get::<i64>(0)?)
        });
        assert_eq!(count.unwrap(), 1);
    }
}
