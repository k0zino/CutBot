//! A cover has its own revision history. Once handed off, only PhotoCraft writes the .pcraft.
use std::{io::ErrorKind, path::{Path, PathBuf}, process::Stdio};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::{fs, process::Command};
use uuid::Uuid;

use crate::{adapters::photocraft::{self, Failure}, app::AppState, domain::{Actor, ProjectTarget}, store::{Store, atomic_json}};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Cover {
    pub id: Uuid,
    pub project_id: Uuid,
    pub revision: u64,
    pub source_project_revision: u64,
    pub source_export_revision: u64,
    pub frame: i64,
    pub ticks: i64,
    pub initial_title: String,
    pub actor: Actor,
    pub created_at: DateTime<Utc>,
    pub exported_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub expected_revision: u64,
    pub ticks: i64,
    pub title: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CoverError {
    #[error("请输入 1–18 个字符的单行封面标题。")]
    InvalidTitle,
    #[error("封面或导出版本不存在。")]
    Missing,
    #[error("这张封面的 PNG 已更新到 R{current}。请重新打开封面面板。")]
    Conflict { current: u64 },
    #[error("未能打开 PhotoCraft。可下载 .pcraft，也可安装 PhotoCraft 桌面版后重开 CutBot。")]
    Desktop,
    #[error("无法读取或保存封面。请检查本机数据目录和剩余空间。")]
    Storage,
    #[error(transparent)]
    Engine(#[from] Failure),
}

fn cover_root(store: &Store, project: Uuid) -> PathBuf { store.project_dir(project).join("covers") }
fn cover_dir(store: &Store, project: Uuid, id: Uuid) -> PathBuf { cover_root(store, project).join(id.to_string()) }
fn image_path(dir: &Path, revision: u64) -> PathBuf { dir.join(format!("cover-r{revision}.png")) }
const NATIVE: &str = "cover.pcraft";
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
    if !state.config.photocraft.health.available { return Err(CoverError::Engine(Failure::Unavailable).into()); }
    let video = &project.artifact("preview_video").ok_or(CoverError::Engine(Failure::Video))?.path;
    let export_revision = state.store.operations(project_id).await?.into_iter().rev()
        .find(|op| op.revision <= project.revision && (
            matches!(op.kind.as_str(), "project.compile" | "timeline.render" | "effectcraft.sync" | "effectcraft.title.edit")
            || op.kind == crate::rough_cut::KIND
            || (op.kind == crate::edits::BATCH_KIND && op.payload["receipt"]["media_refreshed"] == true)
        ))
        .ok_or(CoverError::Engine(Failure::Video))?.revision;
    let root = cover_root(&state.store, project_id);
    fs::create_dir_all(&root).await.map_err(|_| CoverError::Storage)?;
    let scratch = stage(&root)?;
    let frame_png = scratch.path().join("frame.png");
    let frame = photocraft::extract(&state.config, &std::path::absolute(video).map_err(|_| CoverError::Storage)?,
        &frame_png, request.ticks, project.duration_ticks).await.map_err(CoverError::from)?;
    let document = scratch.path().join(NATIVE);
    photocraft::compose(&state.config, &frame_png, &document, title).await.map_err(CoverError::from)?;
    fs::remove_file(&frame_png).await.map_err(|_| CoverError::Storage)?;
    photocraft::export(&state.config, &document, &image_path(scratch.path(), 1), false).await.map_err(CoverError::from)?;
    let now = Utc::now();
    let cover = Cover {
        id: Uuid::new_v4(), project_id, revision: 1, source_project_revision: project.revision, source_export_revision: export_revision,
        frame: frame.index, ticks: frame.ticks, initial_title: title.into(), actor: Actor::Human, created_at: now, exported_at: now,
    };
    atomic_json(&scratch.path().join(RECEIPT), &cover).await.map_err(|_| CoverError::Storage)?;
    fs::rename(scratch.path(), cover_dir(&state.store, project_id, cover.id)).await.map_err(|_| CoverError::Storage)?;
    Ok(cover)
}

pub async fn export(state: &AppState, project: Uuid, id: Uuid, expected_revision: u64) -> anyhow::Result<Cover> {
    let _guard = state.store.lock_writes().await?;
    let mut cover = read(&state.store, project, id).await?;
    if expected_revision != cover.revision { return Err(CoverError::Conflict { current: cover.revision }.into()); }
    let dir = cover_dir(&state.store, project, id);
    let scratch = stage(&dir)?;
    let png = scratch.path().join("cover.png");
    let native = std::path::absolute(dir.join(NATIVE)).map_err(|_| CoverError::Storage)?;
    // We never write to this file after handing it off. Reopening reads the saved document,
    // not the current desktop tab. The user saves and closes it before requesting a snapshot.
    photocraft::export(&state.config, &native, &png, true).await.map_err(CoverError::from)?;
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
    let path = file(&state.store, project, id, "project", None).await?;
    let desktop = state.config.photocraft.desktop.as_deref().ok_or(CoverError::Desktop)?;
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
    let dir = cover_dir(store, project, id);
    let path = match (kind, revision) {
        ("project", None) => dir.join(NATIVE),
        ("image", Some(revision)) if (1..=cover.revision).contains(&revision) => image_path(&dir, revision),
        _ => return Err(CoverError::Missing.into()),
    };
    if !fs::symlink_metadata(&path).await.is_ok_and(|meta| meta.is_file()) { return Err(CoverError::Missing.into()); }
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
