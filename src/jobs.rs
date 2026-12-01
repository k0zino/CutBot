use std::{sync::Arc, time::Duration};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    app::AppState,
    domain::{Actor, DemoRequest, ProjectTarget, StateError},
    project_compile, project_render, qa,
    store::Store,
};

const POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const DEFAULT_TIMEOUT: u64 = 120;
const DEFAULT_RENDER_TIMEOUT: u64 = 900;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Qa,
    TimelineRender,
    EffectSync,
    ProjectCompile,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Qa => "qa",
            Self::TimelineRender => "timeline_render",
            Self::EffectSync => "effect_sync",
            Self::ProjectCompile => "project_compile",
        }
    }

    fn not_found(self, id: Uuid) -> StateError {
        match self {
            Self::Qa => StateError::QaJobNotFound(id),
            Self::TimelineRender | Self::EffectSync | Self::ProjectCompile => {
                StateError::RenderJobNotFound(id)
            }
        }
    }

    fn timeout(self) -> &'static str {
        match self {
            Self::Qa => "qa_timeout",
            Self::TimelineRender | Self::EffectSync | Self::ProjectCompile => "render_timeout",
        }
    }
}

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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderRequest {
    expected_revision: u64,
    #[serde(default = "default_render_timeout")]
    timeout_seconds: u64,
}

fn default_render_timeout() -> u64 {
    DEFAULT_RENDER_TIMEOUT
}

#[derive(Serialize)]
pub struct Job {
    id: Uuid,
    project_id: Uuid,
    kind: Kind,
    request: Request,
    state: String,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    cancel_requested: bool,
    publishing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effectcraft_revision: Option<String>,
    report: Option<Value>,
    error: Option<String>,
}

pub async fn enqueue(store: &Store, project_id: Uuid, request: Request) -> anyhow::Result<Job> {
    anyhow::ensure!(
        request.expected_revision > 0 && (1..=900).contains(&request.timeout_seconds),
        StateError::InvalidQaRequest
    );
    enqueue_job(store, project_id, Kind::Qa, request).await
}

pub async fn enqueue_render(
    store: &Store,
    project_id: Uuid,
    kind: Kind,
    request: RenderRequest,
) -> anyhow::Result<Job> {
    anyhow::ensure!(
        request.expected_revision > 0 && (1..=7_200).contains(&request.timeout_seconds),
        StateError::InvalidRenderRequest
    );
    let request = Request {
        expected_revision: request.expected_revision,
        subtitle_id: None,
        timeout_seconds: request.timeout_seconds,
    };
    enqueue_job(store, project_id, kind, request).await
}

pub async fn enqueue_compile(state: &AppState, request: DemoRequest) -> anyhow::Result<Job> {
    let _guard = state.store.lock_writes().await?;
    let project = project_compile::reserve(state, &request).await?;
    let payload = Request {
        expected_revision: project.revision,
        subtitle_id: None,
        timeout_seconds: DEFAULT_RENDER_TIMEOUT,
    };
    insert_job(
        &state.store,
        project.id,
        project.id,
        Kind::ProjectCompile,
        payload,
        (None, None),
    )
    .await
}

async fn enqueue_job(
    store: &Store,
    project_id: Uuid,
    kind: Kind,
    request: Request,
) -> anyhow::Result<Job> {
    let _guard = store.lock_reads().await?;
    let target = ProjectTarget {
        project_id,
        expected_revision: request.expected_revision,
    };
    let project = store.ready_project_at(target).await?;
    let native = if kind != Kind::Qa {
        Some(project_render::native_revision(&project, "filmcraft").await?)
    } else {
        None
    };
    let effectcraft = if kind == Kind::EffectSync {
        Some(project_render::native_revision(&project, "effectcraft").await?)
    } else {
        None
    };
    insert_job(
        store,
        Uuid::new_v4(),
        project_id,
        kind,
        request,
        (native, effectcraft),
    )
    .await
}

async fn insert_job(
    store: &Store,
    id: Uuid,
    project_id: Uuid,
    kind: Kind,
    request: Request,
    (native, effectcraft): (Option<String>, Option<String>),
) -> anyhow::Result<Job> {
    let payload = serde_json::to_string(&request)?;
    store.database.run(move |db| {
        db.execute(
            "INSERT INTO project_jobs (id, project_id, request, state, created_at_ms, kind, native_revision, effectcraft_revision)
             VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?6, ?7)",
            params![id.to_string(), project_id.to_string(), payload, now(), kind.as_str(), native, effectcraft],
        )?;
        lookup(db, project_id, id, kind)
    }).await
}

pub async fn get(store: &Store, project_id: Uuid, id: Uuid, kind: Kind) -> anyhow::Result<Job> {
    store
        .database
        .run(move |db| lookup(db, project_id, id, kind))
        .await
}

pub async fn latest(store: &Store, project_id: Uuid, kind: Kind) -> anyhow::Result<Option<Job>> {
    store.database.run(move |db| {
        let id: Option<String> = db.query_row(
            "SELECT id FROM project_jobs WHERE project_id = ?1 AND kind = ?2 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
            [project_id.to_string(), kind.as_str().into()], |row| row.get(0),
        ).optional()?;
        id.map(|id| lookup(db, project_id, Uuid::parse_str(&id)?, kind)).transpose()
    }).await
}

pub async fn latest_compile(store: &Store) -> anyhow::Result<Option<Job>> {
    store.database.run(|db| {
        let id: Option<String> = db.query_row(
            "SELECT id FROM project_jobs WHERE kind = 'project_compile' ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
            [], |row| row.get(0),
        ).optional()?;
        id.map(|id| {
            let id = Uuid::parse_str(&id)?;
            lookup(db, id, id, Kind::ProjectCompile)
        }).transpose()
    }).await
}

pub async fn cancel(store: &Store, project_id: Uuid, id: Uuid, kind: Kind) -> anyhow::Result<Job> {
    let job = store
        .database
        .run(move |db| {
            db.execute(
                "UPDATE project_jobs SET cancel_requested = 1,
                 finished_at_ms = CASE WHEN state = 'queued' THEN ?3 ELSE finished_at_ms END,
                 state = CASE WHEN state = 'queued' THEN 'cancelled' ELSE state END
             WHERE id = ?1 AND project_id = ?2 AND kind = ?4 AND state IN ('queued', 'running') AND publishing = 0",
                params![id.to_string(), project_id.to_string(), now(), kind.as_str()],
            )?;
            lookup(db, project_id, id, kind)
        })
        .await?;
    if job.kind == Kind::ProjectCompile && job.state == "cancelled" {
        project_compile::clean_checkpoints(store, project_id).await;
    }
    Ok(job)
}

fn lookup(connection: &Connection, project_id: Uuid, id: Uuid, kind: Kind) -> anyhow::Result<Job> {
    let (request, state, created_at_ms, started_at_ms, finished_at_ms, cancel_requested, report, error, publishing, native_revision, effectcraft_revision) = connection.query_row(
        "SELECT request, state, created_at_ms, started_at_ms, finished_at_ms, cancel_requested, report, error, publishing, native_revision, effectcraft_revision
         FROM project_jobs WHERE id = ?1 AND project_id = ?2 AND kind = ?3",
        params![id.to_string(), project_id.to_string(), kind.as_str()],
        |row| Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?, row.get(3)?,
            row.get(4)?, row.get(5)?, row.get::<_, Option<String>>(6)?, row.get(7)?, row.get(8)?, row.get(9)?, row.get(10)?)),
    ).optional()?.ok_or_else(|| kind.not_found(id))?;
    Ok(Job {
        id,
        project_id,
        kind,
        state,
        created_at_ms,
        started_at_ms,
        finished_at_ms,
        cancel_requested,
        publishing,
        native_revision,
        effectcraft_revision,
        error,
        request: serde_json::from_str(&request)?,
        report: report.map(|text| serde_json::from_str(&text)).transpose()?,
    })
}

/// A process holds the worker lease for the whole run. A new worker resumes the
/// unfinished job with its existing deadline and the completed content cache.
pub async fn worker(state: Arc<AppState>) {
    loop {
        if let Ok(_lease) = state.store.lock_job_worker().await
            && let Err(error) = run_next(&state).await
        {
            if !matches!(
                error.downcast_ref::<StateError>(),
                Some(StateError::Busy | StateError::EngineBusy(_))
            ) {
                eprintln!("CutBot could not update its local project queue");
            }
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn claim(store: &Store) -> anyhow::Result<Option<Job>> {
    store.database.run(|connection| {
        let available: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_jobs WHERE state IN ('queued','running'))", [], |row| row.get(0),
        )?;
        if !available { return Ok(None); }
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let job = tx.query_row(
            "SELECT id, project_id, kind FROM project_jobs
             WHERE state IN ('queued','running')
             ORDER BY CASE state WHEN 'running' THEN 0 ELSE 1 END, created_at_ms, rowid LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
        ).optional()?;
        let result = if let Some((id, project_id, kind)) = job {
            let kind = match kind.as_str() {
                "qa" => Kind::Qa,
                "timeline_render" => Kind::TimelineRender,
                "effect_sync" => Kind::EffectSync,
                "project_compile" => Kind::ProjectCompile,
                _ => anyhow::bail!("unknown project job kind"),
            };
            tx.execute(
                "UPDATE project_jobs SET state = 'running', started_at_ms = coalesce(started_at_ms, ?2) WHERE id = ?1",
                params![id, now()],
            )?;
            Some(lookup(&tx, Uuid::parse_str(&project_id)?, Uuid::parse_str(&id)?, kind)?)
        } else { None };
        tx.commit()?;
        Ok(result)
    }).await
}

async fn run_next(state: &AppState) -> anyhow::Result<()> {
    let Some(job) = claim(&state.store).await? else {
        return Ok(());
    };
    if job.publishing {
        return publish(state, &job).await;
    }
    if job.cancel_requested {
        return finish_job(&state.store, &job, "cancelled", None, None).await;
    }
    let remaining = Duration::from_millis(job.deadline().saturating_sub(now()).max(0) as u64);
    if remaining.is_zero() {
        return finish_job(
            &state.store,
            &job,
            "timed_out",
            None,
            Some(job.kind.timeout()),
        )
        .await;
    }
    let target = ProjectTarget {
        project_id: job.project_id,
        expected_revision: job.request.expected_revision,
    };
    let work = async {
        match job.kind {
            Kind::Qa => Ok(Some(serde_json::to_string(
                &qa::inspect(state, target, job.request.subtitle_id).await?,
            )?)),
            Kind::TimelineRender | Kind::EffectSync => {
                let _guard = state.store.lock_reads().await?;
                let project = state.store.ready_project_at(target).await?;
                project_render::prepare(state, &project, job.id, job.render_inputs()?).await?;
                Ok::<_, anyhow::Error>(None)
            }
            Kind::ProjectCompile => {
                project_compile::prepare(state, job.project_id).await?;
                Ok(None)
            }
        }
    };
    tokio::select! {
        result = tokio::time::timeout(remaining, work) => match result {
            Ok(Ok(Some(report))) => finish_job(&state.store, &job, "succeeded", Some(report), None).await,
            Ok(Ok(None)) => publish(state, &job).await,
            Ok(Err(error)) => fail_job(&state.store, &job, error).await,
            Err(_) => finish_job(&state.store, &job, "timed_out", None, Some(job.kind.timeout())).await,
        },
        cancelled = cancellation(&state.store, job.id) => {
            cancelled?;
            finish_job(&state.store, &job, "cancelled", None, None).await
        }
    }
}

impl Job {
    fn render_inputs(&self) -> anyhow::Result<project_render::Inputs<'_>> {
        let filmcraft = self
            .native_revision
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("render job has no native revision"))?;
        let effectcraft = self.effectcraft_revision.as_deref();
        anyhow::ensure!(
            self.kind != Kind::EffectSync || effectcraft.is_some(),
            "sync job has no EffectCraft revision"
        );
        Ok(project_render::Inputs {
            filmcraft,
            effectcraft,
        })
    }

    fn deadline(&self) -> i64 {
        self.started_at_ms
            .unwrap_or_else(now)
            .saturating_add(1_000 * self.request.timeout_seconds as i64)
    }
}

async fn publish(state: &AppState, job: &Job) -> anyhow::Result<()> {
    let store = &state.store;
    let guard = store.lock_writes().await?;
    if job.kind == Kind::ProjectCompile {
        return publish_compile(store, job, guard).await;
    }
    if let Some(receipt) = project_render::existing_receipt(store, job.project_id, job.id).await? {
        drop(guard);
        return finish_job(
            store,
            job,
            "succeeded",
            Some(serde_json::to_string(&receipt)?),
            None,
        )
        .await;
    }
    let target = ProjectTarget {
        project_id: job.project_id,
        expected_revision: job.request.expected_revision,
    };
    let prepared = match project_render::publication(
        store,
        target,
        job.id,
        job.render_inputs()?,
        Actor::Human,
    )
    .await
    {
        Ok(prepared) => prepared,
        Err(error) => {
            drop(guard);
            return fail_job(store, job, error).await;
        }
    };
    if !job.publishing && !begin_publication(store, job.id, job.deadline()).await? {
        drop(guard);
        return finish_job(store, job, "timed_out", None, Some(job.kind.timeout())).await;
    }

    if let Err(error) = store
        .commit_render_outputs(
            &prepared.manifest,
            &prepared.operation,
            job.id,
            prepared.outputs,
        )
        .await
    {
        if store.publication_pending().await? {
            return Err(error);
        }
        drop(guard);
        return fail_job(store, job, error).await;
    }
    drop(guard);
    let receipt = serde_json::to_string(&project_render::receipt(&prepared.operation))?;
    finish_job(store, job, "succeeded", Some(receipt), None).await
}

async fn publish_compile(
    store: &Store,
    job: &Job,
    guard: crate::store::FileLock,
) -> anyhow::Result<()> {
    let receipt = if let Some(receipt) =
        project_compile::existing_receipt(store, job.project_id).await?
    {
        receipt
    } else {
        let (project, operation) = match project_compile::publication(store, job.project_id).await {
            Ok(result) => result,
            Err(error) => {
                drop(guard);
                return fail_job(store, job, error).await;
            }
        };
        if !job.publishing && !begin_publication(store, job.id, job.deadline()).await? {
            drop(guard);
            return finish_job(store, job, "timed_out", None, Some(job.kind.timeout())).await;
        }
        if let Err(error) = store.commit_compiled_project(&project, &operation).await {
            if store.publication_pending().await? {
                return Err(error);
            }
            drop(guard);
            return fail_job(store, job, error).await;
        }
        project_compile::receipt(&operation)
    };
    drop(guard);
    finish_job(
        store,
        job,
        "succeeded",
        Some(serde_json::to_string(&receipt)?),
        None,
    )
    .await
}

async fn begin_publication(store: &Store, id: Uuid, deadline: i64) -> anyhow::Result<bool> {
    store.database.run(move |db| {
        let count = db.execute(
            "UPDATE project_jobs SET publishing = 1
             WHERE id = ?1 AND kind IN ('timeline_render', 'effect_sync', 'project_compile') AND state = 'running' AND cancel_requested = 0 AND ?2 > ?3",
            params![id.to_string(), deadline, now()],
        )?;
        Ok(count == 1)
    }).await
}

async fn fail_job(store: &Store, job: &Job, error: anyhow::Error) -> anyhow::Result<()> {
    let state_error = error.downcast_ref::<StateError>();
    if matches!(
        state_error,
        Some(StateError::Busy | StateError::EngineBusy(_))
    ) {
        return Err(error);
    }
    if let Some(engine @ StateError::EngineTimeout(_)) = state_error {
        return finish_job(store, job, "timed_out", None, Some(engine.code())).await;
    }
    let default = match job.kind {
        Kind::Qa => "qa_failed",
        Kind::ProjectCompile => "compile_failed",
        _ => "render_failed",
    };
    let code = state_error.map(StateError::code).unwrap_or(default);
    finish_job(store, job, "failed", None, Some(code)).await
}

async fn finish_job(
    store: &Store,
    job: &Job,
    state: &'static str,
    report: Option<String>,
    error: Option<&'static str>,
) -> anyhow::Result<()> {
    finish(store, job.id, state, report, error).await?;
    match job.kind {
        Kind::Qa => (),
        Kind::ProjectCompile => project_compile::clean_checkpoints(store, job.project_id).await,
        Kind::TimelineRender | Kind::EffectSync => {
            let _ = tokio::fs::remove_dir_all(store.render_job_dir(job.project_id, job.id)).await;
        }
    }
    Ok(())
}

async fn cancellation(store: &Store, id: Uuid) -> anyhow::Result<()> {
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        let requested: bool = store
            .database
            .run(move |db| {
                Ok(db.query_row(
                    "SELECT cancel_requested FROM project_jobs WHERE id = ?1",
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
                "UPDATE project_jobs SET
                 state = CASE WHEN cancel_requested THEN 'cancelled' ELSE ?2 END,
                 report = CASE WHEN cancel_requested THEN null ELSE ?3 END,
                 error = CASE WHEN cancel_requested THEN null ELSE ?4 END,
                 finished_at_ms = ?5, publishing = 0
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
        domain::{Actor, Artifact, DemoRequest, ProjectStatus},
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
        let guard = store.lock_job_worker().await.unwrap();
        let started = claim(&store).await.unwrap().unwrap();
        assert_eq!(started.id, accepted.id);
        assert!(started.started_at_ms.is_some());
        assert!(store.lock_job_worker().await.is_err());
        drop(guard);

        let reopened = Store::new(directory.path().to_path_buf());
        reopened.init().await.unwrap();
        let _guard = reopened.lock_job_worker().await.unwrap();
        let restarted = claim(&reopened).await.unwrap().unwrap();
        assert_eq!(restarted.id, started.id);
        assert_eq!(restarted.started_at_ms, started.started_at_ms);
        assert!(
            cancel(&reopened, project.id, restarted.id, Kind::Qa)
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
        let cancelled = get(&reopened, project.id, started.id, Kind::Qa)
            .await
            .unwrap();
        assert_eq!(cancelled.state, "cancelled");
        assert!(cancelled.report.is_none());

        let queued = enqueue(&reopened, project.id, request()).await.unwrap();
        assert_eq!(
            cancel(&reopened, project.id, queued.id, Kind::Qa)
                .await
                .unwrap()
                .state,
            "cancelled"
        );
        assert!(claim(&reopened).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn cancellation_and_deadlines_stop_at_the_render_publication_boundary() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let mut project = store
            .create_project(&DemoRequest::default(), TICKS_PER_SECOND)
            .await
            .unwrap();
        project.status = ProjectStatus::Ready;
        let path = store.project_dir(project.id).join("timeline.fcproj");
        tokio::fs::write(&path, b"saved timeline").await.unwrap();
        project.native.filmcraft = Some(Artifact {
            role: "filmcraft".into(),
            provider: "filmcraft".into(),
            path,
            metadata: Default::default(),
        });
        store.save_project(&project).await.unwrap();
        let request = || RenderRequest {
            expected_revision: project.revision,
            timeout_seconds: 30,
        };
        let cancelled = enqueue_render(&store, project.id, Kind::TimelineRender, request())
            .await
            .unwrap();
        let _worker = store.lock_job_worker().await.unwrap();
        let claimed = claim(&store).await.unwrap().unwrap();
        assert_eq!(claimed.id, cancelled.id);
        assert!(
            cancel(&store, project.id, claimed.id, Kind::TimelineRender)
                .await
                .unwrap()
                .cancel_requested
        );
        assert!(
            !begin_publication(&store, claimed.id, claimed.deadline())
                .await
                .unwrap()
        );
        finish_job(&store, &claimed, "timed_out", None, Some("render_timeout"))
            .await
            .unwrap();
        assert_eq!(
            get(&store, project.id, claimed.id, Kind::TimelineRender)
                .await
                .unwrap()
                .state,
            "cancelled"
        );

        let ready = enqueue_render(&store, project.id, Kind::TimelineRender, request())
            .await
            .unwrap();
        assert_eq!(claim(&store).await.unwrap().unwrap().id, ready.id);
        assert!(
            !begin_publication(&store, ready.id, now() - 1)
                .await
                .unwrap()
        );
        assert!(
            begin_publication(&store, ready.id, now() + 30_000)
                .await
                .unwrap()
        );
        let rendering = cancel(&store, project.id, ready.id, Kind::TimelineRender)
            .await
            .unwrap();
        assert!(rendering.publishing);
        assert!(!rendering.cancel_requested);
        assert!(get(&store, project.id, ready.id, Kind::Qa).await.is_err());
    }
}
