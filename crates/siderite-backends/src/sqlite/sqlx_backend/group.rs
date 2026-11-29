//! Group commit on the SQLx backend: the worker that runs each batch on a
//! pooled connection. Queueing and semantics:
//! [`group_commit`](crate::sqlite::group_commit).

use super::run_write;
use crate::shared::{map_error, sql_text};
use crate::sqlite::gate::WriteGate;
use crate::sqlite::group_commit::{
    BEGIN, Committer, GroupCommit, Job, RELEASE, ROLLBACK_TO, Reply, SAVEPOINT, answer, fail_all,
    next_batch,
};
use siderite_orm::OrmError;
use sqlx::SqlStr;
use sqlx::sqlite::{SqliteConnection, SqlitePool, SqliteTransactionManager};
use sqlx_core::transaction::TransactionManager;
use tokio::sync::mpsc;

/// Start the committer for `pool`, queueing for `gate` like any write.
pub(super) fn spawn(pool: SqlitePool, gate: WriteGate, config: GroupCommit) -> Committer {
    Committer::spawn(config, move |queue, max| run(pool, gate, queue, max))
}

async fn run(pool: SqlitePool, gate: WriteGate, mut queue: mpsc::Receiver<Job>, max: usize) {
    let mut batch = Vec::with_capacity(max);
    while next_batch(&mut queue, &mut batch, max).await {
        let replies = match gate.acquire().await {
            Ok(_permit) => match pool.acquire().await {
                Ok(mut conn) => write(&mut conn, &mut batch).await,
                Err(err) => fail_all(batch.len(), &OrmError::from(map_error(err))),
            },
            Err(err) => fail_all(batch.len(), &err),
        };
        answer(&mut batch, replies);
    }
}

async fn write(conn: &mut SqliteConnection, batch: &mut [Job]) -> Vec<Reply> {
    if let [job] = batch {
        let compiled = job.take();
        return vec![run_write(&mut *conn, compiled, job.returning).await];
    }
    let begin = Some(SqlStr::from_static(BEGIN));
    if let Err(err) = SqliteTransactionManager::begin(conn, begin).await {
        return fail_all(batch.len(), &OrmError::from(map_error(err)));
    }
    let mut replies = Vec::with_capacity(batch.len());
    for job in batch.iter_mut() {
        if let Err(err) = savepoint(conn, SAVEPOINT).await {
            return abort(conn, batch.len(), &err).await;
        }
        let compiled = job.take();
        let reply = run_write(&mut *conn, compiled, job.returning).await;
        let close = if reply.is_ok() {
            savepoint(conn, RELEASE).await
        } else {
            // Fails when the statement ended the whole transaction.
            match savepoint(conn, ROLLBACK_TO).await {
                Ok(()) => savepoint(conn, RELEASE).await,
                Err(err) => Err(err),
            }
        };
        if let Err(err) = close {
            return abort(conn, batch.len(), &err).await;
        }
        replies.push(reply);
    }
    match SqliteTransactionManager::commit(conn).await {
        Ok(()) => replies,
        Err(err) => {
            let err = OrmError::from(map_error(err));
            abort(conn, batch.len(), &err).await
        }
    }
}

/// Roll the batch back and fail every caller with `err`.
async fn abort(conn: &mut SqliteConnection, len: usize, err: &OrmError) -> Vec<Reply> {
    drop(SqliteTransactionManager::rollback(conn).await);
    fail_all(len, err)
}

async fn savepoint(conn: &mut SqliteConnection, sql: &'static str) -> Result<(), OrmError> {
    sqlx::Executor::execute(&mut *conn, sql_text(sql))
        .await
        .map(|_| ())
        .map_err(|e| map_error(e).into())
}
