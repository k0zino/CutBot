use std::{path::{Path, PathBuf}, process::Stdio, sync::Arc};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::process::Command;
use uuid::Uuid;

use cutbot_harness::providers::{ModelRequest, ModelResponse, ProviderRegistry, ProviderStatus, RunBudget};

use crate::{
    adapters::{cutecube::{CuteCubeClient, RenderedAnimation}, effectcraft, filmcraft::{self, FilmCraftInput, HighlightClip}, media::{self, ExportSpec}, native_mcp::Transport},
    config::{Config, CuteCubeHealth, CuteCubeStatus, Health},
    adapters::filmcraft_live::LiveFilmCraft,
    domain::{Actor, Artifact, AudioItem, AudioKind, Bootstrap, DemoRequest, MarkerRequest, ProjectManifest, ProjectStatus, ProjectSummary, ProjectTarget, StateError, StylePreset},
    motion::{self, Choice, HIGHLIGHT_END, HIGHLIGHT_START}, native_state::{self, NativeRevisions}, presets, project_render,
    store::{atomic_write, Store},
    time::TICKS_PER_SECOND,
};

pub struct AppState {
    pub config: Config,
    pub store: Store,
    presets: Vec<StylePreset>,
    pub providers: Arc<ProviderRegistry>,
    pub live_filmcraft: LiveFilmCraft,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CompileReceipt {
    pub project_id: Uuid,
    pub clips: usize,
    pub effectcraft_project: PathBuf,
    pub filmcraft_project: PathBuf,
    pub preview_video: PathBuf,
    pub cutecube_job: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<serde_json::Value>,
}

impl AppState {
    pub async fn new(config: Config) -> anyhow::Result<Arc<Self>> {
        let store = Store::new(config.data_dir.clone());
        store.init().await?;
        let providers = ProviderRegistry::load(&config.root).await?;
        let presets = presets::presets();
        for preset in &presets { preset.validate()?; }
        Ok(Arc::new(Self {
            config,
            store,
            presets,
            providers,
            live_filmcraft: LiveFilmCraft::default(),
        }))
    }

    pub fn health(&self) -> Health { self.config.health() }

    pub async fn check_cutecube(&self) -> CuteCubeHealth {
        let Some(config) = self.config.cutecube.clone() else { return CuteCubeStatus::NotConfigured.into(); };
        match CuteCubeClient::new(config).ping().await {
            Ok(()) => CuteCubeStatus::Reachable.into(),
            Err(_) => CuteCubeStatus::Unreachable.into(),
        }
    }

    pub fn provider_statuses(&self) -> Vec<ProviderStatus> { self.providers.statuses() }

    pub async fn generate_model(
        &self,
        provider: Option<&str>,
        task: Option<&str>,
        request: ModelRequest,
        budget: RunBudget,
    ) -> anyhow::Result<ModelResponse> {
        match (provider, task) {
            (Some(provider), None) => Ok(self.providers.session(provider, budget)?.generate(request).await?),
            (None, Some(task)) => Ok(self.providers.router().generate(task, request, budget).await?),
            _ => anyhow::bail!("specify exactly one of provider or task"),
        }
    }

    pub async fn context(&self, project_id: Option<Uuid>) -> anyhow::Result<serde_json::Value> {
        let project = self.store.project_or_current(project_id).await?;
        let operations = match &project {
            Some(project) => self.store.committed_operations(project).await?,
            None => vec![],
        };
        let recent = operations.iter().rev().take(10).map(|operation| json!({
            "revision": operation.revision,
            "actor": operation.actor,
            "kind": operation.kind,
            "summary": operation.summary,
            "created_at": operation.created_at,
        })).collect::<Vec<_>>();
        let statuses = self.provider_statuses();
        Ok(json!({
            "project": project,
            "operations": recent,
            "engines": self.health(),
            "providers": {
                "total": statuses.len(),
                "configured": statuses.iter().filter(|status| status.configured && status.adapter_available).count(),
            },
        }))
    }

    pub async fn audio_library(&self) -> anyhow::Result<Vec<AudioItem>> { self.store.library().await }

    pub async fn inspect_filmcraft(&self, project_id: Option<Uuid>, transport: Transport) -> anyhow::Result<serde_json::Value> {
        let _guard = self.store.lock_reads().await?;
        let project = self.store.project_or_current(project_id).await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        let native = project.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let native_revision = native_state::file_revision(&native.path).await?;
        let sequence = filmcraft::inspect_via(&self.config, &native.path, transport).await?;
        anyhow::ensure!(native_state::file_revision(&native.path).await? == native_revision, StateError::NativeFileChanged);
        Ok(json!({"project_id":project.id,"revision":project.revision,"path":native.path,
            "sequence":sequence,"transport":transport,"native_revision":native_revision}))
    }

    pub async fn inspect_effectcraft(&self, project_id: Option<Uuid>, transport: Transport) -> anyhow::Result<serde_json::Value> {
        let _guard = self.store.lock_reads().await?;
        let project = self.store.project_or_current(project_id).await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        let native = project.native.effectcraft.as_ref().ok_or_else(|| anyhow::anyhow!("EffectCraft project is missing"))?;
        let native_revision = native_state::file_revision(&native.path).await?;
        let info = effectcraft::inspect_via(&self.config, &native.path, transport).await?;
        let editable_title = effectcraft::editable_title(&self.config, &native.path, &info, transport).await?;
        anyhow::ensure!(native_state::file_revision(&native.path).await? == native_revision, StateError::NativeFileChanged);
        Ok(json!({"project_id":project.id,"revision":project.revision,"path":native.path,
            "info":info,"editable_title":editable_title,"transport":transport,"native_revision":native_revision}))
    }

    pub async fn inspect_workspace(&self, project_id: Uuid, engine: &str, transport: Transport) -> anyhow::Result<serde_json::Value> {
        match engine {
            "filmcraft" => self.inspect_filmcraft(Some(project_id), transport).await,
            "effectcraft" => self.inspect_effectcraft(Some(project_id), transport).await,
            _ => anyhow::bail!("unknown engine"),
        }
    }

    pub async fn bootstrap(&self, project_id: Option<Uuid>) -> anyhow::Result<Bootstrap> {
        let project = self.store.project_or_current(project_id).await?;
        let operations = match &project {
            Some(project) => self.store.committed_operations(project).await?,
            None => vec![],
        };
        let projects = self.store.projects().await?.into_iter()
            .filter(|project| project.status == ProjectStatus::Ready)
            .map(|project| ProjectSummary { id: project.id, name: project.name, revision: project.revision })
            .collect();
        let native_revisions = if let Some(active) = &project
            && active.status == ProjectStatus::Ready
            && let Ok(_guard) = self.store.lock_reads().await
            && self.store.project(active.id).await?.revision == active.revision
        {
            NativeRevisions::read(active).await.ok()
        } else {
            None
        };
        Ok(Bootstrap {
            presets: self.presets.clone(),
            library: self.store.library().await?,
            project,
            projects,
            operations,
            native_revisions,
            health: self.health(),
        })
    }

    pub(crate) fn preset(&self, id: &str) -> anyhow::Result<&StylePreset> {
        self.presets.iter().find(|preset| preset.id == id).ok_or_else(|| anyhow::anyhow!("unknown preset"))
    }

    pub async fn motion_plan(&self, preset: &str, scene: motion::Scene) -> anyhow::Result<motion::Plan> {
        motion::plan(&self.config, self.preset(preset)?, scene).await
    }

    pub async fn generate_demo(&self, request: DemoRequest) -> anyhow::Result<ProjectManifest> {
        self.validate_request(&request)?;
        let preset = self.preset(&request.preset_id)?;
        let duration_ticks = preset.duration_ticks()?;
        if request.motion.is_some() { motion::check_slot(preset)?; }
        // A clean installation can reach Settings without FFmpeg or either editing engine.
        self.config.filmcraft_cli()?;
        self.config.effectcraft_cli()?;
        let media = media::ensure_demo_media(&self.config, &self.store).await?;
        let _guard = self.store.lock_writes().await?;
        let library = self.store.library().await?;
        let music = select_audio(&library, request.music_id, &media.music)?;
        let sfx = select_audio(&library, request.sfx_id, &media.sfx)?;

        let cutecube = if let Some(motion::Selection { scene, choice: Choice::CuteCube { candidate } }) = &request.motion {
            let rendered = motion::render_confirmed(&self.config, preset, *scene, candidate).await?;
            Some((candidate.id, rendered))
        } else if request.use_cutecube {
            let config = self.config.cutecube.clone().ok_or_else(|| anyhow::anyhow!("CuteCube MCP is not configured"))?;
            let fps = u32::try_from(preset.canvas.frame_rate.frames_for_ticks(TICKS_PER_SECOND)
                .context("CuteCube demo requires a whole-number frame rate")?)?;
            anyhow::ensure!([24, 25, 30, 50, 60].contains(&fps), "CuteCube does not support fps {fps}");
            anyhow::ensure!([540, 720, 1080, 1440, 2160].contains(&preset.canvas.height), "CuteCube does not support output height {}", preset.canvas.height);
            let client = CuteCubeClient::new(config);
            let rendered = client.render(
                &self.config.data_dir,
                request.cutecube_template_id,
                preset.canvas.height,
                fps,
            ).await?;
            Some((request.cutecube_template_id, rendered))
        } else {
            None
        };

        let mut manifest = self.store.create_project(&request, duration_ticks).await?;
        let project_dir = self.store.project_dir(manifest.id);
        let compile = self.compile_project(&request, preset, &project_dir, &media.source, music, sfx, cutecube.as_ref(), None).await;
        match compile {
            Ok((artifacts, filmcraft_project, effectcraft_project, receipt)) => {
                manifest.artifacts = artifacts;
                manifest.native.filmcraft = Some(filmcraft_project);
                manifest.native.effectcraft = Some(effectcraft_project);
                manifest.status = ProjectStatus::Ready;
                let motion = match receipt.highlight.as_ref() {
                    Some(highlight) if highlight["provider"] == "cutecube" => format!("；亮点使用 CuteCube #{}", highlight["template_id"]),
                    Some(_) => "；亮点使用 EffectCraft 可编辑合成".into(),
                    None => String::new(),
                };
                let (manifest, _) = self.store.record(
                    manifest,
                    Actor::System,
                    "project.compile",
                    format!("规则编译、工程检查与成片验收完成：{} 个时间线 clips{motion}", receipt.clips),
                    serde_json::to_value(receipt)?,
                ).await?;
                self.store.set_current(manifest.id).await?;
                Ok(manifest)
            }
            Err(error) => {
                manifest.status = ProjectStatus::Failed;
                manifest.error = Some(error.to_string());
                self.store.record(manifest, Actor::System, "project.failed", "工程编译失败", json!({"error":error.to_string()})).await?;
                Err(error)
            }
        }
    }

    pub(crate) async fn compile_project(
        &self,
        request: &DemoRequest,
        preset: &StylePreset,
        project_dir: &Path,
        source: &Path,
        music: &AudioItem,
        sfx: &AudioItem,
        cutecube: Option<&(u32, RenderedAnimation)>,
        staged_title: Option<effectcraft::EffectCraftOutput>,
    ) -> anyhow::Result<(Vec<Artifact>, Artifact, Artifact, CompileReceipt)> {
        let highlight_text = match request.motion.as_ref().map(|selection| &selection.choice) {
            Some(Choice::EffectCraft { text }) => Some(text.trim()),
            _ => None,
        };
        let cube_ticks = match cutecube { Some((_, rendered)) => rendered.duration_ticks()?, None => None };
        let title = match staged_title {
            Some(title) => title,
            None => effectcraft::create_title(&self.config, project_dir, preset, &request.title, highlight_text).await?,
        };
        let cube_artifact = if let Some((id, rendered)) = cutecube {
            let path = if request.motion.is_some() {
                let owned = project_dir.join(format!("CuteCube-{id}-highlight.mov"));
                tokio::fs::copy(&rendered.path, &owned).await?;
                owned
            } else { rendered.path.clone() };
            let mut metadata: std::collections::BTreeMap<String, String> = [
                ("job_id".into(), rendered.job_id.clone()), ("template_id".into(), id.to_string()),
            ].into_iter().collect();
            if let Some(frames) = rendered.frames { metadata.insert("frames".into(), frames.to_string()); }
            if let Some(ticks) = cube_ticks { metadata.insert("duration_ticks".into(), ticks.to_string()); }
            Some(Artifact { role: "cutecube_animation".into(), provider: "cutecube".into(), path, metadata })
        } else { None };
        let duration_ticks = if cutecube.is_some() { cube_ticks }
            else { title.highlight.as_ref().map(|_| HIGHLIGHT_END - HIGHLIGHT_START) };
        let highlight = cube_artifact.or(title.highlight);
        if let Some(artifact) = &highlight {
            if request.motion.is_some() {
                let duration = duration_ticks.ok_or_else(|| anyhow::anyhow!("highlight duration missing"))?;
                media::verify_overlay(&self.config, &artifact.path, overlay_spec(preset, duration)?).await?;
            }
        }
        let filmcraft_project = filmcraft::create_project(&self.config, FilmCraftInput {
            project_dir,
            name: &request.name,
            preset,
            source,
            title_movie: &title.movie.path,
            music,
            sfx,
            highlight: highlight.as_ref().map(|artifact| HighlightClip { artifact, duration_ticks, require_exact_duration: request.motion.is_some() }),
        }).await?;
        let mut artifacts = vec![
            Artifact {
                role: "source_video".into(), provider: "ffmpeg".into(), path: source.to_owned(),
                metadata: [("license".into(), "original synthetic demo media".into())].into_iter().collect(),
            },
            title.movie,
            title.preview,
            Artifact { role: "music".into(), provider: "user_library".into(), path: music.path.clone(), metadata: [("library_id".into(), music.id.to_string())].into_iter().collect() },
            Artifact { role: "sfx".into(), provider: "user_library".into(), path: sfx.path.clone(), metadata: [("library_id".into(), sfx.id.to_string())].into_iter().collect() },
        ];
        let highlight_receipt = filmcraft_project.highlight.map(|mut receipt| {
            if let Some(artifact) = &highlight { receipt["provider"] = json!(artifact.provider); }
            if let Some((id, _)) = cutecube { receipt["template_id"] = json!(id); }
            if let Some(selection) = &request.motion { receipt["scene"] = json!(selection.scene); }
            if let Some(text) = highlight_text { receipt["text"] = json!(text); }
            receipt
        });
        artifacts.extend(highlight);
        artifacts.push(filmcraft_project.preview.clone());
        artifacts.push(filmcraft_project.export.clone());
        let receipt = CompileReceipt {
            project_id: project_dir.file_name().and_then(|name| name.to_str()).unwrap_or_default().parse()?,
            clips: filmcraft_project.clip_count,
            effectcraft_project: title.project.path.clone(),
            filmcraft_project: filmcraft_project.project.path.clone(),
            preview_video: filmcraft_project.export.path.clone(),
            cutecube_job: cutecube.map(|(_, rendered)| rendered.job_id.clone()),
            highlight: highlight_receipt,
        };
        Ok((artifacts, filmcraft_project.project, title.project, receipt))
    }

    pub(crate) fn validate_request(&self, request: &DemoRequest) -> anyhow::Result<()> {
        anyhow::ensure!(!request.name.trim().is_empty() && request.name.len() <= 120, "project name must contain 1–120 bytes");
        anyhow::ensure!(request.title.len() <= 160, "title is too long");
        anyhow::ensure!(request.brief.len() <= 8_000, "brief is too long");
        anyhow::ensure!(!(request.use_cutecube && request.motion.is_some()), "choose one highlight strategy, not both");
        if let Some(motion::Selection { choice: Choice::EffectCraft { text }, .. }) = &request.motion {
            anyhow::ensure!(text.len() <= 112 && (1..=28).contains(&text.trim().chars().count()) && !text.chars().any(char::is_control),
                "亮点文字需要 1–28 个字符，不含换行和控制字符");
        }
        Ok(())
    }

    pub async fn sync_effectcraft_as(&self, target: ProjectTarget, actor: Actor) -> anyhow::Result<ProjectManifest> {
        self.render_and_publish(target, actor, true).await
    }

    pub async fn refresh_timeline_outputs_as(&self, target: ProjectTarget, actor: Actor) -> anyhow::Result<ProjectManifest> {
        self.render_and_publish(target, actor, false).await
    }

    async fn render_and_publish(&self, target: ProjectTarget, actor: Actor, sync_effects: bool) -> anyhow::Result<ProjectManifest> {
        let _guard = self.store.lock_writes().await?;
        let project = self.store.ready_project_at(target).await?;
        let filmcraft = project_render::native_revision(&project, "filmcraft").await?;
        let effectcraft = if sync_effects { Some(project_render::native_revision(&project, "effectcraft").await?) } else { None };
        let inputs = project_render::Inputs { filmcraft: &filmcraft, effectcraft: effectcraft.as_deref() };
        let id = Uuid::new_v4();
        let result = async {
            project_render::prepare(self, &project, id, inputs).await?;
            let prepared = project_render::publication(&self.store, target, id, inputs, actor).await?;
            self.store.commit_render_outputs(&prepared.manifest, &prepared.operation, id, prepared.outputs).await?;
            Ok(prepared.manifest)
        }.await;
        if !self.store.publication_pending().await? {
            let _ = tokio::fs::remove_dir_all(self.store.render_job_dir(project.id, id)).await;
        }
        result
    }

    pub async fn set_effectcraft_title_as(&self, target: ProjectTarget, actor: Actor, before: &str, after: &str) -> anyhow::Result<ProjectManifest> {
        anyhow::ensure!(!after.trim().is_empty() && after.len() <= 160 && before.len() <= 8_000 && after != before,
            "invalid title edit: specify different, nonempty text of at most 160 bytes");
        let _guard = self.store.lock_writes().await?;
        let mut manifest = self.store.ready_project_at(target).await?;
        let filmcraft_project = manifest.native.filmcraft.clone().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let preview = manifest.artifact("preview_image").cloned().ok_or_else(|| anyhow::anyhow!("preview image is missing"))?;
        let export = manifest.artifact("preview_video").cloned().ok_or_else(|| anyhow::anyhow!("preview video is missing"))?;
        let project_dir = self.store.project_dir(manifest.id);
        let history = project_dir.join("history").join(format!("revision-{}", manifest.revision + 1));
        let staging = project_dir.join(format!(".render-{}", Uuid::new_v4()));
        tokio::fs::create_dir(&staging).await?;
        let mut installed = Vec::new();
        let mut title_edit = None;
        let rendered = async {
            let source = manifest.native.effectcraft.as_ref().ok_or_else(|| anyhow::anyhow!("EffectCraft project is missing"))?;
            let movie = manifest.artifact("title_alpha").ok_or_else(|| anyhow::anyhow!("title movie is missing"))?;
            let title_preview = manifest.artifact("title_preview").ok_or_else(|| anyhow::anyhow!("title preview is missing"))?;
            let new_movie = staging.join("title-alpha.mov");
            let new_title_preview = staging.join("title-preview.png");
            let previous = tokio::fs::read(&source.path).await?;
            let info = effectcraft::inspect(&self.config, &source.path).await?;
            if effectcraft::editable_title(&self.config, &source.path, &info, Transport::Cli).await?.as_deref() != Some(before) {
                return Err(StateError::NativeConflict.into());
            }
            // Save next to the original to preserve relative footage references.
            let render_source = source.path.with_file_name(format!(".cutbot-title-{}.ecproj", Uuid::new_v4()));
            title_edit = Some((source.path.clone(), render_source.clone(), previous));
            effectcraft::stage_title(&self.config, &source.path, &render_source, after).await?;
            effectcraft::render_project(&self.config, &render_source, &new_movie, &new_title_preview).await?;
            // FilmCraft references the stable title path. Restore it if the final render fails QA.
            install_with_history(&new_movie, &movie.path, &history, &mut installed).await?;
            install_with_history(&new_title_preview, &title_preview.path, &history, &mut installed).await?;
            if let Some(highlight) = manifest.artifact("effectcraft_highlight") {
                let new_highlight = staging.join("highlight-alpha.mov");
                effectcraft::render_highlight(&self.config, &render_source, &new_highlight).await?;
                let spec = overlay_spec(self.preset(&manifest.preset_id)?, HIGHLIGHT_END - HIGHLIGHT_START)?;
                media::verify_overlay(&self.config, &new_highlight, spec).await?;
                install_with_history(&new_highlight, &highlight.path, &history, &mut installed).await?;
            }
            let new_preview = staging.join("preview.png");
            let new_export = staging.join("final.mp4");
            let output = filmcraft::refresh_outputs(&self.config, &filmcraft_project.path, &new_preview, &new_export).await?;
            install_with_history(&new_preview, &preview.path, &history, &mut installed).await?;
            install_with_history(&new_export, &export.path, &history, &mut installed).await?;
            if let Some((source, staged, previous)) = &title_edit {
                // A desktop save during rendering invalidates the staged edit.
                if tokio::fs::read(source).await? != *previous {
                    return Err(StateError::NativeConflict.into());
                }
                install_with_history(staged, source, &history, &mut installed).await?;
            }
            Ok::<_, anyhow::Error>(output)
        }.await;
        if let Some((_, staged, _)) = title_edit { let _ = tokio::fs::remove_file(staged).await; }
        let _ = tokio::fs::remove_dir_all(&staging).await;
        let (duration, audit) = match rendered {
            Ok(output) => output,
            Err(error) => {
                let mut failures = Vec::new();
                for (path, backup) in installed.into_iter().rev() {
                    if let Err(restore) = restore_from_history(backup, &path).await {
                        failures.push(format!("{}: {restore}", path.display()));
                    }
                }
                return if failures.is_empty() { Err(error) }
                    else { Err(error.context(format!("could not restore artifacts: {}", failures.join("; ")))) };
            }
        };
        manifest.duration_ticks = duration;
        if let Some(video) = manifest.artifacts.iter_mut().find(|artifact| artifact.role == "preview_video") {
            audit.record_in(&mut video.metadata);
        }
        let payload = json!({"filmcraft":filmcraft_project.path,"preview":preview.path,"export":export.path,"history":history,
            "title_change":{"before":before,"after":after}});
        let (manifest, _) = self.store.record(manifest, actor, "effectcraft.title.edit", "已修改原生片头文字并验收成片", payload).await?;
        Ok(manifest)
    }

    pub async fn add_marker_as(&self, target: ProjectTarget, actor: Actor, request: MarkerRequest) -> anyhow::Result<ProjectManifest> {
        let _guard = self.store.lock_writes().await?;
        let manifest = self.store.ready_project_at(target).await?;
        request.validate(manifest.duration_ticks)?;
        let native = manifest.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let result = filmcraft::add_marker(&self.config, &native.path, &request, actor).await?;
        let (manifest, _) = self.store.record(
            manifest, actor, "timeline.marker.add",
            format!("写入审阅标记「{}」", request.name), json!({"request":request,"result":result}),
        ).await?;
        Ok(manifest)
    }

    pub async fn upload_audio(&self, kind: AudioKind, name: String, tags: Vec<String>, extension: String, bytes: &[u8]) -> anyhow::Result<AudioItem> {
        anyhow::ensure!(!bytes.is_empty(), "audio file is empty");
        anyhow::ensure!(bytes.len() <= 256 * 1024 * 1024, "audio file exceeds 256 MiB");
        let extension = extension.to_ascii_lowercase().replace('.', "");
        anyhow::ensure!(["wav", "mp3", "ogg", "flac", "aac", "m4a"].contains(&extension.as_str()), "unsupported audio extension");
        let _guard = self.store.lock_writes().await?;
        let id = Uuid::new_v4();
        let path = self.store.uploads_dir().join(format!("{id}.{extension}"));
        atomic_write(&path, bytes).await?;
        let item = AudioItem {
            id,
            kind,
            name: if name.trim().is_empty() { format!("未命名音频 {id}") } else { name.trim().to_owned() },
            path,
            tags: tags.into_iter().map(|tag| tag.trim().to_owned()).filter(|tag| !tag.is_empty()).take(20).collect(),
            built_in: false,
            created_at: chrono::Utc::now(),
        };
        let mut library = self.store.library().await?;
        library.push(item.clone());
        self.store.save_library(&library).await?;
        Ok(item)
    }

    pub async fn delete_audio(&self, id: Uuid) -> anyhow::Result<()> {
        let _guard = self.store.lock_writes().await?;
        let mut library = self.store.library().await?;
        let item = library.iter().find(|item| item.id == id).ok_or_else(|| anyhow::anyhow!("audio item not found"))?.clone();
        anyhow::ensure!(!item.built_in, "built-in demo audio cannot be deleted");
        let library_id = id.to_string();
        for project in self.store.projects().await? {
            if project.artifacts.iter().any(|artifact| artifact.path == item.path || artifact.metadata.get("library_id") == Some(&library_id)) {
                return Err(StateError::AudioInUse { project_id: project.id, name: project.name }.into());
            }
        }
        library.retain(|existing| existing.id != id);
        self.store.save_library(&library).await?;
        match tokio::fs::remove_file(&item.path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn audio_path(&self, id: Uuid) -> anyhow::Result<PathBuf> {
        let item = self.store.library().await?.into_iter().find(|item| item.id == id)
            .ok_or_else(|| anyhow::anyhow!("audio item not found"))?;
        Ok(item.path)
    }

    pub async fn artifact_path(&self, project_id: Uuid, role: &str) -> anyhow::Result<PathBuf> {
        let project = self.store.project(project_id).await?;
        project.artifact(role).map(|artifact| artifact.path.clone()).ok_or_else(|| anyhow::anyhow!("artifact not found: {role}"))
    }

    pub async fn open_native(&self, project_id: Uuid, engine: &str) -> anyhow::Result<String> {
        let _guard = if engine == "filmcraft" { Some(self.store.lock_reads().await?) } else { None };
        let project = self.store.project(project_id).await?;
        let (desktop, artifact) = match engine {
            "filmcraft" => (self.config.filmcraft.desktop.as_ref(), project.native.filmcraft.as_ref()),
            "effectcraft" => (self.config.effectcraft.desktop.as_ref(), project.native.effectcraft.as_ref()),
            _ => anyhow::bail!("unknown engine"),
        };
        let desktop = desktop.ok_or_else(|| anyhow::anyhow!("{engine} desktop not found"))?;
        let artifact = artifact.ok_or_else(|| anyhow::anyhow!("{engine} project not found"))?;
        Command::new(desktop).arg(&artifact.path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        Ok(format!("已请求 {engine} 打开 {}", artifact.path.display()))
    }

    pub async fn cutecube_animations(&self, query: &str) -> anyhow::Result<serde_json::Value> {
        let config = self.config.cutecube.clone().ok_or_else(|| anyhow::anyhow!("CuteCube MCP is not configured"))?;
        CuteCubeClient::new(config).list_animations(query).await
    }
}

pub(crate) fn overlay_spec(preset: &StylePreset, ticks: i64) -> anyhow::Result<ExportSpec> {
    let rate = preset.canvas.frame_rate;
    let frames = rate.frames_for_ticks(ticks)?;
    anyhow::ensure!(frames > 0, "overlay duration must be positive");
    Ok(ExportSpec { width: preset.canvas.width, height: preset.canvas.height, rate, frames })
}

pub(crate) fn select_audio<'a>(library: &'a [AudioItem], id: Option<Uuid>, fallback: &'a AudioItem) -> anyhow::Result<&'a AudioItem> {
    let Some(id) = id else { return Ok(fallback); };
    library.iter().find(|item| item.id == id && item.kind == fallback.kind)
        .ok_or_else(|| anyhow::anyhow!("selected {:?} item not found: {id}", fallback.kind))
}

async fn install_with_history(source: &Path, target: &Path, history: &Path, installed: &mut Vec<(PathBuf, Option<PathBuf>)>) -> anyhow::Result<()> {
    tokio::fs::create_dir_all(history).await?;
    let backup = history.join(target.file_name().ok_or_else(|| anyhow::anyhow!("artifact has no filename"))?);
    anyhow::ensure!(!backup.exists(), "history already contains {}; recover the earlier render before retrying", backup.display());
    let backup = if target.exists() {
        tokio::fs::rename(target, &backup).await?;
        Some(backup)
    } else { None };
    if let Err(error) = tokio::fs::rename(source, target).await {
        if let Some(backup) = &backup { tokio::fs::rename(backup, target).await?; }
        return Err(error.into());
    }
    installed.push((target.to_path_buf(), backup));
    Ok(())
}

async fn restore_from_history(backup: Option<PathBuf>, target: &Path) -> anyhow::Result<()> {
    if let Some(backup) = backup {
        tokio::fs::rename(backup, target).await?;
    } else if target.exists() {
        tokio::fs::remove_file(target).await?;
    }
    Ok(())
}
