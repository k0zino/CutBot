//! Resolve and commit a confirmed batch. The native CLI only ever writes staged files.

use std::{path::{Path, PathBuf}, time::Duration};

use async_trait::async_trait;
use cutbot_harness::edit_ops::{EditBatch, SCHEMA_VERSION, VerifiedOp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{fs, time::timeout};
use uuid::Uuid;

use crate::{
    adapters::filmcraft_edit::FilmCraft,
    config::Config,
    domain::{Actor, Artifact, ProjectManifest, ProjectStatus, ProjectTarget, StateError},
    store::Store,
    time::{RationalRate, TICKS_PER_SECOND},
};

pub const BATCH_KIND: &str = "timeline.edit_batch";
static FILMCRAFT: FilmCraft = FilmCraft;

#[derive(Debug, thiserror::Error)]
pub enum EditError {
    #[error("{0}")]
    Invalid(String),
    #[error("save and close the native project before confirming EditOp execution")]
    ConfirmNativeClosed,
    #[error("no EditOp adapter for this project's timeline")]
    NoAdapter,
    #[error("the native timeline changed: {0}. Inspect the saved project and prepare a new batch")]
    NativeChanged(&'static str),
    #[error("this idempotency_key was already used for a different batch on this project")]
    KeyConflict,
    #[error("the editor did not finish preparing the verified edit in time")]
    Timeout,
}

#[derive(Serialize)]
pub struct EditContext {
    schema_version: u32,
    project_id: Uuid,
    revision: u64,
    adapter: &'static str,
    supported_ops: &'static [&'static str],
    ticks_per_second: i64,
    #[serde(flatten)]
    timeline: Timeline,
}

#[derive(Serialize)]
pub struct Timeline {
    pub sequence_id: String,
    pub frame_rate: RationalRate,
    pub duration_ticks: i64,
    pub clips: Vec<Clip>,
}

#[derive(Serialize)]
pub struct Clip {
    pub clip_id: String,
    pub track_id: String,
    pub track_name: String,
    pub track_locked: bool,
    pub name: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Receipt {
    schema_version: u32,
    project_id: Uuid,
    previous_revision: u64,
    revision: u64,
    adapter: String,
    sequence_id: String,
    idempotency_key: Uuid,
    actor: Actor,
    duration_ticks: i64,
    media_refreshed: bool,
    #[serde(default)]
    warnings: Vec<String>,
    results: Vec<VerifiedOp>,
    replayed: bool,
}

pub struct StageInput<'a> {
    pub original: &'a Path,
    pub original_bytes: &'a [u8],
    pub scratch: &'a Path,
    pub batch: &'a EditBatch,
    pub actor: Actor,
}

pub struct StagedEdit {
    pub native: tempfile::TempPath,
    pub media: Option<[PathBuf; 2]>, // preview PNG and final MP4, both already checked
    pub duration_ticks: i64,
    pub results: Vec<VerifiedOp>,
    pub warnings: Vec<String>,
}

#[async_trait]
pub trait Adapter: Sync {
    fn id(&self) -> &'static str;
    fn supported_ops(&self) -> &'static [&'static str];
    async fn inspect(&self, config: &Config, path: &Path) -> anyhow::Result<Timeline>;
    async fn stage(&self, config: &Config, input: StageInput<'_>) -> anyhow::Result<StagedEdit>;
}

fn adapter(project: &ProjectManifest) -> Result<(&'static dyn Adapter, &Artifact), EditError> {
    // Resolve using the registered timeline, never a command, editor or path supplied by a batch.
    match project.native.filmcraft.as_ref() {
        Some(native) if native.provider == FILMCRAFT.id() => Ok((&FILMCRAFT, native)),
        _ => Err(EditError::NoAdapter),
    }
}

pub async fn context(config: &Config, store: &Store, project_id: Uuid) -> anyhow::Result<EditContext> {
    let _guard = store.lock_reads().await?;
    let project = store.project(project_id).await?;
    if project.status != ProjectStatus::Ready { return Err(StateError::ProjectNotReady(project_id).into()); }
    let (adapter, native) = adapter(&project)?;
    let timeline = timeout(Duration::from_secs(15), adapter.inspect(config, &native.path))
        .await.map_err(|_| EditError::Timeout)??;
    Ok(EditContext {
        schema_version: SCHEMA_VERSION, project_id, revision: project.revision,
        adapter: adapter.id(), supported_ops: adapter.supported_ops(), ticks_per_second: TICKS_PER_SECOND, timeline,
    })
}

pub async fn apply(
    config: &Config, store: &Store, batch: EditBatch, actor: Actor, confirmed_closed: bool,
) -> anyhow::Result<Receipt> {
    batch.validate().map_err(|error| EditError::Invalid(error.to_string()))?;
    if !confirmed_closed { return Err(EditError::ConfirmNativeClosed.into()); }
    let _guard = store.lock_writes().await?;
    let project = store.project(batch.project_id).await?;
    let batch_json = serde_json::to_value(&batch)?;
    // A successful retry uses its original precondition, which is now stale by definition.
    // Check the committed receipt before checking the expected revision.
    for op in store.operations(project.id).await?.into_iter().rev() {
        if op.revision > project.revision || op.kind != BATCH_KIND { continue; }
        let key = op.payload["batch"]["idempotency_key"].as_str().and_then(|key| Uuid::parse_str(key).ok());
        if key != Some(batch.idempotency_key) { continue; }
        if op.payload["batch"] != batch_json || op.actor != actor { return Err(EditError::KeyConflict.into()); }
        let mut receipt: Receipt = serde_json::from_value(op.payload["receipt"].clone())?;
        receipt.replayed = true;
        return Ok(receipt);
    }
    let target = ProjectTarget { project_id: batch.project_id, expected_revision: batch.expected_revision };
    let mut project = store.ready_project_at(target).await?;
    let revision = project.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("project revision exhausted"))?;
    anyhow::ensure!(project.ticks_per_second == TICKS_PER_SECOND, "project uses an unsupported tick rate");
    let (adapter, artifact) = adapter(&project)?;
    let dir = fs::canonicalize(store.project_dir(project.id)).await?;
    let original = managed_file(&dir, &artifact.path).await?;
    let original_bytes = fs::read(&original).await?;
    let scratch = tempfile::Builder::new().prefix(".edit-").tempdir_in(&dir)?;
    let input = StageInput { original: &original, original_bytes: &original_bytes, scratch: scratch.path(), batch: &batch, actor };
    let staged = timeout(Duration::from_secs(180), adapter.stage(config, input)).await.map_err(|_| EditError::Timeout)??;
    let media_refreshed = staged.media.is_some();
    let mut replacements = vec![(staged.native.to_path_buf(), original.clone())];
    if let Some([preview, export]) = staged.media {
        for (staged, role) in [(preview, "preview_image"), (export, "preview_video")] {
            let media = project.artifact(role).ok_or_else(|| anyhow::anyhow!("missing registered artifact {role}"))?;
            replacements.push((staged, managed_file(&dir, &media.path).await?));
        }
        project.duration_ticks = staged.duration_ticks;
    } else if project.duration_ticks != staged.duration_ticks {
        return Err(EditError::NativeChanged("saved sequence duration differs from the registered export; refresh the export first").into());
    }
    // A competing native save invalidates the result. This is not a desktop lease;
    // the original must stay closed for the entire request.
    if fs::read(&original).await? != original_bytes {
        return Err(EditError::NativeChanged("project was saved during preparation").into());
    }
    let receipt = Receipt {
        schema_version: SCHEMA_VERSION, project_id: project.id, previous_revision: project.revision, revision,
        adapter: adapter.id().into(), sequence_id: batch.sequence_id, idempotency_key: batch.idempotency_key,
        actor, duration_ticks: staged.duration_ticks, media_refreshed, results: staged.results, warnings: staged.warnings, replayed: false,
    };
    store.record_with_replacements(project, actor, BATCH_KIND,
        format!("已执行并读回验收 {} 条剪辑操作", receipt.results.len()),
        json!({"batch":batch_json,"receipt":receipt}), &replacements).await?;
    Ok(receipt)
}

pub(crate) async fn managed_file(directory: &Path, path: &Path) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(fs::symlink_metadata(path).await?.is_file(), "EditOps require a regular managed project file");
    let path = fs::canonicalize(path).await?;
    anyhow::ensure!(path.parent() == Some(directory), "EditOps only replace files in the CutBot project directory");
    Ok(path)
}
