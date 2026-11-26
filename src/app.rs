use std::{path::{Path, PathBuf}, process::Stdio, sync::Arc};

use serde::Serialize;
use serde_json::json;
use tokio::{process::Command, sync::Mutex};
use uuid::Uuid;

use cutbot_harness::providers::{ModelRequest, ModelResponse, ProviderRegistry, ProviderStatus, RunBudget};

use crate::{
    adapters::{cutecube::{CuteCubeClient, RenderedAnimation}, effectcraft, filmcraft::{self, FilmCraftInput}, media::{self, DemoMedia}},
    config::{Config, Health},
    domain::{Actor, Artifact, AudioItem, AudioKind, Bootstrap, DemoRequest, MarkerRequest, ProjectManifest, ProjectStatus, StylePreset},
    presets,
    store::{atomic_write, Store},
};

pub struct AppState {
    pub config: Config,
    pub store: Store,
    presets: Vec<StylePreset>,
    demo_media: DemoMedia,
    pub providers: Arc<ProviderRegistry>,
    generation_lock: Mutex<()>,
    library_lock: Mutex<()>,
}

#[derive(Debug, Serialize)]
pub struct CompileReceipt {
    pub project_id: Uuid,
    pub clips: usize,
    pub effectcraft_project: PathBuf,
    pub filmcraft_project: PathBuf,
    pub preview_video: PathBuf,
    pub cutecube_job: Option<String>,
}

impl AppState {
    pub async fn new(config: Config) -> anyhow::Result<Arc<Self>> {
        let store = Store::new(config.data_dir.clone());
        store.init().await?;
        let demo_media = media::ensure_demo_media(&config, &store).await?;
        let providers = ProviderRegistry::load(&config.root).await?;
        let presets = presets::presets();
        for preset in &presets { preset.validate()?; }
        Ok(Arc::new(Self {
            config,
            store,
            presets,
            demo_media,
            providers,
            generation_lock: Mutex::new(()),
            library_lock: Mutex::new(()),
        }))
    }

    pub fn health(&self) -> Health { self.config.health() }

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

    pub async fn context(&self) -> anyhow::Result<serde_json::Value> {
        let project = self.store.current_project().await?;
        let operations = match &project {
            Some(project) => self.store.operations(project.id).await?,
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

    pub async fn inspect_filmcraft(&self) -> anyhow::Result<serde_json::Value> {
        let project = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        let native = project.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let sequence = filmcraft::inspect(&self.config, &native.path).await?;
        Ok(json!({"project_id": project.id, "revision": project.revision, "path": native.path, "sequence": sequence}))
    }

    pub async fn inspect_effectcraft(&self) -> anyhow::Result<serde_json::Value> {
        let project = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        let native = project.native.effectcraft.as_ref().ok_or_else(|| anyhow::anyhow!("EffectCraft project is missing"))?;
        let info = effectcraft::inspect(&self.config, &native.path).await?;
        Ok(json!({"project_id": project.id, "revision": project.revision, "path": native.path, "info": info}))
    }

    pub async fn refresh_timeline_outputs_as(&self, actor: Actor) -> anyhow::Result<ProjectManifest> {
        let _guard = self.generation_lock.lock().await;
        let manifest = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        anyhow::ensure!(manifest.status == ProjectStatus::Ready, "project is not ready");
        let native = manifest.native.filmcraft.clone().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let preview = manifest.artifact("preview_image").cloned().ok_or_else(|| anyhow::anyhow!("preview image is missing"))?;
        let export = manifest.artifact("preview_video").cloned().ok_or_else(|| anyhow::anyhow!("preview video is missing"))?;
        filmcraft::refresh_outputs(&self.config, &native.path, &preview.path, &export.path).await?;
        let (manifest, _) = self.store.record(
            manifest, actor, "timeline.render",
            "已从当前 .fcproj 重新生成预览与成片",
            json!({"preview":preview.path,"export":export.path}),
        ).await?;
        Ok(manifest)
    }

    pub async fn bootstrap(&self) -> anyhow::Result<Bootstrap> {
        let project = self.store.current_project().await?;
        let operations = match &project {
            Some(project) => self.store.operations(project.id).await?,
            None => vec![],
        };
        Ok(Bootstrap {
            presets: self.presets.clone(),
            library: self.store.library().await?,
            project,
            operations,
            health: self.health(),
        })
    }

    pub async fn generate_demo(&self, request: DemoRequest) -> anyhow::Result<ProjectManifest> {
        let _guard = self.generation_lock.lock().await;
        self.validate_request(&request)?;
        let preset = self.presets.iter().find(|preset| preset.id == request.preset_id)
            .cloned().ok_or_else(|| anyhow::anyhow!("unknown preset: {}", request.preset_id))?;
        let library = self.store.library().await?;
        let music = request.music_id.and_then(|id| library.iter().find(|item| item.id == id && item.kind == AudioKind::Music))
            .unwrap_or(&self.demo_media.music).clone();
        let sfx = request.sfx_id.and_then(|id| library.iter().find(|item| item.id == id && item.kind == AudioKind::Sfx))
            .unwrap_or(&self.demo_media.sfx).clone();

        let cutecube = if request.use_cutecube {
            let config = self.config.cutecube.clone().ok_or_else(|| anyhow::anyhow!("CuteCube MCP is not configured"))?;
            let rate = preset.canvas.frame_rate;
            anyhow::ensure!(rate.num % rate.den == 0, "CuteCube demo requires a whole-number frame rate");
            let fps = rate.num / rate.den;
            anyhow::ensure!([24, 25, 30, 50, 60].contains(&fps), "CuteCube does not support fps {fps}");
            anyhow::ensure!([540, 720, 1080, 1440, 2160].contains(&preset.canvas.height), "CuteCube does not support output height {}", preset.canvas.height);
            let client = CuteCubeClient::new(config);
            let rendered = client.render(
                request.cutecube_template_id,
                preset.canvas.height,
                fps,
            ).await?;
            Some(rendered)
        } else {
            None
        };

        let mut manifest = self.store.create_project(&request, preset.duration_ticks()).await?;
        let project_dir = self.store.project_dir(manifest.id);
        let compile = self.compile_project(&request, &preset, &project_dir, &music, &sfx, cutecube.as_ref()).await;
        match compile {
            Ok((artifacts, filmcraft_project, effectcraft_project, receipt)) => {
                manifest.artifacts = artifacts;
                manifest.native.filmcraft = Some(filmcraft_project);
                manifest.native.effectcraft = Some(effectcraft_project);
                manifest.status = ProjectStatus::Ready;
                self.store.save_project(&manifest).await?;
                let (manifest, _) = self.store.record(
                    manifest,
                    Actor::System,
                    "project.compile",
                    format!("规则编译完成：{} 个时间线 clips，生成 .fcproj 与 .ecproj", receipt.clips),
                    serde_json::to_value(receipt)?,
                ).await?;
                Ok(manifest)
            }
            Err(error) => {
                manifest.status = ProjectStatus::Failed;
                manifest.error = Some(error.to_string());
                self.store.save_project(&manifest).await?;
                self.store.record(manifest, Actor::System, "project.failed", "工程编译失败", json!({"error":error.to_string()})).await?;
                Err(error)
            }
        }
    }

    async fn compile_project(
        &self,
        request: &DemoRequest,
        preset: &StylePreset,
        project_dir: &Path,
        music: &AudioItem,
        sfx: &AudioItem,
        cutecube: Option<&RenderedAnimation>,
    ) -> anyhow::Result<(Vec<Artifact>, Artifact, Artifact, CompileReceipt)> {
        let title = effectcraft::create_title(&self.config, project_dir, preset, &request.title).await?;
        let filmcraft_project = filmcraft::create_project(&self.config, FilmCraftInput {
            project_dir,
            name: &request.name,
            preset,
            source: &self.demo_media.source,
            title_movie: &title.movie.path,
            music,
            sfx,
            cutecube_movie: cutecube.map(|rendered| rendered.path.as_path()),
            cutecube_duration_ticks: cutecube.and_then(RenderedAnimation::duration_ticks),
        }).await?;
        let mut artifacts = vec![
            Artifact {
                role: "source_video".into(), provider: "ffmpeg".into(), path: self.demo_media.source.clone(),
                metadata: [("license".into(), "original synthetic demo media".into())].into_iter().collect(),
            },
            title.movie,
            title.preview,
            Artifact { role: "music".into(), provider: "user_library".into(), path: music.path.clone(), metadata: [("library_id".into(), music.id.to_string())].into_iter().collect() },
            Artifact { role: "sfx".into(), provider: "user_library".into(), path: sfx.path.clone(), metadata: [("library_id".into(), sfx.id.to_string())].into_iter().collect() },
        ];
        if let Some(rendered) = cutecube {
            let mut metadata: std::collections::BTreeMap<String, String> = [("job_id".into(), rendered.job_id.clone()), ("template_id".into(), request.cutecube_template_id.to_string())].into_iter().collect();
            if let Some(frames) = rendered.frames { metadata.insert("frames".into(), frames.to_string()); }
            if let Some(ticks) = rendered.duration_ticks() { metadata.insert("duration_ticks".into(), ticks.to_string()); }
            artifacts.push(Artifact {
                role: "cutecube_animation".into(), provider: "cutecube".into(), path: rendered.path.clone(),
                metadata,
            });
        }
        artifacts.push(filmcraft_project.preview.clone());
        artifacts.push(filmcraft_project.export.clone());
        let receipt = CompileReceipt {
            project_id: project_dir.file_name().and_then(|name| name.to_str()).unwrap_or_default().parse()?,
            clips: filmcraft_project.clip_count,
            effectcraft_project: title.project.path.clone(),
            filmcraft_project: filmcraft_project.project.path.clone(),
            preview_video: filmcraft_project.export.path.clone(),
            cutecube_job: cutecube.map(|rendered| rendered.job_id.clone()),
        };
        Ok((artifacts, filmcraft_project.project, title.project, receipt))
    }

    fn validate_request(&self, request: &DemoRequest) -> anyhow::Result<()> {
        anyhow::ensure!(!request.name.trim().is_empty() && request.name.len() <= 120, "project name must contain 1–120 bytes");
        anyhow::ensure!(request.title.len() <= 160, "title is too long");
        anyhow::ensure!(request.brief.len() <= 8_000, "brief is too long");
        Ok(())
    }

    pub async fn sync_effectcraft(&self) -> anyhow::Result<ProjectManifest> {
        self.sync_effectcraft_as(Actor::Human).await
    }

    pub async fn sync_effectcraft_as(&self, actor: Actor) -> anyhow::Result<ProjectManifest> {
        let _guard = self.generation_lock.lock().await;
        let manifest = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        anyhow::ensure!(manifest.status == ProjectStatus::Ready, "project is not ready");
        let effectcraft_project = manifest.native.effectcraft.clone().ok_or_else(|| anyhow::anyhow!("EffectCraft project is missing"))?;
        let filmcraft_project = manifest.native.filmcraft.clone().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let title_movie = manifest.artifact("title_alpha").cloned().ok_or_else(|| anyhow::anyhow!("title movie is missing"))?;
        let title_preview = manifest.artifact("title_preview").cloned().ok_or_else(|| anyhow::anyhow!("title preview is missing"))?;
        let preview = manifest.artifact("preview_image").cloned().ok_or_else(|| anyhow::anyhow!("preview image is missing"))?;
        let export = manifest.artifact("preview_video").cloned().ok_or_else(|| anyhow::anyhow!("preview video is missing"))?;
        let project_dir = self.store.project_dir(manifest.id);
        let history = project_dir.join("history").join(format!("revision-{}", manifest.revision + 1));
        let nonce = Uuid::new_v4();
        let new_movie = project_dir.join(format!(".title-{nonce}.mov"));
        let new_title_preview = project_dir.join(format!(".title-preview-{nonce}.png"));
        let new_preview = project_dir.join(format!(".preview-{nonce}.png"));
        let new_export = project_dir.join(format!(".final-{nonce}.mp4"));

        effectcraft::render_project(&self.config, &effectcraft_project.path, &new_movie, &new_title_preview).await?;
        let title_backup = install_with_history(&new_movie, &title_movie.path, &history).await?;
        if let Err(error) = filmcraft::refresh_outputs(&self.config, &filmcraft_project.path, &new_preview, &new_export).await {
            restore_from_history(title_backup, &title_movie.path).await?;
            return Err(error);
        }
        install_with_history(&new_preview, &preview.path, &history).await?;
        install_with_history(&new_export, &export.path, &history).await?;
        install_with_history(&new_title_preview, &title_preview.path, &history).await?;
        let (manifest, _) = self.store.record(
            manifest,
            actor,
            "effectcraft.sync",
            "已从保存的 .ecproj 重渲透明动效，并同步到 FilmCraft 时间线",
            json!({"effectcraft":effectcraft_project.path,"filmcraft":filmcraft_project.path,"history":history}),
        ).await?;
        Ok(manifest)
    }

    pub async fn add_marker(&self, request: MarkerRequest) -> anyhow::Result<ProjectManifest> {
        self.add_marker_as(Actor::Human, request).await
    }

    pub async fn add_marker_as(&self, actor: Actor, request: MarkerRequest) -> anyhow::Result<ProjectManifest> {
        let _guard = self.generation_lock.lock().await;
        let manifest = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        anyhow::ensure!(manifest.status == ProjectStatus::Ready, "project is not ready");
        anyhow::ensure!(request.ticks >= 0 && request.ticks <= manifest.duration_ticks, "marker is outside the timeline");
        let native = manifest.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        let result = filmcraft::add_marker(&self.config, &native.path, &request).await?;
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
        let _guard = self.library_lock.lock().await;
        let mut library = self.store.library().await?;
        library.push(item.clone());
        self.store.save_library(&library).await?;
        Ok(item)
    }

    pub async fn delete_audio(&self, id: Uuid) -> anyhow::Result<()> {
        let _guard = self.library_lock.lock().await;
        let mut library = self.store.library().await?;
        let item = library.iter().find(|item| item.id == id).ok_or_else(|| anyhow::anyhow!("audio item not found"))?.clone();
        anyhow::ensure!(!item.built_in, "built-in demo audio cannot be deleted");
        if let Some(project) = self.store.current_project().await? {
            anyhow::ensure!(!project.artifacts.iter().any(|artifact| artifact.path == item.path), "audio is used by the current project");
        }
        library.retain(|existing| existing.id != id);
        self.store.save_library(&library).await?;
        tokio::fs::remove_file(&item.path).await?;
        Ok(())
    }

    pub async fn audio_path(&self, id: Uuid) -> anyhow::Result<PathBuf> {
        let item = self.store.library().await?.into_iter().find(|item| item.id == id)
            .ok_or_else(|| anyhow::anyhow!("audio item not found"))?;
        Ok(item.path)
    }

    pub async fn artifact_path(&self, role: &str) -> anyhow::Result<PathBuf> {
        let project = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        project.artifact(role).map(|artifact| artifact.path.clone()).ok_or_else(|| anyhow::anyhow!("artifact not found: {role}"))
    }

    pub async fn open_native(&self, engine: &str) -> anyhow::Result<String> {
        let project = self.store.current_project().await?.ok_or_else(|| anyhow::anyhow!("no current project"))?;
        let (desktop, artifact) = match engine {
            "filmcraft" => (self.config.filmcraft_desktop.as_ref(), project.native.filmcraft.as_ref()),
            "effectcraft" => (self.config.effectcraft_desktop.as_ref(), project.native.effectcraft.as_ref()),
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

async fn install_with_history(source: &Path, target: &Path, history: &Path) -> anyhow::Result<Option<PathBuf>> {
    tokio::fs::create_dir_all(history).await?;
    let backup = target.file_name().map(|name| history.join(name));
    if target.exists() {
        tokio::fs::rename(target, backup.as_ref().unwrap()).await?;
    }
    if let Err(error) = tokio::fs::rename(source, target).await {
        if let Some(backup) = &backup { tokio::fs::rename(backup, target).await?; }
        return Err(error.into());
    }
    Ok(backup)
}

async fn restore_from_history(backup: Option<PathBuf>, target: &Path) -> anyhow::Result<()> {
    if let Some(backup) = backup {
        if target.exists() { tokio::fs::remove_file(target).await?; }
        tokio::fs::rename(backup, target).await?;
    }
    Ok(())
}
