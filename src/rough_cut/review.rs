//! Review a specific verified render and its original delivery conditions.
use super::*;
use crate::{dialogue::audio, domain::{Operation, ProjectTarget}, history};
use selection::{clean,Sound};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Parent {
    pub(super) project_id: Uuid,
    pub(super) revision: u64,
    pub(super) native_sha256: String,
    pub(super) movie_sha256: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Review {
    pub parent: Parent,
    pub original: Selection,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub delivery_check:Option<delivery::Check>,
    pub frames: i64,
    pub sample_frames: Vec<i64>,
    pub focus: String,
    pub local: Vec<Finding>,
    pub dialogue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comparison: Option<Comparison>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) editing: Option<filmcraft_assembly::VerifiedCut>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_narration: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Comparison {
    Narration { revision: u64, movie_sha256: String },
    Edit { parent: Parent },
}

impl Review {
    pub(super) fn narrated(&self) -> bool {
        self.has_narration || matches!(self.comparison, Some(Comparison::Narration { .. }))
    }
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Finding {
    frame: i64,
    problem: String,
    suggestion: String,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Report {
    pub(super) summary: String,
    pub(super) findings: Vec<Finding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    report: Report,
    edit: Option<Revision>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Revision {
    Complete(Selection),
    Replace(Vec<Change>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    value: Value,
}

// JSON pointers address only existing leaves of the *declarative* proposal,
// never the project, evidence, filesystem or confirmation state.
fn revise(original: &Selection, revision: Option<Revision>) -> anyhow::Result<Selection> {
    let changes = match revision {
        None => return Ok(original.clone()),
        Some(Revision::Complete(edit)) => return Ok(edit),
        Some(Revision::Replace(changes)) => changes,
    };
    if !(1..=64).contains(&changes.len()) { return Err(invalid().into()); }
    let mut data = serde_json::to_value(original)?;
    let mut seen = std::collections::BTreeSet::new();
    for Change { path, value } in changes {
        if path.len()>64 || !seen.insert(path.clone()) || path.contains('~') {
            return Err(invalid().into());
        }
        let leaf = data.pointer_mut(&path).ok_or_else(invalid)?;
        if !(leaf.is_string() && value.is_string() || leaf.is_i64() && value.is_i64()) {
            return Err(invalid().into());
        }
        *leaf = value;
    }
    // The resulting selection goes through new_plan and its normal validation.
    serde_json::from_value(data).map_err(|_|invalid().into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    expected_revision: u64,
    #[serde(flatten)]
    answer: Answer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub(super) expected_revision: u64,
    provider: Option<String>,
    model: Option<String>,
    #[serde(default)]
    focus: String,
    #[serde(default)]
    transcribe: bool,
    #[serde(default)]
    cache_dialogue:bool,
}

impl Start {
    pub(super) fn has_provider(&self) -> bool {
        self.provider.as_ref().is_some_and(|value| !value.trim().is_empty())
    }
}

fn invalid() -> RoughCutError { RoughCutError::Input("审片需要有效报告和成片帧号。返修可提交完整方案，或按路径替换原方案中已有的文字或整数。") }

fn mix_only() -> RoughCutError {
    RoughCutError::Input("当前成片含独立旁白轨。请提交审片报告，再用「局部修改」调整配乐或打开配音窗口调整旁白。")
}

pub const HELP: &str = concat!(
    "按用户目的审查已导出的成片。素材0是成片，先看开头、切点、文字和本机标记附近的成片帧，再和原素材比较。",
    "核对主题是否清晰、选镜、节奏、裁切和文字，结合可用听写与测量指出断句、配乐遮挡的风险。",
    "不能声称听过音频或看过未提供的画面，测量和听写只能提示风险。写清无法判断的部分。",
    "提交 {report:{summary,findings:[{frame,problem,suggestion}]},edit}。frame必须是成片帧号，最多24条。",
    "无须改动或证据不足时 edit=null。优先用 edit=[{path:\"/music/1/gain_db\",value:-26}] 替换现有字段，索引从0起。增删镜头等结构变更用完整方案。用户确认后另存。"
);

pub fn schema() -> Value {
    let text = json!({"type":"string","maxLength":300});
    json!({"type":"object","additionalProperties":false,"required":["run_id","expected_revision","report","edit"],
        "properties":{"run_id":{"type":"string"},"expected_revision":{"type":"integer"},
            "report":{"type":"object","required":["summary","findings"],"additionalProperties":false,
                "properties":{"summary":{"type":"string","maxLength":600},
                    "findings":{"type":"array","maxItems":24,"items":{"type":"object","additionalProperties":false,
                        "required":["frame","problem","suggestion"],
                        "properties":{"frame":{"type":"integer","minimum":0},"problem":text,"suggestion":text}}}}},
            "edit":{"anyOf":[selection::schema(MAX_SOURCES,false),{"type":"null"},
                {"type":"array","minItems":1,"maxItems":64,"items":{"type":"object","additionalProperties":false,
                    "required":["path","value"],"properties":{"path":{"type":"string"},
                        "value":{"anyOf":[{"type":"integer"},{"type":"string"}]}}}}]}}})
}

pub(super) async fn check(state: &AppState, parent: &Parent) -> anyhow::Result<PathBuf> {
    let p = state.store.project(parent.project_id).await?;
    check_revision(p.id,parent.revision,p.revision)?;
    let native = p.artifact("filmcraft").ok_or(StateError::NativeConflict)?;
    let movie = p.artifact("preview_video").ok_or(StateError::NativeConflict)?;
    if p.status!=ProjectStatus::Ready || verified_hash(&native.path).await?!=parent.native_sha256
        || verified_hash(&movie.path).await?!=parent.movie_sha256 {
        return Err(StateError::NativeConflict.into());
    }
    Ok(movie.path.clone())
}

fn conclude(e: Evidence, planner: Planner, answer: Answer) -> anyhow::Result<Plan> {
    let r = e.review.as_ref().ok_or_else(invalid)?;
    if r.editing.is_some() { return Err(invalid().into()); }
    let report = answer.report;
    if !clean(&report.summary,600) || report.findings.len()>24
        || report.findings.iter().any(|f| !(0..r.frames).contains(&f.frame)
            || !clean(&f.problem,300) || !clean(&f.suggestion,300)) {
        return Err(invalid().into());
    }
    let mut edit = revise(&r.original,answer.edit)?;
    delivery::merge(&e,&mut edit)?;
    // A different explanation alone does not change the render.
    let reason = std::mem::replace(&mut edit.output.reason, r.original.output.reason.clone());
    if edit!=r.original { edit.output.reason = reason; }
    if edit != r.original && r.narrated() { return Err(mix_only().into()); }
    if edit!=r.original && report.findings.is_empty() { return Err(invalid().into()); }
    let mut plan = new_plan(e,planner,edit)?;
    plan.report=Some(report);
    Ok(plan)
}

pub(super) fn unchanged(plan: &Plan) -> bool {
    plan.evidence.review.as_ref().is_some_and(|r|r.original==plan.edit)
}

pub(super) fn result(plan: Plan) -> Run {
    if unchanged(&plan) {Run::Reviewed{plan}} else {Run::PendingConfirmation{plan}}
}

pub async fn submit(state: &AppState, id: Uuid, request: Submission) -> anyhow::Result<Run> {
    let _guard=state.store.lock_rough_cut_plans().await?;
    let dir=root(state).join(id.to_string());
    let e=read_evidence(&dir,id).await?;
    check_revision(id,request.expected_revision,e.expected_revision)?;
    check(state,&e.review.as_ref().ok_or_else(invalid)?.parent).await?;
    let plan=conclude(e,Planner::ExternalAgent,request.answer)?;
    if let Some(old)=read_plan(&dir,id).await? {
        if matches!(old.planner,Planner::ExternalAgent) && plan.report==old.report && plan.edit==old.edit {
            return get(state,id).await;
        }
        return Err(RoughCutError::AlreadyPlanned.into());
    }
    atomic_json(&dir.join("plan.json"),&plan).await?;
    Ok(result(plan))
}

pub async fn pending(state:&AppState,id:Uuid) -> anyhow::Result<Option<Run>> {
    pending_at(state, id, "pending-review.json").await
}

pub(super) async fn pending_at(state: &AppState, id: Uuid, name: &str) -> anyhow::Result<Option<Run>> {
    let path=state.store.project_dir(id).join(name);
    let Some((run,rev)):Option<(Uuid,u64)>=crate::store::read_json_or_default(&path).await? else {return Ok(None)};
    if state.store.project(id).await?.revision!=rev { return Ok(None); }
    match get(state,run).await? { Run::Verified{..}=>Ok(None), run=>Ok(Some(run)) }
}

pub async fn start(state:&AppState,id:Uuid,input:Start) -> anyhow::Result<Run> {
    prepare(state, id, input, None, false).await
}

pub async fn start_local(state: &AppState, id: Uuid, target: super::local::Start) -> anyhow::Result<Run> {
    let input = Start {
        expected_revision: target.expected_revision, provider: None, model: None,
        focus: String::new(), transcribe: false, cache_dialogue: false,
    };
    prepare(state, id, input, None, true).await
}

pub(super) async fn prepare(
    state: &AppState, id: Uuid, input: Start, task: Option<&mut task::Task>, editing: bool,
) -> anyhow::Result<Run> {
    if input.cache_dialogue && !input.transcribe {return Err(RoughCutError::Input("请先启用听写").into());}
    let _guard=state.store.lock_rough_cut_plans().await?;
    if input.focus.len()>4000 || input.model.is_some() && input.provider.is_none() {
        return Err(invalid().into());
    }
    let read = state.store.lock_reads().await?;
    let p=state.store.ready_project_at(ProjectTarget { project_id: id, expected_revision: input.expected_revision }).await?;
    if editing && let Some(run) = pending_at(state, id, local::PENDING).await? { return Ok(run); }
    let ops=state.store.operations(id).await?;
    let (parent, movie, op, comparison) = baseline(&p, &ops).await?;
    drop(read);
    let unsupported=||RoughCutError::Input("缺少可审查的粗剪记录。");
    let field=|k:&str|op.payload[k].as_str().ok_or_else(unsupported);
    let previous=Uuid::parse_str(field("run_id")?)?;
    let prev=root(state).join(previous.to_string());
    if verified_hash(&prev.join("plan.json")).await?!=field("plan_sha256")? {
        return Err(StateError::NativeConflict.into());
    }
    let plan=read_plan(&prev,previous).await?.ok_or_else(unsupported)?;
    let mut e=plan.evidence;
    let frames=plan.edit.validate(&e)?;
    if e.destination_id()!=id || frames!=plan.duration_frames { return Err(unsupported().into()); }
    let tmp=tempfile::Builder::new().prefix(".review-").tempdir_in(root(state))?;
    let dir=tmp.path();
    let run_id=task.as_ref().map_or_else(Uuid::new_v4, |task| task.run_id);
    e.draft_id=None;
    e.run_id=run_id;
    e.created_at=Utc::now();
    e.expected_revision=if editing { p.revision } else { BASE_REVISION };
    e.name=if editing { p.name.clone() } else { format!("{} · 返修", p.name.chars().take(115).collect::<String>()) };
    e.required=plan.edit.delivery.clone();
    for s in &mut e.sources { s.analysis_reused=s.width>0; }
    e.review=None;
    e.dialogue=None;
    // A revision is self-contained even if the parent project is later removed.
    for (index,s) in e.sources.iter().enumerate() {
        let n=index+1;
        let ext=extension(&s.name).filter(|x|*x==s.extension).ok_or(RoughCutError::InvalidPlan)?;
        let copy=source_path(dir,n,ext);
        let source = source_path(&prev,n,ext);
        if !editing || fs::hard_link(&source,&copy).await.is_err() { fs::copy(source,&copy).await?; }
        if verified_hash(&copy).await?!=s.sha256 {return Err(RoughCutError::SourceChanged.into());}
        for &f in &s.sample_frames {
            fs::copy(sample_path(&prev,n,f),sample_path(dir,n,f)).await?;
        }
    }
    let editing = editing.then(|| serde_json::from_value(op.payload["result"].clone())).transpose()?;
    let has_narration = crate::narration::track(&p).is_some();
    let scratch=tempfile::tempdir_in(dir)?;
    let render=scratch.path().join("final.mp4");
    fs::copy(&movie,&render).await?;
    if verified_hash(&render).await?!=parent.movie_sha256 {return Err(StateError::NativeConflict.into());}
    let mut review=Review{parent,delivery_check:plan.delivery_check,original:plan.edit,frames,sample_frames:vec![],focus:input.focus,
        local:Vec::new(),dialogue:None,comparison,editing,has_narration};
    // check() bound the native timeline + render to this operation, and
    // the source snapshots and plan were checked above. Reuse measured facts.
    let new_mix = matches!(review.comparison, Some(Comparison::Narration { .. }));
    review.local = match op.payload.get("quality") {
        Some(q) if q["version"]==1 && q["decoded_frames"]==frames => {
            let mut findings: Vec<Finding> = serde_json::from_value(q["local"].clone())?;
            if new_mix {
                // The verified remux kept the picture; previous mix findings
                // describe different samples.
                findings.retain(|f| f.problem == BLACK_PICTURE || f.problem.starts_with(PICTURE_GEOMETRY));
                mix_findings(&mut findings, audio::inspect_mix(&state.config, scratch.path(), e.frame_rate, frames).await?);
                findings.sort_by_key(|f| f.frame);
            }
            findings
        }
        _ => measure(state, dir, scratch.path(), &e.sources, &review.original, frames,e.frame_rate, !review.narrated()).await?,
    };
    if input.transcribe {
        transcribe_review(state, dir, scratch.path(), &e.sources, &mut review,e.frame_rate,input.cache_dialogue).await?;
    }
    if review.editing.is_none() {
        let picks=render_samples(&review,e.frame_rate);
        let images=rough_cut_media::thumbnails(&state.config,&render,&picks,dir,e.frame_rate).await?;
        for (&frame,jpg) in picks.iter().zip(images) {
            fs::write(sample_path(dir,0,frame),jpg).await?;
        }
        review.sample_frames=picks;
    }
    drop(scratch);
    check(state,&review.parent).await?;
    let pending = if review.editing.is_some() { local::PENDING } else { "pending-review.json" };
    e.review=Some(review);
    atomic_json(&dir.join("evidence.json"),&e).await?;
    let run=if let Some(provider)=input.provider {
        if let Some(task) = task { task.advance(state, task::Phase::Planning).await?; }
        let (answer,planner)=ask(state,dir,&e,&provider,input.model).await?;
        check(state,&e.review.as_ref().unwrap().parent).await?;
        let plan=conclude(e,planner,answer)?;
        atomic_json(&dir.join("plan.json"),&plan).await?;
        result(plan)
    } else {Run::AwaitingProposal{evidence:e}};
    fs::rename(dir,root(state).join(run_id.to_string())).await?;
    atomic_json(&state.store.project_dir(id).join(pending),&(run_id,p.revision)).await?;
    Ok(run)
}

async fn baseline<'a>(
    project: &ProjectManifest, ops: &'a [Operation],
) -> anyhow::Result<(Parent, PathBuf, &'a Operation, Option<Comparison>)> {
    if !ops.iter().any(|op| op.kind == KIND && op.revision <= project.revision) {
        return Err(RoughCutError::Input("缺少可审查的粗剪记录。").into());
    }
    let native = project.artifact("filmcraft").ok_or(StateError::NativeConflict)?;
    let render = project.artifact("preview_video").ok_or(StateError::NativeConflict)?;
    let (native_sha256, movie_sha256) = tokio::try_join!(verified_hash(&native.path), verified_hash(&render.path))?;
    let (mut native_hash, mut movie_hash) = (native_sha256.as_str(), movie_sha256.as_str());
    let mut comparison = None;
    // Walk backwards from the file pair actually installed, so a journaled
    // rollback can also resolve to its original verified cut.
    for op in ops.iter().rev().filter(|op| op.revision <= project.revision) {
        if op.kind == KIND && op.payload["native_sha256"] == native_hash && op.payload["movie_sha256"] == movie_hash {
            if comparison.is_none() {
                comparison = serde_json::from_value::<Option<Parent>>(op.payload["parent"].clone())?
                    .map(|parent| Comparison::Edit { parent });
            }
            let parent = Parent { project_id: project.id, revision: project.revision, native_sha256, movie_sha256 };
            return Ok((parent, render.path.clone(), op, comparison));
        }
        if op.kind == crate::narration::KIND && op.actor == Actor::Human {
            let files = &op.payload["files"];
            let native = &files["timeline.fcproj"];
            let movie = &files["final.mp4"];
            if native["after"] == native_hash && movie["after"] == movie_hash {
                native_hash = native["before"].as_str().ok_or(StateError::NativeConflict)?;
                movie_hash = movie["before"].as_str().ok_or(StateError::NativeConflict)?;
                // Each narration commit proved matching encoded video packets.
                comparison.get_or_insert_with(|| Comparison::Narration {
                    revision: op.revision - 1, movie_sha256: movie_hash.into(),
                });
            }
        }
    }
    Err(StateError::NativeConflict.into())
}

pub async fn movie(state: &AppState, id: Uuid, before: bool) -> anyhow::Result<PathBuf> {
    let evidence = read_evidence(&root(state).join(id.to_string()), id).await?;
    let review = evidence.review.ok_or(RoughCutError::Missing)?;
    let parent = review.parent;
    let (project, rev, sha) = if before {
        match review.comparison.ok_or(RoughCutError::Missing)? {
            Comparison::Edit { parent } => (parent.project_id, parent.revision, parent.movie_sha256),
            Comparison::Narration { revision, movie_sha256 } => (parent.project_id, revision, movie_sha256),
        }
    } else { (parent.project_id, parent.revision, parent.movie_sha256) };
    Ok(history::export_at(&state.store, project, rev, &sha).await?.ok_or(RoughCutError::SourceChanged)?)
}

fn render_samples(r:&Review,rate:RationalRate) -> Vec<i64> {
    let mut picks=std::collections::BTreeSet::from([0,r.frames-1,(r.frames-1).min(i64::from(rate.num)*3/(2*i64::from(rate.den)))]);
    let mut time=0;
    for c in &r.original.clips {
        picks.insert(time);
        time+=c.out_frame-c.in_frame;
    }
    let mut extras=Vec::new();
    if let Some(check)=&r.delivery_check {
        if let Some(held)=check.end_title_frames {extras.push(r.frames-held);}
        extras.extend(&check.voice_starts);
    }
    extras.extend(r.original.titles.iter().map(|t|(t.start_frame+t.end_frame)/2));
    extras.extend(r.local.iter().map(|f|f.frame));
    time=0;
    for c in &r.original.clips {
        let len=c.out_frame-c.in_frame;
        extras.extend([time+len-1,time+len/2]);
        extras.extend(c.pan.iter().map(|k|time+k.frame));
        time+=len;
    }
    for i in 1..(r.frames*i64::from(rate.den)/i64::from(rate.num)).clamp(2,12) {
        extras.push(i*r.frames/(r.frames*i64::from(rate.den)/i64::from(rate.num)).clamp(2,12));
    }
    for f in extras {
        if picks.len()>=48 {break;}
        picks.insert(f);
    }
    picks.into_iter().collect()
}

async fn ask(state:&AppState,dir:&Path,e:&Evidence,provider:&str,model:Option<String>) -> anyhow::Result<(Answer,Planner)> {
    let status=state.provider_statuses().into_iter()
        .find(|s|s.id==provider && s.configured && s.adapter_available && s.capabilities.vision
            && s.protocol!=Protocol::OpenCodeGoDecision).ok_or(RoughCutError::Capability)?;
    let model=model.or(status.default_model).ok_or(RoughCutError::Capability)?;
    let session=state.providers().session(provider,RunBudget::single_call(8192)).map_err(RoughCutError::Provider)?;
    let r=e.review.as_ref().unwrap();
    let mut msg=Message::user(format!("用户原始要求 {}{}\n本次审片重点 {}\n锁定规格 {}\n已执行方案 {}\n本机检查 {}\n{}",
        e.brief,crate::prompts::guidance(&e.skills),r.focus,json!(e.target),json!(r.original),json!(r.local),
        r.dialogue.as_deref().unwrap_or("无听写，无法判断台词是否完整")));
    msg.content.push(ContentBlock::Text{text:format!("全部帧号按 {}/{} fps",e.frame_rate.num,e.frame_rate.den)});
    attach_samples(&mut msg, dir, 0, &r.sample_frames, &[]).await?;
    for (i,s) in e.sources.iter().enumerate() {
        msg.content.push(ContentBlock::Text{text:describe_source(s,i+1)});
        attach_samples(&mut msg, dir, i+1, &s.sample_frames, &s.shots).await?;
    }
    let mut request=ModelRequest::prompt(model,"");
    let scope = if r.narrated() {
        "本版仅新增或调整了独立旁白轨，已验证画面未变。聚焦当前混音与旁白；本任务只提交报告，edit 必须为 null。"
    } else { "" };
    request.messages=vec![Message::system(format!("{} {} {scope} 只返回 JSON。",selection::INSTRUCTIONS,HELP)),msg];
    if session.capabilities().structured_output {
        let mut shape=schema();
        if r.narrated() {
            shape["properties"]["edit"] = json!({"type":"null"});
        } else {
            shape["properties"]["edit"]["anyOf"][0]=selection::schema(e.sources.len(),true);
        }
        shape["required"]=json!(["report","edit"]);
        let props=shape["properties"].as_object_mut().unwrap();
        props.remove("expected_revision");
        props.remove("run_id");
        request.response_schema=Some(shape);
    }
    let res=session.generate(request).await.map_err(RoughCutError::Provider)?;
    let answer=serde_json::from_value(response_payload(&res)?).map_err(|_|invalid())?;
    Ok((answer,Planner::Provider{provider:res.provider,model:res.model,usage:res.usage,reviewed_frames:vec![]}))
}

fn flag(out:&mut Vec<Finding>,frame:i64,problem:impl Into<String>,suggestion:&str) {
    out.push(Finding {frame,problem:problem.into(),suggestion:suggestion.into()});
}

const BLACK_PICTURE: &str = "实际成片中检测到近黑画面";
const PICTURE_GEOMETRY: &str = "按尺寸估算约 ";

fn mix_findings(out: &mut Vec<Finding>, mix: audio::MixQuality) {
    for span in mix.quiet.iter().take(8) {
        flag(out, span.start_frame, "成片音频至少半秒接近静音", "试听并确认是否需要保留");
    }
    for span in mix.near_full_scale.iter().take(8) {
        flag(out, span.start_frame, "成片解码为单声道后有接近满幅的峰值", "试听峰值处是否失真，必要时降低增益");
    }
}

// For a change confined to picture or sound, the other stream should
// decode identically. Hash pixels/samples, never MP4 container metadata.
async fn digest(state: &AppState, movie: &Path, video: bool) -> anyhow::Result<Vec<u8>> {
    let mut command = crate::adapters::process::headless(&state.config.ffmpeg);
    command.args(["-v","error","-xerror","-protocol_whitelist","file","-format_whitelist","mov","-i"]).arg(movie);
    if video {
        command.args(["-map","0:v:0","-vsync","0","-c:v","rawvideo","-threads:v","1"]);
    } else {
        command.args(["-map","0:a:0","-c:a","pcm_f32le"]);
    }
    let out = command.args(["-f","hash","-hash","sha256","pipe:1"]).output().await?;
    anyhow::ensure!(out.status.success() && out.stdout.starts_with(b"SHA256=") && out.stdout.len()>=71,
        "could not compare rendered streams");
    Ok(out.stdout)
}

pub(super) async fn verify_render(
    state: &AppState, dir: &Path, scratch: &Path, e: &Evidence, edit: &Selection, frames: i64,
) -> anyhow::Result<Value> {
    let measure_source_mix = !e.review.as_ref().is_some_and(Review::narrated);
    let local = measure(state, dir, scratch, &e.sources, edit, frames,e.frame_rate,measure_source_mix).await?;
    let mut unchanged = Vec::new();
    if let Some(r) = &e.review {
        let old = &r.original;
        let before = check(state, &r.parent).await?;
        let after = scratch.join("final.mp4");
        let same_video = old.clips == edit.clips && old.titles == edit.titles
            && old.output.width == edit.output.width && old.output.height == edit.output.height
            && old.output.framing == edit.output.framing;
        let same_audio = r.frames == frames && old.music == edit.music
            && old.voices(&e.sources) == edit.voices(&e.sources);
        for (same, video, label) in [(same_video,true,"video"), (same_audio,false,"audio")] {
            if same {
                if digest(state, &before, video).await? != digest(state, &after, video).await? {
                    return Err(RoughCutError::Drift.into());
                }
                unchanged.push(label);
            }
        }
    }
    Ok(json!({"version":1,"decoded_frames":frames,"local":local,"unchanged":unchanged}))
}

async fn measure(state: &AppState, dir: &Path, scratch: &Path, sources: &[Source], edit: &Selection, frames: i64,rate:RationalRate, source_mix:bool)
    -> anyhow::Result<Vec<Finding>> {
    let mut local = Vec::new();
    let quality=audio::inspect(&state.config,scratch,rate,frames).await?;
    for span in quality.black.iter().take(8) {
        flag(&mut local,span.start_frame,BLACK_PICTURE,"检查是否有意留黑");
    }
    mix_findings(&mut local, quality.mix);
    let mut start=0;
    for c in &edit.clips {
        let s=&sources[c.source-1];
        let a=u64::from(edit.output.width)*u64::from(s.height);
        let b=u64::from(edit.output.height)*u64::from(s.width);
        let loss=100*a.abs_diff(b)/a.max(b);
        if loss>=5 {
            let what=if c.layout.map_or(edit.output.framing,|l|l.framing)==Framing::Fit {"画布留黑"} else {"源画面被裁切"};
            flag(&mut local,start,format!("{PICTURE_GEOMETRY}{loss}% {what}"),"回看主体位置或改用其他镜头、画幅或构图");
        }
        start+=c.out_frame-c.in_frame;
    }
    let voices=edit.voices(sources);
    let mut levels=BTreeMap::new();
    if source_mix && !voices.is_empty() && !edit.music.is_empty() {
        for cue in voices.iter().chain(&edit.music) {
            if let std::collections::btree_map::Entry::Vacant(slot)=levels.entry(cue.source) {
                let s=&sources[cue.source-1];
                slot.insert(index::levels(state,dir,scratch,cue.source,s,rate).await?);
            }
        }
        masking(&mut local,&voices,&edit.music,&levels,rate);
    }
    local.sort_by_key(|f| f.frame);
    Ok(local)
}

async fn transcribe_review(state: &AppState, dir: &Path, scratch: &Path, sources: &[Source], r: &mut Review,rate:RationalRate,cache:bool)
    -> anyhow::Result<()> {
    let voices = r.original.voices(sources);
    let _guard=subtitles::lock_transcription(&state.store).await?;
    let engine=LocalWhisper::configured(&state.config).ok_or(SubtitleError::Unavailable)?;
    let key=index::asr_key(state,cache).await;
    let (speech,_) = index::speech(state,&engine,scratch,&scratch.join("final.mp4"),&r.parent.movie_sha256,key.as_deref()).await?;
    let mut text=String::from("本机听写可能有错。素材 0 为导出的混音，其他为原始对白。");
    text.push_str(&dialogue_lines(0,&speech,rate.ticks_for_frames(r.frames)?,rate)?);
    if let (Some(d), Some(check)) = (&r.original.delivery, &r.delivery_check) {
        for (i, frame) in delivery::unmatched_lines(d, check, &speech, rate)? {
            flag(&mut r.local, frame, format!("成片听写在此处未匹配第 {} 段指定原话", i+1),
                "试听句首、句尾和配乐盖声情况，核实听写是否有误");
        }
    }
    for (index,s) in sources.iter().enumerate() {
        let number=index+1;
        if !voices.iter().any(|a|a.source==number) {continue;}
        let input=source_path(dir,number,&s.extension);
        let (speech,_)=index::speech(state,&engine,scratch,&input,&s.sha256,key.as_deref()).await?;
        text.push_str(&dialogue_lines(number,&speech,rate.ticks_for_frames(s.frames)?,rate)?);
        let spans=speech.transcription.iter().map(|line| {
            let ticks=|ms:i64| ticks_for_millis(ms.clamp(0,MAX_SOURCE_SECONDS*1000));
            Ok((ticks(line.offsets.from)?,ticks(line.offsets.to)?))
        }).collect::<anyhow::Result<Vec<_>>>()?;
        boundaries(&mut r.local,&voices,number,&spans,rate)?;
    }
    r.dialogue=Some(text);
    r.local.sort_by_key(|f|f.frame);
    Ok(())
}

fn boundaries(out:&mut Vec<Finding>,voices:&[Sound],source:usize,spans:&[(i64,i64)],rate:RationalRate) -> anyhow::Result<()> {
    for c in voices.iter().filter(|a|a.source==source) {
        let connected=|a:&Sound,b:&Sound|a.source==b.source && a.end()==b.start_frame && a.out_frame==b.in_frame;
        let edges=[(c.in_frame,c.start_frame,voices.iter().any(|a|connected(a,c))),
            (c.out_frame,c.end()-1,voices.iter().any(|b|connected(c,b)))];
        for (f,frame,continuous) in edges {
            let t=rate.ticks_for_frames(f)?;
            if !continuous && spans.iter().any(|&(a,b)|a<t && t<b) {
                flag(out,frame,format!("素材 {source} 第 {f} 帧的声音切点落在听写片段内，可能断句"),
                    "对照原声试听切点，必要时让旁白独立跨过画面切点");
            }
        }
    }
    Ok(())
}

pub(super) fn rms(pcm:&[u8],frames:i64,rate:RationalRate) -> Vec<f64> {
    let pos=|i:i64| (((i as u64 * u64::from(whisper::SAMPLE_RATE)*u64::from(rate.den))/u64::from(rate.num)) as usize).min(pcm.len()/2);
    (0..frames).map(|i| {
        let a=pos(i);
        let b=pos(i+1);
        let power=pcm[2*a..2*b].chunks_exact(2)
            .map(|s|f64::from(i16::from_le_bytes([s[0],s[1]])).powi(2)).sum::<f64>();
        10.0*(power/((b-a).max(1) as f64*32768.0*32768.0)).log10()
    }).collect()
}

// Estimate overlap from isolated source levels and verified native gains.
// This is not source separation or an intelligibility score.
fn masking(out:&mut Vec<Finding>,voices:&[Sound],music:&[Sound],levels:&BTreeMap<usize,Vec<f64>>,rate:RationalRate) {
    let min=i64::from(rate.num.div_ceil(rate.den*5));
    let level=|cue:&Sound,f:i64| levels[&cue.source][(cue.in_frame+f-cue.start_frame) as usize]+f64::from(cue.gain_db);
    for m in music {
        for v in voices {
            let mut count=0;
            for f in m.start_frame.max(v.start_frame)..m.end().min(v.end()) {
                let a=level(v,f);
                if a > -48.0 && level(m,f)>a-8.0 {count+=1;} else {count=0;}
                if count>=min {
                    flag(out,f-min+1,"按素材单声道 RMS 和增益估算，配乐连续至少 200 毫秒距主声不足 8 dB 或更响",
                        "若此处有对白，试听并在重叠区间降低配乐");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn continuous_voice_across_picture_cuts_is_not_a_broken_sentence() {
        let make=|i,j|Sound{source:1,in_frame:i,out_frame:j,start_frame:i,gain_db:0};
        let mut out=vec![];
        boundaries(&mut out,&[make(0,15),make(15,30)],1,&[(0,TICKS_PER_SECOND)],RATE).unwrap();
        assert!(out.is_empty());
        boundaries(&mut out,&[make(0,15)],1,&[(0,TICKS_PER_SECOND)],RATE).unwrap();
        assert_eq!(out[0].frame,14);
    }
}
