//! Plan from sampled frames, then assemble a new native project after confirmation.

use std::{io::ErrorKind, path::{Path, PathBuf}, time::Duration};

use axum::extract::Multipart;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use cutbot_harness::providers::{
    ContentBlock, GenerationUsage, MediaData, Message, ModelRequest, Protocol, ProviderError,
    RunBudget, supports_decision_vision,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{fs, io::{AsyncReadExt, AsyncWriteExt}, time::timeout};
use uuid::Uuid;

use crate::{
    adapters::{filmcraft_assembly::{self, Assembly, Movie, Placement}, media::ExportSpec,
        rough_cut_media::{self, MAX_SECONDS, RATE, Shot}},
    app::AppState,
    domain::{Actor, Artifact, NativeProjects, ProjectManifest, ProjectStatus, StateError},
    store::atomic_json,
    time::{RationalRate, TICKS_PER_SECOND},
};

pub const MAX_UPLOAD: usize = 256 * 1024 * 1024;
pub const KIND: &str = "project.rough_cut";
const MAX_SOURCES: usize = 4;
const MAX_CLIPS: usize = 8;
const BASE_REVISION: u64 = 1;
const PRESET_ID: &str = "rough-cut";

#[derive(Debug, thiserror::Error)]
pub enum RoughCutError {
    #[error("{0}")]
    Input(&'static str),
    #[error("需要选择支持视觉输入和结构化输出的已配置模型")]
    Capability,
    #[error("模型没有返回有效的选段方案")]
    InvalidPlan,
    #[error("没有找到该剪辑方案")]
    Missing,
    #[error("请先确认剪辑方案")]
    Confirmation,
    #[error("该任务已有剪辑方案")]
    AlreadyPlanned,
    #[error("导入的素材已变化，请重新生成方案")]
    SourceChanged,
    #[error("FilmCraft 未能生成并验收粗剪成片")]
    Render,
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

#[derive(Serialize, Deserialize)]
pub struct Evidence {
    schema_version: u32,
    run_id: Uuid,
    expected_revision: u64,
    name: String,
    brief: String,
    frame_rate: RationalRate,
    sources: Vec<Source>,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
pub struct Plan {
    #[serde(flatten)]
    evidence: Evidence,
    actor: Actor,
    planner: Planner,
    duration_frames: i64,
    clips: Vec<Segment>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Planner {
    Provider { provider: String, model: String, usage: GenerationUsage },
    ExternalAgent,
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
    Verified {
        project: ProjectManifest,
    },
}

#[derive(Serialize, Deserialize)]
struct Source {
    name: String,
    extension: String,
    frames: i64,
    has_audio: bool,
    sha256: String,
    sample_frames: Vec<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shots: Vec<Shot>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Segment {
    source: usize,
    in_frame: i64,
    out_frame: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    clips: Vec<Segment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    expected_revision: u64,
    clips: Vec<Segment>,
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
        _ => None,
    }
}

pub async fn plan(state: &AppState, mut form: Multipart) -> anyhow::Result<Run> {
    state.config.filmcraft_cli()?;
    let _guard = state.store.lock_rough_cut_plans().await?;
    let root = root(state);
    fs::create_dir_all(&root).await?;
    let work = tempfile::Builder::new().prefix(".upload-").tempdir_in(&root)?;
    let mut name = None;
    let mut brief = None;
    let mut provider = None;
    let mut model = None;
    let mut sources = Vec::new();
    let mut uploaded = 0;
    while let Some(mut field) = form.next_field().await
        .map_err(|_| RoughCutError::Input("无法读取上传表单，文件总大小上限为 256 MiB"))?
    {
        let (slot, limit) = match field.name() {
            Some("name") => (&mut name, 120),
            Some("brief") => (&mut brief, 4_000),
            Some("provider") => (&mut provider, 64),
            Some("model") => (&mut model, 200),
            Some("clips") => {
                if sources.len() == MAX_SOURCES {
                    return Err(RoughCutError::Input("一次最多上传 4 个视频").into());
                }
                let name = field.file_name()
                    .filter(|name| !name.chars().any(char::is_control) && name.len() <= 512)
                    .ok_or(RoughCutError::Input("需要有效的视频文件名"))?.to_owned();
                let ext = extension(&name).ok_or(RoughCutError::Input("请选择 MP4 或 MOV 视频"))?;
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
                let info = rough_cut_media::probe(&state.config, &path, false).await
                    .map_err(|_| RoughCutError::Input("无法读取视频，请使用时长不超过 90 秒的 MP4 或 MOV"))?;
                sources.push(Source {
                    name, extension: ext.into(), sha256: format!("{:x}", hash.finalize()),
                    frames: info.frames, has_audio: info.has_audio,
                    sample_frames: Vec::new(), shots: Vec::new(),
                });
                continue;
            }
            _ => return Err(RoughCutError::Input("未知的粗剪表单字段").into()),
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
    let name = name.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
        .ok_or(RoughCutError::Input("请输入工程名称"))?;
    let brief = brief.filter(|s| !s.is_empty()).ok_or(RoughCutError::Input("请输入剪辑要求"))?;
    if sources.is_empty() {
        return Err(RoughCutError::Input("至少上传一个视频").into());
    }
    for (index, source) in sources.iter_mut().enumerate() {
        let number = index + 1;
        let path = source_path(work.path(), number, &source.extension);
        source.shots = rough_cut_media::detect_shots(&state.config, &path, source.frames)
            .await.unwrap_or_default();
        source.sample_frames = rough_cut_media::sample_frames(source.frames, &source.shots);
        let images = rough_cut_media::thumbnails(&state.config, &path, &source.sample_frames, work.path()).await
            .map_err(|_| RoughCutError::Input("无法从其中一个视频抽取样帧"))?;
        for (&frame, jpeg) in source.sample_frames.iter().zip(images) {
            fs::write(sample_path(work.path(), number, frame), jpeg).await?;
        }
    }
    let evidence = Evidence {
        schema_version: 1, run_id: Uuid::new_v4(), expected_revision: BASE_REVISION, name,
        brief, frame_rate: RATE, sources, created_at: Utc::now(),
    };
    let id = evidence.run_id;
    atomic_json(&work.path().join("evidence.json"), &evidence).await?;
    let run = match provider.filter(|provider| !provider.is_empty()) {
        Some(provider) => {
            let plan = model_plan(state, work.path(), evidence, provider, model).await?;
            atomic_json(&work.path().join("plan.json"), &plan).await?;
            Run::PendingConfirmation { plan }
        }
        None if model.is_none_or(|model| model.is_empty()) => Run::AwaitingProposal { evidence },
        None => return Err(RoughCutError::Capability.into()),
    };
    fs::rename(work.path(), root.join(id.to_string())).await?;
    Ok(run)
}

async fn model_plan(state: &AppState, directory: &Path, evidence: Evidence, provider: String, model: Option<String>) -> anyhow::Result<Plan> {
    let status = state.provider_statuses().into_iter()
        .find(|status| status.id == provider && status.configured && status.adapter_available)
        .ok_or(RoughCutError::Capability)?;
    let session = state.providers.session(&provider, RunBudget::single_call(1_024))
        .map_err(RoughCutError::Provider)?;
    let capabilities = session.capabilities();
    let decision = status.protocol == Protocol::OpenCodeGoDecision;
    let model = model.filter(|model| !model.is_empty()).or(status.default_model)
        .ok_or(RoughCutError::Input("请输入支持视觉和结构化输出的模型 ID"))?;
    let can_plan = if decision { supports_decision_vision(&model) } else { capabilities.structured_output };
    if !capabilities.vision || !can_plan {
        return Err(RoughCutError::Capability.into());
    }
    let mut message = Message::user(format!("用户的剪辑要求\n{}", evidence.brief));
    let mut image_index = 0;
    for (index, source) in evidence.sources.iter().enumerate() {
        let number = index + 1;
        message.content.push(ContentBlock::Text {
            text: format!("素材 {number} 有 {} 帧，可用区间 [0, {})", source.frames, source.frames),
        });
        for &frame in &source.sample_frames {
            image_index += 1;
            let jpeg = fs::read(sample_path(directory, number, frame)).await?;
            let mut text = format!("第 {image_index} 张图为素材 {number} 的第 {frame} 帧");
            if let Some(shot) = source.shots.iter().find(|shot| (shot.in_frame..shot.out_frame).contains(&frame)) {
                text.push_str(&format!("，所在镜头估计为第 {} 帧起至第 {} 帧前", shot.in_frame, shot.out_frame));
            }
            message.content.push(ContentBlock::Text { text });
            message.content.push(ContentBlock::ImageBase64(MediaData {
                media_type: "image/jpeg".into(), data: STANDARD.encode(jpeg),
            }));
        }
    }
    let mut request = ModelRequest::prompt(model, "");
    let candidates = if decision {
        let candidates = decision_candidates(&evidence.sources);
        let criteria: serde_json::Map<_, _> = candidates.iter().enumerate().map(|(index, clips)| {
            let sequence = clips.iter().map(|clip| {
                format!("素材 {} 的第 {} 帧起至第 {} 帧前", clip.source, clip.in_frame, clip.out_frame)
            }).collect::<Vec<_>>().join("，接着播放");
            (format!("cut_{index}"), json!(sequence))
        }).collect();
        request.messages = vec![message];
        request.extra.insert("decision_choice".into(), json!({
            "instructions":"结合用户的剪辑要求与每张样帧的编号，选择最合适的完整剪辑方案。每个方案列出按顺序播放的片段。",
            "criteria":criteria
        }));
        Some(candidates)
    } else {
        request.messages = vec![
            Message::system(concat!(
                "根据用户要求和按顺序编号的样帧，选择素材区间并安排播放顺序。输出 JSON 对象 clips。",
                "每条有整数 source（从 1 开始的素材编号）、in_frame（含）和 out_frame（不含）。",
                "帧编号从 0 开始，使用统一的 30 fps 坐标。输出顺序就是剪辑顺序，片段直接衔接。",
                "只选已列出的素材并保持区间有效。尽量去掉与要求无关的素材，禁止输出命令、路径或额外字段。",
            )),
            message,
        ];
        request.response_schema = Some(selection_schema(evidence.sources.len()));
        None
    };
    if status.protocol == Protocol::Ollama {
        request.reasoning = Some(Default::default());
    }
    let response = session.generate(request).await.map_err(RoughCutError::Provider)?;
    if !response.tool_calls.is_empty() {
        return Err(RoughCutError::InvalidPlan.into());
    }
    let payload = response.structured_payload().map_err(|_| RoughCutError::InvalidPlan)?;
    let clips = if let Some(candidates) = candidates {
        let index = payload["choice"].as_str().and_then(|choice| choice.strip_prefix("cut_"))
            .and_then(|index| index.parse::<usize>().ok()).ok_or(RoughCutError::InvalidPlan)?;
        candidates.into_iter().nth(index).ok_or(RoughCutError::InvalidPlan)?
    } else {
        serde_json::from_value::<Selection>(payload).map_err(|_| RoughCutError::InvalidPlan)?.clips
    };
    let planner = Planner::Provider {
        provider: response.provider, model: response.model, usage: response.usage,
    };
    new_plan(evidence, planner, clips)
}

fn decision_candidates(sources: &[Source]) -> Vec<Vec<Segment>> {
    let centered = |index: usize| {
        let frames = sources[index].frames;
        let start = frames / 4;
        Segment { source: index + 1, in_frame: start, out_frame: frames - start }
    };
    let mut candidates: Vec<_> = (0..sources.len()).map(|index| vec![centered(index)]).collect();
    if sources.len() == 1 {
        let frames = sources[0].frames;
        candidates.push(vec![Segment { source: 1, in_frame: 0, out_frame: frames }]);
        if frames >= 4 {
            candidates.push(vec![Segment { source: 1, in_frame: 0, out_frame: frames / 2 }]);
            candidates.push(vec![Segment { source: 1, in_frame: frames / 2, out_frame: frames }]);
        }
        return candidates;
    }
    for left in 0..sources.len() {
        for right in 0..sources.len() {
            if left != right {
                let pair = vec![centered(left), centered(right)];
                if validate_clips(&pair, sources).is_ok() {
                    candidates.push(pair);
                }
            }
        }
    }
    if sources.len() >= 3 {
        let mut all: Vec<_> = (0..sources.len()).map(centered).collect();
        if validate_clips(&all, sources).is_ok() {
            candidates.push(all.clone());
            all.reverse();
            candidates.push(all);
        }
    }
    candidates
}

fn new_plan(evidence: Evidence, planner: Planner, clips: Vec<Segment>) -> anyhow::Result<Plan> {
    let duration_frames = validate_clips(&clips, &evidence.sources)?;
    Ok(Plan { evidence, actor: Actor::Ai, planner, duration_frames, clips })
}

fn selection_schema(sources: usize) -> Value {
    json!({
        "type": "object", "additionalProperties": false, "required": ["clips"],
        "properties": { "clips": {
            "type": "array", "minItems": 1, "maxItems": MAX_CLIPS,
            "items": {
                "type": "object", "additionalProperties": false,
                "required": ["source", "in_frame", "out_frame"],
                "properties": {
                    "source": {"type": "integer", "minimum": 1, "maximum": sources},
                    "in_frame": {"type": "integer", "minimum": 0},
                    "out_frame": {"type": "integer", "minimum": 1}
                }
            }
        }}
    })
}

fn validate_clips(clips: &[Segment], sources: &[Source]) -> anyhow::Result<i64> {
    if !(1..=MAX_CLIPS).contains(&clips.len()) || !(1..=MAX_SOURCES).contains(&sources.len()) {
        return Err(RoughCutError::InvalidPlan.into());
    }
    let max_frames = RATE.frames_for_ticks(MAX_SECONDS * TICKS_PER_SECOND)?;
    let mut total = 0;
    for clip in clips {
        let source = sources.get(clip.source.checked_sub(1).ok_or(RoughCutError::InvalidPlan)?)
            .ok_or(RoughCutError::InvalidPlan)?;
        if clip.in_frame < 0 || clip.in_frame >= clip.out_frame || clip.out_frame > source.frames
            || clip.out_frame > max_frames
        {
            return Err(RoughCutError::InvalidPlan.into());
        }
        total += clip.out_frame - clip.in_frame;
    }
    if total > max_frames {
        return Err(RoughCutError::InvalidPlan.into());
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
    if evidence.run_id != id || evidence.schema_version != 1
        || evidence.expected_revision != BASE_REVISION || evidence.frame_rate != RATE {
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
    let plan: Plan = serde_json::from_slice(&bytes)?;
    check_evidence(&plan.evidence, id)?;
    if plan.actor != Actor::Ai {
        return Err(RoughCutError::InvalidPlan.into());
    }
    Ok(Some(plan))
}

pub async fn get(state: &AppState, id: Uuid) -> anyhow::Result<Run> {
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    let Some(plan) = read_plan(&directory, id).await? else {
        return Ok(Run::AwaitingProposal { evidence });
    };
    match state.store.project(id).await {
        Ok(project) if project.preset_id == PRESET_ID => Ok(Run::Verified { project }),
        Ok(_) => Err(StateError::NativeConflict.into()),
        Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::ProjectNotFound(_))) =>
            Ok(Run::PendingConfirmation { plan }),
        Err(error) => Err(error),
    }
}

pub async fn submit(state: &AppState, id: Uuid, proposal: Proposal) -> anyhow::Result<Run> {
    let _guard = state.store.lock_rough_cut_plans().await?;
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    check_revision(id, proposal.expected_revision, evidence.expected_revision)?;
    if let Some(plan) = read_plan(&directory, id).await? {
        if matches!(plan.planner, Planner::ExternalAgent) && plan.clips == proposal.clips {
            return get(state, id).await;
        }
        return Err(RoughCutError::AlreadyPlanned.into());
    }
    let plan = new_plan(evidence, Planner::ExternalAgent, proposal.clips)?;
    atomic_json(&directory.join("plan.json"), &plan).await?;
    Ok(Run::PendingConfirmation { plan })
}

pub async fn sample(state: &AppState, id: Uuid, source: usize, frame: i64) -> anyhow::Result<Vec<u8>> {
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    let found = source.checked_sub(1).and_then(|index| evidence.sources.get(index))
        .is_some_and(|source| source.sample_frames.contains(&frame));
    if !found {
        return Err(RoughCutError::Missing.into());
    }
    Ok(fs::read(sample_path(&directory, source, frame)).await?)
}

pub async fn inspect_frame(state: &AppState, id: Uuid, source: usize, frame: i64) -> anyhow::Result<Vec<u8>> {
    let directory = root(state).join(id.to_string());
    let evidence = read_evidence(&directory, id).await?;
    let item = source.checked_sub(1).and_then(|index| evidence.sources.get(index))
        .filter(|item| (0..item.frames).contains(&frame)).ok_or(RoughCutError::Missing)?;
    if item.sample_frames.contains(&frame) {
        return Ok(fs::read(sample_path(&directory, source, frame)).await?);
    }
    let _guard = state.store.lock_rough_cut_plans().await?;
    let ext = extension(&item.name).filter(|ext| *ext == item.extension)
        .ok_or(RoughCutError::InvalidPlan)?;
    let path = source_path(&directory, source, ext);
    if verified_hash(&path).await.ok().as_deref() != Some(item.sha256.as_str()) {
        return Err(RoughCutError::SourceChanged.into());
    }
    let mut images = rough_cut_media::thumbnails(&state.config, &path, &[frame], &directory).await
        .map_err(|_| RoughCutError::Input("无法读取指定帧"))?;
    images.pop().ok_or_else(|| RoughCutError::Input("无法读取指定帧").into())
}

fn check_revision(id: Uuid, expected: u64, current: u64) -> anyhow::Result<()> {
    if expected != current {
        return Err(StateError::RevisionConflict { project_id: id, expected, current }.into());
    }
    Ok(())
}

pub async fn apply(state: &AppState, id: Uuid, expected_revision: u64, confirmed: bool) -> anyhow::Result<ProjectManifest> {
    if !confirmed {
        return Err(RoughCutError::Confirmation.into());
    }
    let _guard = state.store.lock_writes().await?;
    let plan = read_plan(&root(state).join(id.to_string()), id).await?.ok_or(RoughCutError::Missing)?;
    let evidence = plan.evidence;
    check_revision(id, expected_revision, evidence.expected_revision)?;
    match state.store.project(id).await {
        Ok(project) if project.status == ProjectStatus::Ready && project.preset_id == PRESET_ID => return Ok(project),
        Ok(_) => return Err(StateError::NativeConflict.into()),
        Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::ProjectNotFound(_))) => (),
        Err(error) => return Err(error),
    }
    let frames = validate_clips(&plan.clips, &evidence.sources)?;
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
        movies.push(Movie { path, has_audio: source.has_audio });
    }

    let mut position = 0;
    let mut clips = Vec::new();
    for clip in &plan.clips {
        let length = clip.out_frame - clip.in_frame;
        clips.push(Placement {
            source: clip.source - 1, start: RATE.ticks_for_frames(position)?,
            source_in: RATE.ticks_for_frames(clip.in_frame)?, duration: RATE.ticks_for_frames(length)?,
        });
        position += length;
    }
    let spec = ExportSpec { width: 960, height: 540, rate: RATE, frames };
    let directory = state.store.project_dir(id);
    fs::create_dir_all(&directory).await?;
    let directory = fs::canonicalize(directory).await?;
    let work = tempfile::Builder::new().prefix(".rough-cut-").tempdir_in(&directory)?;
    let assembly = Assembly { name: &evidence.name, sources: &movies, clips: &clips, music: None, spec };
    let staged = timeout(Duration::from_secs(300),
        filmcraft_assembly::stage(&state.config, &directory, work.path(), assembly)).await
        .map_err(|_| RoughCutError::Render)?.map_err(|error| error.context(RoughCutError::Render))?;
    let native_path = directory.join("timeline.fcproj");
    let preview_path = directory.join("preview.png");
    let export_path = directory.join("final.mp4");
    fs::rename(&staged.native, &native_path).await?;
    fs::rename(&staged.preview, &preview_path).await?;
    fs::rename(&staged.export, &export_path).await?;

    let artifact = |role: &str, path| Artifact {
        role: role.into(), provider: "filmcraft".into(), path, metadata: Default::default(),
    };
    let mut artifacts = vec![artifact("preview_image", preview_path), artifact("preview_video", export_path)];
    artifacts.extend(movies.into_iter().enumerate().map(|(index, movie)| Artifact {
        role: format!("source_video_{}", index + 1), provider: "upload".into(), path: movie.path,
        metadata: [("name".into(), evidence.sources[index].name.clone())].into_iter().collect(),
    }));
    let manifest = ProjectManifest {
        format: "cutbot.project".into(), schema_version: 1, id, revision: BASE_REVISION,
        status: ProjectStatus::Ready, error: None, name: evidence.name, brief: evidence.brief,
        preset_id: PRESET_ID.into(), ticks_per_second: TICKS_PER_SECOND, duration_ticks: staged.verified.duration_ticks,
        native: NativeProjects { filmcraft: Some(artifact("filmcraft", native_path)), effectcraft: None },
        artifacts, created_at: evidence.created_at, updated_at: Utc::now(),
    };
    let published = state.store.publish_new(
        manifest, Actor::Ai, KIND, format!("人工确认后剪辑 {} 个选段，原生工程和 MP4 已验收", plan.clips.len()),
        json!({"run_id":id, "expected_revision":expected_revision, "confirmed_by":Actor::Human,
            "planner":plan.planner, "clips":plan.clips,
            "result":staged.verified}),
    ).await?;
    state.store.set_current(id).await?;
    Ok(published)
}

async fn verified_hash(path: &Path) -> std::io::Result<String> {
    if !fs::symlink_metadata(path).await?.is_file() {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "material is not a regular file"));
    }
    let mut file = fs::File::open(path).await?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let size = file.read(&mut buffer).await?;
        if size == 0 { break; }
        hash.update(&buffer[..size]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
