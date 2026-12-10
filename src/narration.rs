//! Write against an existing cut, confirm its version, and audition a native mix before publishing it.
use std::{collections::BTreeSet, path::{Path, PathBuf}, time::Duration};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{fs, time::timeout};
use uuid::Uuid;

use crate::{
    adapters::{filmcraft, filmcraft_narration, tts}, app::AppState,
    domain::{Actor, Artifact, ProjectManifest, ProjectTarget, StateError},
    edits::managed_file, store::{atomic_json, read_json_or_default, verified_hash}, time::RationalRate,
};

pub const KIND: &str = "timeline.narration";
const TRACK_KEY: &str = "narration_track";
const PREVIEW_KEY: &str = "narration_mix";
const MAX_CUES: usize = 24;
const MAX_TEXT: usize = 800;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("另一窗口更新了旁白文稿。请重新打开后继续。")]
    Conflict,
    #[error("请先核对并确认当前画面和文稿。")]
    Unconfirmed,
    #[error("原生画面或成片已变化。请保存并关闭 FilmCraft 工程，在配音窗口点「更新画面」后重新确认。")]
    Stale,
    #[error("合成的旁白或混音试听已变化，请重新生成。")]
    Changed,
    #[error("请先保存并关闭 FilmCraft 中的原件，再确认加入旁白。")]
    NativeOpen,
    #[error("没有这段旁白或混音试听。")]
    Missing,
    #[error("FilmCraft 未能生成可用的混音：{0}")]
    Mix(String),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    id: Uuid,
    start_frame: i64,
    end_frame: i64,
    text: String,
    speed: u16,
}

#[derive(Clone, Deserialize, Serialize)]
struct Voice {
    id: Uuid,
    actor: Actor,
    model: tts::ModelId,
    #[serde(default)]
    speaker: u16,
    model_revision: String,
    project_revision: u64,
    script_revision: u64,
    sha256: String,
    speech_ticks: i64,
    clip_ticks: i64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Cue {
    #[serde(flatten)]
    line: Line,
    picture: Option<String>,
    voice: Option<Voice>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Snapshot {
    native: String,
    movie: String,
}

#[derive(Deserialize, Serialize)]
struct Confirmation {
    revision: u64,
    basis: Snapshot,
}

#[derive(Deserialize, Serialize)]
struct Preview {
    id: Uuid,
    native: String,
    movie: String,
    track: u64,
}

#[derive(Default, Deserialize, Serialize)]
struct Document {
    revision: u64,
    cues: Vec<Cue>,
    confirmation: Option<Confirmation>,
    preview: Option<Preview>,
}

#[derive(Serialize)]
pub struct View {
    revision: u64,
    project_revision: u64,
    frame_rate: RationalRate,
    frames: i64,
    cues: Vec<Cue>,
    confirmed: bool,
    preview: Option<Uuid>,
    applied: bool,
    has_track: bool,
    source_script: Option<String>,
    engine: tts::Status,
}

#[derive(Deserialize)]
pub struct Request {
    expected_revision: u64,
    document_revision: u64,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Save { lines: Vec<Line> },
    Confirm { lines: Vec<Line> },
    Generate { cue: Uuid, #[serde(default)] model: tts::ModelId, #[serde(default)] speaker: u16 },
    Preview,
    Apply { mix: Uuid, confirm_native_closed: bool, confirm_audition: bool },
}

struct Timeline {
    dir: PathBuf,
    native: PathBuf,
    movie: PathBuf,
    sequence: u64,
    rate: RationalRate,
    frames: i64,
    duration: i64,
    has_voice: bool,
}

impl Timeline {
    async fn read(state: &AppState, project: &ProjectManifest) -> anyhow::Result<Self> {
        let dir = fs::canonicalize(state.store.project_dir(project.id)).await?;
        let native = project.native.filmcraft.as_ref().filter(|a| a.provider == "filmcraft")
            .ok_or(Error::Invalid("需要已保存的 FilmCraft 时间线。"))?;
        let movie = project.artifact("preview_video").ok_or(Error::Invalid("请先生成当前时间线的成片。"))?;
        let native = managed_file(&dir, &native.path).await?;
        let movie = managed_file(&dir, &movie.path).await?;
        let info = timeout(Duration::from_secs(20), filmcraft::inspect(&state.config, &native)).await??;
        let sequence = info["id"].as_u64().context("FilmCraft 没有返回序列 ID")?;
        let rate: RationalRate = serde_json::from_value(info["settings"]["frame_rate"].clone())?;
        let frames = info["durationFrames"].as_i64().filter(|&v| v > 0).ok_or(Error::Invalid("请先剪出可播放的画面。"))?;
        let duration = rate.ticks_for_frames(frames)?;
        anyhow::ensure!(info["duration"] == duration && duration <= 9_007_199_254_740_991_i64,
            "时间线时长无法精确表示为整帧");
        let has_voice = track(project).is_some_and(|id| info["audio"].as_array().into_iter().flatten()
            .any(|track| track["id"] == id && track["items"].as_array().is_some_and(|items| !items.is_empty())));
        Ok(Self { dir, native, movie, sequence, rate, frames, duration, has_voice })
    }

    async fn snapshot(&self) -> anyhow::Result<Snapshot> {
        let (native, movie) = tokio::try_join!(verified_hash(&self.native), verified_hash(&self.movie))?;
        Ok(Snapshot { native, movie })
    }

    fn doc(&self) -> PathBuf { self.dir.join("narration.json") }
    fn asset(&self, id: Uuid) -> PathBuf { self.dir.join("assets").join(voice_name(id)) }
    fn stage_native(&self, id: Uuid) -> PathBuf { self.dir.join(format!(".narration-{id}.fcproj")) }
    fn stage_movie(&self, id: Uuid) -> PathBuf { self.dir.join(format!(".narration-{id}.mp4")) }
}

fn voice_name(id: Uuid) -> String { format!("旁白-{id}.wav") }

pub(crate) fn track(project: &ProjectManifest) -> Option<u64> {
    project.native.filmcraft.as_ref()?.metadata.get(TRACK_KEY)?.parse().ok()
}

async fn view(state: &AppState, project: &ProjectManifest, timeline: &Timeline, doc: Document) -> View {
    let confirmed = doc.confirmation.as_ref().is_some_and(|c| c.revision == project.revision);
    let mix = doc.preview.as_ref().map(|p| p.id);
    let preview = mix.filter(|_| confirmed);
    let applied = project.native.filmcraft.as_ref().and_then(|a| a.metadata.get(PREVIEW_KEY))
        .is_some_and(|value| mix.is_some_and(|id| value == &id.to_string()));
    View {
        revision: doc.revision, project_revision: project.revision, frame_rate: timeline.rate,
        frames: timeline.frames, cues: doc.cues, confirmed, preview, applied, has_track: timeline.has_voice,
        source_script: crate::assistant::footage_script(state, project.id).await.unwrap_or_default(),
        engine: tts::status(&state.config).await,
    }
}

pub async fn get(state: &AppState, id: Uuid) -> anyhow::Result<View> {
    let _guard = state.store.lock_reads().await?;
    let project = state.store.project(id).await?;
    if project.status != crate::domain::ProjectStatus::Ready { return Err(StateError::ProjectNotReady(id).into()); }
    let timeline = Timeline::read(state, &project).await?;
    let doc = read_json_or_default(&timeline.doc()).await?;
    Ok(view(state, &project, &timeline, doc).await)
}

fn check_document(doc: &Document, expected: u64) -> anyhow::Result<()> {
    if doc.revision != expected { return Err(Error::Conflict.into()); }
    Ok(())
}

fn validate(lines: &mut [Line], frames: i64, confirming: bool) -> anyhow::Result<()> {
    if lines.len() > MAX_CUES { return Err(Error::Invalid("最多写 24 段旁白。").into()); }
    lines.sort_by_key(|line| line.start_frame);
    let mut ids = BTreeSet::new();
    let mut last = 0;
    for line in lines {
        line.text = line.text.trim().to_owned();
        if !ids.insert(line.id) || line.start_frame < last || line.end_frame <= line.start_frame || line.end_frame > frames {
            return Err(Error::Invalid("旁白区间须在时间线内，起止不能相同，也不能互相重叠。").into());
        }
        if line.text.chars().count() > MAX_TEXT || line.text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            || (confirming && line.text.is_empty()) || !(75..=150).contains(&line.speed) {
            return Err(Error::Invalid("确认时每段需要 1–800 字，语速须在 0.75× 至 1.50×。").into());
        }
        last = line.end_frame;
    }
    Ok(())
}

async fn approved_basis(state: &AppState, project: &ProjectManifest, timeline: &Timeline) -> anyhow::Result<Snapshot> {
    let basis = timeline.snapshot().await?;
    let operations = state.store.operations(project.id).await?;
    let path_hash = |path: &Path, explicit: &str| -> Option<String> {
        let name = path.file_name()?.to_str()?;
        operations.iter().rev().filter(|op| op.revision <= project.revision).find_map(|op|
            op.payload[explicit].as_str().or_else(|| op.payload["files"][name]["after"].as_str()).map(str::to_owned))
    };
    if project.duration_ticks != timeline.duration
        || path_hash(&timeline.native, "native_sha256").as_deref() != Some(&basis.native)
        || path_hash(&timeline.movie, "movie_sha256").as_deref() != Some(&basis.movie) {
        return Err(Error::Stale.into());
    }
    Ok(basis)
}

// Compare the clips that actually intersect each range. Hash the saved native values
// (including keyframes) rather than the approximate inspect projection. Generated
// overlay files may change without modifying their clip, so include their content.
async fn pictures(project: &ProjectManifest, timeline: &Timeline, lines: &[Line]) -> anyhow::Result<Vec<String>> {
    let raw: Value = serde_json::from_slice(&fs::read(&timeline.native).await?)?;
    let native = filmcraft_narration::saved_sequence(&raw, timeline.sequence)?;
    let tracks = native["video_tracks"].as_array().context("无法读取画面轨")?;
    let items = &raw["project"]["items"];
    let mut overlays = Vec::new();
    for item in project.artifacts.iter().filter(|a| matches!(a.role.as_str(), "title_alpha" | "effectcraft_highlight" | "cutecube_animation")) {
        if let Some(name) = item.path.file_name().and_then(|v| v.to_str()) {
            overlays.push((name, verified_hash(&item.path).await?));
        }
    }
    lines.iter().map(|line| {
        let start = timeline.rate.ticks_for_frames(line.start_frame)?;
        let end = timeline.rate.ticks_for_frames(line.end_frame)?;
        let overlap = |clip: &&Value| {
            let at = clip["start"].as_i64().unwrap_or_default();
            let duration = clip["duration"].as_i64().unwrap_or_default();
            at < end && at.saturating_add(duration) > start
        };
        let mut visible = Vec::new();
        for track in tracks.iter().filter(|track| track["enabled"] == true) {
            let clips = track["items"].as_array().context("无法读取画面片段")?;
            let transitions = track["transitions"].as_array().context("无法读取画面转场")?;
            let range = clips.iter().filter(overlap).map(|clip| {
                let item = clip["item"].as_u64().map(|id| &items[id.to_string()]);
                let path = item.and_then(|item| item["kind"]["Media"]["media"]["File"]["path"].as_str());
                let name = path.and_then(|path| Path::new(path).file_name()?.to_str());
                let overlay = overlays.iter().find(|(file, _)| Some(*file) == name);
                json!([clip, item, overlay])
            }).collect::<Vec<_>>();
            // Transitions reference their own clip IDs and can straddle the cut.
            let transitions = transitions.iter().filter(|t| {
                let has_time = t["start"].is_i64() && t["duration"].is_i64();
                !has_time || overlap(t)
            }).collect::<Vec<_>>();
            if !range.is_empty() || !transitions.is_empty() { visible.push(json!([track["id"], range, transitions])); }
        }
        let description = json!([timeline.sequence, native["settings"], start, end, visible]);
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&description)?)))
    }).collect()
}

fn checked<'a>(doc: &'a Document, project: &ProjectManifest) -> anyhow::Result<&'a Snapshot> {
    Ok(&doc.confirmation.as_ref().filter(|c| c.revision == project.revision).ok_or(Error::Unconfirmed)?.basis)
}

async fn assert_basis(timeline: &Timeline, basis: &Snapshot) -> anyhow::Result<()> {
    if &timeline.snapshot().await? != basis { return Err(Error::Stale.into()); }
    Ok(())
}

async fn save_doc(timeline: &Timeline, doc: &mut Document) -> anyhow::Result<()> {
    doc.revision = doc.revision.checked_add(1).context("旁白文稿版本已耗尽")?;
    atomic_json(&timeline.doc(), doc).await
}

async fn remove_preview(timeline: &Timeline, preview: Option<Preview>) {
    if let Some(preview) = preview {
        let _ = fs::remove_file(timeline.stage_native(preview.id)).await;
        let _ = fs::remove_file(timeline.stage_movie(preview.id)).await;
    }
}

async fn remove_unused(state: &AppState, project: &ProjectManifest, timeline: &Timeline, doc: &Document, retired: Vec<Uuid>) {
    if retired.is_empty() { return; }
    // An audio file that was published can still be referenced by a historical .fcproj.
    let Ok(operations) = state.store.operations(project.id).await else { return; };
    for id in retired {
        if doc.cues.iter().any(|cue| cue.voice.as_ref().is_some_and(|voice| voice.id == id)) { continue; }
        let id_text = id.to_string();
        let used = operations.iter().filter(|op| op.kind == KIND).any(|op|
            op.payload["voices"].as_array().into_iter().flatten().any(|entry| entry["id"] == id_text));
        if !used { let _ = fs::remove_file(timeline.asset(id)).await; }
    }
}

pub async fn update(state: &AppState, project_id: Uuid, input: Request) -> anyhow::Result<View> {
    let guard = state.store.lock_writes().await?;
    let target = ProjectTarget { project_id, expected_revision: input.expected_revision };
    let current = state.store.project(project_id).await?;
    if let Change::Apply { mix, .. } = &input.change
        && current.native.filmcraft.as_ref().and_then(|native| native.metadata.get(PREVIEW_KEY))
            .is_some_and(|saved| saved == &mix.to_string()) {
        drop(guard);
        return get(state, project_id).await;
    }
    let mut project = state.store.ready_project_at(target).await?;
    let timeline = Timeline::read(state, &project).await?;
    let mut doc: Document = read_json_or_default(&timeline.doc()).await?;
    check_document(&doc, input.document_revision)?;
    let retired = doc.cues.iter().filter_map(|cue| cue.voice.as_ref().map(|voice| voice.id)).collect();
    let confirming = matches!(&input.change, Change::Confirm { .. });
    match input.change {
        Change::Save { mut lines } | Change::Confirm { mut lines } => {
            // The caller explicitly distinguishes a scratch save from authorizing inference.
            validate(&mut lines, timeline.frames, confirming)?;
            if confirming && lines.is_empty() && !timeline.has_voice {
                return Err(Error::Invalid("请先写至少一段旁白。").into());
            }
            let pictures = if confirming {
                let basis = approved_basis(state, &project, &timeline).await?;
                let keys = pictures(&project, &timeline, &lines).await?;
                assert_basis(&timeline, &basis).await?;
                doc.confirmation = Some(Confirmation { revision: project.revision, basis });
                Some(keys)
            } else {
                doc.confirmation = None;
                None
            };
            doc.cues = lines.into_iter().enumerate().map(|(index, line)| {
                let old = doc.cues.iter().find(|old| old.line == line);
                let picture = pictures.as_ref().map(|keys| keys[index].clone()).or_else(|| old.and_then(|cue| cue.picture.clone()));
                let voice = old.filter(|cue| cue.picture == picture).and_then(|cue| cue.voice.clone());
                Cue { line, picture, voice }
            }).collect();
            let clear = doc.preview.take();
            save_doc(&timeline, &mut doc).await?;
            remove_preview(&timeline, clear).await;
        }
        Change::Generate { cue, model, speaker } => {
            let basis = checked(&doc, &project)?.clone();
            assert_basis(&timeline, &basis).await?;
            let index = doc.cues.iter().position(|item| item.line.id == cue).ok_or(Error::Missing)?;
            let line = &doc.cues[index].line;
            let work = tempfile::tempdir_in(&timeline.dir)?;
            drop(guard);
            let audio = tts::synthesize(&state.config, (model, speaker), &line.text, line.speed, timeline.rate, work.path()).await?;
            let _guard = state.store.lock_writes().await?;
            state.store.ready_project_at(target).await?;
            check_document(&read_json_or_default(&timeline.doc()).await?, input.document_revision)?;
            assert_basis(&timeline, &basis).await?;
            let id = Uuid::new_v4();
            let wave = work.path().join("voice.wav");
            let sha256 = verified_hash(&wave).await?;
            let voice = Voice {
                id, actor: Actor::Ai, model, speaker, model_revision: model.spec().revision.into(), project_revision: project.revision,
                script_revision: doc.revision, sha256, speech_ticks: audio.speech_ticks, clip_ticks: audio.clip_ticks,
            };
            fs::create_dir_all(timeline.dir.join("assets")).await?;
            fs::rename(wave, timeline.asset(id)).await?;
            doc.cues[index].voice = Some(voice);
            let clear = doc.preview.take();
            if let Err(error) = save_doc(&timeline, &mut doc).await {
                let _ = fs::remove_file(timeline.asset(id)).await;
                return Err(error);
            }
            remove_preview(&timeline, clear).await;
            remove_unused(state, &project, &timeline, &doc, retired).await;
            return Ok(view(state, &project, &timeline, doc).await);
        }
        Change::Preview => {
            let basis = checked(&doc, &project)?.clone();
            assert_basis(&timeline, &basis).await?;
            let placements = placements(&timeline, &doc).await?;
            let operations = state.store.operations(project_id).await?;
            let size_limit = operations.iter().rev().find(|op| op.revision <= project.revision
                && op.kind == crate::rough_cut::KIND).and_then(|op| op.payload["encoding"]["limit"]["mib"].as_u64());
            let own = project.artifacts.iter().filter(|item| item.role.starts_with("asset_narration_"))
                .filter_map(|item| item.path.file_name()?.to_str()).collect();
            let work = tempfile::tempdir_in(&timeline.dir)?;
            let staged = tempfile::Builder::new().prefix(".mix-").suffix(".fcproj").tempfile_in(&timeline.dir)?.into_temp_path();
            let movie = work.path().join("mixed.mp4");
            drop(guard);
            let track = timeout(Duration::from_secs(900), filmcraft_narration::stage(&state.config, &timeline.native, &timeline.movie,
                &staged, &movie, work.path(), &placements, track(&project), &own)).await
                .map_err(|_| Error::Mix("混音超时".into()))?
                .map_err(|error| Error::Mix(error.to_string()))?;
            if let Some(mib) = size_limit && fs::metadata(&movie).await?.len() > mib.saturating_mul(1_048_576) {
                return Err(Error::Mix(format!("含旁白的 MP4 超过当前工程设置的 {mib} MiB 交付上限")).into());
            }
            let _guard = state.store.lock_writes().await?;
            state.store.ready_project_at(target).await?;
            check_document(&read_json_or_default(&timeline.doc()).await?, input.document_revision)?;
            assert_basis(&timeline, &basis).await?;
            verify_voices(&timeline, &doc).await?;
            let preview = Preview { id: Uuid::new_v4(), native: verified_hash(&staged).await?, movie: verified_hash(&movie).await?, track };
            let previous = doc.preview.take();
            let id = preview.id;
            if let Err(error) = async {
                fs::rename(&staged, timeline.stage_native(preview.id)).await?;
                fs::rename(&movie, timeline.stage_movie(preview.id)).await?;
                doc.preview = Some(preview);
                save_doc(&timeline, &mut doc).await
            }.await {
                let _ = fs::remove_file(timeline.stage_native(id)).await;
                let _ = fs::remove_file(timeline.stage_movie(id)).await;
                return Err(error);
            }
            remove_preview(&timeline, previous).await;
            return Ok(view(state, &project, &timeline, doc).await);
        }
        Change::Apply { mix, confirm_native_closed, confirm_audition } => {
            if !confirm_native_closed { return Err(Error::NativeOpen.into()); }
            if !confirm_audition { return Err(Error::Invalid("请先试听并确认这版混音。").into()); }
            let basis = checked(&doc, &project)?;
            assert_basis(&timeline, basis).await?;
            let preview = doc.preview.as_ref().filter(|p| p.id == mix).ok_or(Error::Missing)?;
            let staged = timeline.stage_native(mix);
            let movie = timeline.stage_movie(mix);
            verify_voices(&timeline, &doc).await?;
            if verified_hash(&staged).await.ok().as_deref() != Some(&preview.native)
                || verified_hash(&movie).await.ok().as_deref() != Some(&preview.movie) { return Err(Error::Changed.into()); }
            let work = tempfile::tempdir_in(&timeline.dir)?;
            let staged_copy = work.path().join("timeline.fcproj");
            let movie_copy = work.path().join("final.mp4");
            fs::copy(&staged, &staged_copy).await?;
            fs::copy(&movie, &movie_copy).await?;
            if verified_hash(&staged_copy).await? != preview.native || verified_hash(&movie_copy).await? != preview.movie {
                return Err(Error::Changed.into());
            }
            let native = project.native.filmcraft.as_mut().context("缺少 FilmCraft 工程")?;
            native.metadata.insert(TRACK_KEY.into(), preview.track.to_string());
            native.metadata.insert(PREVIEW_KEY.into(), mix.to_string());
            let mut voices = Vec::new();
            for cue in &doc.cues {
                let voice = cue.voice.as_ref().ok_or(Error::Changed)?;
                voices.push(json!({"id":voice.id,"actor":voice.actor,"model":voice.model,"speaker":voice.speaker,"model_revision":voice.model_revision,
                    "start_frame":cue.line.start_frame,"end_frame":cue.line.end_frame,"clip_ticks":voice.clip_ticks,
                    "speed":cue.line.speed,"project_revision":voice.project_revision,"script_revision":voice.script_revision,
                    "sha256":voice.sha256,"picture":cue.picture}));
                let role = format!("asset_narration_{}", voice.id);
                if project.artifact(&role).is_none() {
                    project.artifacts.push(Artifact { role, provider: voice.model.spec().slug.into(), path: timeline.asset(voice.id),
                        metadata: [("kind".into(), "audio".into()), ("name".into(), voice_name(voice.id)),
                            ("duration_ticks".into(), voice.clip_ticks.to_string())].into_iter().collect() });
                }
            }
            assert_basis(&timeline, basis).await?;
            state.store.record_with_replacements(project, Actor::Human, KIND,
                format!("已试听并提交 {} 段 AI 旁白", voices.len()),
                json!({"mix":mix,"expected_revision":input.expected_revision,"script_revision":doc.revision,
                    "frame_rate":timeline.rate,"sequence":timeline.sequence,"track":preview.track,"voices":voices,"auditioned":true}),
                &[(staged_copy, timeline.native.clone()), (movie_copy, timeline.movie.clone())]).await?;
            project = state.store.project(project_id).await?;
            let _ = fs::remove_file(staged).await;
            let _ = fs::remove_file(movie).await;
            let timeline = Timeline { has_voice: !doc.cues.is_empty(), ..timeline };
            return Ok(view(state, &project, &timeline, doc).await);
        }
    }
    remove_unused(state, &project, &timeline, &doc, retired).await;
    Ok(view(state, &project, &timeline, doc).await)
}

async fn verify_voices(timeline: &Timeline, doc: &Document) -> anyhow::Result<()> {
    for cue in &doc.cues {
        let voice = cue.voice.as_ref().ok_or(Error::Invalid("请先为每段文稿生成旁白。"))?;
        if verified_hash(&timeline.asset(voice.id)).await.ok().as_deref() != Some(&voice.sha256) {
            return Err(Error::Changed.into());
        }
    }
    Ok(())
}

async fn placements(timeline: &Timeline, doc: &Document) -> anyhow::Result<Vec<filmcraft_narration::Placement>> {
    verify_voices(timeline, doc).await?;
    doc.cues.iter().map(|cue| {
        let voice = cue.voice.as_ref().ok_or(Error::Changed)?;
        let start = timeline.rate.ticks_for_frames(cue.line.start_frame)?;
        let end = timeline.rate.ticks_for_frames(cue.line.end_frame)?;
        if voice.clip_ticks > end - start {
            return Err(Error::Invalid("有配音长于对应画面。请缩短文稿、扩大区间或调快语速后重新确认。").into());
        }
        Ok(filmcraft_narration::Placement { path: timeline.asset(voice.id), start, duration: voice.clip_ticks })
    }).collect()
}

pub async fn media(state: &AppState, project_id: Uuid, id: Uuid, mixed: bool) -> anyhow::Result<PathBuf> {
    let _guard = state.store.lock_reads().await?;
    let project = state.store.project(project_id).await?;
    let dir = state.store.project_dir(project_id);
    let doc: Document = read_json_or_default(&dir.join("narration.json")).await?;
    let path = if mixed {
        checked(&doc, &project)?;
        if !doc.preview.is_some_and(|p| p.id == id) { return Err(Error::Missing.into()); }
        dir.join(format!(".narration-{id}.mp4"))
    } else {
        if !doc.cues.iter().any(|cue| cue.voice.as_ref().is_some_and(|voice| voice.id == id)) {
            return Err(Error::Missing.into());
        }
        dir.join("assets").join(voice_name(id))
    };
    if !fs::symlink_metadata(&path).await.is_ok_and(|meta| meta.is_file()) { return Err(Error::Missing.into()); }
    Ok(path)
}
