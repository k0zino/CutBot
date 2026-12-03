use std::{collections::HashSet, fs::TryLockError, io::ErrorKind, path::{Path, PathBuf}};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::fs;
use uuid::Uuid;

use crate::{
    adapters::whisper::{self, LocalWhisper}, config::Config, domain::Actor, store::{atomic_json, FileLock, Store},
    time::{RationalRate, floor_millis_for_ticks, millis_for_ticks, ticks_for_millis},
};

const MAX_REVIEWS: usize = 32;
const MAX_CUES: usize = 600;
const MAX_TEXT: usize = 2048;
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
    #[error("没有可导出的字幕。请先保存至少一段。")]
    Empty,
    #[error("无法读取或保存本机字幕。请检查数据目录权限与空间。")]
    Storage,
    #[error(transparent)]
    Engine(#[from] whisper::Failure),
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

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub text: String,
    pub raw_index: Option<usize>,
    pub reviewed: bool,
}

#[derive(Deserialize, Serialize)]
pub struct Review {
    #[serde(flatten)]
    pub info: Summary,
    pub cues: Vec<Cue>,
    raw: Vec<RawSegment>,
    gaps: Vec<Bounds>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub expected_revision: u64,
    pub cues: Vec<Cue>,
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
    validate(&review, &mut cues)?;
    if review.info.revision == u64::MAX { return Err(SubtitleError::Storage); }
    review.info.revision += 1;
    review.info.actor = Actor::Human;
    review.cues = cues;
    atomic_json(&dir(store, id).join(REVIEW_FILE), &review).await.map_err(|_| SubtitleError::Storage)?;
    Ok(review)
}

pub async fn delete(store: &Store, id: Uuid, expected: u64) -> Result<(), SubtitleError> {
    let _guard = lock(&store.subtitles_dir(), ".review.lock").await?;
    at_revision(store, id, expected).await?;
    fs::remove_dir_all(dir(store, id)).await.map_err(|_| SubtitleError::Storage)
}

pub async fn srt(store: &Store, id: Uuid, expected: u64) -> Result<String, SubtitleError> {
    let mut review = at_revision(store, id, expected).await?;
    let mut cues = std::mem::take(&mut review.cues);
    validate(&review, &mut cues)?;
    if cues.is_empty() { return Err(SubtitleError::Empty); }
    use std::fmt::Write;
    let mut output = String::new();
    for (index, cue) in cues.iter().enumerate() {
        let start = srt_time(cue_millis(cue.start_ticks)?);
        let end = srt_time(cue_millis(cue.end_ticks)?);
        let _ = write!(output, "{}\r\n{start} --> {end}\r\n{}\r\n\r\n", index + 1, cue.text.replace('\n', "\r\n"));
    }
    Ok(output)
}

fn srt_time(ms: i64) -> String {
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn cue_millis(ticks: i64) -> Result<i64, SubtitleError> {
    millis_for_ticks(ticks).map_err(|_| SubtitleError::InvalidCue)
}

fn cue_ticks(ms: i64) -> Result<i64, SubtitleError> {
    ticks_for_millis(ms).map_err(|_| SubtitleError::InvalidCue)
}

fn validate(review: &Review, cues: &mut [Cue]) -> Result<(), SubtitleError> {
    if cues.len() > MAX_CUES { return Err(SubtitleError::InvalidCue); }
    cues.sort_by_key(|cue| cue.start_ticks);
    let mut end = 0;
    let mut raw_ids = HashSet::new();
    for cue in cues {
        if cue.start_ticks < end || cue.end_ticks <= cue.start_ticks || cue.end_ticks > review.info.duration_ticks
           || cue_millis(cue.start_ticks).is_err() || cue_millis(cue.end_ticks).is_err() || cue.text.len() > MAX_TEXT
           || cue.raw_index.is_some_and(|id| id >= review.raw.len() || !raw_ids.insert(id)) {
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
        cues.push(Cue { start_ticks: cue_ticks(start)?, end_ticks: cue_ticks(stop)?, text, raw_index: Some(index), reviewed: false });
        end = stop;
    }
    let gaps = audible_gaps(pcm, &cues, limit)?;
    let mut review = Review { info, cues: vec![], raw, gaps };
    validate(&review, &mut cues)?;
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
        let saved = save(&store, id, Update { expected_revision: 1, cues: cues.clone() }).await.unwrap();
        assert_eq!(saved.raw[0].text, "  十二颗钻石  ");
        assert_eq!(saved.raw[0].source_end_ms, 3300);
        assert_eq!(saved.info.revision, 2);
        assert!(matches!(saved.info.actor, Actor::Human));
        assert!(matches!(save(&store, id, Update { expected_revision: 1, cues }).await, Err(SubtitleError::Conflict { current: 2 })));
        assert!(matches!(srt(&store, id, 1).await, Err(SubtitleError::Conflict { current: 2 })));
        assert_eq!(srt(&store, id, 2).await.unwrap(), "1\r\n00:00:00,000 --> 00:00:01,000\r\n先把金锭放进去\r\n\r\n2\r\n00:00:01,000 --> 00:00:03,000\r\n十二块钻石\r\n请核对\r\n\r\n");
        assert!(matches!(delete(&store, id, 1).await, Err(SubtitleError::Conflict { current: 2 })));
        delete(&store, id, 2).await.unwrap();
        assert!(list(&store).await.unwrap().is_empty());
    }

    #[test]
    fn flags_audible_unmatched_spans_and_rejects_overlapping_edits() {
        let review = fixture();
        let mut cues = review.cues.clone();
        cues[0].end_ticks += ticks_for_millis(1).unwrap();
        assert!(matches!(validate(&review, &mut cues), Err(SubtitleError::InvalidCue)));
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
        assert!(matches!(validate(&review, &mut cues), Err(SubtitleError::InvalidCue)));
    }
}
