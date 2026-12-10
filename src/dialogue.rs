//! Review a local, versioned dialogue cut. MCP has no publish or undo entry point.
pub(crate) mod audio;
mod seed;

use std::{collections::BTreeSet, path::{Path, PathBuf}, time::Duration};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{fs, time::timeout};
use uuid::Uuid;

use crate::{
    adapters::{filmcraft_dialogue as engine, media, whisper},
    app::AppState,
    domain::{Actor, Operation, ProjectManifest, ProjectTarget},
    edits::{EditError, managed_file},
    store::{atomic_json, verified_hash, read_json_or_default},
    time::RationalRate,
};

const CUT: &str = "dialogue.cut";
const UNDO: &str = "dialogue.undo";
const FILES: [&str; 3] = ["timeline.fcproj", "preview.png", "final.mp4"];
const TASK: &str = ".dialogue-review.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start_frame: i64,
    pub end_frame: i64,
}

impl Span {
    pub fn len(self) -> i64 { self.end_frame - self.start_frame }
    pub fn project(self, other: Span) -> Span {
        let map = |frame: i64| frame - (frame - self.start_frame).clamp(0, self.len());
        Span { start_frame:map(other.start_frame), end_frame:map(other.end_frame) }
    }
    fn contains(self, range: Span) -> bool {
        self.start_frame <= range.start_frame && range.end_frame <= self.end_frame
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cue {
    pub span: Span,
    pub text: String,
}

#[derive(Serialize, Deserialize)]
struct Task {
    id: Uuid,
    project_id: Uuid,
    revision: u64,
    sequence_id: String,
    frame_rate: RationalRate,
    frames: i64,
    max_remove: i64,
    protected: Vec<String>,
    pairs: Vec<engine::Pair>,
    cues: Vec<Cue>,
    pauses: Vec<Span>,
    #[serde(default)]
    noisy: bool,
    whisper_model: Option<String>,
    native_captions: bool,
    import_captions: bool,
    share: bool,
    preview: Option<Preview>,
}

#[derive(Serialize, Deserialize)]
struct Preview {
    id: Uuid,
    actor: Actor,
    cut: Span,
    after_frames: i64,
    after_pairs: Vec<engine::Pair>,
    after_cues: Vec<Cue>,
    quality: audio::Quality,
    warnings: Vec<String>,
}

// No material paths, media hashes or raw transcript in the operation log.
#[derive(Serialize, Deserialize)]
struct Stored {
    task: Task,
    #[serde(default)]
    waveform: Vec<u8>,
    #[serde(default)]
    protected_lanes: std::collections::BTreeMap<String, Vec<Span>>,
    base: String,
    sources: String,
    staged: Option<String>,
}

impl Stored {
    fn view(&self, actor: Actor) -> Value {
        let mut result = json!(self.task);
        if actor == Actor::Human {
            result["waveform"] = json!(self.waveform);
            result["protected_lanes"] = json!(self.protected_lanes);
        }
        result
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub expected_revision: u64,
    pub task_id: Uuid,
    pub start_frame: i64,
    pub end_frame: i64,
}

#[derive(Deserialize)]
#[serde(tag="action", rename_all="snake_case", deny_unknown_fields)]
pub enum Request {
    Seed { expected_revision: u64, role: String },
    Prepare { expected_revision: u64, transcribe: bool, import_captions: bool, share: bool, #[serde(default)] noisy: bool },
    Propose(Proposal),
    Discard { expected_revision: u64, task_id: Uuid, preview_id: Option<Uuid> },
    Revise { expected_revision: u64, task_id: Uuid, preview_id: Uuid },
    Apply { expected_revision: u64, preview_id: Uuid, confirmed: bool, confirm_native_closed: bool, accept_warnings: bool },
    Undo { expected_revision: u64, preview_id: Uuid, confirmed: bool, confirm_native_closed: bool },
}

fn invalid(message: &str) -> anyhow::Error { EditError::Invalid(message.into()).into() }

fn matches_base(ok: bool) -> Result<()> {
    if !ok { return Err(EditError::NativeChanged("工程、素材或试听版本已变化，请重新准备").into()); }
    Ok(())
}

fn preview_dir(dir: &Path, id: Uuid) -> PathBuf { dir.join(format!(".dialogue-preview-{id}")) }

async fn registered(state: &AppState, target: ProjectTarget) -> Result<(ProjectManifest, PathBuf)> {
    let p = state.store.ready_project_at(target).await?;
    let dir = fs::canonicalize(state.store.project_dir(p.id)).await?;
    let files = [p.native.filmcraft.as_ref(), p.artifact("preview_image"), p.artifact("preview_video")];
    for (f, name) in files.into_iter().zip(FILES) {
        let f = f.context("工程缺少原生时间线或成片")?;
        ensure!(managed_file(&dir, &f.path).await? == dir.join(name), "口播改片仅支持 CutBot 登记的工程文件");
    }
    Ok((p, dir))
}

async fn fingerprint(dir: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for name in FILES { hash.update(verified_hash(&dir.join(name)).await.context("工程或试听文件丢失")?); }
    Ok(format!("{:x}", hash.finalize()))
}

async fn sources(paths: &BTreeSet<PathBuf>) -> Result<String> {
    let mut hash = Sha256::new();
    for path in paths { hash.update(verified_hash(path).await.context("素材离线，无法核验")?); }
    Ok(format!("{:x}", hash.finalize()))
}

async fn read(dir: &Path) -> Result<Option<Stored>> { read_json_or_default(&dir.join(TASK)).await }

async fn clear_preview(dir: &Path, stored: Option<&Stored>) {
    if let Some(p) = stored.and_then(|s| s.task.preview.as_ref()) {
        let _ = fs::remove_dir_all(preview_dir(dir, p.id)).await;
    }
}

fn undoable(ops: &[Operation], revision: u64) -> Option<&Operation> {
    let mut stack = Vec::new();
    let mut prev = 0;
    for op in ops {
        if op.revision != prev + 1 { stack.clear(); }
        prev = op.revision;
        match op.kind.as_str() {
            CUT => stack.push(op),
            UNDO => {
                if stack.pop()?.payload["preview_id"] != op.payload["preview_id"] { return None; }
            }
            _ => stack.clear(),
        }
    }
    if prev == revision { stack.pop() } else { None }
}

pub async fn status(state: &AppState, target: ProjectTarget, agent_task: Option<Uuid>) -> Result<Value> {
    let _guard = state.store.lock_reads().await?;
    let (p, dir) = registered(state, target).await?;
    let stored = read(&dir).await?.filter(|s| s.task.project_id == p.id && s.task.revision == p.revision);
    if let Some(id) = agent_task {
        let s = stored.filter(|s| s.task.share && s.task.id == id).ok_or_else(|| invalid("用户未分享此任务或任务已失效"))?;
        matches_base(fingerprint(&dir).await? == s.base)?;
        return Ok(json!(s.task));
    }
    let ops = state.store.operations(p.id).await?;
    let undo = undoable(&ops, p.revision).map(|op| json!({
        "preview_id":op.payload["preview_id"], "revision":op.revision, "cut":op.payload["cut"],"captions":op.payload["captions"]
    }));
    Ok(json!({"task":stored.map(|s| s.view(Actor::Human)), "undo":undo, "whisper":whisper::LocalWhisper::configured(&state.config).is_some()}))
}

pub async fn prepare(
    state: &AppState, target: ProjectTarget, transcribe: bool, import_captions: bool, share: bool, noisy: bool,
) -> Result<Value> {
    let _guard = state.store.lock_writes().await?;
    let (p, dir) = registered(state, target).await?;
    let old = read(&dir).await?;
    if old.as_ref().is_some_and(|s| s.task.revision == p.revision) {
        return Err(invalid("已有口播任务，请刷新或先放弃该任务"));
    }
    let base = fingerprint(&dir).await?;
    let native = dir.join(FILES[0]);
    let info = engine::snapshot(&state.config, &native).await.map_err(|err| invalid(&err.to_string()))?;
    let rate = info.spec.rate;
    let frames = info.spec.frames;
    if info.max_remove == 0 {
        return Err(invalid("缩短会使配乐、其他轨道或标记超出画面，请先在原生工程调整并同步"));
    }
    if import_captions && (!transcribe || info.has_track) {
        return Err(invalid("只有开启听写且没有原生字幕轨时，才能新建字幕。已有字幕会自动跟随"));
    }
    matches_base(rate.ticks_for_frames(frames)? == p.duration_ticks)?;
    media::verify_export(&state.config, &dir.join(FILES[2]), info.spec).await.context("请先同步已保存的时间线和成片")?;
    let asset_hash = sources(&info.sources).await?;
    let scratch = tempfile::tempdir_in(&dir)?;
    engine::solo(&state.config, &native, scratch.path()).await?;
    let (pauses, lines, model, waveform) = audio::analyze(&state.config, scratch.path(), rate, frames, transcribe && !info.has_track, noisy).await?;
    matches_base(fingerprint(&dir).await? == base && sources(&info.sources).await? == asset_hash)?;
    let cues = if info.has_track { info.captions } else { lines };
    ensure!(cues.len() <= 300 && cues.iter().map(|c| c.text.len()).sum::<usize>() <= 32_000, "字幕过多，请缩短序列");
    let task = Task {
        id:Uuid::new_v4(), project_id:p.id, revision:p.revision, sequence_id:info.sequence,
        frame_rate:rate, frames, max_remove:info.max_remove, protected:info.protected.keys().cloned().collect(), pairs:info.pairs,
        cues, pauses, noisy, whisper_model:model, native_captions:info.has_track, import_captions, share, preview:None,
    };
    let stored = Stored { task, waveform, protected_lanes:info.protected, base, sources:asset_hash, staged:None };
    atomic_json(&dir.join(TASK), &stored).await?;
    clear_preview(&dir, old.as_ref()).await;
    Ok(stored.view(Actor::Human))
}

pub async fn propose(state: &AppState, project_id: Uuid, request: Proposal, actor: Actor) -> Result<Value> {
    let _guard = state.store.lock_writes().await?;
    let (p, dir) = registered(state, ProjectTarget {project_id, expected_revision:request.expected_revision}).await?;
    let mut stored = read(&dir).await?.ok_or_else(|| invalid("请先在口播改片中准备任务"))?;
    let t = &mut stored.task;
    matches_base(t.project_id == p.id && t.id == request.task_id && t.revision == p.revision)?;
    if actor == Actor::Ai && !t.share { return Err(invalid("用户未分享此任务")); }
    let cut = Span {start_frame:request.start_frame, end_frame:request.end_frame};
    if cut.start_frame < 0 || cut.end_frame > t.frames || cut.start_frame >= cut.end_frame || cut.len() >= t.frames {
        return Err(invalid("请输入有效的整帧范围，且至少保留一帧"));
    }
    if cut.len() > t.max_remove { return Err(invalid("缩短后其他轨道或标记将超出画面，请减少删除帧数")); }
    let quiet = t.pauses.iter().any(|span| span.contains(cut));
    if actor == Actor::Ai && !quiet { return Err(invalid("外部提案必须位于一个低音量区间内，请让用户试听后手动选帧")); }
    matches_base(fingerprint(&dir).await? == stored.base)?;
    let native = dir.join(FILES[0]);
    let info = engine::snapshot(&state.config, &native).await?;
    matches_base(sources(&info.sources).await? == stored.sources)?;
    if let Some(previous) = &t.preview {
        if previous.actor != actor || previous.cut != cut { return Err(invalid("已有待审版本，请先放弃或提交")); }
        matches_base(stored.staged.as_ref() == Some(&fingerprint(&preview_dir(&dir, previous.id)).await?))?;
        return Ok(stored.view(actor));
    }
    let mut after_cues = t.cues.clone();
    let mut crosses = false;
    for c in &mut after_cues {
        let after = cut.project(c.span);
        if after.len() == 0 { return Err(invalid("范围覆盖了完整的一句字幕或听写，请缩小范围")); }
        crosses |= after.len() != c.span.len();
        c.span = after;
    }
    let scratch = tempfile::tempdir_in(&dir)?;
    let before_sources = info.sources.clone();
    let after = timeout(Duration::from_secs(300), engine::stage(&state.config, &native, scratch.path(), info,
        cut, t.import_captions.then_some(after_cues.as_slice()))).await.map_err(|_| EditError::Timeout)??;
    let quality = timeout(Duration::from_secs(60), audio::inspect(&state.config, scratch.path(), t.frame_rate, after.spec.frames))
        .await.map_err(|_| EditError::Timeout)??;
    let mut warnings = Vec::new();
    if t.noisy { warnings.push("底噪模式可能把轻声说话当作停顿，请核对字词".into()); }
    if !quiet { warnings.push("所选范围包含未被判断为低音量的声音".into()); }
    if crosses { warnings.push("切点与对白时间重叠，请核对是否截断字词".into()); }
    if !quality.black.is_empty() { warnings.push("试听版存在接近全黑的画面".into()); }
    if !quality.mix.quiet.is_empty() { warnings.push("试听版混音存在至少半秒的低音量区间".into()); }
    if t.import_captions { warnings.push("将新增本机听写字幕，请核对文字和时间".into()); }
    let id = Uuid::new_v4();
    t.preview = Some(Preview {id, actor, cut, after_frames:after.spec.frames, after_pairs:after.pairs, after_cues, quality, warnings});
    matches_base(sources(&before_sources).await? == stored.sources && fingerprint(&dir).await? == stored.base)?;
    let staged = tempfile::tempdir_in(&dir)?;
    for name in FILES { fs::rename(scratch.path().join(name), staged.path().join(name)).await?; }
    stored.staged = Some(fingerprint(staged.path()).await?);
    fs::rename(staged.path(), preview_dir(&dir, id)).await?;
    if let Err(err) = atomic_json(&dir.join(TASK), &stored).await {
        clear_preview(&dir, Some(&stored)).await;
        return Err(err);
    }
    Ok(stored.view(actor))
}

pub async fn movie(state: &AppState, target: ProjectTarget, id: Uuid) -> Result<PathBuf> {
    let _guard = state.store.lock_reads().await?;
    let (_, dir) = registered(state, target).await?;
    let s = read(&dir).await?.ok_or_else(|| invalid("试听版本不存在"))?;
    matches_base(s.task.revision == target.expected_revision && s.task.preview.as_ref().is_some_and(|p| p.id == id))?;
    let folder = preview_dir(&dir, id);
    managed_file(&folder, &folder.join(FILES[2])).await
}

pub async fn captions(state: &AppState, target: ProjectTarget) -> Result<String> {
    let _guard = state.store.lock_reads().await?;
    let (_, dir) = registered(state, target).await?;
    let s = engine::snapshot(&state.config, &dir.join(FILES[0])).await?;
    if s.captions.is_empty() { return Err(invalid("当前工程没有原生字幕")); }
    engine::srt(&s.captions, s.spec.rate)
}

async fn discard(state: &AppState, target: ProjectTarget, task: Uuid, preview: Option<Uuid>) -> Result<Value> {
    let _guard = state.store.lock_writes().await?;
    let (_, dir) = registered(state, target).await?;
    if let Some(s) = read(&dir).await? {
        matches_base(s.task.id == task && s.task.preview.as_ref().map(|p| p.id) == preview)?;
        fs::remove_file(dir.join(TASK)).await?;
        clear_preview(&dir, Some(&s)).await;
    }
    Ok(json!({"discarded":true}))
}

async fn commit(
    state: &AppState, target: ProjectTarget, id: Uuid, undo: bool, accept_warnings: bool,
) -> Result<Value> {
    let _guard = state.store.lock_writes().await?;
    let store = &state.store;
    let kind = if undo { UNDO } else { CUT };
    let ops = store.operations(target.project_id).await?;
    let revision = target.expected_revision.checked_add(1).context("工程版本溢出")?;
    if let Some(op) = ops.last().filter(|op| op.kind == kind && op.revision == revision && op.payload["preview_id"] == json!(id)) {
        let p = store.project(target.project_id).await?;
        matches_base(p.revision == op.revision)?;
        return Ok(json!({"revision":revision, "replayed":true}));
    }
    let (mut p, dir) = registered(state, target).await?;
    let stored = read(&dir).await?;
    let before = fingerprint(&dir).await?;
    let (source_dir, required, asset_hash, actor, summary, payload) = if undo {
        if stored.as_ref().is_some_and(|s| s.task.revision == p.revision && s.task.preview.is_some()) {
            return Err(invalid("请先放弃待审版本再撤销"));
        }
        let op = undoable(&ops, p.revision).ok_or_else(|| invalid("当前没有可撤销的口播修改"))?;
        let fields = &op.payload;
        matches_base(fields["preview_id"] == json!(id) && fields["after"] == before)?;
        p.duration_ticks = fields["before_ticks"].as_i64().context("缺少历史时长")?;
        (dir.join("history").join(format!("revision-{}",op.revision)),
            fields["before"].as_str().context("缺少原版本指纹")?.to_owned(),
            fields["sources"].as_str().context("缺少素材指纹")?.to_owned(),
            Actor::Human, format!("撤销 R{} 的口播修改",op.revision),
            json!({"preview_id":id,"reverts_revision":op.revision,"before":before,"after":fields["before"]}))
    } else {
        let s = stored.as_ref().ok_or_else(|| invalid("没有待审的口播修改"))?;
        let t = &s.task;
        let preview = t.preview.as_ref().ok_or_else(|| invalid("请先生成试听版本"))?;
        matches_base(t.project_id == p.id && t.revision == p.revision && preview.id == id && before == s.base)?;
        if !preview.warnings.is_empty() && !accept_warnings { return Err(invalid("请试听并确认警告后再提交")); }
        let stage_hash = s.staged.as_ref().context("缺少试听版本指纹")?;
        let before_ticks = p.duration_ticks;
        p.duration_ticks = t.frame_rate.ticks_for_frames(preview.after_frames)?;
        (preview_dir(&dir, id), stage_hash.clone(), s.sources.clone(), preview.actor,
            format!("已确认口播改片，音画联动删除 {} 帧",preview.cut.len()),
            json!({"preview_id":id,"task_id":t.id,"expected_revision":t.revision,"confirmed_by":Actor::Human,
                "cut":preview.cut,"sequence_id":t.sequence_id,"rate":t.frame_rate,"before_ticks":before_ticks,
                "after_frames":preview.after_frames,"quality":preview.quality,"warnings":preview.warnings,
                "protected":t.protected,"captions":t.native_captions || t.import_captions,
                "noisy":t.noisy,"whisper_model":t.whisper_model,"sources":s.sources,"before":before,"after":stage_hash}))
    };
    // Consume neither the approved preview nor the undo backup until publication.
    let scratch = tempfile::tempdir_in(&dir)?;
    let mut replacements = Vec::new();
    for name in FILES {
        let source = managed_file(&source_dir, &source_dir.join(name)).await?;
        let staged = scratch.path().join(name);
        fs::copy(source, &staged).await?;
        replacements.push((staged, dir.join(name)));
    }
    matches_base(fingerprint(scratch.path()).await? == required)?;
    let sibling = tempfile::Builder::new().suffix(".fcproj").tempfile_in(&dir)?.into_temp_path();
    fs::copy(scratch.path().join(FILES[0]), &sibling).await?;
    let result = engine::snapshot(&state.config, &sibling).await?;
    matches_base(result.spec.rate.ticks_for_frames(result.spec.frames)? == p.duration_ticks)?;
    media::verify_export(&state.config, &scratch.path().join(FILES[2]), result.spec).await.context("待发布版本媒体验收失败")?;
    let dependencies = if undo { result.sources } else { engine::snapshot(&state.config, &dir.join(FILES[0])).await?.sources };
    matches_base(sources(&dependencies).await? == asset_hash && fingerprint(&dir).await? == before)?;
    store.record_with_replacements(p, actor, kind, summary, payload, &replacements).await?;
    clear_preview(&dir, stored.as_ref()).await;
    let _ = fs::remove_file(dir.join(TASK)).await;
    Ok(json!({"revision":revision, "replayed":false}))
}

pub async fn handle(state: &AppState, project_id: Uuid, request: Request) -> Result<Value> {
    let target = |expected_revision| ProjectTarget {project_id, expected_revision};
    match request {
        Request::Seed {expected_revision, role} => seed::create(state,target(expected_revision),role).await,
        Request::Prepare {expected_revision, transcribe, import_captions, share, noisy} =>
            timeout(Duration::from_secs(300), prepare(state,target(expected_revision),transcribe,import_captions,share,noisy))
                .await.map_err(|_| EditError::Timeout)?,
        Request::Propose(req) => propose(state, project_id, req, Actor::Human).await,
        Request::Revise {expected_revision,task_id,preview_id} => {
            let _guard = state.store.lock_writes().await?;
            let (_,dir) = registered(state,target(expected_revision)).await?;
            let mut s = read(&dir).await?.ok_or_else(|| invalid("任务不存在"))?;
            matches_base(s.task.id == task_id && s.task.revision == expected_revision
                && s.task.preview.as_ref().is_some_and(|p| p.id == preview_id))?;
            s.task.id = Uuid::new_v4();
            s.task.preview = None;
            s.staged = None;
            atomic_json(&dir.join(TASK), &s).await?;
            let _ = fs::remove_dir_all(preview_dir(&dir,preview_id)).await;
            Ok(s.view(Actor::Human))
        }
        Request::Discard {expected_revision, task_id, preview_id} => discard(state,target(expected_revision),task_id,preview_id).await,
        Request::Apply {expected_revision, preview_id, confirmed:true, confirm_native_closed:true, accept_warnings} =>
            commit(state,target(expected_revision),preview_id,false,accept_warnings).await,
        Request::Undo {expected_revision, preview_id, confirmed:true, confirm_native_closed:true} =>
            commit(state,target(expected_revision),preview_id,true,false).await,
        _ => Err(EditError::ConfirmNativeClosed.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_half_open_intervals_and_crossing_cues() {
        let at = |start_frame,end_frame| Span {start_frame,end_frame};
        let cut = at(10,18);
        for (original,expected) in [(at(0,10),at(0,10)),(at(18,20),at(10,12)),
            (at(5,15),at(5,10)),(at(11,20),at(10,12)),(at(5,25),at(5,17)),(cut,at(10,10))] {
            assert_eq!(cut.project(original), expected);
        }
    }

    #[test]
    fn proposal_cannot_smuggle_confirmation_or_actor() {
        let proposal = json!({"task_id":Uuid::new_v4(),"expected_revision":1,"start_frame":3,"end_frame":5,"actor":"human"});
        assert!(serde_json::from_value::<Proposal>(proposal).is_err());
    }
}
