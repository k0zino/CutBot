//! Local evidence collection for the rough-cut planner. Only still images leave CutBot.

use std::{path::Path, time::Duration};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{fs, time::timeout};

use crate::{
    adapters::process::{run, run_json},
    config::Config,
    time::{RationalRate, TICKS_PER_SECOND},
};

pub const RATE: RationalRate = RationalRate::per_second(30);
pub const MAX_SECONDS: i64 = 90;
const FRAME_CLOCK: &str = "fps=30:start_time=0:round=up";
const MAX_SAMPLES: usize = 8;
const MAX_THUMBNAIL: usize = 128 * 1024;

pub struct MediaInfo {
    pub frames: i64,
    pub has_audio: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shot {
    pub in_frame: i64,
    pub out_frame: i64,
}

pub async fn probe(config: &Config, path: &Path, music: bool) -> anyhow::Result<MediaInfo> {
    let path = path.to_str().context("media path is not Unicode")?;
    let args = [
        "-v", "error", "-protocol_whitelist", "file", "-format_whitelist", "mov,mp3,wav",
        "-show_entries", "stream=codec_type,width,height,start_pts,duration_ts,time_base:stream_disposition=attached_pic",
        "-of", "json", "-i", path,
    ].map(str::to_owned);
    let probe = timeout(Duration::from_secs(10), run_json(&config.ffprobe, &args)).await??;
    let streams = probe["streams"].as_array().context("source has no readable streams")?;
    let picture = streams.iter().filter(|s| s["codec_type"] == "video").collect::<Vec<_>>();
    let sound = streams.iter().filter(|s| s["codec_type"] == "audio").collect::<Vec<_>>();
    anyhow::ensure!(picture.len() == usize::from(!music) && sound.len() <= 1, "unsupported stream layout");
    let stream = if music {
        *sound.first().context("music has no audio stream")?
    } else {
        let stream = picture[0];
        let width = stream["width"].as_u64().unwrap_or(0);
        let height = stream["height"].as_u64().unwrap_or(0);
        anyhow::ensure!((2..=4096).contains(&width) && (2..=4096).contains(&height)
            && width * height <= 4096 * 2160, "source dimensions are outside the supported range");
        anyhow::ensure!(stream["disposition"]["attached_pic"] == 0 && stream["start_pts"] == 0,
            "not a video with a zero-based clock");
        stream
    };
    let ticks = duration_ticks(stream).context("source has no exact stream duration")?;
    anyhow::ensure!(ticks <= MAX_SECONDS * TICKS_PER_SECOND, "source exceeds the rough-cut duration limit");
    let frames = ticks / RATE.ticks_for_frames(1)?;
    anyhow::ensure!(frames > 0, "source is shorter than one output frame");
    Ok(MediaInfo { frames, has_audio: !sound.is_empty() })
}

pub fn duration_ticks(stream: &Value) -> Option<i64> {
    let count = stream["duration_ts"].as_i64().filter(|&count| count > 0)?;
    let (num, den) = stream["time_base"].as_str()?.split_once('/')?;
    let num = num.parse::<u32>().ok().filter(|&n| n > 0)?;
    let den = den.parse::<u32>().ok().filter(|&n| n > 0)?;
    let ticks = (i128::from(count) * i128::from(num)).checked_mul(i128::from(TICKS_PER_SECOND))?;
    i64::try_from(ticks / i128::from(den)).ok()
}

pub async fn detect_shots(config: &Config, path: &Path, frames: i64) -> anyhow::Result<Vec<Shot>> {
    let filter = format!(
        "{FRAME_CLOCK},scale=96:54,format=rgb24,scdet=t=20,metadata=mode=print:key=lavfi.scd.time:file=-"
    );
    let count = frames.to_string();
    let path = path.to_str().context("media path is not Unicode")?;
    let args = [
        "-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file",
        "-format_whitelist", "mov", "-threads", "2", "-i", path,
        "-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", "1",
        "-vf", &filter, "-frames:v", &count, "-f", "null", "-",
    ].map(str::to_owned);
    let output = timeout(Duration::from_secs(45), run(&config.ffmpeg, &args)).await??;
    let mut start = 0;
    let mut shots = Vec::new();
    // The metadata filter prints the normalized frame number before each detected
    // change. Use that number rather than parsing FFmpeg's rounded seconds.
    for line in std::str::from_utf8(&output.stdout)?.lines() {
        if let Some(value) = line.strip_prefix("frame:") {
            let cut = value.split_ascii_whitespace().next()
                .context("missing scene change frame")?.parse::<i64>()?;
            if cut > start && cut < frames {
                shots.push(Shot { in_frame: start, out_frame: cut });
                start = cut;
            }
        }
    }
    shots.push(Shot { in_frame: start, out_frame: frames });
    Ok(shots)
}

pub fn sample_frames(frames: i64, shots: &[Shot]) -> Vec<i64> {
    let mut indices: Vec<_> = [1, 3, 5].into_iter().map(|fraction| frames * fraction / 6).collect();
    indices.dedup();
    // Keep the time-spaced overview and spend the extra slots on short shots it missed.
    let mut uncovered: Vec<_> = shots.iter().filter(|shot| {
        !indices.iter().any(|frame| (shot.in_frame..shot.out_frame).contains(frame))
    }).collect();
    uncovered.sort_by_key(|shot| (shot.out_frame - shot.in_frame, shot.in_frame));
    let available = MAX_SAMPLES - indices.len();
    indices.extend(uncovered.into_iter().take(available)
        .map(|shot| shot.in_frame + (shot.out_frame - shot.in_frame) / 2));
    indices.sort_unstable();
    indices
}

pub async fn thumbnails(config: &Config, path: &Path, frames: &[i64], scratch: &Path) -> anyhow::Result<Vec<Vec<u8>>> {
    anyhow::ensure!((1..=MAX_SAMPLES).contains(&frames.len())
        && frames[0] >= 0 && frames.windows(2).all(|pair| pair[0] < pair[1]),
        "sample frames must be in increasing order");
    let selected = frames.iter().map(|frame| format!("eq(n\\,{frame})")).collect::<Vec<_>>().join("+");
    let filter = format!(
        "{FRAME_CLOCK},select={selected},scale=384:384:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1"
    );
    let directory = tempfile::Builder::new().prefix(".frames-").tempdir_in(scratch)?;
    let parent = directory.path().to_str().context("sample directory is not Unicode")?.replace('%', "%%");
    let output = Path::new(&parent).join("frame-%03d.jpg");
    let output = output.to_str().context("sample path is not Unicode")?;
    let path = path.to_str().context("media path is not Unicode")?;
    let count = frames.len().to_string();
    let args = [
        "-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file",
        "-format_whitelist", "mov", "-threads", "2", "-i", path,
        "-map", "0:v:0", "-an", "-sn", "-dn", "-frames:v", &count, "-filter_threads", "1",
        "-vf", &filter, "-fps_mode", "passthrough",
        "-threads:v", "1", "-c:v", "mjpeg", "-q:v", "6", "-start_number", "0", "-f", "image2", output,
    ].map(str::to_owned);
    timeout(Duration::from_secs(60), run(&config.ffmpeg, &args)).await??;
    let mut images = Vec::with_capacity(frames.len());
    for index in 0..frames.len() {
        let path = directory.path().join(format!("frame-{index:03}.jpg"));
        anyhow::ensure!(fs::metadata(&path).await?.len() <= MAX_THUMBNAIL as u64, "sample JPEG is too large");
        let bytes = fs::read(&path).await?;
        anyhow::ensure!(bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9]),
            "could not extract a JPEG");
        images.push(bytes);
    }
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn duration_and_samples_use_the_timeline_clock() {
        let duration = duration_ticks(&json!({"duration_ts":24_000,"time_base":"1/24000"})).unwrap();
        assert_eq!(duration, TICKS_PER_SECOND);
        assert_eq!(RATE.frames_for_ticks(duration), Ok(30));
        assert_eq!(sample_frames(30, &[]), [5, 15, 25]);
        assert_eq!(sample_frames(1, &[]), [0]);
        assert!(duration_ticks(&json!({"duration_ts":i64::MAX,"time_base":"4294967295/1"})).is_none());
    }

    #[test]
    fn samples_short_shots_and_keeps_the_overview_within_budget() {
        let shots = vec![
            Shot { in_frame: 0, out_frame: 30 },
            Shot { in_frame: 30, out_frame: 35 },
            Shot { in_frame: 35, out_frame: 90 },
        ];
        assert_eq!(sample_frames(90, &shots), [15, 32, 45, 75]);

        let many: Vec<_> = (0..90).map(|frame| Shot { in_frame: frame, out_frame: frame + 1 }).collect();
        assert_eq!(sample_frames(90, &many), [0, 1, 2, 3, 4, 15, 45, 75]);
    }
}
