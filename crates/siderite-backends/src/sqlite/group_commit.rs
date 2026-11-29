//! Opt-in group commit for autocommit SQLite writes, shared by both
//! SQLite backends.
//!
//! Every autocommit write is its own transaction, so each pays SQLite's
//! commit sync (several `fsync`s in rollback-journal mode). With group commit
//! one task performs the writes: whatever queued while the previous commit
//! was running shares the next transaction, and therefore one commit sync.
//!
//! - Each write runs inside its own savepoint, so a failing statement fails
//!   only its own caller; the rest of the batch still commits.
//! - A caller is answered only after the shared `COMMIT` succeeds, so an
//!   acknowledged write is as durable as an ungrouped one.
//! - If `COMMIT` fails, every caller in the batch gets the error. Nothing is
//!   retried: the outcome of a failed commit is not always known.
//! - A lone queued write runs as a plain autocommit statement, so light load
//!   pays no transaction or savepoint overhead.
//!
//! What changes: writes in one batch become visible together, a commit
//! failure fails every write in the batch, and a statement that ends the
//! surrounding transaction itself (`INSERT OR ROLLBACK`, `RAISE(ROLLBACK)`)
//! fails the writes queued with it.
//!
//! This module owns the queue; each backend supplies the worker that runs
//! a batch on its writer connection.

use crate::sql::CompiledQuery;
use siderite_orm::{BackendError, ExecResult, OrmError};
use std::future::Future;
use tokio::sync::{mpsc, oneshot};

/// Group commit settings for `SqliteBackend::group_commit` and
/// `NativeSqliteBackend::group_commit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupCommit {
    /// Most writes sharing one transaction.
    pub max_batch: usize,
    /// Writes waiting for the committer before callers wait to enqueue.
    pub queue: usize,
}

impl Default for GroupCommit {
    fn default() -> Self {
        Self {
            max_batch: 64,
            queue: 1024,
        }
    }
}

/// Opens the shared transaction of a batch.
pub(super) const BEGIN: &str = "BEGIN IMMEDIATE";
/// Isolates one write of a batch.
pub(super) const SAVEPOINT: &str = "SAVEPOINT siderite_group";
/// Keeps one write of a batch.
pub(super) const RELEASE: &str = "RELEASE siderite_group";
/// Undoes one failed write of a batch.
pub(super) const ROLLBACK_TO: &str = "ROLLBACK TO siderite_group";

/// The outcome a caller receives.
pub(super) type Reply = Result<ExecResult, OrmError>;

/// One queued write.
pub(super) struct Job {
    /// The statement; taken out by [`Job::take`] when it runs.
    compiled: CompiledQuery,
    /// Whether the write has a `RETURNING` clause.
    pub(super) returning: bool,
    reply: oneshot::Sender<Reply>,
}

impl Job {
    /// Move the statement out, leaving an empty one behind.
    pub(super) fn take(&mut self) -> CompiledQuery {
        CompiledQuery {
            sql: std::mem::take(&mut self.compiled.sql),
            params: std::mem::take(&mut self.compiled.params),
        }
    }
}

/// Handle to the committer task. The task ends once every handle is gone.
#[derive(Debug, Clone)]
pub(super) struct Committer {
    jobs: mpsc::Sender<Job>,
}

impl Committer {
    /// Start a committer on the current Tokio runtime.
    ///
    /// Args:
    ///     config: Batch size and queue length (each at least one).
    ///     worker: Runs the task: it receives the queue and the batch size,
    ///         usually through [`next_batch`] and [`answer`].
    ///
    /// Returns:
    ///     The handle that queues writes.
    ///
    /// # Panics
    /// Outside a Tokio runtime.
    pub(super) fn spawn<F, Fut>(config: GroupCommit, worker: F) -> Self
    where
        F: FnOnce(mpsc::Receiver<Job>, usize) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let (jobs, queue) = mpsc::channel(config.queue.max(1));
        tokio::spawn(worker(queue, config.max_batch.max(1)));
        Self { jobs }
    }

    /// Queue one write and wait for its committed result.
    ///
    /// Args:
    ///     compiled: The write.
    ///     returning: Whether it has a `RETURNING` clause.
    ///
    /// Returns:
    ///     The write's result once its batch has committed.
    ///
    /// # Errors
    /// The write's own error, the batch's commit error, or a stopped
    /// committer.
    pub(super) async fn submit(&self, compiled: CompiledQuery, returning: bool) -> Reply {
        let (reply, answer) = oneshot::channel();
        let job = Job {
            compiled,
            returning,
            reply,
        };
        self.jobs.send(job).await.map_err(|_| stopped())?;
        answer.await.map_err(|_| stopped())?
    }
}

fn stopped() -> OrmError {
    BackendError::Database("SQLite group committer stopped".into()).into()
}

/// Wait for the next batch: up to `max` queued writes whose callers still
/// wait.
///
/// A caller that gave up before its write started never gets one, as with
/// an ungrouped write cancelled before it was sent.
///
/// Args:
///     queue: The committer's queue.
///     batch: Emptied buffer the batch is collected into.
///     max: Most writes per batch.
///
/// Returns:
///     `false` once every handle is gone and the queue is drained.
pub(super) async fn next_batch(
    queue: &mut mpsc::Receiver<Job>,
    batch: &mut Vec<Job>,
    max: usize,
) -> bool {
    loop {
        if queue.recv_many(batch, max).await == 0 {
            return false;
        }
        batch.retain(|job| !job.reply.is_closed());
        if !batch.is_empty() {
            return true;
        }
    }
}

/// Answer every caller of `batch`, in order, and empty it.
pub(super) fn answer(batch: &mut Vec<Job>, replies: Vec<Reply>) {
    for (job, reply) in batch.drain(..).zip(replies) {
        drop(job.reply.send(reply));
    }
}

/// The same failure for each of `len` callers.
pub(super) fn fail_all(len: usize, err: &OrmError) -> Vec<Reply> {
    let message = format!("SQLite group commit failed: {err}");
    (0..len)
        .map(|_| Err(BackendError::Database(message.clone()).into()))
        .collect()
}
