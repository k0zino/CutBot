use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::fs;
use uuid::Uuid;

use crate::{
    adapters::{
        effectcraft::{self, EffectCraftOutput},
        media,
        native_mcp::Transport,
    },
    app::{AppState, CompileReceipt, select_audio},
    domain::{Actor, Artifact, DemoRequest, Operation, ProjectManifest, ProjectStatus, StateError},
    motion::{self, Choice},
    native_state::{digest, file_revision},
    store::{Store, atomic_json},
};

const CHECKPOINT_VERSION: u32 = 1;
const REQUEST: &str = ".compile-request.json";
const EFFECTS: &str = ".compile-effects.json";
const VERIFIED: &str = ".compile-verified.json";

#[derive(Serialize, Deserialize)]
struct Effects {
    version: u32,
    inputs: String,
    outputs: EffectCraftOutput,
    digests: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Verified {
    version: u32,
    inputs: String,
    project: ProjectManifest,
    receipt: CompileReceipt,
    digests: Vec<String>,
}

pub async fn reserve(state: &AppState, request: &DemoRequest) -> anyhow::Result<ProjectManifest> {
    state.validate_request(request)?;
    anyhow::ensure!(
        !request.use_cutecube
            && !request
                .motion
                .as_ref()
                .is_some_and(|motion| matches!(motion.choice, Choice::CuteCube { .. })),
        StateError::InvalidCompileRequest
    );
    let preset = state.preset(&request.preset_id)?;
    if request.motion.is_some() {
        motion::check_slot(preset)?;
    }
    let project = state
        .store
        .create_project(request, preset.duration_ticks()?)
        .await?;
    atomic_json(&state.store.project_dir(project.id).join(REQUEST), request).await?;
    Ok(project)
}

pub async fn prepare(state: &AppState, id: Uuid) -> anyhow::Result<()> {
    let media = media::ensure_demo_media(&state.config, &state.store).await?;
    let _guard = state.store.lock_reads().await?;
    let mut project = state.store.project(id).await?;
    anyhow::ensure!(
        project.status == ProjectStatus::Draft && project.revision == 1,
        "initial render project is no longer a draft"
    );
    let directory = state.store.project_dir(id);
    let request: DemoRequest = serde_json::from_slice(&fs::read(directory.join(REQUEST)).await?)?;
    let preset = state.preset(&request.preset_id)?;
    let library = state.store.library().await?;
    let music = select_audio(&library, request.music_id, &media.music)?;
    let sfx = select_audio(&library, request.sfx_id, &media.sfx)?;
    let inputs = [
        media.source.as_path(),
        music.path.as_path(),
        sfx.path.as_path(),
    ];
    let signature = input_digest(&request, &inputs).await?;

    if let Some(verified) = checkpoint::<Verified>(&directory.join(VERIFIED)).await?
        && verified.version == CHECKPOINT_VERSION
        && verified.inputs == signature
        && file_digests(assets(&verified.project)).await?.as_ref() == Some(&verified.digests)
    {
        return Ok(());
    }

    let effects_path = directory.join(EFFECTS);
    let title = match checkpoint::<Effects>(&effects_path).await? {
        Some(cached)
            if cached.version == CHECKPOINT_VERSION
                && cached.inputs == signature
                && file_digests(effect_assets(&cached.outputs)).await?.as_ref()
                    == Some(&cached.digests) =>
        {
            cached.outputs
        }
        _ => {
            let text = request
                .motion
                .as_ref()
                .and_then(|selection| match &selection.choice {
                    Choice::EffectCraft { text } => Some(text.trim()),
                    _ => None,
                });
            let outputs =
                effectcraft::create_title(&state.config, &directory, preset, &request.title, text)
                    .await?;
            let info = effectcraft::inspect(&state.config, &outputs.project.path).await?;
            let title = effectcraft::editable_title(
                &state.config,
                &outputs.project.path,
                &info,
                Transport::Cli,
            )
            .await?;
            let expected = if request.title.trim().is_empty() {
                &preset.title.title
            } else {
                &request.title
            };
            anyhow::ensure!(
                title.as_deref() == Some(expected.as_str()),
                "EffectCraft did not save the requested title"
            );
            media::inspect_alpha(&state.config, &outputs.movie.path).await?;
            let digests = file_digests(effect_assets(&outputs))
                .await?
                .context("missing compiled EffectCraft media")?;
            let verified = Effects {
                version: CHECKPOINT_VERSION,
                inputs: signature.clone(),
                outputs,
                digests,
            };
            atomic_json(&effects_path, &verified).await?;
            verified.outputs
        }
    };
    let (artifacts, filmcraft, effectcraft, receipt) = state
        .compile_project(
            &request,
            preset,
            &directory,
            &media.source,
            music,
            sfx,
            None,
            Some(title),
        )
        .await?;
    anyhow::ensure!(
        input_digest(&request, &inputs).await? == signature,
        StateError::NativeFileChanged
    );
    project.artifacts = artifacts;
    project.native.filmcraft = Some(filmcraft);
    project.native.effectcraft = Some(effectcraft);
    project.status = ProjectStatus::Ready;
    let digests = file_digests(assets(&project))
        .await?
        .context("missing compiled project media")?;
    atomic_json(
        &directory.join(VERIFIED),
        &Verified {
            version: CHECKPOINT_VERSION,
            inputs: signature,
            project,
            receipt,
            digests,
        },
    )
    .await
}

pub async fn publication(store: &Store, id: Uuid) -> anyhow::Result<(ProjectManifest, Operation)> {
    let draft = store.project(id).await?;
    anyhow::ensure!(
        draft.status == ProjectStatus::Draft && draft.revision == 1,
        "initial render project is no longer a draft"
    );
    let directory = store.project_dir(id);
    let saved = checkpoint::<Verified>(&directory.join(VERIFIED))
        .await?
        .context("verified initial render checkpoint is missing")?;
    let Verified {
        version,
        mut project,
        receipt,
        digests,
        ..
    } = saved;
    anyhow::ensure!(
        version == CHECKPOINT_VERSION
            && project.id == id
            && project.revision == draft.revision
            && project.status == ProjectStatus::Ready
            && file_digests(assets(&project)).await?.as_ref() == Some(&digests),
        StateError::NativeFileChanged
    );
    let mut payload = serde_json::to_value(&receipt)?;
    payload["job_id"] = json!(id);
    let operation = Store::next_operation(
        &mut project,
        Actor::System,
        "project.compile",
        format!("规则编译与成片验收完成，共 {} 个时间线片段", receipt.clips),
        payload,
    )?;
    Ok((project, operation))
}

pub async fn existing_receipt(
    store: &Store,
    id: Uuid,
) -> anyhow::Result<Option<serde_json::Value>> {
    let project = store.project(id).await?;
    if project.status != ProjectStatus::Ready {
        return Ok(None);
    }
    let operations = store.committed_operations(&project).await?;
    let compiled = operations
        .iter()
        .find(|operation| {
            operation.kind == "project.compile" && operation.payload["job_id"] == json!(id)
        })
        .context("compiled project is missing its audit entry")?;
    Ok(Some(receipt(compiled)))
}

pub fn receipt(operation: &Operation) -> serde_json::Value {
    json!({"project_id":operation.project_id, "revision":operation.revision, "operation_id":operation.id})
}

pub async fn clean_checkpoints(store: &Store, id: Uuid) {
    let directory = store.project_dir(id);
    for filename in [REQUEST, EFFECTS, VERIFIED] {
        let _ = fs::remove_file(directory.join(filename)).await;
    }
}

fn assets(project: &ProjectManifest) -> impl Iterator<Item = &Artifact> {
    project
        .native
        .filmcraft
        .iter()
        .chain(project.native.effectcraft.iter())
        .chain(&project.artifacts)
}

fn effect_assets(outputs: &EffectCraftOutput) -> impl Iterator<Item = &Artifact> {
    [&outputs.project, &outputs.movie, &outputs.preview]
        .into_iter()
        .chain(outputs.highlight.iter())
}

async fn file_digests<'a>(
    files: impl Iterator<Item = &'a Artifact>,
) -> anyhow::Result<Option<Vec<String>>> {
    let mut digests = Vec::new();
    for file in files {
        let Some(digest) = file_revision(&file.path).await? else {
            return Ok(None);
        };
        digests.push(digest);
    }
    Ok(Some(digests))
}

async fn input_digest(request: &DemoRequest, files: &[&Path]) -> anyhow::Result<String> {
    let mut digests = Vec::new();
    for file in files {
        digests.push(
            file_revision(file)
                .await?
                .context("initial render input is missing")?,
        );
    }
    Ok(digest(&serde_json::to_vec(&(request, files, digests))?))
}

async fn checkpoint<T: serde::de::DeserializeOwned>(path: &Path) -> anyhow::Result<Option<T>> {
    match fs::read(path).await {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}
