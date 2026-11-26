use std::path::{Path, PathBuf};

use chrono::Utc;
use uuid::Uuid;

use crate::{adapters::process::run, config::Config, domain::{AudioItem, AudioKind}, store::Store};

pub const DEMO_MUSIC_ID: &str = "00000000-0000-0000-0000-000000000001";
pub const DEMO_SFX_ID: &str = "00000000-0000-0000-0000-000000000002";

pub struct DemoMedia {
    pub source: PathBuf,
    pub music: AudioItem,
    pub sfx: AudioItem,
}

pub async fn ensure_demo_media(config: &Config, store: &Store) -> anyhow::Result<DemoMedia> {
    store.init().await?;
    let media = store.media_dir();
    let source = media.join("source.mp4");
    let music_path = media.join("demo-music.wav");
    let sfx_path = media.join("demo-sfx.wav");

    if !source.exists() {
        run(&config.ffmpeg, &strings(&[
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "testsrc2=size=960x540:rate=30:duration=6",
            "-f", "lavfi", "-i", "sine=frequency=220:sample_rate=48000:duration=6",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20",
            "-c:a", "aac", "-shortest",
        ], &source)).await?;
    }
    if !music_path.exists() {
        run(&config.ffmpeg, &strings(&[
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "aevalsrc=0.07*sin(2*PI*220*t)+0.035*sin(2*PI*330*t)+0.025*sin(2*PI*440*t):s=48000:d=6",
            "-af", "afade=t=in:d=0.5,afade=t=out:st=5.5:d=0.5", "-c:a", "pcm_s16le",
        ], &music_path)).await?;
    }
    if !sfx_path.exists() {
        run(&config.ffmpeg, &strings(&[
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "anoisesrc=color=pink:sample_rate=48000:duration=0.35",
            "-af", "highpass=f=700,lowpass=f=5000,volume=0.22,afade=t=out:st=0.08:d=0.27",
            "-c:a", "pcm_s16le",
        ], &sfx_path)).await?;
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
    for item in [&music, &sfx] {
        if !library.iter().any(|existing| existing.id == item.id) {
            library.push(item.clone());
        }
    }
    store.save_library(&library).await?;
    Ok(DemoMedia { source, music, sfx })
}

fn strings(args: &[&str], output: &Path) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned())
        .chain([output.to_string_lossy().into_owned()]).collect()
}
