use std::{collections::BTreeSet, path::Path};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{fs, io::AsyncReadExt};
use uuid::Uuid;

use crate::{
    adapters::{
        effectcraft,
        filmcraft::{self, ExportAudit},
        media,
    },
    app::{AppState, overlay_spec},
    domain::{Actor, Operation, ProjectManifest, ProjectTarget, StateError},
    motion::{HIGHLIGHT_END, HIGHLIGHT_START},
    native_state::{digest, file_revision},
    store::{RENDER_OUTPUTS, Store, atomic_json},
};

const CHECKPOINT_VERSION: u32 = 1;
type Output = (&'static str, &'static str);
const TITLE_OUTPUTS: [Output; 2] = [
    ("title_alpha", "title-alpha.mov"),
    ("title_preview", "title-preview.png"),
];
const HIGHLIGHT: Output = ("effectcraft_highlight", "highlight-alpha.mov");

#[derive(Deserialize, Serialize)]
struct FileCheckpoint {
    version: u32,
    input_digest: String,
    digests: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    #[serde(flatten)]
    files: FileCheckpoint,
    duration_ticks: i64,
    audit: ExportAudit,
}

#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    pub filmcraft: &'a str,
    pub effectcraft: Option<&'a str>,
}

pub struct Publication {
    pub manifest: ProjectManifest,
    pub operation: Operation,
    pub outputs: Vec<(&'static str, &'static str, String)>,
}

pub async fn native_revision(project: &ProjectManifest, engine: &str) -> anyhow::Result<String> {
    file_revision(native_path(project, engine)?)
        .await?
        .with_context(|| format!("{engine} project is missing"))
}

pub async fn prepare(
    state: &AppState,
    project: &ProjectManifest,
    job_id: Uuid,
    inputs: Inputs<'_>,
) -> anyhow::Result<()> {
    let source = native_path(project, "filmcraft")?;
    let input_digest = render_inputs(project, inputs).await?;
    let directory = state.store.render_job_dir(project.id, job_id);
    let effects = effect_outputs(project, inputs);
    let outputs: Vec<Output> = RENDER_OUTPUTS
        .into_iter()
        .chain(effects.iter().copied())
        .collect();
    if let Some(checkpoint) =
        load_checkpoint::<Checkpoint>(&directory.join("checkpoint.json")).await?
        && checkpoint
            .files
            .matches(&directory, &outputs, &input_digest)
            .await?
    {
        return Ok(());
    }

    fs::create_dir_all(&directory).await?;
    let staged = tempfile::tempdir_in(&directory)?;
    let preview = staged.path().join(RENDER_OUTPUTS[0].1);
    let export = staged.path().join(RENDER_OUTPUTS[1].1);
    if inputs.effectcraft.is_some() {
        prepare_effects(state, project, &directory, &effects, &input_digest).await?;
    }
    let mut replacements = Vec::new();
    for (role, filename) in effects
        .iter()
        .copied()
        .filter(|(role, _)| *role != "title_preview")
    {
        replacements.push((artifact_path(project, role)?, directory.join(filename)));
    }
    let replacements: Vec<_> = replacements
        .iter()
        .map(|(old, new)| (*old, new.as_path()))
        .collect();
    let (duration_ticks, audit) = if replacements.is_empty() {
        filmcraft::refresh_outputs(&state.config, source, &preview, &export).await?
    } else {
        filmcraft::render_with_new_footage(&state.config, source, &replacements, &preview, &export)
            .await?
    };
    anyhow::ensure!(
        render_inputs(project, inputs).await? == input_digest,
        StateError::NativeFileChanged
    );
    install_staged(staged.path(), &directory, &RENDER_OUTPUTS).await?;
    atomic_json(
        &directory.join("checkpoint.json"),
        &Checkpoint {
            files: FileCheckpoint::capture(&directory, &outputs, input_digest).await?,
            duration_ticks,
            audit,
        },
    )
    .await
}

async fn prepare_effects(
    state: &AppState,
    project: &ProjectManifest,
    directory: &Path,
    outputs: &[Output],
    input_digest: &str,
) -> anyhow::Result<()> {
    let record = directory.join("effectcraft-checkpoint.json");
    if let Some(checkpoint) = load_checkpoint::<FileCheckpoint>(&record).await?
        && checkpoint.matches(directory, outputs, input_digest).await?
    {
        return Ok(());
    }
    let source = native_path(project, "effectcraft")?;
    let staged = tempfile::tempdir_in(directory)?;
    let alpha = staged.path().join(TITLE_OUTPUTS[0].1);
    let poster = staged.path().join(TITLE_OUTPUTS[1].1);
    let footage = effectcraft::check_footage(&state.config, source).await?;
    anyhow::ensure!(
        footage["missing"] == 0,
        "EffectCraft contains missing footage"
    );
    effectcraft::render_project(&state.config, source, &alpha, &poster).await?;
    media::inspect_alpha(&state.config, &alpha).await?;
    let mut signature = [0; 8];
    fs::File::open(&poster)
        .await?
        .read_exact(&mut signature)
        .await?;
    anyhow::ensure!(
        signature == *b"\x89PNG\r\n\x1a\n",
        "EffectCraft preview is not a PNG"
    );
    if outputs.contains(&HIGHLIGHT) {
        let highlight = staged.path().join(HIGHLIGHT.1);
        effectcraft::render_highlight(&state.config, source, &highlight).await?;
        let spec = overlay_spec(
            state.preset(&project.preset_id)?,
            HIGHLIGHT_END - HIGHLIGHT_START,
        )?;
        media::verify_overlay(&state.config, &highlight, spec).await?;
    }
    install_staged(staged.path(), directory, outputs).await?;
    atomic_json(
        &record,
        &FileCheckpoint::capture(directory, outputs, input_digest.into()).await?,
    )
    .await
}

pub async fn publication(
    store: &Store,
    target: ProjectTarget,
    job_id: Uuid,
    inputs: Inputs<'_>,
    actor: Actor,
) -> anyhow::Result<Publication> {
    let mut project = store.ready_project_at(target).await?;
    let directory = store.render_job_dir(project.id, job_id);
    let checkpoint = load_checkpoint::<Checkpoint>(&directory.join("checkpoint.json"))
        .await?
        .context("verified render checkpoint is missing")?;
    let input_digest = render_inputs(&project, inputs).await?;
    anyhow::ensure!(
        checkpoint.files.input_digest == input_digest,
        StateError::NativeFileChanged
    );
    let outputs: Vec<Output> = RENDER_OUTPUTS
        .into_iter()
        .chain(effect_outputs(&project, inputs))
        .collect();
    anyhow::ensure!(
        checkpoint
            .files
            .matches(&directory, &outputs, &input_digest)
            .await?,
        "verified render checkpoint has changed"
    );

    let revision = project
        .revision
        .checked_add(1)
        .context("project revision overflow")?;
    let history = store
        .project_dir(project.id)
        .join("history")
        .join(format!("revision-{revision}"));
    let mut payload = json!({
        "job_id":job_id,"native_revision":inputs.filmcraft,"filmcraft":native_path(&project, "filmcraft")?,
        "preview":artifact_path(&project, "preview_image")?,"export":artifact_path(&project, "preview_video")?,"history":history,
    });
    let (kind, summary) = if let Some(revision) = inputs.effectcraft {
        payload["effectcraft_revision"] = json!(revision);
        ("effectcraft.sync", "已从 .ecproj 重渲动效并验收成片")
    } else {
        ("timeline.render", "已从 .fcproj 重新生成并验收成片")
    };
    project.duration_ticks = checkpoint.duration_ticks;
    if let Some(video) = project
        .artifacts
        .iter_mut()
        .find(|artifact| artifact.role == "preview_video")
    {
        checkpoint.audit.record_in(&mut video.metadata);
    }
    let operation = Store::next_operation(&mut project, actor, kind, summary, payload)?;
    Ok(Publication {
        manifest: project,
        operation,
        outputs: outputs
            .into_iter()
            .zip(checkpoint.files.digests)
            .map(|((role, filename), digest)| (role, filename, digest))
            .collect(),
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
            matches!(
                operation.kind.as_str(),
                "timeline.render" | "effectcraft.sync"
            ) && operation.payload["job_id"] == job_id
        })
        .map(receipt))
}

pub fn receipt(operation: &Operation) -> Value {
    let mut value = json!({
        "project_id":operation.project_id,"revision":operation.revision,"operation_id":operation.id,
        "native_revision":operation.payload["native_revision"],"preview":operation.payload["preview"],
        "export":operation.payload["export"],"history":operation.payload["history"],
    });
    if let Some(effectcraft) = operation.payload.get("effectcraft_revision") {
        value["effectcraft_revision"] = effectcraft.clone();
    }
    value
}

async fn load_checkpoint<T: serde::de::DeserializeOwned>(path: &Path) -> anyhow::Result<Option<T>> {
    match fs::read(path).await {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl FileCheckpoint {
    async fn capture(
        directory: &Path,
        outputs: &[Output],
        input_digest: String,
    ) -> anyhow::Result<Self> {
        let mut digests = Vec::with_capacity(outputs.len());
        for (_, filename) in outputs {
            digests.push(
                file_revision(&directory.join(filename))
                    .await?
                    .context("render output is missing")?,
            );
        }
        Ok(Self {
            version: CHECKPOINT_VERSION,
            input_digest,
            digests,
        })
    }

    async fn matches(
        &self,
        directory: &Path,
        outputs: &[Output],
        input_digest: &str,
    ) -> anyhow::Result<bool> {
        if self.version != CHECKPOINT_VERSION
            || self.input_digest != input_digest
            || self.digests.len() != outputs.len()
        {
            return Ok(false);
        }
        for ((_, filename), digest) in outputs.iter().zip(&self.digests) {
            if file_revision(&directory.join(filename)).await?.as_ref() != Some(digest) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

async fn install_staged(source: &Path, target: &Path, outputs: &[Output]) -> anyhow::Result<()> {
    for (_, filename) in outputs {
        fs::rename(source.join(filename), target.join(filename)).await?;
    }
    Ok(())
}

fn effect_outputs(project: &ProjectManifest, inputs: Inputs<'_>) -> Vec<Output> {
    if inputs.effectcraft.is_none() {
        return Vec::new();
    }
    let mut outputs = TITLE_OUTPUTS.to_vec();
    if project.artifact(HIGHLIGHT.0).is_some() {
        outputs.push(HIGHLIGHT);
    }
    outputs
}

fn artifact_path<'a>(project: &'a ProjectManifest, role: &str) -> anyhow::Result<&'a Path> {
    project
        .artifact(role)
        .map(|artifact| artifact.path.as_path())
        .with_context(|| format!("{role} is missing"))
}

fn native_path<'a>(project: &'a ProjectManifest, engine: &str) -> anyhow::Result<&'a Path> {
    artifact_path(project, engine)
}

async fn render_inputs(project: &ProjectManifest, inputs: Inputs<'_>) -> anyhow::Result<String> {
    let path = native_path(project, "filmcraft")?;
    let bytes = fs::read(path).await?;
    let native_revision = digest(&bytes);
    anyhow::ensure!(
        native_revision == inputs.filmcraft,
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
    if let Some(expected) = inputs.effectcraft {
        let source = native_path(project, "effectcraft")?;
        let bytes = fs::read(source).await?;
        anyhow::ensure!(digest(&bytes) == expected, StateError::NativeFileChanged);
        let effect: Value = serde_json::from_slice(&bytes)?;
        let directory = source
            .parent()
            .context("EffectCraft project has no parent directory")?;
        if let Some(items) = effect["items"].as_object() {
            for kind in items
                .values()
                .map(|item| &item["kind"])
                .filter(|kind| kind["type"] == "Footage")
            {
                if let Some(path) = kind["path"].as_str().filter(|path| !path.is_empty()) {
                    paths.insert(directory.join(path));
                }
            }
        }
    }
    let mut fingerprints = Vec::with_capacity(paths.len());
    for input in paths {
        let signature = file_revision(&input).await?;
        fingerprints.push((input, signature));
    }
    let content = match inputs.effectcraft {
        Some(effect) => serde_json::to_vec(&(native_revision, effect, fingerprints))?,
        None => serde_json::to_vec(&(native_revision, fingerprints))?,
    };
    Ok(digest(&content))
}
