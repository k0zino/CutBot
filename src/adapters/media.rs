use std::path::{Path, PathBuf};

use chrono::Utc;
use uuid::Uuid;

use serde_json::Value;

use crate::{adapters::process::{run, run_json}, config::Config, domain::{AudioItem, AudioKind}, store::Store, time::RationalRate};

pub const DEMO_MUSIC_ID: &str = "00000000-0000-0000-0000-000000000001";
pub const DEMO_SFX_ID: &str = "00000000-0000-0000-0000-000000000002";

pub struct DemoMedia {
    pub source: PathBuf,
    pub music: AudioItem,
    pub sfx: AudioItem,
}

pub async fn ensure_demo_media(config: &Config, store: &Store) -> anyhow::Result<DemoMedia> {
    let media = store.media_dir();
    let source = media.join("source.mp4");
    let music_path = media.join("demo-music.wav");
    let sfx_path = media.join("demo-sfx.wav");
    let library = store.library().await?;
    if source.is_file()
        && let Some(music) = library.iter().find(|item| item.built_in && item.id.to_string() == DEMO_MUSIC_ID && item.path.is_file())
        && let Some(sfx) = library.iter().find(|item| item.built_in && item.id.to_string() == DEMO_SFX_ID && item.path.is_file())
    {
        return Ok(DemoMedia { source, music: music.clone(), sfx: sfx.clone() });
    }

    // Most starts are read-only; only initialize missing shared demo assets under the lock.
    let _guard = store.lock_writes().await?;
    if !source.exists() {
        generate_demo_file(config, &[
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "testsrc2=size=960x540:rate=30:duration=6",
            "-f", "lavfi", "-i", "sine=frequency=220:sample_rate=48000:duration=6",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20",
            "-c:a", "aac", "-shortest",
        ], &source).await?;
    }
    if !music_path.exists() {
        generate_demo_file(config, &[
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "aevalsrc=0.07*sin(2*PI*220*t)+0.035*sin(2*PI*330*t)+0.025*sin(2*PI*440*t):s=48000:d=6",
            "-af", "afade=t=in:d=0.5,afade=t=out:st=5.5:d=0.5", "-c:a", "pcm_s16le",
        ], &music_path).await?;
    }
    if !sfx_path.exists() {
        generate_demo_file(config, &[
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "anoisesrc=color=pink:sample_rate=48000:duration=0.35",
            "-af", "highpass=f=700,lowpass=f=5000,volume=0.22,afade=t=out:st=0.08:d=0.27",
            "-c:a", "pcm_s16le",
        ], &sfx_path).await?;
    }

    let now = Utc::now();
    let music = AudioItem {
        id: Uuid::parse_str(DEMO_MUSIC_ID)?,
        kind: AudioKind::Music,
        name: "合成氛围配乐（Demo）".into(),
        path: music_path,
        tags: vec!["ambient".into(), "synth".into(), "energetic".into()],
        built_in: true,
        created_at: now,
    };
    let sfx = AudioItem {
        id: Uuid::parse_str(DEMO_SFX_ID)?,
        kind: AudioKind::Sfx,
        name: "短促转场音效（Demo）".into(),
        path: sfx_path,
        tags: vec!["click".into(), "whoosh".into(), "soft".into()],
        built_in: true,
        created_at: now,
    };
    let mut library = store.library().await?;
    let mut changed = false;
    for item in [&music, &sfx] {
        match library.iter_mut().find(|existing| existing.id == item.id) {
            Some(existing) if existing.path != item.path => { *existing = item.clone(); changed = true; }
            None => { library.push(item.clone()); changed = true; }
            _ => (),
        }
    }
    if changed { store.save_library(&library).await?; }
    Ok(DemoMedia { source, music, sfx })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSpec {
    pub width: u32,
    pub height: u32,
    pub rate: RationalRate,
    pub frames: i64,
}

pub async fn verify_export(config: &Config, file: &Path, spec: ExportSpec) -> anyhow::Result<()> {
    verify_streams(&probe_streams(config, file).await?, spec)
}

pub async fn probe_streams(config: &Config, file: &Path) -> anyhow::Result<Value> {
    run_json(&config.ffprobe, &[
        "-v".into(), "error".into(), "-show_entries".into(),
        "stream=codec_type,codec_name,pix_fmt,width,height,avg_frame_rate,nb_frames,time_base,start_pts,duration_ts".into(),
        "-of".into(), "json".into(), "-i".into(), file.to_string_lossy().into_owned(),
    ]).await
}

pub async fn ffmpeg_version(config: &Config) -> anyhow::Result<String> {
    let output = run(&config.ffmpeg, &["-version".into()]).await?;
    Ok(String::from_utf8(output.stdout)?)
}

pub fn verify_streams(probe: &Value, spec: ExportSpec) -> anyhow::Result<()> {
    let streams = probe["streams"].as_array().ok_or_else(|| anyhow::anyhow!("export has no streams"))?;
    let video = streams.iter().find(|stream| stream["codec_type"] == "video")
        .ok_or_else(|| anyhow::anyhow!("export has no video stream"))?;
    anyhow::ensure!(video["codec_name"] == "h264", "export video is not H.264");
    verify_video_spec(video, spec)?;
    anyhow::ensure!(streams.iter().any(|stream| stream["codec_type"] == "audio" && stream["codec_name"] == "aac"),
        "export has no AAC audio stream");
    Ok(())
}

pub async fn verify_overlay(config: &Config, file: &Path, spec: ExportSpec) -> anyhow::Result<()> {
    let probe = probe_streams(config, file).await?;
    verify_video_spec(alpha_video(&probe)?, spec)
}

pub async fn inspect_alpha(config: &Config, file: &Path) -> anyhow::Result<Value> {
    let probe = probe_streams(config, file).await?;
    let video = alpha_video(&probe)?;
    anyhow::ensure!(video["nb_frames"].as_str().and_then(|value| value.parse::<u64>().ok()).is_some_and(|frames| frames > 0),
        "overlay contains no verified video frames");
    Ok(video.clone())
}

fn alpha_video(probe: &Value) -> anyhow::Result<&Value> {
    let streams = probe["streams"].as_array().ok_or_else(|| anyhow::anyhow!("overlay has no streams"))?;
    let video = streams.iter().find(|stream| stream["codec_type"] == "video")
        .ok_or_else(|| anyhow::anyhow!("overlay has no video stream"))?;
    anyhow::ensure!(video["codec_name"] == "prores"
        && video["pix_fmt"].as_str().is_some_and(|format| format.starts_with("yuva444"))
        && !streams.iter().any(|stream| stream["codec_type"] == "audio"), "overlay is not silent ProRes 4444 with alpha");
    Ok(video)
}

fn verify_video_spec(video: &Value, spec: ExportSpec) -> anyhow::Result<()> {
    anyhow::ensure!(video["width"] == spec.width && video["height"] == spec.height,
        "export dimensions do not match the timeline (expected {}x{})", spec.width, spec.height);
    let frames = video["nb_frames"].as_str().and_then(|value| value.parse::<i64>().ok());
    anyhow::ensure!(frames == Some(spec.frames), "export frame count does not match the timeline (expected {}, found {:?})", spec.frames, frames);
    let rate = video["avg_frame_rate"].as_str().and_then(|value| value.split_once('/'))
        .and_then(|(num, den)| Some((num.parse::<u32>().ok()?, den.parse::<u32>().ok()?)));
    anyhow::ensure!(rate.is_some_and(|(num, den)| num > 0 && den > 0
        && u64::from(num) * u64::from(spec.rate.den) == u64::from(den) * u64::from(spec.rate.num)),
        "export frame rate does not match the timeline (expected {}/{})", spec.rate.num, spec.rate.den);
    Ok(())
}

async fn generate_demo_file(config: &Config, args: &[&str], output: &Path) -> anyhow::Result<()> {
    let directory = output.parent().ok_or_else(|| anyhow::anyhow!("demo media has no parent directory"))?;
    let extension = output.extension().and_then(|value| value.to_str()).ok_or_else(|| anyhow::anyhow!("demo media has no extension"))?;
    let staged = tempfile::Builder::new().suffix(&format!(".{extension}")).tempfile_in(directory)?.into_temp_path();
    let arguments: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).chain([staged.to_string_lossy().into_owned()]).collect();
    run(&config.ffmpeg, &arguments).await?;
    anyhow::ensure!(tokio::fs::metadata(&staged).await?.len() > 0, "FFmpeg produced empty demo media");
    tokio::fs::rename(&staged, output).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_exports_with_wrong_frame_count_rate_or_missing_audio() {
        let spec = ExportSpec { width: 960, height: 540, rate: RationalRate { num: 30, den: 1 }, frames: 180 };
        let mut probe = json!({"streams": [
            {"codec_type":"video","codec_name":"h264","width":960,"height":540,"avg_frame_rate":"60/2","nb_frames":"180"},
            {"codec_type":"audio","codec_name":"aac"},
        ]});
        assert!(verify_streams(&probe, spec).is_ok());
        assert!(verify_streams(&probe, ExportSpec { frames: 270, ..spec }).is_err());
        assert!(verify_streams(&probe, ExportSpec { rate: RationalRate { num: 24, den: 1 }, ..spec }).is_err());
        probe["streams"].as_array_mut().unwrap().pop();
        assert!(verify_streams(&probe, spec).is_err());
    }
}
