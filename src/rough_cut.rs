//! Plan from sampled frames, then build and verify an authorized native edit.

use std::{collections::BTreeMap, io::ErrorKind, path::{Path, PathBuf}, time::Duration};

use axum::extract::Multipart;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use cutbot_harness::providers::{
    ContentBlock, GenerationUsage, MediaData, Message, ModelRequest, ModelResponse, Protocol,
    ProviderError, ProviderSession, RunBudget, supports_decision_vision,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{fs, io::AsyncWriteExt, time::timeout};
use uuid::Uuid;

use crate::{
    adapters::{filmcraft::Encoding, filmcraft_assembly::{self, Assembly, Framing, Layout, Movie, Placement}, media::ExportSpec,
        rough_cut_media::{self, MAX_SECONDS, MAX_SOURCE_SECONDS, RATE, Shot}, whisper::{self, LocalWhisper}},
    app::AppState,
    domain::{Actor, Artifact, NativeProjects, ProjectManifest, ProjectStatus, StateError},
    store::{atomic_json, verified_hash},
    subtitles::{self, SubtitleError},
    time::{RationalRate, TICKS_PER_SECOND, ticks_for_millis},
};

pub mod agent;
pub mod delivery;
pub use rough_cut_media::Detail;
mod selection;
mod index;
pub mod local;
pub mod review;
pub mod task;
use selection::{Selection, Target};
pub const MAX_UPLOAD: usize = 256 * 1024 * 1024;
pub const PROPOSAL_HELP: &str = selection::INSTRUCTIONS;
pub const KIND: &str = "project.rough_cut";
const MAX_SOURCES: usize = 8;
const MAX_CLIPS: usize = 24;
const MAX_REVIEW_FRAMES: usize = 12;
const MAX_DIALOGUE_CHARS: usize = 2_400;
const BASE_REVISION: u64 = 1;
const PRESET_ID: &str = "rough-cut";

#[derive(Debug, thiserror::Error)]
pub enum RoughCutError {
    #[error("{0}")]
    Input(&'static str),
    #[error("需要选择支持图片输入的已配置模型")]
    Capability,
    #[error("模型没有返回有效的选段方案")]
    InvalidPlan,
    #[error("方案缺少有效画幅、构图理由，或不符合锁定规格。请重新规划。")]
    InvalidOutput,
    #[error("声轨或文字无效。请检查素材、增益、位置和范围，同轨选段必须有序且不重叠。")]
    InvalidTracks,
    #[error("{0}")]
    Delivery(&'static str),
    #[error("模型达到输出上限，没能写完剪辑方案。可简化要求后重新生成，时间线未修改。")]
    Truncated,
    #[error("选段超出素材范围、起止顺序有误，或全片超过 180 秒。请重新规划切点。")]
    InvalidRange,
    #[error("模型请求复看的帧格式无效或超出素材范围")]
    InvalidReview,
    #[error("没有找到该剪辑方案")]
    Missing,
    #[error("请先确认剪辑方案")]
    Confirmation,
    #[error("{0}")]
    UnattendedBlocked(&'static str),
    #[error("该任务已有剪辑方案")]
    AlreadyPlanned,
    #[error("导入的素材已变化，请重新生成方案")]
    SourceChanged,
    #[error("FilmCraft 未能生成并验收粗剪成片")]
    Render,
    #[error("返修后原本应保持不变的画面或音轨发生变化，未发布新版本")]
    Drift,
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

#[derive(Serialize, Deserialize)]
pub struct Evidence {
    schema_version: u32,
    run_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft_id: Option<Uuid>,
    expected_revision: u64,
    name: String,
    brief: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    skills: Vec<crate::prompts::Entry>,
    #[serde(default)]
    target: Option<Target>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    required: Option<delivery::Delivery>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    required_quote: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    review: Option<review::Review>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    dialogue: Option<String>,
    #[serde(default)]
    encoding: Encoding,
    frame_rate: RationalRate,
    sources: Vec<Source>,
    created_at: DateTime<Utc>,
}

impl Evidence {
    fn local_parent(&self) -> Option<&review::Parent> {
        self.review.as_ref().filter(|r| r.editing.is_some()).map(|r| &r.parent)
    }

    fn destination_id(&self) -> Uuid {
        self.local_parent().map(|parent| parent.project_id).or(self.draft_id).unwrap_or(self.run_id)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Plan {
    #[serde(flatten)]
    evidence: Evidence,
    actor: Actor,
    planner: Planner,
    #[serde(default, skip_serializing_if="Option::is_none")]
    report: Option<review::Report>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    delivery_check: Option<delivery::Check>,
    duration_frames: i64,
    #[serde(flatten)]
    edit: Selection,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Planner {
    Provider {
        provider: String,
        model: String,
        usage: GenerationUsage,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reviewed_frames: Vec<FrameRef>,
    },
    ExternalAgent,
    Manual { key: Uuid },
}

impl Planner {
    fn actor(&self) -> Actor {
        match self {
            Self::Manual { .. } => Actor::Human,
            _ => Actor::Ai,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Run {
    AwaitingProposal {
        #[serde(flatten)]
        evidence: Evidence,
    },
    PendingConfirmation {
        #[serde(flatten)]
        plan: Plan,
    },
    Reviewed {
        #[serde(flatten)]
        plan: Plan,
    },
    Verified {
        project: ProjectManifest,
    },
}

#[derive(Serialize, Deserialize)]
struct Source {
    #[serde(default)]
    analysis_reused: bool,
    name: String,
    extension: String,
    frames: i64,
    #[serde(default)]
    native_rate: Option<RationalRate>,
    #[serde(default)]
    ticks: i64,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    motion_frames: Vec<i64>,
    has_audio: bool,
    sha256: String,
    sample_frames: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shots: Vec<Shot>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Segment {
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pan: Vec<filmcraft_assembly::Point>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    layout: Option<Layout>,
    source: usize,
    in_frame: i64,
    out_frame: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct FrameRef {
    #[serde(default,skip_serializing_if="Option::is_none")]
    detail:Option<Detail>,
    source: usize,
    frame: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    expected_revision: u64,
    #[serde(flatten)]
    edit: Selection,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ExecutionMode {
    #[default]
    Confirm,
    Unattended,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildRequest {
    expected_revision: u64,
    manual_key: Option<Uuid>,
    #[serde(default)]
    confirm_native_closed: bool,
    #[serde(default)]
    execution_mode: ExecutionMode,
    #[serde(default)]
    confirmed: bool,
    delivery_key: Option<String>,
    #[serde(default)]
    auditioned: bool,
}

fn root(state: &AppState) -> PathBuf {
    state.config.data_dir.join("rough-cut-plans")
}

fn source_path(dir: &Path, number: usize, extension: &str) -> PathBuf {
    dir.join(format!("source-{number}.{extension}"))
}

fn sample_path(dir: &Path, source: usize, frame: i64) -> PathBuf {
    dir.join(format!("sample-{source}-{frame}.jpg"))
}

fn extension(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "mp4" => Some("mp4"),
        "mov" => Some("mov"),
        "wav" => Some("wav"),
        "mp3" => Some("mp3"),
        "m4a" => Some("m4a"),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BinSelection {
    project_id: Uuid,
    expected_revision: u64,
    roles: Vec<String>,
}

async fn inspect_source(state: &AppState, path: &Path, name: String, ext: &str, sha256: String) -> anyhow::Result<Source> {
    let info = rough_cut_media::probe(&state.config, path, !matches!(ext,"mp4"|"mov")).await
        .map_err(|_| RoughCutError::Input("请用不超过 300 秒的 MP4/MOV（方形像素）或 WAV/MP3/M4A，最多一条音轨"))?;
    Ok(Source {
        analysis_reused:false,
        name, extension: ext.into(), sha256, frames: 0, native_rate:info.native_rate, ticks:info.ticks, has_audio: info.has_audio,
        width:info.width, height:info.height, motion_frames: Vec::new(), sample_frames: Vec::new(), shots: Vec::new(),
    })
}

// Take the same immutable snapshot as a direct upload, without sending the files back
// through the browser. A finished project is always cut into a separate project.
async fn from_bin(
    state: &AppState, dir: &Path, selection: BinSelection, sources: &mut Vec<Source>,
) -> anyhow::Result<Option<ProjectManifest>> {
    if !sources.is_empty() || !(1..=MAX_SOURCES).contains(&selection.roles.len()) {
        return Err(RoughCutError::Input("请从工程素材库选择 1 至 8 个素材").into());
    }
    let _read = state.store.lock_reads().await?;
    let project = state.store.project(selection.project_id).await?;
    check_revision(project.id, selection.expected_revision, project.revision)?;
    if !project.is_blank() && project.status != ProjectStatus::Ready {
        return Err(StateError::ProjectNotReady(project.id).into());
    }
    let mut remaining = MAX_UPLOAD as u64;
    for (i, role) in selection.roles.iter().enumerate() {
        let item = project.artifact(role).filter(|_| crate::project_media::is_source(role))
            .ok_or(RoughCutError::Input("工程中找不到所选素材"))?;
        if selection.roles[..i].contains(role) {
            return Err(RoughCutError::Input("请勿重复选择同一素材").into());
        }
        let name = item.metadata.get("name").cloned()
            .unwrap_or_else(|| item.path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        let ext = extension(&name).ok_or(RoughCutError::Input("粗剪支持 MP4/MOV 和 WAV/MP3/M4A"))?;
        let meta = fs::symlink_metadata(&item.path).await?;
        if !meta.is_file() || meta.len() > remaining {
            return Err(RoughCutError::Input("视频不可读取或所选视频合计超过 256 MiB").into());
        }
        let path = source_path(dir, i + 1, ext);
        let size = fs::copy(&item.path, &path).await?;
        if size != meta.len() { return Err(RoughCutError::SourceChanged.into()); }
        remaining -= size;
        let sha256 = verified_hash(&path).await?;
        if role.strip_prefix("asset_").is_some_and(|hash| hash != sha256) {
            return Err(RoughCutError::SourceChanged.into());
        }
        sources.push(inspect_source(state, &path, name, ext, sha256).await?);
    }
    Ok(project.is_blank().then_some(project))
}

#[derive(Default)]
struct Inputs {
    name: Option<String>,
    brief: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    dialogue: Option<String>,
    cache: Option<String>,
    skills: Option<String>,
    bin: Option<String>,
    target: Option<String>,
    fps: Option<String>,
    required: Option<String>,
    quote: Option<String>,
    encoding: Option<String>,
}

impl Inputs {
    fn slot(&mut self, name: &str) -> Result<(&mut Option<String>, usize), RoughCutError> {
        Ok(match name {
            "name" => (&mut self.name, 480),
            "bin" => (&mut self.bin, 1024),
            "encoding" => (&mut self.encoding, 32),
            "required" => (&mut self.required, 16384),
            "required_quote" => (&mut self.quote, 960),
            "fps" => (&mut self.fps, 32),
            "output_size" => (&mut self.target, 64),
            "skills" => (&mut self.skills, 1024),
            "brief" => (&mut self.brief, 4000),
            "provider" => (&mut self.provider, 64),
            "model" => (&mut self.model, 200),
            "cache_dialogue" => (&mut self.cache, 3),
            "include_dialogue" => (&mut self.dialogue, 3),
            _ => return Err(RoughCutError::Input("未知的粗剪表单字段")),
        })
    }
}

async fn upload_dir(state: &AppState) -> anyhow::Result<tempfile::TempDir> {
    let root = root(state);
    fs::create_dir_all(&root).await?;
    Ok(tempfile::Builder::new().prefix(".upload-").tempdir_in(root)?)
}

pub async fn plan(state: &AppState, mut form: Multipart) -> anyhow::Result<Run> {
    state.config.filmcraft_cli()?;
    let _guard = state.store.lock_rough_cut_plans().await?;
    let work = upload_dir(state).await?;
    let mut inputs = Inputs::default();
    let mut sources = Vec::new();
    let mut uploaded = 0;
    while let Some(mut field) = form.next_field().await
        .map_err(|_| RoughCutError::Input("无法读取上传表单，文件总大小上限为 256 MiB"))?
    {
        let (slot, limit) = match field.name() {
            Some("clips") => {
                if sources.len() == MAX_SOURCES {
                    return Err(RoughCutError::Input("一次最多上传 8 个素材").into());
                }
                let name = field.file_name()
                    .filter(|name| !name.chars().any(char::is_control) && name.len() <= 512)
                    .ok_or(RoughCutError::Input("需要有效的视频文件名"))?.to_owned();
                let ext = extension(&name).ok_or(RoughCutError::Input("请选择 MP4/MOV 或 WAV/MP3/M4A"))?;
                let path = source_path(work.path(), sources.len() + 1, ext);
                let mut file = fs::File::create(&path).await?;
                let mut hash = Sha256::new();
                while let Some(bytes) = field.chunk().await
                    .map_err(|_| RoughCutError::Input("视频上传未完成，文件总大小上限为 256 MiB"))?
                {
                    uploaded += bytes.len();
                    if uploaded > MAX_UPLOAD {
                        return Err(RoughCutError::Input("视频文件总大小上限为 256 MiB").into());
                    }
                    hash.update(&bytes);
                    file.write_all(&bytes).await?;
                }
                file.flush().await?;
                drop(file);
                sources.push(inspect_source(state, &path, name, ext, format!("{:x}", hash.finalize())).await?);
                continue;
            }
            field => inputs.slot(field.unwrap_or_default())?,
        };
        if slot.is_some() || field.file_name().is_some() {
            return Err(RoughCutError::Input("粗剪表单字段重复或格式错误").into());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(|_| RoughCutError::Input("无法读取表单"))? {
            if bytes.len() + chunk.len() > limit {
                return Err(RoughCutError::Input("粗剪说明或模型配置字段过长").into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8(bytes).map_err(|_| RoughCutError::Input("表单文字必须使用 UTF-8"))?;
        *slot = Some(text.trim().to_owned());
    }
    finish_plan(state, work, inputs, sources, None).await
}

async fn plan_task(state: &AppState, fields: BTreeMap<String, String>, task: &mut task::Task) -> anyhow::Result<Run> {
    state.config.filmcraft_cli()?;
    let _guard = state.store.lock_rough_cut_plans().await?;
    let mut inputs = Inputs::default();
    for (name, text) in fields {
        let (slot, limit) = inputs.slot(&name)?;
        if text.len() > limit { return Err(RoughCutError::Input("粗剪说明或模型配置字段过长").into()); }
        *slot = Some(text.trim().into());
    }
    finish_plan(state, upload_dir(state).await?, inputs, Vec::new(), Some(task)).await
}

async fn finish_plan(
    state: &AppState, work: tempfile::TempDir, inputs: Inputs, mut sources: Vec<Source>, task: Option<&mut task::Task>,
) -> anyhow::Result<Run> {
    let Inputs { name, brief, provider, model, dialogue, cache, skills, bin, target, fps, required, quote, encoding } = inputs;
    let name = name.filter(|s| !s.is_empty() && s.chars().count() <= 120 && !s.chars().any(char::is_control))
        .ok_or(RoughCutError::Input("请输入工程名称"))?;
    let brief = brief.filter(|s| !s.is_empty()).ok_or(RoughCutError::Input("请输入剪辑要求"))?;
    let provider = provider.filter(|provider| !provider.is_empty());
    if task.is_some() && (provider.is_none() || bin.is_none()) {
        return Err(RoughCutError::Input("自动剪辑需要指定剪辑模型和本工程素材").into());
    }
    let refs: Vec<crate::prompts::SkillRef> = serde_json::from_str(skills.as_deref().unwrap_or("[]"))
        .map_err(|_| RoughCutError::Input("无效的技能选择"))?;
    let skills = crate::prompts::selected(&state.store, &refs).await?;
    let include_dialogue = match dialogue.as_deref() {
        None => false,
        Some("yes") => true,
        Some(_) => return Err(RoughCutError::Input("无效的对白设置").into()),
    };
    let cache_dialogue = match cache.as_deref() {
        None => false,
        Some("yes") if include_dialogue => true,
        _ => return Err(RoughCutError::Input("请先启用听写，再选择是否在本机缓存").into()),
    };
    let mut origin = None;
    let draft = if let Some(bin) = bin {
        let selection: BinSelection = serde_json::from_str(&bin).map_err(|_| RoughCutError::Input("无效的素材选择"))?;
        if let Some(task) = &task { task.check_origin(selection.project_id, selection.expected_revision)?; }
        origin = Some((selection.project_id, selection.expected_revision));
        from_bin(state, work.path(), selection, &mut sources).await?
    } else { None };
    let target = target.filter(|s| !s.is_empty()).map(|s| Target::parse(&s)).transpose()?;
    if !sources.iter().any(|s|s.width > 0) {
        return Err(RoughCutError::Input("至少上传一个视频").into());
    }
    let encoding=match encoding.as_deref() {
        None | Some("") | Some("publish") => Encoding::Publish,
        Some("compact") => Encoding::Compact,
        Some("master") => Encoding::Master,
        Some(limit) => Encoding::Limit{mib: limit.parse::<u32>().ok().filter(|n|(1..=2048).contains(n))
            .ok_or(RoughCutError::Input("文件上限须为 1 至 2048 MiB 的整数"))?},
    };
    let rate=match fps.as_deref() {
        Some("native") => sources.iter().find(|s|s.width>0).and_then(|s|s.native_rate)
            .ok_or(RoughCutError::Input("首条视频帧率可变或无法保留，请指定统一帧率"))?,
        None | Some("") => sources.iter().find(|s|s.width>0).and_then(|s|s.native_rate).unwrap_or(RATE),
        Some(input) => rough_cut_media::parse_rate(input).ok_or(RoughCutError::Input("不支持这个时间线帧率"))?,
    };
    for s in &mut sources {
        s.frames=rate.frame_at_tick(s.ticks)?;
        if s.frames==0 {return Err(RoughCutError::Input("素材不足一帧").into());}
    }
    let required:Option<delivery::Delivery>=required.map(|v|serde_json::from_str(&v)
        .map_err(|_|RoughCutError::Delivery("交付条件格式不正确"))).transpose()?;
    let required_quote=quote.filter(|s|!s.is_empty());
    if required_quote.as_ref().is_some_and(|q|!selection::clean(q,240)) {
        return Err(RoughCutError::Delivery("台词不能为空或超过 240 字").into());
    }
    if let Some(d)=&required {delivery::validate(d,rate,&sources)?;}
    for (index, source) in sources.iter_mut().enumerate() {
        if source.width > 0 {
            index::video(state,work.path(),index+1,source,rate).await?;
        }
    }
    let dialogue = if include_dialogue && provider.is_none() && sources.iter().any(|s|s.has_audio) {
        Some(transcribe_sources(state,work.path(),&sources,rate,cache_dialogue).await?)
    } else {None};
    let run_id = task.as_ref().map_or_else(Uuid::new_v4, |task| task.run_id);
    if let Some(task) = task { task.advance(state, task::Phase::Planning).await?; }
    let evidence = Evidence {
        schema_version: 3, required,required_quote,encoding, review:None, dialogue, target, run_id, name: draft.as_ref().map_or(name, |p| p.name.clone()),
        draft_id: draft.as_ref().map(|p| p.id),
        expected_revision: draft.map_or(BASE_REVISION, |p| p.revision),
        brief, skills, frame_rate: rate, sources, created_at: Utc::now(),
    };
    let id = evidence.run_id;
    let path = work.path().join("evidence.json");
    let run = match provider {
        Some(provider) => {
            let plan = model_plan(state, work.path(), evidence, provider, model, include_dialogue,cache_dialogue).await?;
            atomic_json(&path, &plan.evidence).await?;
            atomic_json(&work.path().join("plan.json"), &plan).await?;
            Run::PendingConfirmation { plan }
        }
        None if model.is_none_or(|model| model.is_empty()) => {
            atomic_json(&path, &evidence).await?;
            Run::AwaitingProposal { evidence }
        }
        None => return Err(RoughCutError::Capability.into()),
    };
    fs::rename(work.path(), root(state).join(id.to_string())).await?;
    if let Some((project, revision)) = origin {
        let path = pending_path(state, project, matches!(run, Run::AwaitingProposal { .. }));
        atomic_json(&path, &(id, revision)).await?;
    }
    Ok(run)
}

fn pending_path(state: &AppState, project: Uuid, external: bool) -> PathBuf {
    state.store.project_dir(project).join(if external { "pending-external.json" } else { "pending-cut.json" })
}

/// A desktop restart changes the local origin. Resume from the project, not browser storage.
pub async fn pending(state: &AppState, project: Uuid, external: bool) -> anyhow::Result<Option<Run>> {
    let current = state.store.project(project).await?;
    let path = pending_path(state, project, external);
    let Some((id, revision)): Option<(Uuid, u64)> = crate::store::read_json_or_default(&path).await? else { return Ok(None) };
    if revision != current.revision { return Ok(None); }
    match get(state, id).await? {
        Run::Verified { .. } => Ok(None),
        run => Ok(Some(run)),
    }
}

async fn model_plan(
    state: &AppState, directory: &Path, mut evidence: Evidence, provider: String,
    model: Option<String>, include_dialogue: bool,cache_dialogue:bool,
) -> anyhow::Result<Plan> {
    let status = state.provider_statuses().into_iter()
        .find(|status| status.id == provider && status.configured && status.adapter_available)
        .ok_or(RoughCutError::Capability)?;
    let decision = status.protocol == Protocol::OpenCodeGoDecision;
    if decision && (evidence.required.is_some() || evidence.required_quote.is_some()) {
        return Err(RoughCutError::Input("候选选择模型无法规划交付条件，请选通用视觉模型或交给 Codex").into());
    }
    // Several reasoning models charge their planning tokens against the output
    // limit. Leave room for the actual cut list without adding automatic retries.
    let output_limit = if !decision && status.capabilities.reasoning {
        (1024 * evidence.sources.len() as u32).max(4096)
    } else { 4096 };
    let budget = RunBudget {
        max_provider_calls: if decision { 1 } else { 2 },
        ..RunBudget::single_call(output_limit)
    };
    let session = state.providers().session(&provider, budget).map_err(RoughCutError::Provider)?;
    let model = model.filter(|model| !model.is_empty()).or(status.default_model)
        .ok_or(RoughCutError::Input("请输入支持图片输入的模型 ID"))?;
    if !session.capabilities().vision || (decision && !supports_decision_vision(&model)) {
        return Err(RoughCutError::Capability.into());
    }
    let mut message = Message::user(format!("用户的剪辑要求\n{}{}", evidence.brief,
        crate::prompts::guidance(&evidence.skills)));
    if include_dialogue && evidence.sources.iter().any(|source| source.has_audio) {
        let dialogue = transcribe_sources(state, directory, &evidence.sources,evidence.frame_rate,cache_dialogue).await?;
        message.content.push(ContentBlock::Text { text: dialogue });
    }
    message.content.push(ContentBlock::Text{text:format!("全部帧号按 {}/{} fps",evidence.frame_rate.num,evidence.frame_rate.den)});
    if evidence.required.is_some() || evidence.required_quote.is_some() {
        message.content.push(ContentBlock::Text{text:format!("用户锁定条件 {}，必须保留并定位原声台词 {}",
            json!(evidence.required),json!(evidence.required_quote))});
    }
    if let Some(target) = evidence.target {
        message.content.push(ContentBlock::Text { text: format!("用户锁定规格 {}",json!(target)) });
    }
    for (index, source) in evidence.sources.iter().enumerate() {
        let number = index + 1;
        message.content.push(ContentBlock::Text {
            text: describe_source(source, number),
        });
        if !decision {
            attach_samples(&mut message, directory, number, &source.sample_frames, &source.shots).await?;
            continue;
        }
        for &frame in &source.sample_frames {
            let jpeg = fs::read(sample_path(directory, number, frame)).await?;
            let mut text = format!("素材 {number} 的第 {frame} 帧");
            if let Some(shot) = source.shots.iter().find(|shot| (shot.in_frame..shot.out_frame).contains(&frame)) {
                text.push_str(&format!("，所在镜头估计为第 {} 帧起至第 {} 帧前", shot.in_frame, shot.out_frame));
            }
            attach_frame(&mut message, text, jpeg);
        }
    }
    let mut request = ModelRequest::prompt(model, "");
    request.cache_key = Some(evidence.run_id.to_string());
    if status.protocol == Protocol::Ollama {
        request.reasoning = Some(Default::default());
    }
    let (edit, response, reviewed_frames) = if decision {
        if evidence.sources.len()>4 || evidence.sources.iter().any(|s|s.width==0) {
            return Err(RoughCutError::Input("Decision 只支持从最多四段视频中选择候选粗剪，请用通用视觉模型规划多轨").into());
        }
        let outputs = selection::choices(&evidence);
        let output_criteria: BTreeMap<_,_> = outputs.iter().enumerate().map(|(i,o)|(format!("size_{i}"),&o.reason)).collect();
        let candidates = decision_candidates(&evidence.sources,evidence.frame_rate);
        let criteria: serde_json::Map<_, _> = candidates.iter().enumerate().map(|(index, clips)| {
            let sequence = clips.iter().map(|clip| {
                format!("素材 {} 的第 {} 帧起至第 {} 帧前", clip.source, clip.in_frame, clip.out_frame)
            }).collect::<Vec<_>>().join("，接着播放");
            (format!("cut_{index}"), json!(sequence))
        }).collect();
        request.messages = vec![message];
        request.extra.insert("decision_choice".into(), json!({
            "instructions":"结合用户的剪辑要求与每张样帧的编号，选择最合适的完整剪辑方案。每个方案列出按顺序播放的片段。",
            "criteria":criteria, "output":output_criteria
        }));
        let response = session.generate(request).await.map_err(RoughCutError::Provider)?;
        let payload = response_payload(&response)?;
        let index = payload["choice"].as_str().and_then(|choice| choice.strip_prefix("cut_"))
            .and_then(|index| index.parse::<usize>().ok()).ok_or(RoughCutError::InvalidPlan)?;
        let clips = candidates.into_iter().nth(index).ok_or(RoughCutError::InvalidPlan)?;
        let output = payload["output"].as_str().and_then(|s|s.strip_prefix("size_"))
            .and_then(|s|s.parse::<usize>().ok()).and_then(|i|outputs.get(i))
            .cloned().ok_or(RoughCutError::InvalidOutput)?;
        (Selection { delivery:None, output, clips, voice:None, music:vec![], titles:vec![] }, response, Vec::new())
    } else {
        request.messages = vec![Message::system(format!(
            "{}\n如果需要看更多画面，只回复一行，例如 LOOK 2:30 2:40。\
             冒号前是素材号，后面是帧号。最多请求 {MAX_REVIEW_FRAMES} 张，只能复看一次。可密看动作前后、听写句末的反应。高清单素材用 ZOOM 后接JSON，字段source、frames数组和detail。detail含edge最长边至1920，可选rect=[左,上,宽,高]为原图像素。高清最多12帧且合计1200万像素。", edit_instructions()
        )), message];
        plan_with_review(state, directory, &mut evidence.sources, &session, request,evidence.frame_rate).await?
    };
    let planner = Planner::Provider {
        provider: response.provider, model: response.model, usage: response.usage, reviewed_frames,
    };
    new_plan(evidence, planner, edit)
}

fn edit_instructions() -> String {
    format!("{} 只返回包含 delivery、output、clips、voice、music、titles 的 JSON 对象。", selection::INSTRUCTIONS)
}

fn describe_source(s: &Source, number: usize) -> String {
    let kind = if s.width == 0 { "纯音频".to_owned() } else {
        format!("视频 {}×{}，原声 {}，镜头内变化峰值 {:?}（可能是相机移动）",s.width,s.height,s.has_audio,s.motion_frames)
    };
    let warning = if s.width>0 && s.shots.is_empty() { "，动态扫描未完成" } else { "" };
    format!("素材 {number} 有 {} 帧，可用区间 [0, {})，{kind}{warning}",s.frames,s.frames)
}

fn attach_frame(message: &mut Message, label: String, jpeg: Vec<u8>) {
    message.content.push(ContentBlock::Text { text: label });
    message.content.push(ContentBlock::ImageBase64(MediaData {
        media_type: "image/jpeg".into(), data: STANDARD.encode(jpeg),
    }));
}

// No similarity threshold: even small visual differences can matter to an
// edit. Keep all frame numbers and the shot bounds of the selected samples.
async fn attach_samples(
    message: &mut Message, dir: &Path, source: usize, frames: &[i64], shots: &[Shot],
) -> anyhow::Result<()> {
    if shots.len() > 1 {
        let bounds: Vec<_> = shots.iter().filter(|s| frames.iter().any(|&f|s.in_frame<=f && f<s.out_frame))
            .map(|s| [s.in_frame,s.out_frame]).collect();
        message.content.push(ContentBlock::Text{text:format!("样帧所在镜头 [入,出) {}",json!(bounds))});
    }
    let mut samples = Vec::with_capacity(frames.len());
    for &frame in frames {
        samples.push(fs::read(sample_path(dir,source,frame)).await?);
    }
    for (numbers,jpeg) in group_identical(frames, samples) {
        let label = if source==0 { "实际成片".to_owned() } else { format!("原素材 {source}") };
        let mut caption = format!("{label}第 {} 帧",numbers[0]);
        if numbers.len()>1 { caption.push_str(&format!("，同图帧 {}",json!(&numbers[1..]))); }
        attach_frame(message, caption, jpeg);
    }
    Ok(())
}

fn group_identical(frames: &[i64], images: Vec<Vec<u8>>) -> Vec<(Vec<i64>,Vec<u8>)> {
    let mut groups: Vec<(Vec<i64>,Vec<u8>)> = Vec::new();
    for (&frame, jpg) in frames.iter().zip(images) {
        if let Some((numbers,_)) = groups.iter_mut().find(|(_,image)| *image==jpg) {
            numbers.push(frame);
        } else {
            groups.push((vec![frame],jpg));
        }
    }
    groups
}

#[cfg(test)]
mod image_tests {
    #[test]
    fn keep_every_distinct_image_and_repeated_frame_index() {
        assert_eq!(super::group_identical(&[0,1,2], vec![vec![0,10],vec![0,11],vec![0,10]]),
            vec![(vec![0,2],vec![0,10]),(vec![1],vec![0,11])]);
    }
}

fn check_reply(response: &ModelResponse) -> Result<(), RoughCutError> {
    if matches!(response.finish_reason.as_deref(), Some("length" | "max_tokens" | "MAX_TOKENS")) {
        return Err(RoughCutError::Truncated);
    }
    if !response.tool_calls.is_empty() {
        return Err(RoughCutError::InvalidPlan);
    }
    Ok(())
}

fn response_payload(response: &ModelResponse) -> Result<Value, RoughCutError> {
    check_reply(response)?;
    response.structured_payload().map_err(|_| RoughCutError::InvalidPlan)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zoom {
    pub source: usize,
    pub frames: Vec<i64>,
    pub detail: Detail,
}

fn parse_review(text: &str, sources: &[Source]) -> Result<Option<Vec<FrameRef>>, RoughCutError> {
    if let Some(body)=text.trim().strip_prefix("ZOOM ") {
        let Zoom{source,frames,detail}=serde_json::from_str(body).map_err(|_|RoughCutError::InvalidReview)?;
        let s=source.checked_sub(1).and_then(|n|sources.get(n)).ok_or(RoughCutError::InvalidReview)?;
        if !detail.valid(s.width,s.height,frames.len()) || frames.windows(2).any(|a|a[0]>=a[1])
            || frames.iter().any(|f|!(0..s.frames).contains(f)) {
            return Err(RoughCutError::InvalidReview);
        }
        return Ok(Some(frames.into_iter().map(|frame| FrameRef{source,frame,detail:Some(detail)}).collect()));
    }
    let mut parts = text.split_whitespace();
    if parts.next() != Some("LOOK") {
        return Ok(None);
    }
    let mut frames = Vec::new();
    for part in parts {
        if frames.len() == MAX_REVIEW_FRAMES {
            return Err(RoughCutError::InvalidReview);
        }
        let (source, frame) = part.split_once(':').ok_or(RoughCutError::InvalidReview)?;
        let source = source.parse::<usize>().map_err(|_| RoughCutError::InvalidReview)?;
        let frame = frame.parse::<i64>().map_err(|_| RoughCutError::InvalidReview)?;
        let item = source.checked_sub(1).and_then(|index| sources.get(index))
            .ok_or(RoughCutError::InvalidReview)?;
        if item.width == 0 || !(0..item.frames).contains(&frame) {
            return Err(RoughCutError::InvalidReview);
        }
        frames.push(FrameRef { source, frame, detail:None });
    }
    if frames.is_empty() {
        return Err(RoughCutError::InvalidReview);
    }
    frames.sort_unstable();
    frames.dedup();
    Ok(Some(frames))
}

async fn plan_with_review(
    state: &AppState, directory: &Path, sources: &mut [Source], session: &ProviderSession,
    mut request: ModelRequest,rate:RationalRate,
) -> anyhow::Result<(Selection, ModelResponse, Vec<FrameRef>)> {
    let first = session.generate(request.clone()).await.map_err(RoughCutError::Provider)?;
    check_reply(&first)?;
    let Some(frames) = parse_review(&first.text, sources)? else {
        let clips = serde_json::from_value::<Selection>(response_payload(&first)?)
            .map_err(|_| RoughCutError::InvalidPlan)?;
        return Ok((clips, first, Vec::new()));
    };
    let review = review_images(state, directory, sources, &frames,rate).await?;
    request.messages[0] = Message::system(edit_instructions());
    request.messages[1].content.extend(review.content);
    if session.capabilities().structured_output {
        request.response_schema = Some(selection::schema(sources.len(),true));
    }
    let mut response = session.generate(request).await.map_err(RoughCutError::Provider)?;
    response.usage.add(&first.usage);
    let clips = serde_json::from_value::<Selection>(response_payload(&response)?)
        .map_err(|_| RoughCutError::InvalidPlan)?;
    Ok((clips, response, frames))
}

async fn review_images(
    state: &AppState, directory: &Path, sources: &mut [Source], frames: &[FrameRef],rate:RationalRate,
) -> anyhow::Result<Message> {
    let mut message = Message::user("以下是你要求复看的画面。看完请交剪辑清单。");
    if let Some(detail)=frames[0].detail {
        let n=frames[0].source;
        let path=source_path(directory,n,&sources[n-1].extension);
        let numbers=frames.iter().map(|r|r.frame).collect::<Vec<_>>();
        let images=rough_cut_media::extract(&state.config,&path,&numbers,directory,rate,Some(detail)).await?;
        for (nums,jpg) in group_identical(&numbers,images) {
            attach_frame(&mut message,format!("高清复看素材 {n} 帧 {} 区域 {}",json!(nums),json!(detail)),jpg);
        }
        return Ok(message);
    }
    let mut by_source = BTreeMap::<usize, Vec<i64>>::new();
    for frame in frames {
        by_source.entry(frame.source).or_default().push(frame.frame);
    }
    for (number, frames) in by_source {
        let source = &mut sources[number - 1];
        let requested: Vec<_> = frames.iter().copied().filter(|frame| !source.sample_frames.contains(frame)).collect();
        if !requested.is_empty() {
            let path = source_path(directory, number, &source.extension);
            let images = rough_cut_media::thumbnails(&state.config, &path, &requested, directory,rate).await
                .map_err(|_| RoughCutError::Input("无法读取指定帧"))?;
            for (&frame, jpeg) in requested.iter().zip(images) {
                fs::write(sample_path(directory, number, frame), jpeg).await?;
            }
            source.sample_frames.extend(requested);
            source.sample_frames.sort_unstable();
        }
        for frame in frames {
            let jpeg = fs::read(sample_path(directory, number, frame)).await?;
            attach_frame(&mut message, format!("复看素材 {number} 的第 {frame} 帧"), jpeg);
        }
    }
    Ok(message)
}

async fn transcribe_sources(state: &AppState, directory: &Path, sources: &[Source],rate:RationalRate,cache:bool) -> anyhow::Result<String> {
    let engine = LocalWhisper::configured(&state.config).ok_or(SubtitleError::Unavailable)?;
    let _guard = subtitles::lock_transcription(&state.store).await?;
    let scratch = tempfile::Builder::new().prefix(".dialogue-").tempdir_in(directory)?;
    let key=index::asr_key(state,cache).await;
    let mut text = String::from("本机听写（可能有错，括号里是对白所在的估计帧范围）");
    for (index, source) in sources.iter().enumerate().filter(|(_, source)| source.has_audio) {
        let number = index + 1;
        let input = source_path(directory, number, &source.extension);
        let (speech,audio_ticks)=index::speech(state,&engine,scratch.path(),&input,&source.sha256,key.as_deref()).await?;
        let end_ticks = audio_ticks.min(rate.ticks_for_frames(source.frames)?);
        let segments = dialogue_lines(number, &speech, end_ticks,rate)?;
        text.push_str(&segments);
    }
    Ok(text)
}

fn dialogue_lines(source: usize, speech: &whisper::Speech, end_ticks: i64,rate:RationalRate) -> anyhow::Result<String> {
    let mut text = String::new();
    let mut remaining = MAX_DIALOGUE_CHARS;
    let limit_ms = crate::time::floor_millis_for_ticks(end_ticks)?;
    for segment in &speech.transcription {
        let from = ticks_for_millis(segment.offsets.from.clamp(0, limit_ms))?;
        let to = ticks_for_millis(segment.offsets.to.clamp(0, limit_ms))?;
        if from >= to {
            continue;
        }
        let words: String = segment.text.trim().chars()
            .map(|character| if character.is_control() { ' ' } else { character }).take(remaining).collect();
        if words.trim().is_empty() {
            continue;
        }
        let first = rate.frame_at_tick(from)?;
        let last = rate.frame_at_tick(to - 1)?;
        text.push_str(&format!("\n素材 {source} 第 {first}–{last} 帧：{words}"));
        remaining -= words.chars().count();
        if remaining == 0 {
            break;
        }
    }
    Ok(text)
}

fn decision_candidates(sources: &[Source],rate:RationalRate) -> Vec<Vec<Segment>> {
    let centered = |index: usize| {
        let frames = sources[index].frames;
        let start = frames / 4;
        Segment { pan:vec![],layout:None, source: index + 1, in_frame: start, out_frame: frames - start }
    };
    let mut candidates: Vec<_> = (0..sources.len()).map(|index| vec![centered(index)]).collect();
    if sources.len() == 1 {
        let frames = sources[0].frames;
        candidates.push(vec![Segment { pan:vec![],layout:None, source: 1, in_frame: 0, out_frame: frames }]);
        if frames >= 4 {
            candidates.push(vec![Segment { pan:vec![],layout:None, source: 1, in_frame: 0, out_frame: frames / 2 }]);
            candidates.push(vec![Segment { pan:vec![],layout:None, source: 1, in_frame: frames / 2, out_frame: frames }]);
        }
        return candidates;
    }
    for left in 0..sources.len() {
        for right in 0..sources.len() {
            if left != right {
                let pair = vec![centered(left), centered(right)];
                if validate_clips(&pair, sources,rate).is_ok() {
                    candidates.push(pair);
                }
            }
        }
    }
    if sources.len() >= 3 {
        let mut all: Vec<_> = (0..sources.len()).map(centered).collect();
        if validate_clips(&all, sources,rate).is_ok() {
            candidates.push(all.clone());
            all.reverse();
            candidates.push(all);
        }
    }
    candidates
}

fn new_plan(evidence: Evidence, planner: Planner, mut edit: Selection) -> anyhow::Result<Plan> {
    delivery::merge(&evidence,&mut edit)?;
    let duration_frames = edit.validate(&evidence)?;
    let delivery_check=delivery::preflight(&evidence,&edit,duration_frames)?;
    Ok(Plan { delivery_check, evidence, actor: planner.actor(), planner, duration_frames, edit, report:None })
}

pub fn proposal_schema() -> Value {
    let mut schema = selection::schema(MAX_SOURCES,false);
    schema["required"] = json!(["run_id","expected_revision","output","clips"]);
    schema["properties"]["run_id"] = json!({"type":"string"});
    schema["properties"]["expected_revision"] = json!({"type":"integer"});
    schema
}

fn validate_clips(clips: &[Segment], sources: &[Source],rate:RationalRate) -> anyhow::Result<i64> {
    if !(1..=MAX_CLIPS).contains(&clips.len()) || !(1..=MAX_SOURCES).contains(&sources.len()) {
        return Err(RoughCutError::InvalidPlan.into());
    }
    let max_frames = rate.frame_at_tick(MAX_SECONDS * TICKS_PER_SECOND)?;
    let mut total = 0;
    for clip in clips {
        let source = sources.get(clip.source.checked_sub(1).ok_or(RoughCutError::InvalidPlan)?)
            .ok_or(RoughCutError::InvalidPlan)?;
        if source.width == 0 || clip.in_frame < 0 || clip.in_frame >= clip.out_frame || clip.out_frame > source.frames
            || clip.out_frame > rate.frame_at_tick(MAX_SOURCE_SECONDS*TICKS_PER_SECOND)?
        {
            return Err(RoughCutError::InvalidRange.into());
        }
        total += clip.out_frame - clip.in_frame;
    }
    if total > max_frames {
        return Err(RoughCutError::InvalidRange.into());
    }
    Ok(total)
}

async fn read_evidence(directory: &Path, id: Uuid) -> anyhow::Result<Evidence> {
    let bytes = match fs::read(directory.join("evidence.json")).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(RoughCutError::Missing.into()),
        Err(error) => return Err(error.into()),
    };
    let evidence: Evidence = serde_json::from_slice(&bytes)?;
    check_evidence(&evidence, id)?;
    Ok(evidence)
}

fn check_evidence(evidence: &Evidence, id: Uuid) -> anyhow::Result<()> {
    if evidence.run_id != id || !matches!(evidence.schema_version, 1..=3)
        || evidence.expected_revision == 0 || !rough_cut_media::supported(evidence.frame_rate)
        || match evidence.local_parent() {
            Some(parent) => evidence.draft_id.is_some() || evidence.expected_revision != parent.revision,
            None => evidence.draft_id.is_none() && evidence.expected_revision != BASE_REVISION,
        } {
        return Err(RoughCutError::InvalidPlan.into());
    }
    Ok(())
}

async fn read_plan(directory: &Path, id: Uuid) -> anyhow::Result<Option<Plan>> {
    let bytes = match fs::read(directory.join("plan.json")).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let plan: Plan = serde_json::from_slice(&bytes).map_err(|_| RoughCutError::InvalidPlan)?;
    check_evidence(&plan.evidence, id)?;
    if plan.actor != plan.planner.actor() || plan.edit.validate(&plan.evidence)?!=plan.duration_frames
        || matches!(plan.planner, Planner::Manual { .. }) != plan.evidence.local_parent().is_some()
        || plan.report.is_some()!=plan.evidence.review.is_some() {
        return Err(RoughCutError::InvalidPlan.into());
    }
    if delivery::preflight(&plan.evidence,&plan.edit,plan.duration_frames)?!=plan.delivery_check {
        return Err(RoughCutError::Delivery("交付条件已变，不能沿用旧确认").into());
    }
    Ok(Some(plan))
}

async fn destination(state: &AppState, evidence: &Evidence) -> anyhow::Result<Option<ProjectManifest>> {
    let id = evidence.destination_id();
    if let Some(parent) = evidence.local_parent() {
        let project = state.store.project(id).await?;
        if local::published_revision(state, evidence, &project).await?.is_some() { return Ok(Some(project)); }
        check_revision(id, parent.revision, project.revision)?;
        return Ok(None);
    }
    match state.store.project(id).await {
        Ok(project) if project.status == ProjectStatus::Ready && project.preset_id == PRESET_ID
            && (id == evidence.run_id || project.artifact("filmcraft")
                .and_then(|file| file.metadata.get("rough_cut_run")) == Some(&evidence.run_id.to_string())) =>
            Ok(Some(project)),
        Ok(project) if evidence.draft_id.is_some() => {
            check_revision(id, evidence.expected_revision, project.revision)?;
            if !project.is_blank() { return Err(StateError::NativeConflict.into()); }
            Ok(Some(project))
        }
        Ok(_) => Err(StateError::NativeConflict.into()),
        Err(error) if evidence.draft_id.is_none()
            && matches!(error.downcast_ref::<StateError>(), Some(StateError::ProjectNotFound(_))) => Ok(None),
        Err(error) => Err(error),
    }
}

pub async fn get(state: &AppState, id: Uuid) -> anyhow::Result<Run> {
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    if evidence.schema_version == 1 {
        if let Some(project) = destination(state, &evidence).await?.filter(|p| p.status == ProjectStatus::Ready) {
            return Ok(Run::Verified { project });
        }
        return Err(RoughCutError::Input("旧方案缺少画幅，请重新生成。已导出的工程不受影响。").into());
    }
    let Some(plan) = read_plan(&directory, id).await? else {
        if evidence.draft_id.is_some() { destination(state, &evidence).await?; }
        return Ok(Run::AwaitingProposal { evidence });
    };
    match destination(state, &plan.evidence).await? {
        Some(project) if project.status == ProjectStatus::Ready => Ok(Run::Verified { project }),
        _ => Ok(review::result(plan)),
    }
}

pub async fn submit(state: &AppState, id: Uuid, mut proposal: Proposal) -> anyhow::Result<Run> {
    let _guard = state.store.lock_rough_cut_plans().await?;
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    check_revision(id, proposal.expected_revision, evidence.expected_revision)?;
    if evidence.review.is_some() {
        return Err(RoughCutError::Input("审片任务请提交审片报告和可选的完整返修方案").into());
    }
    delivery::merge(&evidence,&mut proposal.edit)?;
    if let Some(plan) = read_plan(&directory, id).await? {
        if matches!(plan.planner, Planner::ExternalAgent) && plan.edit == proposal.edit {
            return get(state, id).await;
        }
        return Err(RoughCutError::AlreadyPlanned.into());
    }
    let plan = new_plan(evidence, Planner::ExternalAgent, proposal.edit)?;
    destination(state, &plan.evidence).await?;
    atomic_json(&directory.join("plan.json"), &plan).await?;
    Ok(Run::PendingConfirmation { plan })
}

pub async fn sample(state: &AppState, id: Uuid, source: usize, frame: i64) -> anyhow::Result<Vec<u8>> {
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    if source==0 && evidence.review.as_ref().is_some_and(|r|r.sample_frames.contains(&frame)) {
        return Ok(fs::read(sample_path(&directory,0,frame)).await?);
    }
    let found = source.checked_sub(1).and_then(|index| evidence.sources.get(index))
        .is_some_and(|source| source.sample_frames.contains(&frame));
    if !found {
        return Err(RoughCutError::Missing.into());
    }
    Ok(fs::read(sample_path(&directory, source, frame)).await?)
}

pub async fn inspect_frame(state: &AppState, id: Uuid, source: usize, frame: i64) -> anyhow::Result<Vec<u8>> {
    inspect_frames(state,id,source,&[frame],None).await?.pop().ok_or_else(||RoughCutError::Missing.into())
}

async fn inspect_frames(state: &AppState, id: Uuid, source: usize, frames: &[i64],detail:Option<Detail>) -> anyhow::Result<Vec<Vec<u8>>> {
    if !(1..=17).contains(&frames.len()) || frames.windows(2).any(|p|p[0]>=p[1]) {
        return Err(RoughCutError::Input("请选择 1 至 17 个递增的帧号").into());
    }
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    let (limit,normal,w,h) = if source==0 {
        let r=evidence.review.as_ref().ok_or(RoughCutError::Missing)?;
        (r.frames,&r.sample_frames,r.original.output.width,r.original.output.height)
    } else {
        let s=evidence.sources.get(source-1).filter(|s|s.width>0).ok_or(RoughCutError::Missing)?;
        (s.frames,&s.sample_frames,s.width,s.height)
    };
    if frames.iter().any(|f| !(0..limit).contains(f)) { return Err(RoughCutError::Missing.into()); }
    if detail.is_some_and(|d|!d.valid(w,h,frames.len())) {
        return Err(RoughCutError::Input("复看区域超出画面，或超过 12 帧、1920 像素长边、1200 万总像素上限").into());
    }
    let cached:&[i64]=if detail.is_some(){ &[] } else {normal};
    let extra: Vec<_> = frames.iter().copied().filter(|f|!cached.contains(f)).collect();
    let mut decoded = Vec::new();
    if !extra.is_empty() {
        let _guard = state.store.lock_rough_cut_plans().await?;
        let path = if source==0 {
            review::check(state,&evidence.review.as_ref().unwrap().parent).await?
        } else {
            let item = &evidence.sources[source-1];
            let ext = extension(&item.name).filter(|ext| *ext == item.extension).ok_or(RoughCutError::InvalidPlan)?;
            let path = source_path(&directory, source, ext);
            if verified_hash(&path).await.ok().as_deref() != Some(item.sha256.as_str()) {
                return Err(RoughCutError::SourceChanged.into());
            }
            path
        };
        decoded = rough_cut_media::extract(&state.config,&path,&extra,&directory,evidence.frame_rate,detail).await
            .map_err(|_| RoughCutError::Input("无法读取指定帧"))?;
    }
    let mut decoded = decoded.into_iter();
    let mut result = Vec::with_capacity(frames.len());
    for &f in frames {
        result.push(if cached.contains(&f) { fs::read(sample_path(&directory,source,f)).await? }
            else { decoded.next().ok_or(RoughCutError::Missing)? });
    }
    Ok(result)
}

fn check_revision(id: Uuid, expected: u64, current: u64) -> anyhow::Result<()> {
    if expected != current {
        return Err(StateError::RevisionConflict { project_id: id, expected, current }.into());
    }
    Ok(())
}

pub async fn apply(state: &AppState, id: Uuid, request: BuildRequest) -> anyhow::Result<ProjectManifest> {
    build(state, id, request, None).await
}

async fn build(state: &AppState, id: Uuid, request: BuildRequest, mut task: Option<&mut task::Task>) -> anyhow::Result<ProjectManifest> {
    let BuildRequest { expected_revision, execution_mode, confirmed, delivery_key, auditioned, manual_key, confirm_native_closed } = request;
    let unattended = execution_mode == ExecutionMode::Unattended;
    if unattended {
        if confirmed || delivery_key.is_some() || auditioned || confirm_native_closed {
            return Err(RoughCutError::Input("不提问模式不能代替人工确认或试听").into());
        }
    } else if !confirmed {
        return Err(RoughCutError::Confirmation.into());
    }
    let _guard = state.store.lock_writes().await?;
    let directory = root(state).join(id.to_string());
    let baseline = read_evidence(&directory,id).await?;
    check_revision(id,expected_revision,baseline.expected_revision)?;
    if baseline.schema_version == 1 {
        if let Run::Verified {project} = get(state,id).await? { return Ok(project); }
        return Err(RoughCutError::InvalidOutput.into());
    }
    let plan = read_plan(&directory, id).await?.ok_or(RoughCutError::Missing)?;
    if serde_json::to_value(&baseline)? != serde_json::to_value(&plan.evidence)? {
        return Err(RoughCutError::SourceChanged.into());
    }
    if review::unchanged(&plan) { return Err(RoughCutError::Input("审片没有提出改动，无须导出").into()); }
    let current_key = match plan.planner { Planner::Manual { key } => Some(key), _ => None };
    if manual_key != current_key {
        return Err(RoughCutError::Input("局部修改已更新，请重新核对本版修改").into());
    }
    if unattended {
        if !matches!(plan.planner, Planner::Provider { .. }) {
            return Err(RoughCutError::UnattendedBlocked("外部协作方案需要人工确认").into());
        }
        if plan.delivery_check.as_ref().is_some_and(|check| !check.voice_starts.is_empty()) {
            return Err(RoughCutError::UnattendedBlocked("方案包含需要人工试听的原话").into());
        }
    }
    let evidence = plan.evidence;
    check_revision(id, expected_revision, evidence.expected_revision)?;
    let draft = match destination(state, &evidence).await? {
        Some(project) if project.status == ProjectStatus::Ready => return Ok(project),
        draft => draft,
    };
    if let Some(task) = &task {
        let origin = state.store.project(task.project_id).await?;
        check_revision(origin.id, task.expected_revision, origin.revision)?;
    }
    if !unattended {
        match &plan.delivery_check {
            None if delivery_key.is_some() => return Err(RoughCutError::Delivery("交付条件已变，请刷新方案").into()),
            Some(check) if delivery_key.as_ref() != Some(&check.key) || (!check.voice_starts.is_empty() && !auditioned) => {
                return Err(RoughCutError::Delivery("请确认本版交付条件，并试听核实受保护的原声").into());
            }
            _ => {}
        }
    }
    if let Some(r)=&evidence.review { review::check(state,&r.parent).await?; }
    if let Some(key) = manual_key {
        if !confirm_native_closed {
            return Err(RoughCutError::Input("请先保存并关闭 FilmCraft 工程，再提交局部修改").into());
        }
        return local::commit(state, &directory, &evidence, key, auditioned).await;
    }
    let project_id = evidence.draft_id.unwrap_or(id);
    let edit = plan.edit;
    let frames = edit.validate(&evidence)?;
    if frames != plan.duration_frames {
        return Err(RoughCutError::InvalidPlan.into());
    }
    let source_dir = fs::canonicalize(root(state).join(id.to_string())).await?;
    let mut movies = Vec::new();
    for (index, source) in evidence.sources.iter().enumerate() {
        let ext = extension(&source.name).filter(|ext| *ext == source.extension)
            .ok_or(RoughCutError::InvalidPlan)?;
        let path = source_path(&source_dir, index + 1, ext);
        if verified_hash(&path).await.ok().as_deref() != Some(source.sha256.as_str()) {
            return Err(RoughCutError::SourceChanged.into());
        }
        movies.push(Movie { path, has_audio: source.has_audio, width:source.width, height:source.height });
    }

    let rate=evidence.frame_rate;
    let mut position = 0;
    let mut clips = Vec::new();
    for clip in &edit.clips {
        let length = clip.out_frame - clip.in_frame;
        clips.push(Placement {
            source: clip.source - 1, start: rate.ticks_for_frames(position)?,
            source_in: rate.ticks_for_frames(clip.in_frame)?, duration: rate.ticks_for_frames(length)?,
        });
        position += length;
    }
    let spec = ExportSpec { width: edit.output.width, height: edit.output.height, rate, frames };
    let directory = state.store.project_dir(project_id);
    fs::create_dir_all(&directory).await?;
    let directory = fs::canonicalize(directory).await?;
    let work = tempfile::Builder::new().prefix(".rough-cut-").tempdir_in(&directory)?;
    let audio_track = |cues: &[selection::Sound]| -> anyhow::Result<Vec<filmcraft_assembly::Audio>> {
        cues.iter().map(|a| Ok(filmcraft_assembly::Audio {
            clip:Placement { source:a.source-1, start:rate.ticks_for_frames(a.start_frame)?,
                source_in:rate.ticks_for_frames(a.in_frame)?,duration:rate.ticks_for_frames(a.out_frame-a.in_frame)? },
            gain:a.gain_db
        })).collect()
    };
    let voice = edit.voice.as_deref().map(audio_track).transpose()?;
    let music = audio_track(&edit.music)?;
    let titles = edit.titles.iter().map(|t| Ok(filmcraft_assembly::Text {
        text:&t.text, position:&t.position, start:rate.ticks_for_frames(t.start_frame)?,
        duration:rate.ticks_for_frames(t.end_frame-t.start_frame)?,
    })).collect::<anyhow::Result<Vec<_>>>()?;
    let layouts: Vec<_> = edit.clips.iter().map(|clip|clip.layout.unwrap_or(Layout::centered(edit.output.framing))).collect();
    let pans:Vec<_> = edit.clips.iter().map(|clip|clip.pan.as_slice()).collect();
    let assembly = Assembly { pans:&pans, encoding:evidence.encoding, name:&evidence.name, sources:&movies, clips:&clips, spec,
        layouts:&layouts, voice:voice.as_deref(), music:&music, titles:&titles };
    let staged = timeout(Duration::from_secs(300),
        filmcraft_assembly::stage(&state.config, &directory, work.path(), assembly)).await
        .map_err(|_| RoughCutError::Render)?.map_err(|error| error.context(RoughCutError::Render))?;
    if let Some(task) = task.as_mut() { task.advance(state, task::Phase::Verifying).await?; }
    let (quality, export_bytes) = verify_build(state, &source_dir, work.path(), &evidence, &edit, &staged.verified, &plan.delivery_check).await?;
    let native_path = directory.join("timeline.fcproj");
    let preview_path = directory.join("preview.png");
    let export_path = directory.join("final.mp4");
    if let Some(r)=&evidence.review { review::check(state,&r.parent).await?; }
    let native_sha256=verified_hash(&staged.native).await?;
    let movie_sha256=verified_hash(&staged.export).await?;
    let plan_sha256=verified_hash(&source_dir.join("plan.json")).await?;
    // Keep the staged files until the journaled commit installs them. Renaming first
    // would leave new media beside an old manifest with no recovery marker.
    let staged_files = [
        (staged.native.to_path_buf(), native_path.clone()),
        (staged.preview.to_path_buf(), preview_path.clone()),
        (staged.export.to_path_buf(), export_path.clone()),
    ];

    let artifact = |role: &str, path| Artifact {
        role: role.into(), provider: "filmcraft".into(), path, metadata: Default::default(),
    };
    let mut artifacts = vec![artifact("preview_image", preview_path), artifact("preview_video", export_path)];
    artifacts.extend(movies.into_iter().enumerate().map(|(index, movie)| Artifact {
        role: format!("source_{}_{}",if movie.width==0 {"audio"} else {"video"}, index + 1), provider: "upload".into(), path: movie.path,
        metadata: [
            ("name".into(), evidence.sources[index].name.clone()),
            ("asset_role".into(), format!("asset_{}", evidence.sources[index].sha256)),
        ].into_iter().collect(),
    }));
    let mut native = artifact("filmcraft", native_path);
    let created_at = if let Some(draft) = draft {
        artifacts.extend(draft.artifacts);
        native.metadata.insert("rough_cut_run".into(), id.to_string());
        draft.created_at
    } else { evidence.created_at };
    let manifest = ProjectManifest {
        format: "cutbot.project".into(), schema_version: 1, id: project_id, revision: expected_revision,
        status: ProjectStatus::Ready, error: None, name: evidence.name, brief: evidence.brief,
        preset_id: PRESET_ID.into(), ticks_per_second: TICKS_PER_SECOND, duration_ticks: staged.verified.duration_ticks,
        native: NativeProjects { filmcraft: Some(native), effectcraft: None },
        artifacts, created_at, updated_at: Utc::now(),
    };
    let warnings = quality["local"].as_array().map_or(0, Vec::len);
    let authorization = if unattended { "按不提问模式" } else { "人工确认后" };
    let summary = format!("{authorization}剪辑 {} 个选段，工程已回读，成片完整解码 {frames} 帧，{warnings} 条审片提示", edit.clips.len());
    let mut payload = json!({"run_id":id, "expected_revision":expected_revision, "execution_mode":execution_mode, "authorized_by":Actor::Human,
        "delivery":edit.delivery,"delivery_check":plan.delivery_check,"auditioned":auditioned,"frame_rate":rate,"encoding":evidence.encoding,"export_bytes":export_bytes,"quality":quality,"native_sha256":native_sha256,"movie_sha256":movie_sha256,"plan_sha256":plan_sha256,
        "parent":evidence.review.as_ref().map(|r|&r.parent),"report":plan.report,
        "planner":plan.planner, "skills":evidence.skills, "clips":edit.clips, "output":edit.output,"voice":edit.voice,"titles":edit.titles,"music":edit.music, "result":staged.verified});
    if confirmed { payload["confirmed_by"] = json!(Actor::Human); }
    let published = if evidence.draft_id.is_some() {
        state.store.record_with_replacements(manifest, plan.actor, KIND, summary, payload, &staged_files).await?;
        state.store.project(project_id).await?
    } else {
        // A brand-new project directory has nothing to back up; publish its manifest last.
        for (staged, target) in &staged_files { fs::rename(staged, target).await?; }
        state.store.publish_new(manifest, plan.actor, KIND, summary, payload).await?
    };
    state.store.set_current(project_id).await?;
    Ok(published)
}

async fn verify_build(
    state: &AppState, source_dir: &Path, work: &Path, evidence: &Evidence, edit: &Selection,
    native: &filmcraft_assembly::VerifiedCut, delivery_check: &Option<delivery::Check>,
) -> anyhow::Result<(Value, u64)> {
    let export = work.join("final.mp4");
    let export_bytes = fs::metadata(&export).await?.len();
    if let Encoding::Limit{mib} = evidence.encoding && export_bytes > u64::from(mib)*1048576 {
        return Err(RoughCutError::Input("实际 MP4 超过设定上限，已停止发布。请提高大小上限或缩短时长。").into());
    }
    let frames = native.duration_frames;
    let rate = evidence.frame_rate;
    let quality = timeout(Duration::from_secs(300),
        review::verify_render(state, source_dir, work, evidence, edit, frames)).await
        .map_err(|_| RoughCutError::Render)??;
    if native.duration_ticks != rate.ticks_for_frames(frames)? || quality["decoded_frames"] != frames
        || &delivery::preflight(evidence,edit,frames)? != delivery_check {
        return Err(RoughCutError::Delivery("实际成片与已确认的交付条件不一致").into());
    }
    if let (Some(d), Some(check)) = (&edit.delivery, delivery_check) {
        let actual = rough_cut_media::probe(&state.config,&export,false).await?;
        delivery::verify_clock(actual.ticks,frames,rate,d,check)?;
        if actual.native_rate != Some(rate) {
            return Err(RoughCutError::Delivery("MP4 画面时钟与确认的时间线不一致").into());
        }
    }
    Ok((quality, export_bytes))
}
