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
pub const MAX_SECONDS: i64 = 180;
pub const MAX_SOURCE_SECONDS: i64 = 300;

pub fn parse_rate(s: &str) -> Option<RationalRate> {
    let (a,b) = s.split_once('/').unwrap_or((s,"1"));
    let (num,den) = (a.parse::<u32>().ok()?,b.parse::<u32>().ok()?);
    if num==0 || den==0 {return None;}
    let (mut m,mut n)=(num,den);
    while n!=0 {(m,n)=(n,m%n);}
    let rate=RationalRate {num:num/m,den:den/m};
    supported(rate).then_some(rate)
}

pub fn supported(r: RationalRate) -> bool {
    matches!((r.num,r.den),(1..=120,1)|(24000|30000|60000|120000,1001))
        && r.ticks_for_frames(1).is_ok()
}

fn clock(r: RationalRate) -> String {
    format!("fps={}/{}:start_time=0:round=up",r.num,r.den)
}
const MAX_SAMPLES: usize = 8;
const MAX_THUMBNAIL: usize = 128 * 1024;

pub struct MediaInfo {
    pub ticks: i64,
    pub native_rate: Option<RationalRate>,
    pub width: u32,
    pub height: u32,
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
        "-show_entries", "stream=codec_type,width,height,sample_aspect_ratio,avg_frame_rate,r_frame_rate,start_pts,duration_ts,time_base:stream_disposition=attached_pic:stream_side_data=rotation",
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
    anyhow::ensure!(ticks <= MAX_SOURCE_SECONDS * TICKS_PER_SECOND, "source exceeds the rough-cut duration limit");
    let native_rate=stream["avg_frame_rate"].as_str().and_then(parse_rate)
        .filter(|r| !music && stream["r_frame_rate"].as_str().and_then(parse_rate)==Some(*r));
    let (mut width,mut height) = (0,0);
    if !music {
        width = stream["width"].as_u64().unwrap() as u32;
        height = stream["height"].as_u64().unwrap() as u32;
        anyhow::ensure!(stream["sample_aspect_ratio"].as_str().is_none_or(|r| r == "1:1" || r == "N/A"), "non-square pixels");
        for side in stream["side_data_list"].as_array().into_iter().flatten() {
            if let Some(rotation) = side["rotation"].as_i64() {
                anyhow::ensure!(rotation % 90 == 0, "non-right-angle rotation");
                if rotation % 180 != 0 { std::mem::swap(&mut width,&mut height); }
            }
        }
    }
    Ok(MediaInfo { ticks,native_rate, width, height, has_audio: !sound.is_empty() })
}

pub fn duration_ticks(stream: &Value) -> Option<i64> {
    let count = stream["duration_ts"].as_i64().filter(|&count| count > 0)?;
    let (num, den) = stream["time_base"].as_str()?.split_once('/')?;
    let num = num.parse::<u32>().ok().filter(|&n| n > 0)?;
    let den = den.parse::<u32>().ok().filter(|&n| n > 0)?;
    let ticks = (i128::from(count) * i128::from(num)).checked_mul(i128::from(TICKS_PER_SECOND))?;
    i64::try_from(ticks / i128::from(den)).ok()
}

pub async fn scan(config: &Config, path: &Path, frames: i64, rate:RationalRate) -> anyhow::Result<(Vec<Shot>, Vec<i64>)> {
    let clock=clock(rate);
    let filter = format!(
        "{clock},scale=96:54,format=rgb24,scdet=t=20,metadata=mode=print:file=-"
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
    let mut frame = 0;
    let mut change = vec![0f32;frames as usize];
    // The metadata filter prints the normalized frame number before each detected
    // change. Use that number rather than parsing FFmpeg's rounded seconds.
    for line in std::str::from_utf8(&output.stdout)?.lines() {
        if let Some(value) = line.strip_prefix("frame:") {
            frame = value.split_ascii_whitespace().next()
                .context("missing scene change frame")?.parse::<i64>()?;
        } else if let Some(value) = line.strip_prefix("lavfi.scd.mafd=") {
            if let Some(slot) = change.get_mut(frame as usize) { *slot = value.parse()?; }
        } else if line.starts_with("lavfi.scd.time=") {
            let cut = frame;
            if cut > start && cut < frames {
                shots.push(Shot { in_frame: start, out_frame: cut });
                start = cut;
            }
        }
    }
    shots.push(Shot { in_frame: start, out_frame: frames });
    let motion = highlights(&change,&shots,rate);
    Ok((shots,motion))
}

// Local maxima of mean absolute frame difference *inside* a shot. Reserve
// nearby context and separate peaks to avoid spending the budget on one pan.
fn highlights(change: &[f32], shots: &[Shot],rate:RationalRate) -> Vec<i64> {
    let mut candidates = Vec::new();
    for shot in shots {
        for f in (shot.in_frame + 1)..shot.out_frame {
            let d = change[f as usize];
            if d >= 0.08
                && (f == shot.in_frame + 1 || d >= change[f as usize - 1])
                && (f == shot.out_frame - 1 || d >= change[f as usize + 1]) {
                candidates.push((f, d));
            }
        }
    }
    candidates.sort_by(|a,b| b.1.total_cmp(&a.1));
    let mut peaks: Vec<i64> = Vec::new();
    for (f,_) in candidates {
        if peaks.iter().all(|p| (p-f).abs() * i64::from(rate.den) * 5 >= 2 * i64::from(rate.num)) {
            peaks.push(f);
            if peaks.len() == 3 { break; }
        }
    }
    peaks.sort_unstable();
    peaks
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

/// Spend spare slots in the longest unobserved gaps. A slow gesture can
/// have little inter-frame contrast and never rank among motion peaks.
pub fn planner_frames(frames: i64, shots: &[Shot], peaks: &[i64],rate:RationalRate) -> Vec<i64> {
    let mut picks = sample_frames(frames, shots);
    for &f in peaks.iter().take(3) {
        picks.extend([(f-2).max(0), f, (f+2).min(frames-1)]);
    }
    picks.sort_unstable();
    picks.dedup();
    while picks.len() < 17 {
        let mut previous = 0;
        let mut longest = (0, 0);
        for f in picks.iter().copied().chain([frames]) {
            if f-previous > longest.1-longest.0 { longest = (previous, f); }
            previous = f;
        }
        if (longest.1 - longest.0)*i64::from(rate.den) <= 5*i64::from(rate.num) { break; }
        picks.push((longest.0 + longest.1)/2);
        picks.sort_unstable();
    }
    picks
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detail {
    pub edge:u32,
    pub rect:Option<[u32;4]>,
}

impl Detail {
    pub fn valid(self, width:u32,height:u32,count:usize) -> bool {
        let [x,y,w,h]=self.rect.unwrap_or([0,0,width,height]);
        let long=w.max(h).max(1);
        let edge=u64::from(long.min(self.edge));
        let short=(edge*u64::from(w.min(h))).div_ceil(u64::from(long));
        (32..=1920).contains(&self.edge) && (1..=12).contains(&count) && w>=2 && h>=2
            && x.checked_add(w).is_some_and(|v|v<=width) && y.checked_add(h).is_some_and(|v|v<=height)
            && short>=2 && edge * short.next_multiple_of(2) * count as u64 <= 12_000_000
    }
}

pub async fn thumbnails(config: &Config, path: &Path, frames: &[i64], scratch: &Path, rate:RationalRate) -> anyhow::Result<Vec<Vec<u8>>> {
    extract(config,path,frames,scratch,rate,None).await
}

pub async fn extract(config:&Config,path:&Path,frames:&[i64],scratch:&Path,rate:RationalRate,
    detail:Option<Detail>) -> anyhow::Result<Vec<Vec<u8>>> {
    let clock=clock(rate);
    anyhow::ensure!((1..=48).contains(&frames.len())
        && frames[0] >= 0 && frames.windows(2).all(|pair| pair[0] < pair[1]),
        "sample frames must be in increasing order");
    let selected = frames.iter().map(|frame| format!("eq(n\\,{frame})")).collect::<Vec<_>>().join("+");
    let region=match detail.and_then(|d|d.rect) {
        Some([x,y,w,h])=> format!("crop={w}:{h}:{x}:{y}:exact=1,"),
        None=>String::new(),
    };
    let scale=detail.map_or_else(|| "384:384".to_owned(),|d|
        format!("'min(iw,{})':'min(ih,{})'",d.edge,d.edge));
    let filter = format!(
        "{clock},select={selected},{region}scale={scale}:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1"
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
        "-threads:v", "1", "-c:v", "mjpeg", "-q:v", if detail.is_some() {"2"} else {"6"}, "-start_number", "0", "-f", "image2", output,
    ].map(str::to_owned);
    timeout(Duration::from_secs(60), run(&config.ffmpeg, &args)).await??;
    let limit=if detail.is_some() {4*1024*1024} else {MAX_THUMBNAIL};
    let mut images = Vec::with_capacity(frames.len());
    for index in 0..frames.len() {
        let path = directory.path().join(format!("frame-{index:03}.jpg"));
        anyhow::ensure!(fs::metadata(&path).await?.len() <= limit as u64, "sample JPEG is too large");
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
    fn long_takes_keep_action_context_and_fill_sparse_gaps() {
        let picks = planner_frames(5400,&[],&[16,90,330],RATE);
        assert_eq!(picks.len(),17);
        assert!([14,16,18].iter().all(|f| picks.contains(f)));
        assert!(picks.windows(2).all(|p|p[0]<p[1] && p[1]-p[0]<=900));
    }

    #[test]
    fn detail_budgets_apply_to_the_scaled_region() {
        let mut d = Detail{edge:1920,rect:None};
        assert!(d.valid(3840,2160,5));
        assert!(!d.valid(3840,2160,6));
        d.rect=Some([20,30,200,400]);
        assert!(d.valid(3840,2160,12));
        d.rect=Some([u32::MAX,0,200,400]);
        assert!(!d.valid(3840,2160,1));
    }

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
