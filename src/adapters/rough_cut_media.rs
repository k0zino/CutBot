//! Local evidence collection for the rough-cut planner. Only still images leave CutBot.

use std::{path::Path, time::Duration};

use anyhow::Context;
use serde_json::Value;
use tokio::time::timeout;

use crate::{
    adapters::process::{run, run_json},
    config::Config,
    time::{RationalRate, TICKS_PER_SECOND},
};

pub const RATE: RationalRate = RationalRate::per_second(30);
pub const MAX_SECONDS: i64 = 90;
const MAX_THUMBNAIL: usize = 128 * 1024;

pub struct MediaInfo {
    pub frames: i64,
    pub has_audio: bool,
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

fn duration_ticks(stream: &Value) -> Option<i64> {
    let count = stream["duration_ts"].as_i64().filter(|&count| count > 0)?;
    let (num, den) = stream["time_base"].as_str()?.split_once('/')?;
    let num = num.parse::<u32>().ok().filter(|&n| n > 0)?;
    let den = den.parse::<u32>().ok().filter(|&n| n > 0)?;
    let ticks = (i128::from(count) * i128::from(num)).checked_mul(i128::from(TICKS_PER_SECOND))?;
    i64::try_from(ticks / i128::from(den)).ok()
}

pub fn sample_frames(frames: i64) -> Vec<i64> {
    let mut indices: Vec<_> = [1, 3, 5].into_iter().map(|fraction| frames * fraction / 6).collect();
    indices.dedup();
    indices
}

pub async fn thumbnail(config: &Config, path: &Path, frame: i64) -> anyhow::Result<Vec<u8>> {
    // FFmpeg's input interface takes decimal seconds. Floor to microseconds
    // at that boundary only; our plan/placement math stays integer.
    let usec = i128::from(RATE.ticks_for_frames(frame)?) * 1_000_000 / i128::from(TICKS_PER_SECOND);
    let seek = format!("{}.{:06}", usec / 1_000_000, usec % 1_000_000);
    let path = path.to_str().context("media path is not Unicode")?;
    let args = [
        "-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file",
        "-format_whitelist", "mov", "-threads", "2", "-ss", &seek, "-i", path,
        "-map", "0:v:0", "-an", "-sn", "-dn", "-frames:v", "1", "-filter_threads", "1",
        "-vf", "scale=384:384:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1",
        "-threads:v", "1", "-c:v", "mjpeg", "-q:v", "6", "-f", "image2pipe", "pipe:1",
    ].map(str::to_owned);
    let result = timeout(Duration::from_secs(15), run(&config.ffmpeg, &args)).await??.stdout;
    anyhow::ensure!(result.len() <= MAX_THUMBNAIL && result.starts_with(&[0xff, 0xd8])
        && result.ends_with(&[0xff, 0xd9]), "could not extract a bounded JPEG");
    Ok(result)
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
        assert_eq!(sample_frames(30), [5, 15, 25]);
        assert_eq!(sample_frames(1), [0]);
        assert!(duration_ticks(&json!({"duration_ts":i64::MAX,"time_base":"4294967295/1"})).is_none());
    }
}
