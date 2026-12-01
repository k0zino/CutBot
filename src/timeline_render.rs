use std::{collections::BTreeSet, path::Path};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::fs;
use uuid::Uuid;

use crate::{
    adapters::filmcraft::{self, ExportAudit},
    app::AppState,
    domain::{Actor, Operation, ProjectManifest, ProjectTarget, StateError},
    native_state::{digest, file_revision},
    store::{RENDER_OUTPUTS, Store, atomic_json},
};

const CHECKPOINT_VERSION: u32 = 1;

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    version: u32,
    input_digest: String,
    duration_ticks: i64,
    audit: ExportAudit,
    digests: [String; 2],
}

pub struct Publication {
    pub manifest: ProjectManifest,
    pub operation: Operation,
    pub digests: [String; 2],
}

pub async fn native_revision(project: &ProjectManifest) -> anyhow::Result<String> {
    file_revision(native_path(project)?)
        .await?
        .context("FilmCraft project is missing")
}

pub async fn prepare(
    state: &AppState,
    target: ProjectTarget,
    job_id: Uuid,
    expected_native: &str,
) -> anyhow::Result<()> {
    let _guard = state.store.lock_reads().await?;
    let project = state.store.ready_project_at(target).await?;
    let source = native_path(&project)?;
    let input_digest = render_inputs(&project, expected_native).await?;
    let directory = state.store.render_job_dir(project.id, job_id);
    if let Some(checkpoint) = load_checkpoint(&directory).await?
        && checkpoint.input_digest == input_digest
        && checkpoint.media_matches(&directory).await?
    {
        return Ok(());
    }

    fs::create_dir_all(&directory).await?;
    let staged = tempfile::tempdir_in(&directory)?;
    let preview = staged.path().join(RENDER_OUTPUTS[0].1);
    let export = staged.path().join(RENDER_OUTPUTS[1].1);
    let (duration_ticks, audit) =
        filmcraft::refresh_outputs(&state.config, source, &preview, &export)
            .await
            .context("FilmCraft could not render and verify the timeline")?;
    anyhow::ensure!(
        render_inputs(&project, expected_native).await? == input_digest,
        StateError::NativeFileChanged
    );
    let digests = [
        required_digest(&preview).await?,
        required_digest(&export).await?,
    ];
    for (_, filename) in RENDER_OUTPUTS {
        fs::rename(staged.path().join(filename), directory.join(filename)).await?;
    }
    atomic_json(
        &directory.join("checkpoint.json"),
        &Checkpoint {
            version: CHECKPOINT_VERSION,
            input_digest,
            duration_ticks,
            audit,
            digests,
        },
    )
    .await
}

pub async fn publication(
    store: &Store,
    target: ProjectTarget,
    job_id: Uuid,
    expected_native: &str,
) -> anyhow::Result<Publication> {
    let mut project = store.ready_project_at(target).await?;
    let directory = store.render_job_dir(project.id, job_id);
    let checkpoint = load_checkpoint(&directory)
        .await?
        .context("verified render checkpoint is missing")?;
    anyhow::ensure!(
        render_inputs(&project, expected_native).await? == checkpoint.input_digest,
        StateError::NativeFileChanged
    );
    anyhow::ensure!(
        checkpoint.media_matches(&directory).await?,
        "verified render checkpoint has changed"
    );
    let preview = project
        .artifact("preview_image")
        .context("preview image is missing")?
        .path
        .clone();
    let export = project
        .artifact("preview_video")
        .context("preview video is missing")?
        .path
        .clone();
    let native = native_path(&project)?.to_path_buf();
    let revision = project
        .revision
        .checked_add(1)
        .context("project revision overflow")?;
    let history = store
        .project_dir(project.id)
        .join("history")
        .join(format!("revision-{revision}"));
    project.duration_ticks = checkpoint.duration_ticks;
    if let Some(video) = project
        .artifacts
        .iter_mut()
        .find(|artifact| artifact.role == "preview_video")
    {
        checkpoint.audit.record_in(&mut video.metadata);
    }
    let operation = Store::next_operation(
        &mut project,
        Actor::Human,
        "timeline.render",
        "已从 .fcproj 重新生成并验收成片",
        json!({"job_id":job_id,"native_revision":expected_native,"filmcraft":native,"preview":preview,"export":export,"history":history}),
    )?;
    Ok(Publication {
        manifest: project,
        operation,
        digests: checkpoint.digests,
    })
}

pub async fn existing_receipt(
    store: &Store,
    project_id: Uuid,
    job_id: Uuid,
) -> anyhow::Result<Option<Value>> {
    let project = store.project(project_id).await?;
    let job_id = json!(job_id);
    Ok(store
        .committed_operations(&project)
        .await?
        .iter()
        .find(|operation| {
            operation.kind == "timeline.render" && operation.payload["job_id"] == job_id
        })
        .map(receipt))
}

pub fn receipt(operation: &Operation) -> Value {
    json!({
        "project_id":operation.project_id,"revision":operation.revision,"operation_id":operation.id,
        "native_revision":operation.payload["native_revision"],"preview":operation.payload["preview"],
        "export":operation.payload["export"],"history":operation.payload["history"],
    })
}

async fn load_checkpoint(directory: &Path) -> anyhow::Result<Option<Checkpoint>> {
    match fs::read(directory.join("checkpoint.json")).await {
        Ok(bytes) => Ok(serde_json::from_slice::<Checkpoint>(&bytes)
            .ok()
            .filter(|checkpoint| checkpoint.version == CHECKPOINT_VERSION)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Checkpoint {
    async fn media_matches(&self, directory: &Path) -> anyhow::Result<bool> {
        for ((_, filename), digest) in RENDER_OUTPUTS.into_iter().zip(&self.digests) {
            if file_revision(&directory.join(filename)).await?.as_ref() != Some(digest) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn native_path(project: &ProjectManifest) -> anyhow::Result<&Path> {
    project
        .native
        .filmcraft
        .as_ref()
        .map(|artifact| artifact.path.as_path())
        .context("FilmCraft project is missing")
}

async fn required_digest(path: &Path) -> anyhow::Result<String> {
    file_revision(path)
        .await?
        .context("render output is missing")
}

async fn render_inputs(project: &ProjectManifest, expected_native: &str) -> anyhow::Result<String> {
    let path = native_path(project)?;
    let bytes = fs::read(path).await?;
    let native_revision = digest(&bytes);
    anyhow::ensure!(
        native_revision == expected_native,
        StateError::FilmCraftConflict
    );
    let document: Value = serde_json::from_slice(&bytes)?;
    let directory = path
        .parent()
        .context("FilmCraft project has no parent directory")?;
    let mut paths = BTreeSet::new();
    if let Some(items) = document["project"]["items"].as_object() {
        for item in items.values() {
            let media = &item["kind"]["Media"];
            for file in [
                media["media"]["File"]["path"].as_str(),
                media["proxy"]["path"].as_str(),
            ]
            .into_iter()
            .flatten()
            {
                paths.insert(directory.join(file));
            }
        }
    }
    for role in [
        "source_video",
        "title_alpha",
        "effectcraft_highlight",
        "music",
        "sfx",
    ] {
        if let Some(artifact) = project.artifact(role) {
            paths.insert(artifact.path.clone());
        }
    }
    let mut fingerprints = Vec::with_capacity(paths.len());
    for input in paths {
        let signature = file_revision(&input).await?;
        fingerprints.push((input, signature));
    }
    Ok(digest(&serde_json::to_vec(&(
        native_revision,
        fingerprints,
    ))?))
}
