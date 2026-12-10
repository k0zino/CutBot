//! One automatic cut or repair per project. Plan and Build are separate checkpoints;
//! a retry can read a saved plan but can never call the model again.
use super::*;
use std::sync::Arc;
use tokio::sync::Semaphore;

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Analyzing,
    Planning,
    Building,
    Verifying,
    Verified,
    Reviewed,
    Stopped,
    Failed,
}

impl Phase {
    fn active(self) -> bool {
        matches!(self, Self::Analyzing | Self::Planning | Self::Building | Self::Verifying)
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
pub struct Task {
    pub(super) run_id: Uuid,
    pub(super) project_id: Uuid,
    pub(super) expected_revision: u64,
    review: bool,
    phase: Phase,
    has_plan: bool,
    retryable: bool,
    error: Option<String>,
    result_project: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Cut { expected_revision: u64, fields: BTreeMap<String, String> },
    Review { input: review::Start },
    Retry { run_id: Uuid },
}

impl Task {
    pub(super) fn check_origin(&self, id: Uuid, revision: u64) -> anyhow::Result<()> {
        if self.project_id != id || self.expected_revision != revision {
            return Err(RoughCutError::Input("任务与所选工程版本不一致").into());
        }
        Ok(())
    }

    fn path(state: &AppState, id: Uuid) -> PathBuf {
        root(state).join("tasks").join(format!("{id}.json"))
    }

    async fn save(&self, state: &AppState) -> anyhow::Result<()> {
        atomic_json(&Self::path(state, self.project_id), self).await
    }

    pub(super) async fn advance(&mut self, state: &AppState, phase: Phase) -> anyhow::Result<()> {
        self.phase = phase;
        self.save(state).await
    }

    fn verified(&mut self, project: Uuid) {
        self.result_project = Some(project);
        self.phase = Phase::Verified;
        self.has_plan = true;
        self.error = None;
        self.retryable = false;
    }

    fn reviewed(&mut self) {
        self.phase = Phase::Reviewed;
        self.has_plan = true;
        self.error = None;
        self.retryable = false;
    }

    async fn reconcile(&mut self, state: &AppState) {
        match get(state, self.run_id).await {
            Ok(Run::Verified { project }) => self.verified(project.id),
            Ok(Run::Reviewed { .. }) => self.reviewed(),
            Ok(Run::PendingConfirmation { .. }) => {
                let recovered_plan = !self.has_plan;
                self.has_plan = true;
                if self.phase.active() || recovered_plan {
                    self.error = Some("自动任务已中断".into());
                    self.phase = Phase::Failed;
                    self.retryable = true;
                }
                if self.retryable {
                    if let Err(error) = state.store.project_at(crate::domain::ProjectTarget {
                        project_id: self.project_id, expected_revision: self.expected_revision,
                    }).await {
                        self.failed(&error);
                    }
                }
            }
            Err(error) if self.phase.active()
                && matches!(error.downcast_ref::<RoughCutError>(), Some(RoughCutError::Missing)) => {
                self.error = Some("自动任务已中断".into());
                self.phase = Phase::Failed;
                self.retryable = false;
            }
            Err(error) if self.phase.active() || self.retryable => self.failed(&error),
            _ if self.phase.active() => {
                self.error = Some("自动任务已中断".into());
                self.phase = Phase::Failed;
            }
            _ => {}
        }
    }
}

pub async fn status(state: &AppState, project_id: Uuid) -> anyhow::Result<Option<Task>> {
    let path = Task::path(state, project_id);
    let stored: Option<Task> = crate::store::read_json_or_default(&path).await?;
    let Some(task) = stored else { return Ok(None); };
    if matches!(task.phase, Phase::Verified | Phase::Reviewed) {
        return Ok(Some(task));
    }
    let _guard = match state.store.lock_cut_task(project_id).await {
        Ok(guard) => guard,
        Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::Busy)) => return Ok(Some(task)),
        Err(error) => return Err(error),
    };
    let _read = match state.store.lock_reads().await {
        Ok(guard) => guard,
        Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::Busy)) => return Ok(Some(task)),
        Err(error) => return Err(error),
    };
    // Another window may have finished between our first read and the lock.
    let mut current: Task = serde_json::from_slice(&fs::read(&path).await?)?;
    let original = current.clone();
    current.reconcile(state).await;
    if current != original { current.save(state).await?; }
    Ok(Some(current))
}

pub async fn launch(
    state: Arc<AppState>, writes: Arc<Semaphore>, project_id: Uuid, request: Request,
) -> anyhow::Result<Task> {
    let _read = state.store.lock_reads().await?;
    let project = state.store.project(project_id).await?;
    let guard = state.store.lock_cut_task(project_id).await?;
    let mut task = match &request {
        Request::Retry { run_id } => {
            let saved: Option<Task> = crate::store::read_json_or_default(&Task::path(&state, project_id)).await?;
            let mut task = saved.filter(|task| task.run_id == *run_id).ok_or(RoughCutError::Missing)?;
            task.reconcile(&state).await;
            if task.result_project.is_some() { return Ok(task); }
            check_revision(project_id, task.expected_revision, project.revision)?;
            if !task.retryable { return Err(RoughCutError::Input("此任务没有可重试的剪辑方案").into()); }
            task.retryable = false;
            task.error = None;
            task.phase = Phase::Building;
            task
        }
        start => {
            let (expected_revision, review) = match start {
                Request::Cut { expected_revision, .. } => (*expected_revision, false),
                Request::Review { input } => (input.expected_revision, true),
                Request::Retry { .. } => unreachable!(),
            };
            check_revision(project_id, expected_revision, project.revision)?;
            Task { project_id, expected_revision, run_id: Uuid::new_v4(), review, phase: Phase::Analyzing,
                has_plan: false, retryable: false, error: None, result_project: None }
        }
    };
    task.save(&state).await?;
    let accepted = task.clone();
    drop(_read);
    tokio::spawn(async move {
        let _guard = guard;
        if let Err(error) = execute(&state, writes, &mut task, request).await {
            task.failed(&error);
        }
        if task.save(&state).await.is_err() {
            eprintln!("could not save the final state of rough cut {}", task.run_id);
        }
    });
    Ok(accepted)
}

async fn execute(
    state: &AppState, writes: Arc<Semaphore>, task: &mut Task, request: Request,
) -> anyhow::Result<()> {
    let run = match request {
        Request::Cut { fields, .. } => plan_task(state, fields, task).await?,
        Request::Review { input } => {
            if !input.has_provider() { return Err(RoughCutError::Capability.into()); }
            review::prepare(state, task.project_id, input, Some(task), false).await?
        }
        Request::Retry { .. } => get(state, task.run_id).await?,
    };
    let revision = match run {
        Run::PendingConfirmation { plan } => plan.evidence.expected_revision,
        Run::Reviewed { .. } => {
            task.reviewed();
            return Ok(());
        }
        Run::Verified { project } => {
            task.verified(project.id);
            return Ok(());
        }
        Run::AwaitingProposal { .. } => return Err(RoughCutError::Capability.into()),
    };
    task.has_plan = true;
    task.advance(state, Phase::Building).await?;
    let _permit = writes.try_acquire_owned().map_err(|_| StateError::Busy)?;
    let request = BuildRequest { expected_revision: revision, execution_mode: ExecutionMode::Unattended,
        confirmed: false, delivery_key: None, auditioned: false, manual_key: None, confirm_native_closed: false };
    let project = build(state, task.run_id, request, Some(task)).await?;
    task.verified(project.id);
    Ok(())
}

impl Task {
    fn failed(&mut self, error: &anyhow::Error) {
        let rough = error.downcast_ref::<RoughCutError>();
        let state = error.downcast_ref::<StateError>();
        let stopped = matches!(rough, Some(RoughCutError::UnattendedBlocked(_)));
        self.phase = if stopped { Phase::Stopped } else { Phase::Failed };
        self.retryable = self.has_plan && !stopped
            && !matches!(state, Some(StateError::RevisionConflict { .. } | StateError::NativeConflict | StateError::ProjectNotFound(_)))
            && !matches!(rough, Some(RoughCutError::SourceChanged | RoughCutError::Missing | RoughCutError::InvalidPlan));
        self.error = Some(match (rough, state) {
            (Some(RoughCutError::Provider(_)), _) => "模型服务调用失败".into(),
            (Some(error), _) => error.to_string(),
            (_, Some(StateError::Busy)) => "另一个操作正在写入本机工程，请稍后重试".into(),
            (_, Some(StateError::RevisionConflict { .. })) => "工程版本已变化，请重新核对".into(),
            (_, Some(StateError::NativeConflict)) => "原生工程或成片已变化，请重新核对".into(),
            _ => "自动任务未完成".into(),
        });
    }
}
