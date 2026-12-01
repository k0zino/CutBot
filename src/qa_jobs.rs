use std::{sync::Arc, time::Duration};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    app::AppState,
    domain::{ProjectTarget, StateError},
    qa,
    store::Store,
};

const POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const DEFAULT_TIMEOUT: u64 = 120;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_revision: u64,
    pub subtitle_id: Option<Uuid>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT
}

#[derive(Serialize)]
pub struct Job {
    id: Uuid,
    project_id: Uuid,
    request: Request,
    state: String,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    cancel_requested: bool,
    report: Option<Value>,
    error: Option<String>,
}

pub async fn enqueue(store: &Store, project_id: Uuid, request: Request) -> anyhow::Result<Job> {
    anyhow::ensure!(
        request.expected_revision > 0 && (1..=900).contains(&request.timeout_seconds),
        StateError::InvalidQaRequest
    );
    let _guard = store.lock_reads().await?;
    store
        .ready_project_at(ProjectTarget {
            project_id,
            expected_revision: request.expected_revision,
        })
        .await?;
    let id = Uuid::new_v4();
    let payload = serde_json::to_string(&request)?;
    store.database.run(move |db| {
        db.execute(
            "INSERT INTO qa_jobs (id, project_id, request, state, created_at_ms) VALUES (?1, ?2, ?3, 'queued', ?4)",
            params![id.to_string(), project_id.to_string(), payload, now()],
        )?;
        lookup(db, project_id, id)
    }).await
}

pub async fn get(store: &Store, project_id: Uuid, id: Uuid) -> anyhow::Result<Job> {
    store
        .database
        .run(move |db| lookup(db, project_id, id))
        .await
}

pub async fn latest(store: &Store, project_id: Uuid) -> anyhow::Result<Option<Job>> {
    store.database.run(move |db| {
        let id: Option<String> = db.query_row(
            "SELECT id FROM qa_jobs WHERE project_id = ?1 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
            [project_id.to_string()], |row| row.get(0),
        ).optional()?;
        id.map(|id| lookup(db, project_id, Uuid::parse_str(&id)?)).transpose()
    }).await
}

pub async fn cancel(store: &Store, project_id: Uuid, id: Uuid) -> anyhow::Result<Job> {
    store
        .database
        .run(move |db| {
            db.execute(
                "UPDATE qa_jobs SET cancel_requested = 1,
                 finished_at_ms = CASE WHEN state = 'queued' THEN ?3 ELSE finished_at_ms END,
                 state = CASE WHEN state = 'queued' THEN 'cancelled' ELSE state END
             WHERE id = ?1 AND project_id = ?2 AND state IN ('queued', 'running')",
                params![id.to_string(), project_id.to_string(), now()],
            )?;
            lookup(db, project_id, id)
        })
        .await
}

fn lookup(connection: &Connection, project_id: Uuid, id: Uuid) -> anyhow::Result<Job> {
    let (request, state, created_at_ms, started_at_ms, finished_at_ms, cancel_requested, report, error) = connection.query_row(
        "SELECT request, state, created_at_ms, started_at_ms, finished_at_ms, cancel_requested, report, error
         FROM qa_jobs WHERE id = ?1 AND project_id = ?2",
        [id.to_string(), project_id.to_string()],
        |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?, row.get(3)?,
            row.get(4)?, row.get(5)?, row.get::<_, Option<String>>(6)?, row.get(7)?)),
    ).optional()?.ok_or(StateError::QaJobNotFound(id))?;
    Ok(Job {
        id,
        project_id,
        state,
        created_at_ms,
        started_at_ms,
        finished_at_ms,
        cancel_requested,
        error,
        request: serde_json::from_str(&request)?,
        report: report.map(|text| serde_json::from_str(&text)).transpose()?,
    })
}

/// A process holds the worker lease for the whole run. A new worker resumes the
/// unfinished job with its existing deadline and the completed content cache.
pub async fn worker(state: Arc<AppState>) {
    loop {
        if let Ok(_lease) = state.store.lock_qa_worker().await
            && let Err(error) = run_next(&state).await
        {
            if !matches!(error.downcast_ref::<StateError>(), Some(StateError::Busy)) {
                eprintln!("CutBot could not update its local QA queue");
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn claim(store: &Store) -> anyhow::Result<Option<Job>> {
    store.database.run(|connection| {
        let available: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM qa_jobs WHERE state IN ('queued','running'))", [], |row| row.get(0),
        )?;
        if !available { return Ok(None); }
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let job = tx.query_row(
            "SELECT id, project_id FROM qa_jobs
             WHERE state IN ('queued','running')
             ORDER BY CASE state WHEN 'running' THEN 0 ELSE 1 END, created_at_ms, rowid LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        ).optional()?;
        let result = if let Some((id, project_id)) = job {
            tx.execute(
                "UPDATE qa_jobs SET state = 'running', started_at_ms = coalesce(started_at_ms, ?2) WHERE id = ?1",
                params![id, now()],
            )?;
            Some(lookup(&tx, Uuid::parse_str(&project_id)?, Uuid::parse_str(&id)?)?)
        } else { None };
        tx.commit()?;
        Ok(result)
    }).await
}

async fn run_next(state: &AppState) -> anyhow::Result<()> {
    let Some(job) = claim(&state.store).await? else {
        return Ok(());
    };
    if job.cancel_requested {
        return finish(&state.store, job.id, "cancelled", None, None).await;
    }
    let deadline = job
        .started_at_ms
        .unwrap_or_else(now)
        .saturating_add(1_000 * job.request.timeout_seconds as i64);
    let remaining = Duration::from_millis(deadline.saturating_sub(now()).max(0) as u64);
    if remaining.is_zero() {
        return finish(&state.store, job.id, "timed_out", None, Some("qa_timeout")).await;
    }
    let target = ProjectTarget {
        project_id: job.project_id,
        expected_revision: job.request.expected_revision,
    };
    let work = qa::inspect(state, target, job.request.subtitle_id);
    tokio::select! {
        result = tokio::time::timeout(remaining, work) => match result {
            Ok(Ok(report)) => finish(&state.store, job.id, "succeeded", Some(serde_json::to_string(&report)?), None).await,
            Ok(Err(error)) => {
                let state_error = error.downcast_ref::<StateError>();
                if matches!(state_error, Some(StateError::Busy)) {
                    return Err(error);
                }
                let code = state_error.map(StateError::code).unwrap_or("qa_failed");
                finish(&state.store, job.id, "failed", None, Some(code)).await
            }
            Err(_) => finish(&state.store, job.id, "timed_out", None, Some("qa_timeout")).await,
        },
        cancelled = cancellation(&state.store, job.id) => {
            cancelled?;
            finish(&state.store, job.id, "cancelled", None, None).await
        }
    }
}

async fn cancellation(store: &Store, id: Uuid) -> anyhow::Result<()> {
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        let requested: bool = store
            .database
            .run(move |db| {
                Ok(db.query_row(
                    "SELECT cancel_requested FROM qa_jobs WHERE id = ?1",
                    [id.to_string()],
                    |row| row.get(0),
                )?)
            })
            .await?;
        if requested {
            return Ok(());
        }
    }
}

async fn finish(
    store: &Store,
    id: Uuid,
    state: &'static str,
    report: Option<String>,
    error: Option<&'static str>,
) -> anyhow::Result<()> {
    store
        .database
        .run(move |connection| {
            connection.execute(
                "UPDATE qa_jobs SET
                 state = CASE WHEN cancel_requested THEN 'cancelled' ELSE ?2 END,
                 report = CASE WHEN cancel_requested THEN null ELSE ?3 END,
                 error = CASE WHEN cancel_requested THEN null ELSE ?4 END,
                 finished_at_ms = ?5
             WHERE id = ?1 AND state = 'running'",
                params![id.to_string(), state, report, error, now()],
            )?;
            Ok(())
        })
        .await
}

fn now() -> i64 {
    Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domain::{Actor, DemoRequest, ProjectStatus},
        time::TICKS_PER_SECOND,
    };

    #[tokio::test]
    async fn unfinished_job_keeps_its_deadline_and_can_be_cancelled_after_reopening() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let mut project = store
            .create_project(&DemoRequest::default(), TICKS_PER_SECOND)
            .await
            .unwrap();
        project.status = ProjectStatus::Ready;
        let (project, _) = store
            .record(
                project,
                Actor::System,
                "test",
                "ready",
                serde_json::json!({}),
            )
            .await
            .unwrap();
        let request = || Request {
            expected_revision: project.revision,
            subtitle_id: None,
            timeout_seconds: 10,
        };
        let accepted = enqueue(&store, project.id, request()).await.unwrap();
        let guard = store.lock_qa_worker().await.unwrap();
        let started = claim(&store).await.unwrap().unwrap();
        assert_eq!(started.id, accepted.id);
        assert!(started.started_at_ms.is_some());
        assert!(store.lock_qa_worker().await.is_err());
        drop(guard);

        let reopened = Store::new(directory.path().to_path_buf());
        reopened.init().await.unwrap();
        let _guard = reopened.lock_qa_worker().await.unwrap();
        let restarted = claim(&reopened).await.unwrap().unwrap();
        assert_eq!(restarted.id, started.id);
        assert_eq!(restarted.started_at_ms, started.started_at_ms);
        assert!(
            cancel(&reopened, project.id, restarted.id)
                .await
                .unwrap()
                .cancel_requested
        );
        finish(
            &reopened,
            restarted.id,
            "succeeded",
            Some("{}".into()),
            None,
        )
        .await
        .unwrap();
        let cancelled = get(&reopened, project.id, started.id).await.unwrap();
        assert_eq!(cancelled.state, "cancelled");
        assert!(cancelled.report.is_none());

        let queued = enqueue(&reopened, project.id, request()).await.unwrap();
        assert_eq!(
            cancel(&reopened, project.id, queued.id)
                .await
                .unwrap()
                .state,
            "cancelled"
        );
        assert!(claim(&reopened).await.unwrap().is_none());
    }
}
