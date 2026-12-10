//! Covers have their own revision history. The desktop editor owns the saved native document.
use std::{io::ErrorKind, path::{Path, PathBuf}, process::Stdio};

use chrono::{DateTime, Utc};
use cutbot_harness::providers::ProviderError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{fs, process::Command};
use uuid::Uuid;

use crate::{
    adapters::{cover_media::{self, Failure}, gimp, photocraft}, app::AppState, config::Config,
    domain::{Actor, ProjectTarget}, engines::{InstalledCraft, is_executable}, store::{Store, atomic_json},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Editor {
    #[default]
    Photocraft,
    Gimp,
}

impl Editor {
    fn native_file(self) -> &'static str {
        match self { Self::Photocraft => "cover.pcraft", Self::Gimp => "cover.xcf" }
    }

    fn installed(self, config: &Config) -> &InstalledCraft {
        match self { Self::Photocraft => &config.photocraft, Self::Gimp => &config.gimp }
    }

    fn require_cli(self, config: &Config) -> Result<(), CoverError> {
        if self.installed(config).health.available { return Ok(()); }
        Err(Failure::Unavailable(match self { Self::Photocraft => "PhotoCraft CLI", Self::Gimp => "带 Python-Fu 的 GIMP 3" }).into())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cover {
    pub id: Uuid,
    pub project_id: Uuid,
    pub revision: u64,
    pub source_project_revision: u64,
    #[serde(default)]
    pub editor: Editor,
    #[serde(flatten)]
    source: Source,
    pub initial_title: String,
    pub actor: Actor,
    pub created_at: DateTime<Utc>,
    pub exported_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
enum Source {
    Frame { source_export_revision: u64, frame: i64, ticks: i64 },
    Generated { generation: Generation },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Generation {
    provider: String,
    model: String,
    background_sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub expected_revision: u64,
    pub ticks: i64,
    pub title: String,
    #[serde(default)]
    pub editor: Editor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generate {
    pub expected_revision: u64,
    pub title: String,
    pub editor: Editor,
    pub provider: String,
    pub model: String,
    pub prompt: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CoverError {
    #[error("请输入 1–18 个字符的单行封面标题。")]
    InvalidTitle,
    #[error("请输入 1–1000 个字符的图片描述。")]
    InvalidPrompt,
    #[error("封面或导出版本不存在。")]
    Missing,
    #[error("这张封面的 PNG 已更新到 R{current}。请重新打开封面面板。")]
    Conflict { current: u64 },
    #[error("未能打开封面编辑器。请检查桌面版安装，或下载原生文档。")]
    Desktop,
    #[error("选中的生图模型不可用。请检查服务配置后重新打开封面面板。")]
    ImageProvider,
    #[error("生图服务未返回可用图片。请检查模型权限、余额或服务状态。")]
    Generation,
    #[error("无法读取或保存封面。请检查本机数据目录和剩余空间。")]
    Storage,
    #[error(transparent)]
    Engine(#[from] Failure),
}

fn cover_root(store: &Store, project: Uuid) -> PathBuf { store.project_dir(project).join("covers") }
fn cover_dir(store: &Store, project: Uuid, id: Uuid) -> PathBuf { cover_root(store, project).join(id.to_string()) }
fn image_path(dir: &Path, revision: u64) -> PathBuf { dir.join(format!("cover-r{revision}.png")) }
const BACKGROUND: &str = "background.png";
const RECEIPT: &str = "cover.json";

pub async fn list(store: &Store, project: Uuid) -> anyhow::Result<Vec<Cover>> {
    store.project(project).await?;
    let mut entries = match fs::read_dir(cover_root(store, project)).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(CoverError::Storage.into()),
    };
    let mut covers = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(|_| CoverError::Storage)? {
        let Some(id) = entry.file_name().to_str().and_then(|value| Uuid::parse_str(value).ok()) else { continue; };
        if !entry.file_type().await.map_err(|_| CoverError::Storage)?.is_dir() { continue; }
        match read(store, project, id).await {
            Ok(cover) => covers.push(cover),
            Err(CoverError::Missing) => (),
            Err(error) => return Err(error.into()),
        }
    }
    covers.sort_by_key(|cover| std::cmp::Reverse(cover.created_at));
    Ok(covers)
}

fn title(value: &str) -> Result<&str, CoverError> {
    let value = value.trim();
    if !(1..=18).contains(&value.chars().count()) || value.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(CoverError::InvalidTitle);
    }
    Ok(value)
}

pub async fn create(state: &AppState, project_id: Uuid, request: Create) -> anyhow::Result<Cover> {
    let title = title(&request.title)?;
    let _guard = state.store.lock_writes().await?;
    let target = ProjectTarget { project_id, expected_revision: request.expected_revision };
    let project = state.store.ready_project_at(target).await?;
    request.editor.require_cli(&state.config)?;
    let video = &project.artifact("preview_video").ok_or(CoverError::Engine(Failure::Video))?.path;
    let export_revision = state.store.operations(project_id).await?.into_iter().rev()
        .find(|op| op.revision <= project.revision && (
            matches!(op.kind.as_str(), "project.compile" | "timeline.render" | "effectcraft.sync" | "effectcraft.title.edit")
             || op.kind == crate::rough_cut::KIND
             || op.kind == crate::narration::KIND
            || (op.kind == crate::edits::BATCH_KIND && op.payload["receipt"]["media_refreshed"] == true)
        ))
        .ok_or(CoverError::Engine(Failure::Video))?.revision;
    let scratch = prepare(&state.store, project_id).await?;
    let frame = cover_media::extract(&state.config, &std::path::absolute(video).map_err(|_| CoverError::Storage)?,
        &scratch.path().join(BACKGROUND), request.ticks, project.duration_ticks).await.map_err(CoverError::from)?;
    let source = Source::Frame { source_export_revision: export_revision, frame: frame.index, ticks: frame.ticks };
    publish(state, target, request.editor, title, source, &scratch).await
}

pub async fn generate(state: &AppState, project_id: Uuid, request: Generate) -> anyhow::Result<Cover> {
    let title = title(&request.title)?;
    let prompt = request.prompt.trim();
    if !(1..=1000).contains(&prompt.chars().count()) { return Err(CoverError::InvalidPrompt.into()); }
    let target = ProjectTarget { project_id, expected_revision: request.expected_revision };
    let scratch = {
        let _guard = state.store.lock_writes().await?;
        state.store.ready_project_at(target).await?;
        request.editor.require_cli(&state.config)?;
        if !is_executable(&state.config.ffmpeg) { return Err(CoverError::from(Failure::Unavailable("FFmpeg")).into()); }
        prepare(&state.store, project_id).await?
    };
    let prompt = format!("Create a landscape video cover background. Keep the main subject in the center and leave space for a title at the lower left. Do not render text or logos. Visual brief:\n{prompt}");
    let png = state.providers().generate_image(&request.provider, &request.model, &prompt).await.map_err(|error| match error {
        ProviderError::Capability(_) | ProviderError::Configuration(_) => CoverError::ImageProvider,
        _ => CoverError::Generation,
    })?;
    let original = scratch.path().join("generated.png");
    fs::write(&original, png).await.map_err(|_| CoverError::Storage)?;
    let background = scratch.path().join(BACKGROUND);
    cover_media::normalize_background(&state.config, &original, &background).await.map_err(CoverError::from)?;
    fs::remove_file(original).await.map_err(|_| CoverError::Storage)?;
    let bytes = fs::read(&background).await.map_err(|_| CoverError::Storage)?;
    let source = Source::Generated { generation: Generation {
        provider: request.provider, model: request.model, background_sha256: format!("{:x}", Sha256::digest(bytes)),
    } };
    let _guard = state.store.lock_writes().await?;
    state.store.ready_project_at(target).await?;
    publish(state, target, request.editor, title, source, &scratch).await
}

async fn prepare(store: &Store, project: Uuid) -> Result<tempfile::TempDir, CoverError> {
    let root = cover_root(store, project);
    fs::create_dir_all(&root).await.map_err(|_| CoverError::Storage)?;
    stage(&root)
}

async fn publish(state: &AppState, target: ProjectTarget, editor: Editor, title: &str, source: Source, scratch: &tempfile::TempDir) -> anyhow::Result<Cover> {
    let generated = matches!(source, Source::Generated { .. });
    let background_name = if generated { "AI background" } else { "Video frame" };
    let background = scratch.path().join(BACKGROUND);
    let document = scratch.path().join(editor.native_file());
    let png = image_path(scratch.path(), 1);
    match editor {
        Editor::Photocraft => {
            photocraft::compose(&state.config, &background, &document, title, background_name).await.map_err(CoverError::from)?;
            photocraft::export(&state.config, &document, &png, false).await.map_err(CoverError::from)?;
        }
        Editor::Gimp => gimp::compose_and_export(&state.config, &background, &document, title, background_name, &png).await.map_err(CoverError::from)?,
    }
    cover_media::verify_png(&state.config, &png).await.map_err(CoverError::from)?;
    if !generated { fs::remove_file(&background).await.map_err(|_| CoverError::Storage)?; }
    let now = Utc::now();
    let cover = Cover {
        id: Uuid::new_v4(), project_id: target.project_id, revision: 1, source_project_revision: target.expected_revision,
        editor, source, initial_title: title.into(), actor: if generated { Actor::Ai } else { Actor::Human },
        created_at: now, exported_at: now,
    };
    atomic_json(&scratch.path().join(RECEIPT), &cover).await.map_err(|_| CoverError::Storage)?;
    fs::rename(scratch.path(), cover_dir(&state.store, target.project_id, cover.id)).await.map_err(|_| CoverError::Storage)?;
    Ok(cover)
}

pub async fn export(state: &AppState, project: Uuid, id: Uuid, expected_revision: u64) -> anyhow::Result<Cover> {
    let _guard = state.store.lock_writes().await?;
    let mut cover = read(&state.store, project, id).await?;
    if expected_revision != cover.revision { return Err(CoverError::Conflict { current: cover.revision }.into()); }
    let dir = cover_dir(&state.store, project, id);
    let scratch = stage(&dir)?;
    let png = scratch.path().join("cover.png");
    let native = std::path::absolute(dir.join(cover.editor.native_file())).map_err(|_| CoverError::Storage)?;
    // We never write to this file after handing it off. Reopening reads the saved document,
    // not the current desktop tab. The user saves and closes it before requesting a snapshot.
    match cover.editor {
        Editor::Photocraft => photocraft::export(&state.config, &native, &png, true).await,
        Editor::Gimp => gimp::export(&state.config, &native, &png).await,
    }.map_err(CoverError::from)?;
    cover_media::verify_png(&state.config, &png).await.map_err(CoverError::from)?;
    cover.revision = cover.revision.checked_add(1).ok_or(CoverError::Storage)?;
    cover.exported_at = Utc::now();
    let destination = image_path(&dir, cover.revision);
    fs::rename(png, &destination).await.map_err(|_| CoverError::Storage)?;
    if atomic_json(&dir.join(RECEIPT), &cover).await.is_err() {
        let _ = fs::remove_file(destination).await;
        return Err(CoverError::Storage.into());
    }
    Ok(cover)
}

pub async fn open(state: &AppState, project: Uuid, id: Uuid) -> anyhow::Result<()> {
    let cover = read(&state.store, project, id).await?;
    let path = cover_file(&state.store, &cover, "project", None).await?;
    let desktop = cover.editor.installed(&state.config).desktop.as_deref().ok_or(CoverError::Desktop)?;
    let mut command = Command::new(desktop);
    command.arg(std::path::absolute(path).map_err(|_| CoverError::Storage)?)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);
    command.spawn().map_err(|_| CoverError::Desktop)?;
    Ok(())
}

pub async fn file(store: &Store, project: Uuid, id: Uuid, kind: &str, revision: Option<u64>) -> anyhow::Result<PathBuf> {
    let cover = read(store, project, id).await?;
    Ok(cover_file(store, &cover, kind, revision).await?)
}

async fn cover_file(store: &Store, cover: &Cover, kind: &str, revision: Option<u64>) -> Result<PathBuf, CoverError> {
    let dir = cover_dir(store, cover.project_id, cover.id);
    let path = match (kind, revision) {
        ("project", None) => dir.join(cover.editor.native_file()),
        ("background", None) if matches!(cover.source, Source::Generated { .. }) => dir.join(BACKGROUND),
        ("image", Some(revision)) if (1..=cover.revision).contains(&revision) => image_path(&dir, revision),
        _ => return Err(CoverError::Missing),
    };
    if !fs::symlink_metadata(&path).await.is_ok_and(|meta| meta.is_file()) { return Err(CoverError::Missing); }
    Ok(path)
}

async fn read(store: &Store, project: Uuid, id: Uuid) -> Result<Cover, CoverError> {
    let path = cover_dir(store, project, id).join(RECEIPT);
    let bytes = match fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(CoverError::Missing),
        Err(_) => return Err(CoverError::Storage),
    };
    let cover: Cover = serde_json::from_slice(&bytes).map_err(|_| CoverError::Storage)?;
    if cover.project_id != project || cover.id != id || cover.revision == 0 { return Err(CoverError::Storage); }
    Ok(cover)
}

fn stage(parent: &Path) -> Result<tempfile::TempDir, CoverError> {
    let parent = std::path::absolute(parent).map_err(|_| CoverError::Storage)?;
    tempfile::Builder::new().prefix(".cover-").tempdir_in(parent).map_err(|_| CoverError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_chinese_and_rejects_overlong_or_multiline_titles() {
        assert_eq!(title("  九宫格配方  ").unwrap(), "九宫格配方");
        for invalid in [" ", "some\ntext", "some\u{2028}text", "0123456789abcdefghi"] {
            assert!(title(invalid).is_err(), "{invalid:?}");
        }
    }
}
