//! Frame coordinates are on the sequence clock. Amplitude is only a hint:
//! low-volume speech can be quieter than the threshold.
use std::path::Path;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{adapters::{process, whisper}, config::Config, time::{RationalRate, ticks_for_millis}};
use super::{Cue, Span};

fn intervals(flags: impl Iterator<Item = bool>, min_frames: i64) -> Vec<Span> {
    let mut start = None;
    let mut spans = Vec::new();
    for (i, on) in flags.chain([false]).enumerate() {
        let i = i as i64;
        if on {
            start.get_or_insert(i);
        } else if let Some(first) = start.take() {
            if i - first >= min_frames { spans.push(Span { start_frame: first, end_frame: i }); }
        }
    }
    spans
}

fn quiet(pcm: &[u8], rate: RationalRate, frames: i64, minimum_ms: i64, threshold: i64) -> Result<Vec<Span>> {
    let sample = |n| sample_at(n, rate);
    let count = pcm.len() / 2;
    // AAC may pad the final packet. Do not classify missing data as silence.
    ensure!(count.abs_diff(sample(frames)) <= 800, "音轨与画面长度不符，未发布工程");
    let min = (minimum_ms * i64::from(rate.num) + 1000 * i64::from(rate.den) - 1) / (1000 * i64::from(rate.den));
    Ok(intervals((0..frames).map(|i| {
        let first = sample(i).min(count);
        let last = sample(i + 1).min(count);
        let energy: i64 = pcm[2 * first..2 * last].chunks_exact(2)
            .map(|b| i64::from(i16::from_le_bytes([b[0], b[1]])).pow(2)).sum();
        last > first && energy <= threshold * threshold * (last - first) as i64
    }), min.max(1)))
}

fn sample_at(frame: i64, rate: RationalRate) -> usize {
    (i128::from(frame) * i128::from(rate.den) * i128::from(whisper::SAMPLE_RATE) / i128::from(rate.num)) as usize
}

/// Store only a compact display envelope. Never send it to an agent.
fn envelope(pcm: &[u8], frames: i64) -> Vec<u8> {
    let samples = pcm.len() / 2;
    let buckets = (frames as usize * 4).min(720).min(samples);
    (0..buckets).map(|i| {
        let values = &pcm[2 * (i * samples / buckets)..2 * ((i + 1) * samples / buckets)];
        let peak = values.chunks_exact(2).map(|p| i16::from_le_bytes([p[0],p[1]]).unsigned_abs()).max().unwrap_or_default();
        (peak / 128).min(255) as u8
    }).collect()
}

pub async fn analyze(
    config: &Config, dir: &Path, rate: RationalRate, frames: i64, transcribe: bool, noisy: bool,
) -> Result<(Vec<Span>, Vec<Cue>, Option<String>, Vec<u8>)> {
    let wav = dir.join("voice.wav");
    let pcm = whisper::extract_audio(config, &dir.join("solo.wav"), &wav).await?;
    let pauses = quiet(&pcm, rate, frames, 200, if noisy { 519 } else { 128 })?;
    let waveform = envelope(&pcm, frames);
    if !transcribe { return Ok((pauses, Vec::new(), None, waveform)); }
    let model = whisper::LocalWhisper::configured(config)
        .ok_or_else(|| anyhow::anyhow!("本机 Whisper 未配置，可取消听写后重试"))?;
    let speech = model.transcribe(&wav, dir, "auto").await?;
    let mut cues = Vec::new();
    let mut last = 0;
    for segment in speech.transcription {
        let text = segment.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() { continue; }
        let from = rate.frame_at_tick(ticks_for_millis(segment.offsets.from.max(0))?)?;
        let to = rate.frame_at_tick(ticks_for_millis(segment.offsets.to.max(0))?)?;
        if from >= frames { break; }
        let span = Span { start_frame: from.max(last), end_frame: to.min(frames) };
        ensure!(span.len() > 0, "听写中有重叠或过短的句子，请关闭听写后手动定位");
        last = span.end_frame;
        cues.push(Cue { span, text });
    }
    ensure!(!cues.is_empty(), "未识别到对白，请关闭听写后手动定位");
    Ok((pauses, cues, Some(model.model_label()), waveform))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Quality {
    pub decoded_frames: i64,
    pub black: Vec<Span>,
    #[serde(flatten)]
    pub mix: MixQuality,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MixQuality {
    pub quiet: Vec<Span>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near_full_scale: Vec<Span>,
}

pub async fn inspect(config: &Config, dir: &Path, rate: RationalRate, frames: i64) -> Result<Quality> {
    let file = dir.join("final.mp4");
    let out = process::headless(&config.ffmpeg).args(["-v","error","-xerror","-i"]).arg(&file)
        .args(["-an","-vf","scale=32:18,format=gray","-vsync","0","-frames:v"])
        .arg((frames + 1).to_string()).args(["-f","rawvideo","pipe:1"]).output().await?;
    const SIZE: usize = 32 * 18;
    ensure!(out.status.success() && out.stdout.len() == frames as usize * SIZE, "成片无法完整解码或实际帧数不符");
    let black = intervals(out.stdout.chunks_exact(SIZE).map(|frame| frame.iter().all(|&v| v <= 8)), 1);
    Ok(Quality { decoded_frames: frames, black, mix: inspect_mix(config, dir, rate, frames).await? })
}

pub async fn inspect_mix(config: &Config, dir: &Path, rate: RationalRate, frames: i64) -> Result<MixQuality> {
    let pcm = whisper::extract_audio(config, &dir.join("final.mp4"), &dir.join("mix.wav")).await?;
    let quiet = quiet(&pcm, rate, frames, 500, 128)?;
    let near_full_scale = intervals((0..frames).map(|frame| {
        let pos = |n| (sample_at(n, rate) * 2).min(pcm.len());
        pcm[pos(frame)..pos(frame + 1)].chunks_exact(2)
            .any(|sample| i16::from_le_bytes([sample[0], sample[1]]).unsigned_abs() >= 32_600)
    }), 1);
    Ok(MixQuality { quiet, near_full_scale })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_full_frames_on_fractional_clock() {
        let rate = RationalRate { num: 30000, den: 1001 };
        let pcm = (0..16016).flat_map(|i| if i < 8008 { 4000i16 } else { 0 }.to_le_bytes()).collect::<Vec<_>>();
        assert_eq!(quiet(&pcm, rate, 30, 500, 128).unwrap(), vec![Span {start_frame:15,end_frame:30}]);
        assert!(quiet(&pcm[..20], rate, 30, 200, 128).is_err());
    }
}
