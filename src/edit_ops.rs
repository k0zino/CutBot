use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::fs;
use uuid::Uuid;

use crate::{
    adapters::{filmcraft, native_mcp::Transport},
    app::AppState,
    domain::{Actor, MarkerRequest, Operation, ProjectTarget, StateError},
    native_state,
    store::Store,
};

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_OPERATIONS: usize = 32;
const BATCH_KIND: &str = "timeline.marker.batch";

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditOp {
    AddReviewMarker(MarkerRequest),
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EditBatch {
    pub schema_version: u32,
    pub expected_revision: u64,
    pub sequence_id: u64,
    pub idempotency_key: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_native_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Transport::is_cli")]
    pub transport: Transport,
    pub operations: Vec<EditOp>,
}

#[derive(Deserialize, Serialize)]
struct RecordedBatch {
    request: EditBatch,
    results: Vec<Value>,
    #[serde(default)]
    native_revision: Option<String>,
}

#[derive(Serialize)]
pub struct EditBatchReceipt {
    schema_version: u32,
    operation_id: Uuid,
    project_id: Uuid,
    base_revision: u64,
    revision: u64,
    sequence_id: u64,
    idempotency_key: Uuid,
    actor: Actor,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_revision: Option<String>,
    results: Vec<Value>,
}

impl EditBatch {
    fn validate(&self) -> anyhow::Result<()> {
        use StateError::InvalidEditBatch;
        anyhow::ensure!(
            self.schema_version == SCHEMA_VERSION,
            InvalidEditBatch("schema_version must be 1")
        );
        anyhow::ensure!(
            self.expected_revision > 0 && self.sequence_id > 0,
            InvalidEditBatch("expected_revision and sequence_id must be positive")
        );
        anyhow::ensure!(
            (1..=MAX_OPERATIONS).contains(&self.operations.len()),
            InvalidEditBatch("operations must contain 1 to 32 entries")
        );
        anyhow::ensure!(
            self.expected_native_revision
                .as_deref()
                .is_none_or(native_state::valid_digest),
            InvalidEditBatch("expected_native_revision must be a lowercase SHA-256 digest")
        );
        Ok(())
    }
}

impl EditBatchReceipt {
    fn from_operation(operation: Operation) -> anyhow::Result<Self> {
        let batch: RecordedBatch = serde_json::from_value(operation.payload)?;
        Ok(Self {
            schema_version: batch.request.schema_version,
            operation_id: operation.id,
            project_id: operation.project_id,
            base_revision: batch.request.expected_revision,
            revision: operation.revision,
            sequence_id: batch.request.sequence_id,
            idempotency_key: batch.request.idempotency_key,
            actor: operation.actor,
            native_revision: batch.native_revision,
            results: batch.results,
        })
    }
}

pub async fn apply(
    state: &AppState,
    project_id: Uuid,
    actor: Actor,
    request: EditBatch,
) -> anyhow::Result<EditBatchReceipt> {
    request.validate()?;
    let _guard = state.store.lock_writes().await?;
    let project = state.store.project(project_id).await?;
    let key = json!(request.idempotency_key);
    // Check the receipt before the revision, because a successful retry uses the original baseline.
    if let Some(operation) = state
        .store
        .committed_operations(&project)
        .await?
        .into_iter()
        .rev()
        .find(|op| op.kind == BATCH_KIND && op.payload["request"]["idempotency_key"] == key)
    {
        anyhow::ensure!(
            operation.actor == actor
                && operation.payload["request"] == serde_json::to_value(&request)?,
            StateError::IdempotencyConflict
        );
        return EditBatchReceipt::from_operation(operation);
    }

    let target = ProjectTarget {
        project_id,
        expected_revision: request.expected_revision,
    };
    let mut project = state.store.ready_project_at(target).await?;
    let markers = request
        .operations
        .iter()
        .map(|op| match op {
            EditOp::AddReviewMarker(marker) => marker,
        })
        .collect::<Vec<_>>();
    for marker in &markers {
        marker.validate(project.duration_ticks)?;
    }
    let native = &project
        .native
        .filmcraft
        .as_ref()
        .context("FilmCraft project is missing")?
        .path;
    let directory = native
        .parent()
        .context("FilmCraft project has no parent directory")?;
    let original = fs::read(native).await?;
    if let Some(expected) = &request.expected_native_revision {
        anyhow::ensure!(
            native_state::digest(&original) == *expected,
            StateError::FilmCraftConflict
        );
    }
    // A sibling copy keeps relative footage paths valid while the CLI writes and verifies it.
    let staged = tempfile::Builder::new()
        .prefix(".cutbot-batch-")
        .suffix(".fcproj")
        .tempfile_in(directory)?
        .into_temp_path();
    fs::write(&staged, &original).await?;
    let results = filmcraft::add_review_markers(
        &state.config,
        &staged,
        request.sequence_id,
        &markers,
        actor,
        request.transport,
    )
    .await;
    if let Some(filename) = staged.file_name() {
        let _ =
            fs::remove_file(staged.with_file_name(format!(".{}.lock", filename.to_string_lossy())))
                .await;
    }
    let results = results?;
    let edited = fs::read(&staged).await?;
    let summary = format!("已写入并回读 {} 个审阅标记", results.len());
    let payload = serde_json::to_value(RecordedBatch {
        request,
        results,
        native_revision: Some(native_state::digest(&edited)),
    })?;
    let operation = Store::next_operation(&mut project, actor, BATCH_KIND, summary, payload)?;
    state
        .store
        .commit_filmcraft_edit(&project, &operation, &original, &edited)
        .await?;
    EditBatchReceipt::from_operation(operation)
}
