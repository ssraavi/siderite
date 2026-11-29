//! Group commit on the native backend: the worker that runs each batch on
//! the writer connection. Queueing and semantics:
//! [`group_commit`](crate::sqlite::group_commit).
//!
//! The batch runs where [`NativeSqliteOptions::writes`] says: inline on the
//! committer task, or on Tokio's blocking pool, as one hand-off for the
//! whole batch rather than one per write.
//!
//! [`NativeSqliteOptions::writes`]: super::NativeSqliteOptions::writes

use super::exec::{blocking, write_fn};
use super::pool::Lease;
use super::{Dispatch, Shared, error};
use crate::sqlite::gate::WriteGate;
use crate::sqlite::group_commit::{
    BEGIN, Committer, GroupCommit, Job, RELEASE, ROLLBACK_TO, Reply, SAVEPOINT, answer, fail_all,
    next_batch,
};
use rusqlite::Connection;
use siderite_orm::OrmError;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Start the committer, queueing for `gate` like any write.
///
/// The task holds the connections, not a backend handle, so it ends once
/// every backend handle (and so every queue sender) is gone.
pub(super) fn spawn(shared: Arc<Shared>, gate: WriteGate, config: GroupCommit) -> Committer {
    Committer::spawn(config, move |queue, max| run(shared, gate, queue, max))
}

async fn run(shared: Arc<Shared>, gate: WriteGate, mut queue: mpsc::Receiver<Job>, max: usize) {
    let mut batch = Vec::with_capacity(max);
    while next_batch(&mut queue, &mut batch, max).await {
        let replies = match shared.writer(&gate).await {
            Ok(lease) => match shared.writes {
                Dispatch::Inline => on_lease(&lease, &mut batch),
                Dispatch::Blocking => {
                    let jobs = std::mem::take(&mut batch);
                    match offload(lease, jobs).await {
                        Ok((jobs, replies)) => {
                            batch = jobs;
                            replies
                        }
                        // The jobs went with the task; their callers see a
                        // stopped committer.
                        Err(_) => continue,
                    }
                }
            },
            Err(err) => fail_all(batch.len(), &err),
        };
        answer(&mut batch, replies);
    }
}

/// Run the batch on the blocking pool, handing the writer back there.
async fn offload(lease: Lease, mut jobs: Vec<Job>) -> Result<(Vec<Job>, Vec<Reply>), OrmError> {
    blocking(move || {
        let replies = on_lease(&lease, &mut jobs);
        lease.release_here();
        Ok((jobs, replies))
    })
    .await
}

/// Run the batch on the lease's connection.
fn on_lease(lease: &Lease, batch: &mut [Job]) -> Vec<Reply> {
    match lease.conn() {
        Ok(conn) => write(conn, batch),
        Err(err) => fail_all(batch.len(), &OrmError::from(err)),
    }
}

/// One transaction for the batch, one savepoint per write; a lone write
/// runs as a plain autocommit statement.
fn write(conn: &Connection, batch: &mut [Job]) -> Vec<Reply> {
    if let [job] = batch {
        let compiled = job.take();
        let run = write_fn(job.returning);
        return vec![run(conn, &compiled.sql, compiled.params)];
    }
    if let Err(err) = control(conn, BEGIN) {
        return fail_all(batch.len(), &err);
    }
    let mut replies = Vec::with_capacity(batch.len());
    for job in batch.iter_mut() {
        if let Err(err) = control(conn, SAVEPOINT) {
            return abort(conn, batch.len(), &err);
        }
        let compiled = job.take();
        let reply = write_fn(job.returning)(conn, &compiled.sql, compiled.params);
        let close = if reply.is_ok() {
            control(conn, RELEASE)
        } else {
            // Fails when the statement ended the whole transaction.
            control(conn, ROLLBACK_TO).and_then(|()| control(conn, RELEASE))
        };
        if let Err(err) = close {
            return abort(conn, batch.len(), &err);
        }
        replies.push(reply);
    }
    match control(conn, "COMMIT") {
        Ok(()) => replies,
        Err(err) => abort(conn, batch.len(), &err),
    }
}

/// Roll the batch back and fail every caller with `err`. A connection the
/// rollback leaves inside a transaction is reset when its lease is handed
/// back.
fn abort(conn: &Connection, len: usize, err: &OrmError) -> Vec<Reply> {
    drop(control(conn, "ROLLBACK"));
    fail_all(len, err)
}

/// Run a parameterless control statement.
fn control(conn: &Connection, sql: &str) -> Result<(), OrmError> {
    conn.execute_batch(sql).map_err(|e| error::map(e).into())
}
