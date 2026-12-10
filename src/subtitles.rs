use std::{collections::HashSet, fs::TryLockError, io::ErrorKind, path::{Path, PathBuf}, process::Stdio, time::Duration};

use tokio::process::Command;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::fs;
use uuid::Uuid;

use crate::{
    adapters::{
        diarize::{self, LocalDiarizer, Turn},
        whisper::{self, LocalWhisper},
    },
    config::Config,
    domain::Actor,
    store::{atomic_json, FileLock, Store},
    time::{RationalRate, floor_millis_for_ticks, millis_for_ticks, ticks_for_millis},
};

/// Speaker colours the console offers first; any `#rrggbb` is accepted.
const PALETTE: [&str; 8] = ["#4c7dff", "#8b5cf6", "#2fbf71", "#e0a93f", "#f0597a", "#22b8cf", "#f97316", "#a3a3a3"];

const MAX_REVIEWS: usize = 32;
const MAX_CUES: usize = 600;
const MAX_TEXT: usize = 2048;
const MAX_SPEAKERS: usize = 16;
const MAX_SPEAKER_NAME: usize = 40;
const MAX_PARTS: usize = 32;
const MAX_PART_TITLE: usize = 60;
const MAX_EXPORT_UPLOAD: usize = 2 * 1024 * 1024 * 1024;
const REVIEW_FILE: &str = "review.json";
const AUDIO_FILE: &str = "review.wav";

#[derive(Debug, thiserror::Error)]
pub enum SubtitleError {
    #[error("尚未配置本机 Whisper；已保存的字幕仍可审阅。")]
    Unavailable,
    #[error("只接受非空的本地媒体（最多 64 MiB）、有效的名称和识别语言。")]
    InvalidSource,
    #[error("本机另一个字幕操作正在进行，请稍后再试。")]
    Busy,
    #[error("本机最多保留 32 份字幕审阅。请先删除不用的记录。")]
    Full,
    #[error("这份字幕审阅不存在。")]
    Missing,
    #[error("字幕已更新到 R{current}；未覆盖已保存的内容。")]
    Conflict { current: u64 },
    #[error("字幕时间不得重叠或超出音轨；每段须有有效的时间和非空文字。")]
    InvalidCue,
    #[error("说话人设置无效：名字不能为空、编号不能重复、颜色须为 #rrggbb。")]
    InvalidSpeaker,
    #[error("分段设置无效：标题不能为空、编号不能重复、时间不能重叠或越界。")]
    InvalidPart,
    #[error("导出失败：需要一条有效的本地视频，且每段都要在时间范围内。")]
    Export,
    #[error("没有可导出的字幕。请先保存至少一段。")]
    Empty,
    #[error("无法读取或保存本机字幕。请检查数据目录权限与空间。")]
    Storage,
    #[error(transparent)]
    Engine(#[from] whisper::Failure),
    #[error(transparent)]
    Diarize(#[from] diarize::Failure),
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Summary {
    pub id: Uuid,
    pub name: String,
    pub duration_ticks: i64,
    pub model: String,
    pub language: String,
    pub revision: u64,
    pub actor: Actor,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Serialize)]
struct RawSegment {
    source_start_ms: i64,
    source_end_ms: i64,
    text: String,
    low_confidence: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds { pub start_ticks: i64, pub end_ticks: i64 }

/// One person in a transcript. Cues only store the id, so renaming or
/// recolouring a speaker changes every line that belongs to them at once.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Speaker {
    pub id: u16,
    pub name: String,
    /// `#rrggbb`.
    pub color: String,
}

/// One "P" of the video: a titled time range. Cues belong to the part that
/// contains their start, so moving a boundary moves whole lines with it.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub id: u16,
    pub title: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub text: String,
    pub raw_index: Option<usize>,
    pub reviewed: bool,
    #[serde(default)]
    pub speaker: Option<u16>,
}

#[derive(Deserialize, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub info: Summary,
    pub cues: Vec<Cue>,
    #[serde(default)]
    pub speakers: Vec<Speaker>,
    #[serde(default)]
    pub parts: Vec<Part>,
    raw: Vec<RawSegment>,
    gaps: Vec<Bounds>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub expected_revision: u64,
    pub cues: Vec<Cue>,
    /// Omitted keeps the saved speakers, so an older client cannot wipe them.
    #[serde(default)]
    pub speakers: Option<Vec<Speaker>>,
    #[serde(default)]
    pub parts: Option<Vec<Part>>,
}

pub async fn list(store: &Store) -> Result<Vec<Summary>, SubtitleError> {
    let dir = store.subtitles_dir();
    let mut entries = match fs::read_dir(&dir).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(_) => return Err(SubtitleError::Storage),
    };
    let mut items = vec![];
    while let Some(entry) = entries.next_entry().await.map_err(|_| SubtitleError::Storage)? {
        let Some(id) = entry.file_name().to_str().and_then(|name| Uuid::parse_str(name).ok()) else { continue; };
        if let Some(item) = read_review::<Summary>(&entry.path(), id).await? { items.push(item); }
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
    Ok(items)
}

fn dir(store: &Store, id: Uuid) -> PathBuf { store.subtitles_dir().join(id.to_string()) }

trait HasId { fn id(&self) -> Uuid; }
impl HasId for Summary { fn id(&self) -> Uuid { self.id } }
impl HasId for Review { fn id(&self) -> Uuid { self.info.id } }

async fn read_review<T: serde::de::DeserializeOwned + HasId>(dir: &Path, id: Uuid) -> Result<Option<T>, SubtitleError> {
    let bytes = match fs::read(dir.join(REVIEW_FILE)).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(SubtitleError::Storage),
    };
    let review: T = serde_json::from_slice(&bytes).map_err(|_| SubtitleError::Storage)?;
    if review.id() != id { return Err(SubtitleError::Storage); }
    Ok(Some(review))
}

pub async fn get(store: &Store, id: Uuid) -> Result<Review, SubtitleError> {
    read_review(&dir(store, id), id).await?.ok_or(SubtitleError::Missing)
}

pub async fn audio(store: &Store, id: Uuid) -> Result<PathBuf, SubtitleError> {
    read_review::<Summary>(&dir(store, id), id).await?.ok_or(SubtitleError::Missing)?;
    Ok(dir(store, id).join(AUDIO_FILE))
}

async fn lock(root: &Path, name: &str) -> Result<FileLock, SubtitleError> {
    fs::create_dir_all(root).await.map_err(|_| SubtitleError::Storage)?;
    let file = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .open(root.join(name)).await.map_err(|_| SubtitleError::Storage)?.into_std().await;
    match file.try_lock() {
        Ok(()) => Ok(FileLock(file)),
        Err(TryLockError::WouldBlock) => Err(SubtitleError::Busy),
        Err(_) => Err(SubtitleError::Storage),
    }
}

pub async fn lock_transcription(store: &Store) -> Result<FileLock, SubtitleError> {
    lock(&store.subtitles_dir(), ".transcribe.lock").await
}

pub async fn transcribe(config: &Config, store: &Store, name: String, language: &str, bytes: &[u8]) -> Result<Review, SubtitleError> {
    use SubtitleError::*;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 160 || name.chars().any(char::is_control)
        || bytes.is_empty() || bytes.len() > whisper::MAX_UPLOAD
        || !matches!(language, "auto" | "zh" | "en" | "ja" | "ko" | "es" | "fr" | "de") {
        return Err(InvalidSource);
    }
    let engine = LocalWhisper::configured(config).ok_or(Unavailable)?;
    let root = store.subtitles_dir();
    // Long ASR never holds the edit/render lock. Separate processes still
    // share this one slot when pointed at the same workspace.
    let _slot = lock_transcription(store).await?;
    // Remove scratch from a killed process before accepting source media again.
    let mut entries = fs::read_dir(&root).await.map_err(|_| Storage)?;
    while let Some(entry) = entries.next_entry().await.map_err(|_| Storage)? {
        if entry.file_name().to_str().is_some_and(|name| name.starts_with(".transcribe-"))
            && entry.file_type().await.map_err(|_| Storage)?.is_dir() {
            fs::remove_dir_all(entry.path()).await.map_err(|_| Storage)?;
        }
    }
    if list(store).await?.len() >= MAX_REVIEWS { return Err(Full); }
    let staging = tempfile::Builder::new().prefix(".transcribe-").tempdir_in(&root).map_err(|_| Storage)?;
    let input = staging.path().join("input.media");
    let wave = staging.path().join(AUDIO_FILE);
    fs::write(&input, bytes).await.map_err(|_| Storage)?;
    let pcm = whisper::extract_audio(config, &input, &wave).await?;
    fs::remove_file(&input).await.map_err(|_| Storage)?;
    let speech = engine.transcribe(&wave, staging.path(), language).await?;
    let samples = i64::try_from(pcm.len() / 2).map_err(|_| Storage)?;
    let duration_ticks = RationalRate::per_second(whisper::SAMPLE_RATE).ticks_for_frames(samples).map_err(|_| Storage)?;
    let info = Summary { id: Uuid::new_v4(), name: name.into(), duration_ticks, model: engine.model_label(),
        language: speech.result.language.clone(), revision: 1, actor: Actor::System, created_at: Utc::now() };
    let review = draft(info, speech, &pcm)?;
    atomic_json(&staging.path().join(REVIEW_FILE), &review).await.map_err(|_| Storage)?;
    // Only publish a complete recognition result and its matching listen track.
    fs::rename(staging.path(), dir(store, review.info.id)).await.map_err(|_| Storage)?;
    Ok(review)
}

async fn at_revision(store: &Store, id: Uuid, expected: u64) -> Result<Review, SubtitleError> {
    let review = get(store, id).await?;
    if expected != review.info.revision { return Err(SubtitleError::Conflict { current: review.info.revision }); }
    Ok(review)
}

pub async fn save(store: &Store, id: Uuid, update: Update) -> Result<Review, SubtitleError> {
    let _guard = lock(&store.subtitles_dir(), ".review.lock").await?;
    let mut review = at_revision(store, id, update.expected_revision).await?;
    let mut cues = update.cues;
    let speakers = update.speakers.unwrap_or_else(|| review.speakers.clone());
    let parts = update.parts.unwrap_or_else(|| review.parts.clone());
    validate_speakers(&speakers)?;
    validate_parts(&review, &parts)?;
    validate(&review, &mut cues, &speakers)?;
    if review.info.revision == u64::MAX { return Err(SubtitleError::Storage); }
    review.info.revision += 1;
    review.info.actor = Actor::Human;
    review.speakers = speakers;
    review.parts = parts;
    review.cues = cues;
    atomic_json(&dir(store, id).join(REVIEW_FILE), &review).await.map_err(|_| SubtitleError::Storage)?;
    Ok(review)
}

/// Work out who speaks which line. A configured local model decides; without
/// one, pauses and voice changes give a rough first guess the operator fixes.
pub async fn diarize(config: &Config, store: &Store, id: Uuid) -> Result<Review, SubtitleError> {
    let _guard = lock(&store.subtitles_dir(), ".review.lock").await?;
    let mut review = get(store, id).await?;
    let wave = dir(store, id).join(AUDIO_FILE);
    if !wave.is_file() { return Err(SubtitleError::Storage); }
    let (plan, actor) = match LocalDiarizer::configured(config) {
        Some(diarizer) => (from_turns(&review.cues, &diarizer.diarize(&wave).await?), Actor::Ai),
        None => (from_voice(&review.cues, &read_wav_pcm(&wave).await?), Actor::System),
    };
    let (speakers, assignment) = speaker_plan(&review.speakers, &plan);
    for (cue, speaker) in review.cues.iter_mut().zip(assignment) { cue.speaker = speaker; }
    review.speakers = speakers;
    if review.info.revision == u64::MAX { return Err(SubtitleError::Storage); }
    review.info.revision += 1;
    review.info.actor = actor;
    atomic_json(&dir(store, id).join(REVIEW_FILE), &review).await.map_err(|_| SubtitleError::Storage)?;
    Ok(review)
}

/// Each cue gets the turn it overlaps most; a cue no turn covers stays unassigned.
fn from_turns(cues: &[Cue], turns: &[Turn]) -> Vec<Option<u32>> {
    cues.iter().map(|cue| {
        let start = millis_for_ticks(cue.start_ticks).unwrap_or(0);
        let end = millis_for_ticks(cue.end_ticks).unwrap_or(start);
        turns.iter()
            .map(|turn| ((end.min(turn.end_ms) - start.max(turn.start_ms)).max(0), turn.speaker))
            .filter(|(overlap, _)| *overlap > 0)
            .max_by_key(|(overlap, _)| *overlap)
            .map(|(_, speaker)| speaker)
    }).collect()
}

/// Rough grouping without a model: a new voice starts when pitch and brightness
/// move far enough from every voice heard so far.
fn from_voice(cues: &[Cue], pcm: &[u8]) -> Vec<Option<u32>> {
    let mut voices: Vec<(f32, f32, usize)> = vec![];
    cues.iter().map(|cue| {
        let start = millis_for_ticks(cue.start_ticks).unwrap_or(0);
        let end = millis_for_ticks(cue.end_ticks).unwrap_or(start);
        let Some((pitch, bright)) = voice_of(pcm, start, end) else { return None; };
        let nearest = voices.iter().enumerate()
            .map(|(index, (mean_pitch, mean_bright, _))| {
                (index, (pitch - mean_pitch).abs() / mean_pitch.max(1.0) + 0.6 * (bright - mean_bright).abs() / mean_bright.max(1e-6))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match nearest {
            Some((index, distance)) if distance < 0.25 => {
                let voice = &mut voices[index];
                let count = voice.2 as f32 + 1.0;
                voice.0 = (voice.0 * voice.2 as f32 + pitch) / count;
                voice.1 = (voice.1 * voice.2 as f32 + bright) / count;
                voice.2 += 1;
                Some(index as u32)
            }
            _ => {
                voices.push((pitch, bright, 1));
                Some((voices.len() - 1) as u32)
            }
        }
    }).collect()
}

/// Pitch (Hz) and brightness (zero crossings per second) of one stretch of audio.
fn voice_of(pcm: &[u8], start_ms: i64, end_ms: i64) -> Option<(f32, f32)> {
    const RATE: i64 = whisper::SAMPLE_RATE as i64;
    let from = (start_ms.max(0) * RATE / 1000) as usize * 2;
    let to = ((end_ms.max(0) * RATE / 1000) as usize * 2).min(pcm.len());
    let samples: Vec<i16> = pcm.get(from..to)?
        .chunks_exact(2)
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    if samples.len() < whisper::SAMPLE_RATE as usize / 10 { return None; }
    let crossings = samples.windows(2).filter(|pair| (pair[0] < 0) != (pair[1] < 0)).count();
    let bright = crossings as f32 / (samples.len() as f32 / whisper::SAMPLE_RATE as f32);
    // Autocorrelation over 40 ms windows: the strongest lag between 80 and 400 Hz.
    const WINDOW: usize = 640;
    const MIN_LAG: usize = 40;
    const MAX_LAG: usize = 200;
    let mut pitches = vec![];
    for window in samples.chunks(WINDOW).take(24) {
        if window.len() < WINDOW { break; }
        let energy: f32 = window.iter().map(|s| f32::from(*s) * f32::from(*s)).sum();
        if energy < 1.0 { continue; }
        let mut best = (0f32, 0usize);
        for lag in MIN_LAG..=MAX_LAG {
            let sum: f32 = window[..WINDOW - lag].iter().zip(&window[lag..]).map(|(a, b)| f32::from(*a) * f32::from(*b)).sum();
            if sum > best.0 { best = (sum, lag); }
        }
        if best.1 > 0 { pitches.push(whisper::SAMPLE_RATE as f32 / best.1 as f32); }
    }
    if pitches.is_empty() { return None; }
    pitches.sort_by(|a, b| a.total_cmp(b));
    Some((pitches[pitches.len() / 2], bright))
}

/// Renames and colours survive a re-run: the nth voice keeps what it had.
fn speaker_plan(previous: &[Speaker], plan: &[Option<u32>]) -> (Vec<Speaker>, Vec<Option<u16>>) {
    let mut order: Vec<u32> = vec![];
    for speaker in plan.iter().flatten() {
        if !order.contains(speaker) { order.push(*speaker); }
    }
    let speakers: Vec<Speaker> = order.iter().enumerate().map(|(position, _)| {
        let id = (position + 1) as u16;
        match previous.get(position) {
            Some(old) => Speaker { id, name: old.name.clone(), color: old.color.clone() },
            None => Speaker { id, name: format!("说话人 {}", position + 1), color: PALETTE[position % PALETTE.len()].into() },
        }
    }).collect();
    let assignment = plan.iter().map(|speaker| {
        speaker.and_then(|raw| order.iter().position(|item| *item == raw)).map(|position| (position + 1) as u16)
    }).collect();
    (speakers, assignment)
}

/// PCM samples of a stored review track, without the WAV container.
async fn read_wav_pcm(path: &Path) -> Result<Vec<u8>, SubtitleError> {
    let bytes = fs::read(path).await.map_err(|_| SubtitleError::Storage)?;
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let size = u32::from_le_bytes([bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7]]) as usize;
        if &bytes[offset..offset + 4] == b"data" {
            return bytes.get(offset + 8..(offset + 8 + size).min(bytes.len())).map(<[u8]>::to_vec).ok_or(SubtitleError::Storage);
        }
        offset += 8 + size + size % 2;
    }
    Err(SubtitleError::Storage)
}

/// Cut the timeline into `count` parts at the longest pauses between lines.
pub async fn auto_parts(store: &Store, id: Uuid, count: usize) -> Result<Review, SubtitleError> {
    let _guard = lock(&store.subtitles_dir(), ".review.lock").await?;
    let mut review = get(store, id).await?;
    let count = count.clamp(1, MAX_PARTS);
    // The widest pauses become the boundaries, longest first.
    let mut gaps: Vec<(i64, i64)> = review.cues.windows(2)
        .filter_map(|pair| (pair[1].start_ticks > pair[0].end_ticks).then_some((pair[1].start_ticks - pair[0].end_ticks, pair[1].start_ticks)))
        .collect();
    gaps.sort_by(|a, b| b.0.cmp(&a.0));
    let mut cuts: Vec<i64> = gaps.iter().take(count.saturating_sub(1)).map(|(_, at)| *at).collect();
    cuts.sort();
    let mut parts = vec![];
    let mut start = 0;
    for boundary in cuts.into_iter().chain(std::iter::once(review.info.duration_ticks)) {
        if boundary <= start { continue; }
        parts.push(Part { id: (parts.len() + 1) as u16, title: format!("第 {} P", parts.len() + 1), start_ticks: start, end_ticks: boundary });
        start = boundary;
    }
    validate_parts(&review, &parts)?;
    review.parts = parts;
    if review.info.revision == u64::MAX { return Err(SubtitleError::Storage); }
    review.info.revision += 1;
    review.info.actor = Actor::Human;
    atomic_json(&dir(store, id).join(REVIEW_FILE), &review).await.map_err(|_| SubtitleError::Storage)?;
    Ok(review)
}

/// SRT for the whole review, one part, or one speaker.
pub async fn srt_filtered(store: &Store, id: Uuid, expected: u64, speaker: Option<u16>, part: Option<u16>) -> Result<String, SubtitleError> {
    let mut review = at_revision(store, id, expected).await?;
    let mut cues = std::mem::take(&mut review.cues);
    validate(&review, &mut cues, &review.speakers)?;
    let range = part.and_then(|id| review.parts.iter().find(|item| item.id == id)).map(|part| (part.start_ticks, part.end_ticks));
    let cues: Vec<Cue> = cues.into_iter()
        .filter(|cue| speaker.is_none_or(|id| cue.speaker == Some(id)))
        .filter(|cue| range.is_none_or(|(start, end)| cue.start_ticks >= start && cue.start_ticks < end))
        .collect();
    if cues.is_empty() { return Err(SubtitleError::Empty); }
    Ok(srt_text(&review, &cues, range.map(|(start, _)| start).unwrap_or(0)))
}

/// ASS keeps the speaker colours, which SRT cannot carry.
pub async fn ass(store: &Store, id: Uuid, expected: u64, part: Option<u16>) -> Result<String, SubtitleError> {
    let mut review = at_revision(store, id, expected).await?;
    let mut cues = std::mem::take(&mut review.cues);
    validate(&review, &mut cues, &review.speakers)?;
    let range = part.and_then(|id| review.parts.iter().find(|item| item.id == id)).map(|part| (part.start_ticks, part.end_ticks));
    let cues: Vec<Cue> = cues.into_iter()
        .filter(|cue| range.is_none_or(|(start, end)| cue.start_ticks >= start && cue.start_ticks < end))
        .collect();
    if cues.is_empty() { return Err(SubtitleError::Empty); }
    let shift = range.map(|(start, _)| start).unwrap_or(0);
    use std::fmt::Write;
    let mut out = String::from("[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Noto Sans CJK SC,48,&H00FFFFFF,&H000000FF,&H00101010,&H80000000,0,0,0,0,100,100,0,0,1,2,0,2,40,40,40,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    for cue in &cues {
        let start = ass_time(cue_millis(cue.start_ticks)? - millis_for_ticks(shift).unwrap_or(0));
        let end = ass_time(cue_millis(cue.end_ticks)? - millis_for_ticks(shift).unwrap_or(0));
        let (name, colour) = match cue.speaker.and_then(|id| review.speakers.iter().find(|speaker| speaker.id == id)) {
            Some(speaker) => (speaker.name.trim().to_string(), ass_colour(&speaker.color)),
            None => (String::new(), String::from("&H00FFFFFF&")),
        };
        let text = cue.text.replace('\n', "\\N");
        let _ = writeln!(out, "Dialogue: 0,{start},{end},Default,{name},0,0,0,,{{\\c{colour}}}{text}");
    }
    Ok(out)
}

fn srt_text(review: &Review, cues: &[Cue], shift_ticks: i64) -> String {
    use std::fmt::Write;
    let shift = millis_for_ticks(shift_ticks).unwrap_or(0);
    let mut output = String::new();
    for (index, cue) in cues.iter().enumerate() {
        let start = srt_time(cue_millis(cue.start_ticks).unwrap_or(0) - shift);
        let end = srt_time(cue_millis(cue.end_ticks).unwrap_or(0) - shift);
        let text = cue.text.replace('\n', "\r\n");
        let line = match cue.speaker.and_then(|id| review.speakers.iter().find(|speaker| speaker.id == id)) {
            Some(speaker) => format!("{}：{text}", speaker.name.trim()),
            None => text,
        };
        let _ = write!(output, "{}\r\n{start} --> {end}\r\n{line}\r\n\r\n", index + 1);
    }
    output
}

fn ass_time(ms: i64) -> String {
    let ms = ms.max(0);
    format!("{}:{:02}:{:02}.{:02}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000 / 10)
}

/// `#rrggbb` to the BGR form ASS expects.
fn ass_colour(hex: &str) -> String {
    let digits: Vec<char> = hex.trim_start_matches('#').chars().collect();
    if digits.len() != 6 { return "&H00FFFFFF&".into(); }
    let channel = |from: usize| digits[from..from + 2].iter().collect::<String>();
    format!("&H{}{}{}&", channel(4).to_uppercase(), channel(2).to_uppercase(), channel(0).to_uppercase())
}

/// One exported part: a cut video plus its subtitle files.
#[derive(Serialize)]
pub struct Exported { pub id: u16, pub title: String, pub video: String, pub srt: String, pub ass: String }

/// Cut every part out of the uploaded source and write its subtitles beside it.
pub async fn export(config: &Config, store: &Store, id: Uuid, expected: u64, bytes: &[u8]) -> Result<Vec<Exported>, SubtitleError> {
    if bytes.is_empty() || bytes.len() > MAX_EXPORT_UPLOAD { return Err(SubtitleError::InvalidSource); }
    let review = at_revision(store, id, expected).await?;
    let root = dir(store, id);
    let out = root.join("exports");
    fs::create_dir_all(&out).await.map_err(|_| SubtitleError::Storage)?;
    let staging = tempfile::Builder::new().prefix(".export-").tempdir_in(&root).map_err(|_| SubtitleError::Storage)?;
    let input = staging.path().join("source.media");
    fs::write(&input, bytes).await.map_err(|_| SubtitleError::Storage)?;
    let parts: Vec<Part> = if review.parts.is_empty() {
        vec![Part { id: 1, title: review.info.name.clone(), start_ticks: 0, end_ticks: review.info.duration_ticks }]
    } else {
        review.parts.clone()
    };
    let mut files = vec![];
    for part in &parts {
        let stem = format!("part-{:02}", part.id);
        let video = out.join(format!("{stem}.mp4"));
        cut(config, &input, &video, part.start_ticks, part.end_ticks).await?;
        fs::write(out.join(format!("{stem}.srt")), srt_filtered(store, id, expected, None, Some(part.id)).await?)
            .await.map_err(|_| SubtitleError::Storage)?;
        fs::write(out.join(format!("{stem}.ass")), ass(store, id, expected, Some(part.id)).await?)
            .await.map_err(|_| SubtitleError::Storage)?;
        files.push(Exported { id: part.id, title: part.title.clone(), video: format!("{stem}.mp4"), srt: format!("{stem}.srt"), ass: format!("{stem}.ass") });
    }
    Ok(files)
}

async fn cut(config: &Config, input: &Path, output: &Path, start_ticks: i64, end_ticks: i64) -> Result<(), SubtitleError> {
    let start = millis_for_ticks(start_ticks).map_err(|_| SubtitleError::Export)?;
    let end = millis_for_ticks(end_ticks).map_err(|_| SubtitleError::Export)?;
    if end <= start { return Err(SubtitleError::Export); }
    let mut cmd = Command::new(&config.ffmpeg);
    cmd.args([
        "-hide_banner", "-loglevel", "error", "-nostdin", "-y",
        "-protocol_whitelist", "file",
        "-format_whitelist", "aac,flac,matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,mp3,ogg,wav",
        "-ss",
    ]).arg(format!("{}.{:03}", start / 1000, start % 1000))
      .arg("-to").arg(format!("{}.{:03}", end / 1000, end % 1000))
      .arg("-i").arg(input)
      .args(["-map", "0:v:0?", "-map", "0:a:0?", "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-c:a", "aac", "-movflags", "+faststart"])
      .arg(output)
      .stdin(Stdio::null());
    let run = tokio::time::timeout(Duration::from_secs(600), cmd.status()).await;
    match run {
        Ok(Ok(status)) if status.success() => Ok(()),
        _ => Err(SubtitleError::Export),
    }
}

/// Read one exported file; the name is a plain file name, never a path.
pub async fn exported(store: &Store, id: Uuid, name: &str) -> Result<(PathBuf, &'static str), SubtitleError> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") { return Err(SubtitleError::Missing); }
    let path = dir(store, id).join("exports").join(name);
    if !path.is_file() { return Err(SubtitleError::Missing); }
    let kind = match path.extension().and_then(|ext| ext.to_str()) {
        Some("mp4") => "video/mp4",
        Some("srt") => "application/x-subrip; charset=utf-8",
        Some("ass") => "text/x-ssa; charset=utf-8",
        _ => return Err(SubtitleError::Missing),
    };
    Ok((path, kind))
}

pub async fn delete(store: &Store, id: Uuid, expected: u64) -> Result<(), SubtitleError> {
    let _guard = lock(&store.subtitles_dir(), ".review.lock").await?;
    at_revision(store, id, expected).await?;
    fs::remove_dir_all(dir(store, id)).await.map_err(|_| SubtitleError::Storage)
}

pub async fn srt(store: &Store, id: Uuid, expected: u64) -> Result<String, SubtitleError> {
    let mut review = at_revision(store, id, expected).await?;
    let mut cues = std::mem::take(&mut review.cues);
    validate(&review, &mut cues, &review.speakers)?;
    if cues.is_empty() { return Err(SubtitleError::Empty); }
    Ok(srt_text(&review, &cues, 0))
}

pub(crate) fn srt_time(ms: i64) -> String {
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn cue_millis(ticks: i64) -> Result<i64, SubtitleError> {
    millis_for_ticks(ticks).map_err(|_| SubtitleError::InvalidCue)
}

fn cue_ticks(ms: i64) -> Result<i64, SubtitleError> {
    ticks_for_millis(ms).map_err(|_| SubtitleError::InvalidCue)
}

fn valid_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn validate_speakers(speakers: &[Speaker]) -> Result<(), SubtitleError> {
    if speakers.len() > MAX_SPEAKERS { return Err(SubtitleError::InvalidSpeaker); }
    let mut ids = HashSet::new();
    for speaker in speakers {
        let name = speaker.name.trim();
        if name.is_empty() || name.chars().count() > MAX_SPEAKER_NAME || name.chars().any(char::is_control)
            || !valid_color(&speaker.color) || !ids.insert(speaker.id) {
            return Err(SubtitleError::InvalidSpeaker);
        }
    }
    Ok(())
}

fn validate_parts(review: &Review, parts: &[Part]) -> Result<(), SubtitleError> {
    if parts.len() > MAX_PARTS { return Err(SubtitleError::InvalidPart); }
    let mut ids = HashSet::new();
    let mut end = 0;
    for part in parts {
        let title = part.title.trim();
        if title.is_empty() || title.chars().count() > MAX_PART_TITLE || title.chars().any(char::is_control)
            || !ids.insert(part.id) || part.start_ticks < end || part.end_ticks <= part.start_ticks
            || part.end_ticks > review.info.duration_ticks {
            return Err(SubtitleError::InvalidPart);
        }
        end = part.end_ticks;
    }
    Ok(())
}

fn validate(review: &Review, cues: &mut [Cue], speakers: &[Speaker]) -> Result<(), SubtitleError> {
    if cues.len() > MAX_CUES { return Err(SubtitleError::InvalidCue); }
    cues.sort_by_key(|cue| cue.start_ticks);
    let mut end = 0;
    let mut raw_ids = HashSet::new();
    for cue in cues {
        if cue.start_ticks < end || cue.end_ticks <= cue.start_ticks || cue.end_ticks > review.info.duration_ticks
           || cue_millis(cue.start_ticks).is_err() || cue_millis(cue.end_ticks).is_err() || cue.text.len() > MAX_TEXT
           || cue.raw_index.is_some_and(|id| id >= review.raw.len() || !raw_ids.insert(id))
           || cue.speaker.is_some_and(|id| !speakers.iter().any(|speaker| speaker.id == id)) {
            return Err(SubtitleError::InvalidCue);
        }
        let normalized = cue.text.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
            return Err(SubtitleError::InvalidCue);
        }
        // A blank line inside a cue would prematurely terminate an SRT block.
        cue.text = normalized.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n");
        if cue.text.is_empty() { return Err(SubtitleError::InvalidCue); }
        end = cue.end_ticks;
    }
    Ok(())
}

fn draft(info: Summary, speech: whisper::Speech, pcm: &[u8]) -> Result<Review, SubtitleError> {
    if speech.transcription.len() > MAX_CUES || info.language.is_empty() || info.language.len() > 8
        || !info.language.bytes().all(|b| b.is_ascii_lowercase())
        || speech.transcription.iter().any(|s| s.text.len() > MAX_TEXT || s.offsets.from.abs_diff(0) > 600_000 || s.offsets.to.abs_diff(0) > 600_000) {
        return Err(whisper::Failure::AsrFailed.into());
    }
    let raw: Vec<_> = speech.transcription.into_iter().map(|segment| {
        let scores = segment.tokens.iter().filter(|token| !token.text.starts_with("[_") && token.text.chars().any(char::is_alphanumeric))
            .filter_map(|token| token.p.filter(|p| (0.0..=1.0).contains(p)));
        let (count, weak) = scores.fold((0, 0), |(n, weak), p| (n + 1, weak + usize::from(p < 0.55)));
        RawSegment { source_start_ms: segment.offsets.from, source_end_ms: segment.offsets.to,
            text: segment.text, low_confidence: weak > 0 && weak * 4 >= count }
    }).collect();
    let mut order: Vec<_> = (0..raw.len()).collect();
    order.sort_by_key(|&index| raw[index].source_start_ms);
    // Do not round the audio endpoint up past the last decoded sample.
    let limit = floor_millis_for_ticks(info.duration_ticks).map_err(|_| SubtitleError::InvalidCue)?;
    let mut end = 0;
    let mut cues = vec![];
    for index in order {
        let original = &raw[index];
        let start = original.source_start_ms.clamp(end, limit);
        let stop = original.source_end_ms.clamp(0, limit);
        let text = wrap(&original.text);
        if start >= stop || text.is_empty() { continue; }
        cues.push(Cue { start_ticks: cue_ticks(start)?, end_ticks: cue_ticks(stop)?, text, raw_index: Some(index), reviewed: false, speaker: None });
        end = stop;
    }
    let gaps = audible_gaps(pcm, &cues, limit)?;
    let mut review = Review { info, cues: vec![], speakers: vec![], parts: vec![], raw, gaps };
    validate(&review, &mut cues, &review.speakers)?;
    review.cues = cues;
    Ok(review)
}

// Preserve words, including names; line breaks never assign speculative timestamps.
fn wrap(text: &str) -> String {
    let mut wrapped = String::new();
    let mut width = 0;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|part| !part.is_empty()) {
        let word_width = word.chars().map(display_width).sum::<usize>();
        if width > 0 {
            if width + 1 + word_width > 42 { wrapped.push('\n'); width = 0; }
            else { wrapped.push(' '); width += 1; }
        }
        for ch in word.chars() {
            let unit = display_width(ch);
            if width > 0 && width + unit > 42 && !ch.is_ascii() { wrapped.push('\n'); width = 0; }
            wrapped.push(ch);
            width += unit;
        }
    }
    wrapped
}

fn display_width(ch: char) -> usize {
    if matches!(ch, '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}') { 2 } else { 1 }
}

// Screen unmatched audio for noticeable energy, not for speech. Be explicit
// about this distinction in the review UI. A held tone/music can be flagged too.
fn audible_gaps(pcm: &[u8], cues: &[Cue], duration_ms: i64) -> Result<Vec<Bounds>, SubtitleError> {
    let mut gaps = vec![];
    let mut previous_end = 0;
    let ranges = cues.iter().map(|cue| -> Result<_, SubtitleError> { Ok((cue_millis(cue.start_ticks)?, cue_millis(cue.end_ticks)?)) });
    for range in ranges.chain([Ok((duration_ms, duration_ms))]) {
        let (start, end) = range?;
        if start - previous_end >= 900 {
            const BLOCK: usize = whisper::SAMPLE_RATE as usize / 10;
            const BYTES_MS: usize = whisper::SAMPLE_RATE as usize * 2 / 1000;
            let from = (previous_end + 100) as usize * BYTES_MS;
            let to = (start - 100) as usize * BYTES_MS;
            let blocks = pcm.get(from..to).ok_or(SubtitleError::InvalidCue)?.chunks_exact(BLOCK * 2);
            let mut run = 0;
            let mut first = None;
            let mut last = 0;
            for (index, block) in blocks.enumerate() {
                let energy: i64 = block.chunks_exact(2).map(|s| i64::from(i16::from_le_bytes([s[0], s[1]])).pow(2)).sum();
                if energy >= 400i64.pow(2) * BLOCK as i64 { run += 1; } else { run = 0; }
                if run >= 3 {
                    first.get_or_insert(index + 1 - run);
                    last = index + 1;
                }
            }
            if let Some(first) = first {
                gaps.push(Bounds { start_ticks: cue_ticks(previous_end + 100 + first as i64 * 100)?,
                    end_ticks: cue_ticks(previous_end + 100 + last as i64 * 100)? });
            }
        }
        previous_end = end;
    }
    Ok(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::time::TICKS_PER_SECOND;

    fn fixture() -> Review {
        let pcm = vec![0; 3 * 16_000 * 2];
        let speech = serde_json::from_value(json!({"result":{"language":"zh"},"transcription":[
            {"offsets":{"from":900,"to":3300},"text":"  十二颗钻石  ","tokens":[{"text":"十","p":0.4},{"text":"[_end_]","p":1.0}]},
            {"offsets":{"from":-10,"to":1000},"text":"先把金锭放进去"},
        ]})).unwrap();
        draft(Summary { id: Uuid::new_v4(), name: "录音.wav".into(), duration_ticks: 3 * TICKS_PER_SECOND,
            model: "base".into(), language: "zh".into(), revision: 1, actor: Actor::System, created_at: Utc::now() }, speech, &pcm).unwrap()
    }

    #[tokio::test]
    async fn saves_edits_and_exports_without_rewriting_the_original_heard_text() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let review = fixture();
        let id = review.info.id;
        assert_eq!(review.cues[0].start_ticks, 0);
        assert_eq!(review.cues[1].start_ticks, TICKS_PER_SECOND);
        assert_eq!(review.cues[1].end_ticks, 3 * TICKS_PER_SECOND);
        assert!(review.raw[0].low_confidence);
        let folder = dir(&store, id);
        atomic_json(&folder.join(REVIEW_FILE), &review).await.unwrap();
        assert_eq!(list(&store).await.unwrap()[0].name, "录音.wav");
        let mut cues = review.cues.clone();
        cues[1].text = "十二块钻石\r\n\r\n请核对".into();
        cues[1].reviewed = true;
        let saved = save(&store, id, Update { expected_revision: 1, cues: cues.clone(), speakers: None, parts: None }).await.unwrap();
        assert_eq!(saved.raw[0].text, "  十二颗钻石  ");
        assert_eq!(saved.raw[0].source_end_ms, 3300);
        assert_eq!(saved.info.revision, 2);
        assert!(matches!(saved.info.actor, Actor::Human));
        assert!(matches!(save(&store, id, Update { expected_revision: 1, cues, speakers: None, parts: None }).await, Err(SubtitleError::Conflict { current: 2 })));
        assert!(matches!(srt(&store, id, 1).await, Err(SubtitleError::Conflict { current: 2 })));
        assert_eq!(srt(&store, id, 2).await.unwrap(), "1\r\n00:00:00,000 --> 00:00:01,000\r\n先把金锭放进去\r\n\r\n2\r\n00:00:01,000 --> 00:00:03,000\r\n十二块钻石\r\n请核对\r\n\r\n");
        assert!(matches!(delete(&store, id, 1).await, Err(SubtitleError::Conflict { current: 2 })));
        delete(&store, id, 2).await.unwrap();
        assert!(list(&store).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn renaming_a_speaker_changes_every_line_of_that_person() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let review = fixture();
        let id = review.info.id;
        atomic_json(&dir(&store, id).join(REVIEW_FILE), &review).await.unwrap();
        let mut cues = review.cues.clone();
        cues[0].speaker = Some(1);
        cues[1].speaker = Some(1);
        let speakers = vec![Speaker { id: 1, name: "A".into(), color: "#4c7dff".into() }];
        let saved = save(&store, id, Update { expected_revision: 1, cues, speakers: Some(speakers), parts: None }).await.unwrap();
        assert_eq!(saved.speakers.len(), 1);
        // The name lives in the table, so one rename reaches both lines.
        let renamed = vec![Speaker { id: 1, name: "主持人".into(), color: "#4c7dff".into() }];
        let saved = save(&store, id, Update { expected_revision: 2, cues: saved.cues.clone(), speakers: Some(renamed), parts: None }).await.unwrap();
        assert_eq!(saved.speakers[0].name, "主持人");
        let exported = srt(&store, id, saved.info.revision).await.unwrap();
        assert_eq!(exported.matches("主持人：").count(), 2);
        // An unknown speaker or a broken colour is refused, not silently dropped.
        let mut orphan = saved.cues.clone();
        orphan[0].speaker = Some(9);
        assert!(matches!(save(&store, id, Update { expected_revision: saved.info.revision, cues: orphan, speakers: None, parts: None }).await, Err(SubtitleError::InvalidCue)));
        let bad = vec![Speaker { id: 1, name: "A".into(), color: "blue".into() }];
        assert!(matches!(save(&store, id, Update { expected_revision: saved.info.revision, cues: saved.cues.clone(), speakers: Some(bad), parts: None }).await, Err(SubtitleError::InvalidSpeaker)));
    }

    #[test]
    fn diarization_turns_become_speakers_and_renames_survive_a_rerun() {
        let review = fixture();
        let turns = vec![
            Turn { start_ms: 0, end_ms: 1000, speaker: 0 },
            Turn { start_ms: 1000, end_ms: 3000, speaker: 1 },
        ];
        let plan = from_turns(&review.cues, &turns);
        assert_eq!(plan, vec![Some(0), Some(1)]);
        let (speakers, assignment) = speaker_plan(&[], &plan);
        assert_eq!(speakers.len(), 2);
        assert_eq!(assignment, vec![Some(1), Some(2)]);
        assert_eq!(speakers[0].name, "说话人 1");
        assert!(speakers[0].color.starts_with('#'));
        // A rename and a colour survive the next run.
        let renamed = vec![Speaker { id: 1, name: "主持人".into(), color: "#123456".into() }, speakers[1].clone()];
        let (speakers, _) = speaker_plan(&renamed, &plan);
        assert_eq!(speakers[0].name, "主持人");
        assert_eq!(speakers[0].color, "#123456");
        // A line no turn covers stays unassigned instead of guessing.
        let plan = from_turns(&review.cues, &[Turn { start_ms: 0, end_ms: 500, speaker: 0 }]);
        assert_eq!(plan[1], None);
        let (_, assignment) = speaker_plan(&[], &plan);
        assert_eq!(assignment, vec![Some(1), None]);
    }

    #[tokio::test]
    async fn parts_split_at_the_widest_pauses_and_export_per_part_subtitles() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let review = fixture();
        let id = review.info.id;
        atomic_json(&dir(&store, id).join(REVIEW_FILE), &review).await.unwrap();
        // The fixture has one cue at 0–1 s and one at 1–3 s: no pause to cut at,
        // so a two-part split still yields one part covering everything.
        let split = auto_parts(&store, id, 2).await.unwrap();
        assert_eq!(split.parts.len(), 1);
        assert_eq!(split.parts[0].end_ticks, review.info.duration_ticks);
        // Overlapping or unnamed parts are refused.
        let parts = vec![
            Part { id: 1, title: "A".into(), start_ticks: 0, end_ticks: 2 * TICKS_PER_SECOND },
            Part { id: 2, title: "B".into(), start_ticks: TICKS_PER_SECOND, end_ticks: 3 * TICKS_PER_SECOND },
        ];
        assert!(matches!(validate_parts(&split, &parts), Err(SubtitleError::InvalidPart)));
        // A part subtitle starts at the part's own zero and names its speaker.
        let mut cues = split.cues.clone();
        cues[0].speaker = Some(1);
        let saved = save(&store, id, Update {
            expected_revision: split.info.revision, cues,
            speakers: Some(vec![Speaker { id: 1, name: "主持人".into(), color: "#4c7dff".into() }]),
            parts: Some(vec![Part { id: 1, title: "开场".into(), start_ticks: 0, end_ticks: TICKS_PER_SECOND }]),
        }).await.unwrap();
        let text = srt_filtered(&store, id, saved.info.revision, None, Some(1)).await.unwrap();
        assert!(text.contains("主持人：先把金锭放进去"));
        assert!(text.starts_with("1\r\n00:00:00,000 --> 00:00:01,000"));
        // A speaker filter keeps only that person's lines.
        let only = srt_filtered(&store, id, saved.info.revision, Some(1), None).await.unwrap();
        assert_eq!(only.matches("-->").count(), 1);
        // ASS carries the colour in BGR order.
        let ass = ass(&store, id, saved.info.revision, Some(1)).await.unwrap();
        assert!(ass.contains("{\\c&HFF7D4C&}"));
        assert!(ass.contains("Dialogue: 0,0:00:00.00,0:00:01.00,Default,主持人"));
    }

    #[test]
    fn flags_audible_unmatched_spans_and_rejects_overlapping_edits() {
        let review = fixture();
        let mut cues = review.cues.clone();
        cues[0].end_ticks += ticks_for_millis(1).unwrap();
        assert!(matches!(validate(&review, &mut cues, &[]), Err(SubtitleError::InvalidCue)));
        let silence = vec![0; 16_000 * 2];
        assert!(audible_gaps(&silence, &[], 1000).unwrap().is_empty());
        let signal = [3000i16.to_le_bytes(); 16000].concat();
        let gaps = audible_gaps(&signal, &[], 1000).unwrap();
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].start_ticks, ticks_for_millis(100).unwrap());
        assert_eq!(gaps[0].end_ticks, ticks_for_millis(900).unwrap());
    }

    #[test]
    fn drafts_floor_partial_milliseconds_and_edits_require_alignment() {
        let samples = 1_601; // 100 ms + one sample at 16 kHz.
        let pcm = vec![0; samples as usize * 2];
        let mut info = fixture().info;
        info.duration_ticks = RationalRate::per_second(whisper::SAMPLE_RATE).ticks_for_frames(samples).unwrap();
        let speech = serde_json::from_value(json!({"result":{"language":"en"},"transcription":[
            {"offsets":{"from":0,"to":101},"text":"Check sample boundary"}
        ]})).unwrap();
        let review = draft(info, speech, &pcm).unwrap();
        assert_eq!(review.cues[0].end_ticks, 25_401_600_000);
        let mut cues = review.cues.clone();
        cues[0].end_ticks += 1; // Still inside the audio, but not a valid SRT boundary.
        assert!(matches!(validate(&review, &mut cues, &[]), Err(SubtitleError::InvalidCue)));
    }
}
