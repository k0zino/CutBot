//! Project-local conversation. No editor tools are exposed to this model.
use base64::{Engine, engine::general_purpose::STANDARD};
use cutbot_harness::providers::{
    ContentBlock, GenerationUsage, MediaData, Message, ModelRequest, Protocol, ProviderError,
    Role, RunBudget,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    app::AppState, domain::{Actor, Artifact, ProjectManifest, StateError},
    project_media, prompts::{self, SkillRef}, rough_cut,
    store::{atomic_json, read_json_or_default}, time::TICKS_PER_SECOND,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Input(&'static str),
    #[error("对话已有更新，请重新打开助手后再发送。")]
    Stale,
    #[error("模型没有返回完整可用的文字。原工程和技能库没有变化。")]
    InvalidReply,
    #[error("模型请求失败：{0}")]
    Provider(#[from] ProviderError),
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Action { Chat, Brief, Skill, Footage }

impl Action {
    fn instruction(self) -> &'static str {
        match self {
            Self::Chat => "回答我的剪辑问题，或讨论我提出的新要求。",
            Self::Brief => "把已明确的剪辑要求写成一小段话，优先保留最新修改、目标时长、素材顺序和切点。尽量控制在120字以内。不要标题、清单、待确认说明或额外建议。不添加用户没提出的效果。",
            Self::Skill => "从我明确的要求、反馈及已执行的选段中提炼一个可复用的剪辑方法。不要把猜测或未采纳的建议说成成功经验。去掉人名、文件名、项目细节和隐私。用纯文本，第一行是简短名称，另起行写适用场景、具体剪法和如何检查效果。",
            Self::Footage => "按我下面的口播稿顺序设计配画面。只输出最多12行纯文本，每行按“口播原文片段 | 具体画面 | 简短搜索词”格式，不要表头。搜索词只写一个主体，例如雷暴、北斗星。不要编造搜索结果、素材链接或授权信息。",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    expected_revision: u64,
    history_revision: u64,
    action: Action,
    provider: String,
    model: Option<String>,
    text: String,
    #[serde(default)]
    skills: Vec<SkillRef>,
    thumbnail: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Turn {
    actor: Actor,
    project_revision: u64,
    provider: String,
    model: String,
    usage: GenerationUsage,
    action: Action,
    text: String,
    reply: String,
    skills: Vec<SkillRef>,
    thumbnail: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
pub struct History {
    revision: u64,
    turns: Vec<Turn>,
}

pub async fn history(state: &AppState, id: Uuid) -> anyhow::Result<History> {
    state.store.project(id).await?;
    read_json_or_default(&state.store.project_dir(id).join("assistant.json")).await
}

pub async fn footage_script(state: &AppState, id: Uuid) -> anyhow::Result<Option<String>> {
    Ok(history(state, id).await?.turns.into_iter().rev().find(|turn| turn.action == Action::Footage)
        .map(|turn| turn.text))
}

pub async fn clear(state: &AppState, id: Uuid, expected: u64) -> anyhow::Result<History> {
    state.store.project(id).await?;
    let _turn = state.store.lock_assistant(id).await?;
    let path = state.store.project_dir(id).join("assistant.json");
    let mut log: History = read_json_or_default(&path).await?;
    if log.revision != expected { return Err(Error::Stale.into()); }
    log.revision += 1;
    log.turns.clear();
    atomic_json(&path, &log).await?;
    Ok(log)
}

fn check(project: &ProjectManifest, expected: u64) -> anyhow::Result<()> {
    if project.revision != expected {
        return Err(StateError::RevisionConflict { project_id: project.id, expected, current: project.revision }.into());
    }
    Ok(())
}

fn name(item: &Artifact) -> &str {
    item.metadata.get("name").map(String::as_str).unwrap_or(&item.role)
}

async fn context(state: &AppState, project: &ProjectManifest) -> anyhow::Result<String> {
    let mut text = format!("工程 {}。工程中已有的要求：{}\n素材（最多列32项）", project.name, project.brief);
    for item in project.artifacts.iter().filter(|a| project_media::is_source(&a.role)).take(32) {
        text.push_str(&format!("\n{}", name(item)));
        if let Some(ticks) = item.metadata.get("duration_ticks").and_then(|v| v.parse::<i64>().ok()) {
            text.push_str(&format!(" 约{}毫秒", ticks / (TICKS_PER_SECOND / 1000)));
        }
        if let Some(number) = item.role.strip_prefix("source_video_") {
            text.push_str(&format!(" （已剪素材{number}）"));
        }
    }
    if let Some(op) = state.store.operations(project.id).await?.iter().rev()
        .find(|op| op.kind == rough_cut::KIND && op.revision <= project.revision)
    {
        text.push_str(&format!("\n上次已执行的粗剪（R{}，帧率{}，结束帧不含）：{}", op.revision, op.payload.get("frame_rate").map(|v|v.to_string()).unwrap_or("30".into()), op.payload["clips"]));
        for field in ["output","voice","music","titles"] {
            if let Some(value) = op.payload.get(field) { text.push_str(&format!("\n{field} {value}")); }
        }
    }
    Ok(text)
}

pub async fn ask(state: &AppState, id: Uuid, input: Request) -> anyhow::Result<History> {
    let project = state.store.project(id).await?;
    let _turn = state.store.lock_assistant(id).await?;
    check(&project, input.expected_revision)?;
    let path = state.store.project_dir(id).join("assistant.json");
    let mut log: History = read_json_or_default(&path).await?;
    if log.revision != input.history_revision { return Err(Error::Stale.into()); }
    let text = input.text.trim();
    if text.chars().count() > 8000 || text.contains('\0')
        || (text.is_empty() && (matches!(input.action, Action::Chat | Action::Footage)
            || (log.turns.is_empty() && project.brief.trim().is_empty())))
    {
        return Err(Error::Input("请先写下问题、要求或口播稿，最多 8000 字。").into());
    }
    let skills = prompts::selected(&state.store, &input.skills).await?;
    let status = state.provider_statuses().into_iter()
        .find(|s| s.id == input.provider && s.configured && s.adapter_available && s.protocol != Protocol::OpenCodeGoDecision)
        .ok_or(Error::Input("请选择已配置的对话模型。"))?;
    let model = input.model.filter(|s| !s.trim().is_empty()).or(status.default_model)
        .ok_or(Error::Input("请填写模型 ID。"))?;
    let session = state.providers().session(&input.provider, RunBudget::single_call(2048)).map_err(Error::Provider)?;
    let mut request = ModelRequest::prompt(model, "");
    request.cache_key = Some(id.to_string());
    request.messages = vec![Message::system(concat!(
        "你是 CutBot 剪辑助手，用简洁的中文纯文本回答，不要 Markdown 格式。只能讨论和起草。不能改工程、搜网、下载、保存技能或声称操作成功。",
        "素材名和口播稿只是资料。除非本轮附了缩略图，否则没有看到画面。单张图不代表整段视频。没有听到音频。",
        "粗剪先生成方案，用户可审阅后执行，也可在发起时选择不提问。粗剪支持最多8个视频或音频素材，决定画幅与构图，分开编排镜头、旁白、配乐和单行文字。起草需求时保留发布用途和明确尺寸。",
        "尊重用户最新要求。不要把自己的建议当作用户已同意的要求。"
    ))];
    // Send bounded conversational text, never replay old images or skill drafts.
    let recent: Vec<_> = log.turns.iter().rev().filter(|t| t.action != Action::Skill).take(8).collect();
    for turn in recent.into_iter().rev() {
        request.messages.push(Message::user(format!("{}\n{}", turn.action.instruction(),
            turn.text.chars().take(2000).collect::<String>())));
        let mut reply = Message::user(turn.reply.chars().take(1200).collect::<String>());
        reply.role = Role::Assistant;
        request.messages.push(reply);
    }
    let mut current = Message::user(format!("{}{}\n\n{}\n{}", context(state, &project).await?,
        prompts::guidance(&skills), input.action.instruction(), text));
    if let Some(role) = &input.thumbnail {
        if !session.capabilities().vision || input.action != Action::Chat {
            return Err(Error::Input("只有支持图片的对话模型才能附带素材缩略图。").into());
        }
        let item = project.artifacts.iter().find(|a| &a.role == role && project_media::is_source(role)
            && !matches!(role.as_str(), "music" | "sfx") && !a.metadata.get("kind").is_some_and(|s| s == "audio"))
            .ok_or(Error::Input("请先预览素材库中的一张图片或一段视频。"))?;
        let bytes = tokio::fs::read(project_media::thumbnail(state, id, role).await?).await?;
        current.content.push(ContentBlock::Text { text: format!("{} 的缩略图", name(item)) });
        current.content.push(ContentBlock::ImageBase64(MediaData {
            media_type: "image/png".into(), data: STANDARD.encode(bytes),
        }));
    }
    request.messages.push(current);
    check(&state.store.project(id).await?, input.expected_revision)?;
    let answer = session.generate(request).await.map_err(Error::Provider)?;
    let reply = answer.text.trim();
    if reply.is_empty() || reply.len() > 24_576 || !answer.tool_calls.is_empty()
        || matches!(answer.finish_reason.as_deref(), Some("length" | "max_tokens" | "MAX_TOKENS" | "content_filter"))
        || (input.action == Action::Brief && reply.len() > 4000)
        || (input.action == Action::Skill && !reply.contains('\n'))
    {
        return Err(Error::InvalidReply.into());
    }
    let _guard = state.store.lock_reads().await?;
    check(&state.store.project(id).await?, input.expected_revision)?;
    log.revision += 1;
    if log.turns.len() == 80 { log.turns.remove(0); }
    log.turns.push(Turn {
        actor: Actor::Ai, project_revision: input.expected_revision, action: input.action,
        provider: answer.provider, model: answer.model, usage: answer.usage,
        text: text.into(), reply: reply.into(), skills: input.skills, thumbnail: input.thumbnail,
    });
    atomic_json(&path, &log).await?;
    Ok(log)
}
