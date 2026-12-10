//! Project-local media. Originals and thumbnails are staged before publishing the manifest.
use std::{collections::BTreeMap, path::{Path, PathBuf}, process::Stdio, time::Duration};

use axum::extract::Multipart;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::{fs, io::AsyncWriteExt, sync::Semaphore, time::timeout};
use uuid::Uuid;

use crate::{
    adapters::{process::headless, rough_cut_media::duration_ticks},
    app::AppState, config::Config,
    domain::{Actor, Artifact, DemoRequest, ProjectManifest, ProjectStatus, StateError},
    store::atomic_write,
};

pub const MAX_FILE: usize = 16 * 1024 * 1024 * 1024;
static DECODERS: Semaphore = Semaphore::const_new(2);

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Invalid(pub &'static str);

pub async fn create(state: &AppState, name: String) -> anyhow::Result<ProjectManifest> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err(Invalid("请填写 1 至 120 个字的工程名称").into());
    }
    let _guard = state.store.lock_writes().await?;
    let project = state.store.create_project(&DemoRequest {
        name: name.into(), preset_id: "blank".into(), brief: String::new(), ..Default::default()
    }, 0).await?;
    state.store.set_current(project.id).await?;
    Ok(project)
}

fn format(ext: &str) -> Result<(&'static str, &'static str), Invalid> {
    Ok(match ext {
        "jpg" | "jpeg" => ("image", "image2,jpeg_pipe"),
        "png" => ("image", "image2,png_pipe"),
        "webp" => ("image", "image2,webp_pipe"),
        "mp4" | "mov" | "m4v" => ("video", "mov"),
        "webm" | "mkv" => ("video", "matroska,webm"),
        "wav" => ("audio", "wav"),
        "mp3" => ("audio", "mp3"),
        "flac" => ("audio", "flac"),
        "ogg" | "opus" => ("audio", "ogg"),
        "m4a" => ("audio", "mov"),
        "aac" => ("audio", "aac"),
        _ => return Err(Invalid("暂不支持此文件格式")),
    })
}

pub fn is_source(role: &str) -> bool {
    role.starts_with("asset_") || role.starts_with("source_video") || role.starts_with("source_audio")
        || matches!(role, "music" | "sfx" | "title_alpha" | "effectcraft_highlight" | "cutecube_animation")
}

async fn inspect(config: &Config, path: &Path, kind: &str, demuxer: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let probe = headless(&config.ffprobe)
        .args(["-v", "error", "-protocol_whitelist", "file", "-format_whitelist", demuxer,
            "-select_streams", if kind == "audio" { "a:0" } else { "V:0" },
            "-show_entries", "stream=width,height,time_base,duration_ts", "-of", "json", "-i"])
        .arg(path).output();
    let result = timeout(Duration::from_secs(20), probe).await??;
    let invalid = Invalid("无法读出素材，请检查文件格式和内容");
    if !result.status.success() { return Err(invalid.into()); }
    let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
    let stream = data["streams"].get(0).ok_or(invalid)?;
    let mut info = BTreeMap::new();
    if kind != "audio" {
        let width = stream["width"].as_u64().unwrap_or_default();
        let height = stream["height"].as_u64().unwrap_or_default();
        if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) || width * height > 64_000_000 {
            return Err(Invalid("无法读取素材尺寸，或画面超过 6400 万像素").into());
        }
        info.insert("width".into(), width.to_string());
        info.insert("height".into(), height.to_string());
    }
    if kind != "image" && let Some(ticks) = duration_ticks(stream) {
        info.insert("duration_ticks".into(), ticks.to_string());
    }
    Ok(info)
}

async fn make_thumb(config: &Config, path: &Path, kind: &str, demuxer: &str) -> anyhow::Result<Vec<u8>> {
    let mut cmd = headless(&config.ffmpeg);
    cmd.args(["-v", "error", "-nostdin", "-protocol_whitelist", "file",
        "-format_whitelist", demuxer, "-threads", "2"]);
    if kind == "audio" { cmd.args(["-t", "30"]); }
    cmd.arg("-i").arg(path);
    if kind == "audio" {
        cmd.args(["-filter_complex_threads", "1", "-filter_complex",
            "[0:a:0]aresample=8000,aformat=channel_layouts=mono,apad=whole_len=384,showwavespic=s=384x160:colors=0x68d8be:scale=sqrt[v]", "-map", "[v]"]);
    } else {
        let mut filter = String::from("scale=384:216:force_original_aspect_ratio=decrease");
        if kind == "video" { filter.push_str(",thumbnail=12"); }
        cmd.args(["-map", "0:V:0", "-filter_threads", "1", "-vf", &filter]);
    }
    let output = timeout(Duration::from_secs(30), cmd.args(["-frames:v", "1", "-threads", "1",
        "-an", "-sn", "-dn", "-c:v", "png", "-f", "image2pipe", "-"]).output()).await??;
    if !output.status.success() || !output.stdout.starts_with(b"\x89PNG") {
        return Err(Invalid("素材解码失败，无法生成缩略图").into());
    }
    Ok(output.stdout)
}

pub async fn import(state: &AppState, id: Uuid, mut form: Multipart) -> anyhow::Result<Artifact> {
    let directory = fs::canonicalize(state.store.project_dir(id)).await?;
    let work = tempfile::tempdir_in(&directory)?;
    let mut field = form.next_field().await?.ok_or(Invalid("请选择素材文件"))?;
    let name = field.file_name()
        .filter(|name| name.len() <= 512 && !name.contains(['/', '\\']) && !name.chars().any(char::is_control))
        .ok_or(Invalid("无效的文件名"))?.to_owned();
    let ext = name.rsplit_once('.').ok_or(Invalid("文件缺少扩展名"))?.1.to_ascii_lowercase();
    let (kind, demuxer) = format(&ext)?;
    let original = work.path().join(format!("original.{ext}"));
    let mut file = fs::File::create(&original).await?;
    let mut hash = Sha256::new();
    let mut size = 0;
    while let Some(chunk) = field.chunk().await.map_err(|_| Invalid("导入中断或文件超过 16 GiB"))? {
        size += chunk.len();
        if size > MAX_FILE { return Err(Invalid("单个素材上限为 16 GiB").into()); }
        hash.update(&chunk);
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);
    drop(field);
    if form.next_field().await?.is_some() { return Err(Invalid("每次请求只能导入一个素材").into()); }
    let role = format!("asset_{:x}", hash.finalize());
    let _permit = DECODERS.acquire().await?;
    let mut metadata = inspect(&state.config, &original, kind, demuxer).await?;
    let thumb = make_thumb(&state.config, &original, kind, demuxer).await?;
    metadata.insert("kind".into(), kind.into());
    metadata.insert("size".into(), size.to_string());
    metadata.insert("name".into(), name.clone());

    let _guard = state.store.lock_writes().await?;
    let mut project = state.store.project(id).await?;
    if !project.is_blank() && project.status != ProjectStatus::Ready {
        return Err(StateError::ProjectNotReady(id).into());
    }
    if let Some(existing) = project.artifact(&role) { return Ok(existing.clone()); }
    let assets = directory.join("assets");
    fs::create_dir_all(&assets).await?;
    let path = assets.join(format!("{role}.{ext}"));
    atomic_write(&assets.join(format!("{role}.thumb.png")), &thumb).await?;
    fs::rename(&original, &path).await?;
    let item = Artifact { role, path, metadata, provider: "import".into() };
    project.artifacts.push(item.clone());
    state.store.record_with_replacements(project, Actor::Human, "media.import",
        format!("导入 {name}"), json!({"role": item.role}), &[]).await?;
    Ok(item)
}

// Cache derived files beside imports. Native editor outputs can change in place,
// so keep their cache entries separate and include the original modification time.
async fn preview_paths(state: &AppState, id: Uuid, role: &str, suffix: &str) -> anyhow::Result<(PathBuf, PathBuf)> {
    if !is_source(role) { return Err(Invalid("无效的素材").into()); }
    let path = state.artifact_path(id, role).await?;
    let derived = if role.starts_with("asset_") {
        path.with_extension(suffix)
    } else {
        let meta = fs::metadata(&path).await?;
        let key = Sha256::digest(format!("{role}:{:?}:{}", meta.modified()?, meta.len()));
        let cache = state.store.project_dir(id).join("media-previews");
        fs::create_dir_all(&cache).await?;
        cache.join(format!("{key:x}.{suffix}"))
    };
    Ok((path, derived))
}

pub async fn thumbnail(state: &AppState, id: Uuid, role: &str) -> anyhow::Result<PathBuf> {
    let (path, thumb) = preview_paths(state, id, role, "thumb.png").await?;
    if !fs::try_exists(&thumb).await? {
        let _permit = DECODERS.acquire().await?;
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let (kind, demuxer) = format(&ext)?;
        atomic_write(&thumb, &make_thumb(&state.config, &path, kind, demuxer).await?).await?;
    }
    Ok(thumb)
}

// Chromium can't decode some camera and editing codecs (e.g. ProRes).
// Generate a viewing copy only when the original fails to play.
pub async fn proxy(state: &AppState, id: Uuid, role: &str) -> anyhow::Result<PathBuf> {
    let (path, target) = preview_paths(state, id, role, "proxy.mp4").await?;
    if fs::try_exists(&target).await? { return Ok(target); }
    let _permit = DECODERS.acquire().await?;
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    let (kind, demuxer) = format(&ext)?;
    if kind != "video" { return Err(Invalid("请选择视频素材").into()); }
    let scratch = tempfile::tempdir_in(state.store.project_dir(id))?;
    let video = scratch.path().join("preview.mp4");
    let encode = headless(&state.config.ffmpeg)
        .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file",
            "-format_whitelist", demuxer, "-threads", "2", "-i"])
        .arg(&path)
        .args(["-map", "0:V:0", "-map", "0:a:0?", "-filter_threads", "1",
            "-vf", "scale=960:960:force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-pix_fmt", "yuv420p", "-c:v", "libx264", "-preset", "veryfast", "-threads", "2",
            "-c:a", "aac", "-movflags", "+faststart"])
        .arg(&video)
        // The result is the MP4 file, not stdout. A long or damaged recording can
        // produce gigabytes of diagnostics; output() would retain all of them in
        // the core process and can get the whole desktop session OOM-killed.
        .stdout(Stdio::null()).stderr(Stdio::null()).status();
    match timeout(Duration::from_secs(300), encode).await {
        Ok(Ok(status)) if status.success() => {}
        Ok(_) => return Err(Invalid("生成播放副本失败").into()),
        Err(_) => return Err(Invalid("生成播放副本超时，请尝试较短的素材").into()),
    }
    fs::rename(video, &target).await?;
    Ok(target)
}
