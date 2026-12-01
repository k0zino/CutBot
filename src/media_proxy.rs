use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    adapters::{media, process},
    app::AppState,
    domain::{Artifact, ProjectManifest, ProjectTarget},
    native_state,
    time::RationalRate,
};

const PROFILE: &str = "preview-h264-640x360-v1";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    SourceVideo,
    PreviewVideo,
}

impl Role {
    fn artifact(self, project: &ProjectManifest) -> anyhow::Result<&Artifact> {
        let role = match self {
            Self::SourceVideo => "source_video",
            Self::PreviewVideo => "preview_video",
        };
        project
            .artifact(role)
            .with_context(|| format!("artifact not found: {role}"))
    }
}

#[derive(Serialize)]
pub struct Probe {
    project_id: Uuid,
    revision: u64,
    role: Role,
    sha256: String,
    streams: Value,
}

#[derive(Serialize)]
pub struct Proxy {
    project_id: Uuid,
    revision: u64,
    role: Role,
    source_sha256: String,
    key: String,
    profile: &'static str,
    path: PathBuf,
    streams: Value,
}

pub async fn probe(state: &AppState, target: ProjectTarget, role: Role) -> anyhow::Result<Probe> {
    let _guard = state.store.lock_reads().await?;
    let project = state.store.ready_project_at(target).await?;
    let path = &role.artifact(&project)?.path;
    let sha256 = fingerprint(path).await?;
    let streams = media::probe_streams(&state.config, path).await?;
    anyhow::ensure!(
        fingerprint(path).await? == sha256,
        "media changed during probing"
    );
    Ok(Probe {
        project_id: project.id,
        revision: project.revision,
        role,
        sha256,
        streams: streams["streams"].clone(),
    })
}

pub async fn prepare(state: &AppState, target: ProjectTarget, role: Role) -> anyhow::Result<Proxy> {
    let _guard = state.store.lock_reads().await?;
    let project = state.store.ready_project_at(target).await?;
    let source = &role.artifact(&project)?.path;
    let source_sha256 = fingerprint(source).await?;
    let input = media::probe_streams(&state.config, source).await?;
    let original = video(&input).context("proxy source must contain video")?;
    anyhow::ensure!(
        Timing::read(original).is_some(),
        "proxy source has incomplete frame timing"
    );
    let key = cache_key(state, &source_sha256).await?;
    let directory = state.store.media_dir().join("proxies");
    let path = directory.join(format!("{key}.mp4"));
    let streams = if let Some(probe) = media::probe_streams(&state.config, &path).await.ok()
        && validate_proxy(&input, &probe)
    {
        anyhow::ensure!(
            fingerprint(source).await? == source_sha256,
            "media changed during proxy lookup"
        );
        probe["streams"].clone()
    } else {
        tokio::fs::create_dir_all(&directory).await?;
        let staging = tempfile::Builder::new()
            .suffix(".mp4")
            .tempfile_in(directory)?
            .into_temp_path();
        let args = [
            "-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i", &source.to_string_lossy(),
            "-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn",
            "-vf", "scale=w=min(640\\,iw):h=min(360\\,ih):force_original_aspect_ratio=decrease:force_divisible_by=2",
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "27", "-pix_fmt", "yuv420p",
            "-fps_mode", "passthrough", "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart",
            &staging.to_string_lossy(),
        ].map(str::to_owned);
        process::run(&state.config.ffmpeg, &args)
            .await
            .context("FFmpeg could not encode the preview proxy")?;
        let observed = media::probe_streams(&state.config, &staging).await?;
        anyhow::ensure!(
            validate_proxy(&input, &observed),
            "proxy frame rate, timing or stream format could not be verified"
        );
        anyhow::ensure!(
            fingerprint(source).await? == source_sha256,
            "media changed while creating the proxy"
        );
        staging.persist(&path)?;
        observed["streams"].clone()
    };
    Ok(Proxy {
        project_id: project.id,
        revision: project.revision,
        role,
        source_sha256,
        key,
        profile: PROFILE,
        path,
        streams,
    })
}

pub async fn file(
    state: &AppState,
    target: ProjectTarget,
    role: Role,
    key: &str,
) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(native_state::valid_digest(key), "proxy not found");
    let project = state.store.ready_project_at(target).await?;
    let source = &role.artifact(&project)?.path;
    anyhow::ensure!(
        cache_key(state, &fingerprint(source).await?).await? == key,
        "proxy not found for this media revision"
    );
    Ok(state
        .store
        .media_dir()
        .join("proxies")
        .join(format!("{key}.mp4")))
}

async fn fingerprint(path: &Path) -> anyhow::Result<String> {
    native_state::file_revision(path)
        .await?
        .context("media artifact not found")
}

async fn cache_key(state: &AppState, source: &str) -> anyhow::Result<String> {
    let version = media::ffmpeg_version(&state.config).await?;
    Ok(native_state::digest(
        format!("{PROFILE}\n{source}\n{version}").as_bytes(),
    ))
}

#[derive(PartialEq, Eq)]
struct Timing {
    frames: u64,
    rate: RationalRate,
    start_ticks: i64,
    duration_ticks: i64,
}

impl Timing {
    fn read(stream: &Value) -> Option<Self> {
        let frames = stream["nb_frames"]
            .as_str()?
            .parse()
            .ok()
            .filter(|frames| *frames > 0)?;
        let rate = ratio(stream["avg_frame_rate"].as_str()?)?;
        let time_base = ratio(stream["time_base"].as_str()?)?;
        let clock = RationalRate {
            num: time_base.den,
            den: time_base.num,
        };
        let start_ticks = clock.ticks_for_frames(stream["start_pts"].as_i64()?).ok()?;
        let duration_ticks = clock
            .ticks_for_frames(stream["duration_ts"].as_i64()?)
            .ok()?;
        (duration_ticks > 0).then_some(Self {
            frames,
            rate,
            start_ticks,
            duration_ticks,
        })
    }
}

fn ratio(value: &str) -> Option<RationalRate> {
    let (num, den) = value.split_once('/')?;
    let num = num.parse::<u32>().ok().filter(|number| *number > 0)?;
    let den = den.parse::<u32>().ok().filter(|number| *number > 0)?;
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Some(RationalRate {
        num: num / a,
        den: den / a,
    })
}

fn video(probe: &Value) -> Option<&Value> {
    probe["streams"]
        .as_array()?
        .iter()
        .find(|stream| stream["codec_type"] == "video")
}

fn validate_proxy(input: &Value, output: &Value) -> bool {
    let (Some(original), Some(proxy)) = (video(input), video(output)) else {
        return false;
    };
    let has_audio = |value: &Value| {
        value["streams"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|stream| stream["codec_type"] == "audio")
    };
    let width = proxy["width"].as_u64().unwrap_or_default();
    let height = proxy["height"].as_u64().unwrap_or_default();
    Timing::read(original)
        .zip(Timing::read(proxy))
        .is_some_and(|(a, b)| a == b)
        && proxy["codec_name"] == "h264"
        && proxy["pix_fmt"] == "yuv420p"
        && (1..=640).contains(&width)
        && (1..=360).contains(&height)
        && has_audio(input) == has_audio(output)
}
