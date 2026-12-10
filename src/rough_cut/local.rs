//! Preview and publish small edits against a checked current cut.
use super::*;
use crate::{adapters::filmcraft_local, domain::ProjectTarget, edits::managed_file, history};

pub(super) const PENDING: &str = "pending-local-cut.json";
const FILES: [(&str, &str); 3] = [
    ("timeline.fcproj", "filmcraft"), ("preview.png", "preview_image"), ("final.mp4", "preview_video"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start { pub(super) expected_revision: u64 }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    expected_revision: u64,
    key: Option<Uuid>,
    change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Clip { index: usize, in_frame: i64, out_frame: i64 },
    Music { index: usize, gain_db: i32 },
    Title { index: usize, text: String },
    Reset,
}

#[derive(Deserialize, Serialize)]
struct Preview {
    plan_sha256: String,
    hashes: [String; 3],
    cut: filmcraft_assembly::VerifiedCut,
    quality: Value,
    bytes: u64,
}

fn preview_dir(dir: &Path, key: Uuid) -> PathBuf { dir.join(format!("preview-{key}")) }

pub async fn pending(state: &AppState, id: Uuid) -> anyhow::Result<Option<Run>> {
    review::pending_at(state, id, PENDING).await
}

pub(super) async fn published_revision(
    state: &AppState, evidence: &Evidence, project: &ProjectManifest,
) -> anyhow::Result<Option<u64>> {
    let id = evidence.run_id.to_string();
    Ok(state.store.operations(project.id).await?.into_iter().rev().find(|op|
        op.revision <= project.revision && op.kind == KIND && op.payload["run_id"] == id).map(|op| op.revision))
}

pub async fn preview(state: &AppState, id: Uuid, input: Request) -> anyhow::Result<Run> {
    let _guard = state.store.lock_writes().await?;
    let dir = root(state).join(id.to_string());
    let evidence = read_evidence(&dir, id).await?;
    check_revision(id, input.expected_revision, evidence.expected_revision)?;
    let parent = evidence.local_parent().ok_or(RoughCutError::Missing)?;
    if destination(state, &evidence).await?.is_some() { return Err(RoughCutError::AlreadyPlanned.into()); }
    let project = state.store.ready_project_at(ProjectTarget {
        project_id: parent.project_id, expected_revision: parent.revision,
    }).await?;
    review::check(state, parent).await?;
    let review = evidence.review.as_ref().ok_or(RoughCutError::Missing)?;
    let mut edit = match read_plan(&dir, id).await? {
        Some(Plan { planner: Planner::Manual { key }, edit, .. }) if Some(key) == input.key => edit,
        None if input.key.is_none() => review.original.clone(),
        _ => return Err(RoughCutError::AlreadyPlanned.into()),
    };
    let missing = || RoughCutError::Input("找不到要修改的片段");
    match input.change {
        Change::Clip { index, in_frame, out_frame } => {
            let base = review.original.clips.get(index).ok_or_else(missing)?;
            if in_frame < base.in_frame || out_frame > base.out_frame || in_frame >= out_frame {
                return Err(RoughCutError::Input("请在原镜头入点和出点内选取更短的范围").into());
            }
            if !base.pan.is_empty() && (in_frame != base.in_frame || out_frame != base.out_frame) {
                return Err(RoughCutError::Input("此镜头有运动裁窗，请在 FilmCraft 中修改切点").into());
            }
            edit.clips[index].in_frame = in_frame;
            edit.clips[index].out_frame = out_frame;
        }
        Change::Music { index, gain_db } => edit.music.get_mut(index).ok_or_else(missing)?.gain_db = gain_db,
        Change::Title { index, text } => edit.titles.get_mut(index).ok_or_else(missing)?.text = text,
        Change::Reset => edit = review.original.clone(),
    }
    let key = Uuid::new_v4();
    let mut plan = new_plan(evidence, Planner::Manual { key }, edit)?;
    plan.report = Some(review::Report { summary: "已核对局部修改和原有交付条件。".into(), findings: vec![] });
    if !review::unchanged(&plan) { render_preview(state, &project, &dir, key, &plan).await?; }
    if let Err(error) = atomic_json(&dir.join("plan.json"), &plan).await {
        let _ = fs::remove_dir_all(preview_dir(&dir, key)).await;
        return Err(error);
    }
    if let Some(old) = input.key { let _ = fs::remove_dir_all(preview_dir(&dir, old)).await; }
    Ok(review::result(plan))
}

fn native_edit(plan: &Plan) -> anyhow::Result<filmcraft_local::Edit<'_>> {
    let review = plan.evidence.review.as_ref().ok_or(RoughCutError::Missing)?;
    let cut = review.editing.as_ref().ok_or(RoughCutError::Missing)?;
    let old = &review.original;
    let new = &plan.edit;
    let rate = plan.evidence.frame_rate;
    let spec = ExportSpec { rate, frames: plan.duration_frames, width: new.output.width, height: new.output.height };
    let (mut old_at, mut new_at) = (0, 0);
    let mut shots = Vec::new();
    for (i, (before, after)) in old.clips.iter().zip(&new.clips).enumerate() {
        let head = after.in_frame - before.in_frame;
        let tail = before.out_frame - after.out_frame;
        if head != 0 || tail != 0 || old_at != new_at {
            shots.push(filmcraft_local::Shot {
                id: *cut.video_clip_ids.get(i).ok_or(RoughCutError::InvalidPlan)?,
                old_start: rate.ticks_for_frames(old_at)?, new_start: rate.ticks_for_frames(new_at)?,
                head: rate.ticks_for_frames(head)?, tail: rate.ticks_for_frames(tail)?,
            });
        }
        old_at += before.out_frame - before.in_frame;
        new_at += after.out_frame - after.in_frame;
    }
    let mut gains = Vec::new();
    for (i, (before, after)) in old.music.iter().zip(&new.music).enumerate() {
        if before != after {
            gains.push((*cut.music_ids.get(i).ok_or(RoughCutError::InvalidPlan)?, after.gain_db));
        }
    }
    let mut titles = Vec::new();
    for (i, (before, after)) in old.titles.iter().zip(&new.titles).enumerate() {
        if before != after {
            titles.push((*cut.title_ids.get(i).ok_or(RoughCutError::InvalidPlan)?, after.text.as_str()));
        }
    }
    let same_audio = old_at == new_at && gains.is_empty()
        && old.voices(&plan.evidence.sources) == new.voices(&plan.evidence.sources);
    Ok(filmcraft_local::Edit {
        original_hash: &review.parent.native_sha256, cut, spec, encoding: plan.evidence.encoding, shots, gains, titles, same_audio,
    })
}

async fn files(state: &AppState, project: &ProjectManifest) -> anyhow::Result<[PathBuf; 3]> {
    let dir = fs::canonicalize(state.store.project_dir(project.id)).await?;
    let get = async |index: usize| {
        let (name, role) = FILES[index];
        let file = project.artifact(role).ok_or(StateError::NativeConflict)?;
        let path = managed_file(&dir, &file.path).await?;
        if path.file_name().and_then(|n| n.to_str()) != Some(name) { return Err(StateError::NativeConflict.into()); }
        Ok::<_, anyhow::Error>(path)
    };
    let (native, image, movie) = tokio::try_join!(get(0), get(1), get(2))?;
    Ok([native, image, movie])
}

async fn verify_sources(
    state: &AppState, project: &ProjectManifest, native: &Path, evidence: &Evidence, frames: i64,
) -> anyhow::Result<()> {
    for (i, source) in evidence.sources.iter().enumerate() {
        let kind = if source.width == 0 { "audio" } else { "video" };
        let artifact = project.artifact(&format!("source_{kind}_{}", i + 1)).ok_or(RoughCutError::SourceChanged)?;
        if verified_hash(&artifact.path).await.ok().as_deref() != Some(&source.sha256) {
            return Err(RoughCutError::SourceChanged.into());
        }
    }
    if let Some(track) = crate::narration::track(project) {
        let raw: Value = serde_json::from_slice(&fs::read(native).await?)?;
        let active = raw["view"]["active_sequence"].as_u64().ok_or(StateError::NativeConflict)?;
        let sequence = crate::adapters::filmcraft_narration::saved_sequence(&raw, active)?;
        let items = sequence["audio_tracks"].as_array().into_iter().flatten().find(|t| t["id"] == track)
            .and_then(|t| t["items"].as_array()).ok_or(StateError::NativeConflict)?;
        let ops = state.store.operations(project.id).await?;
        for item in items {
            let id = item["item"].as_u64().ok_or(StateError::NativeConflict)?;
            let path = raw["project"]["items"][id.to_string()]["kind"]["Media"]["media"]["File"]["path"].as_str()
                .ok_or(StateError::NativeConflict)?;
            let path = fs::canonicalize(native.parent().ok_or(StateError::NativeConflict)?.join(path)).await?;
            let name = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix("旁白-"))
                .ok_or(StateError::NativeConflict)?;
            let voice = ops.iter().rev().filter(|op| op.revision <= project.revision && op.kind == crate::narration::KIND)
                .flat_map(|op| op.payload["voices"].as_array().into_iter().flatten()).find(|v| v["id"] == name)
                .ok_or(StateError::NativeConflict)?;
            let sha = voice["sha256"].as_str().ok_or(StateError::NativeConflict)?;
            if verified_hash(&path).await.ok().as_deref() != Some(sha) { return Err(RoughCutError::SourceChanged.into()); }
            if voice["end_frame"].as_i64().is_some_and(|end| end > frames) {
                return Err(RoughCutError::Input("缩短后旁白文稿会超出画面，请保留旁白区间").into());
            }
        }
    }
    Ok(())
}

async fn render_preview(state: &AppState, project: &ProjectManifest, dir: &Path, key: Uuid, plan: &Plan) -> anyhow::Result<()> {
    let [native, image, movie] = files(state, project).await?;
    let evidence = &plan.evidence;
    let parent = evidence.local_parent().ok_or(RoughCutError::Missing)?;
    verify_sources(state, project, &native, evidence, plan.duration_frames).await?;
    let work = tempfile::tempdir_in(dir)?;
    let edited = native_edit(plan)?;
    let cut = timeout(Duration::from_secs(300),
        filmcraft_local::stage(&state.config, &native, &movie, &image, work.path(), edited)).await
        .map_err(|_| RoughCutError::Render)??;
    let (quality, bytes) = verify_build(state, dir, work.path(), evidence, &plan.edit, &cut, &plan.delivery_check).await?;
    review::check(state, parent).await?;
    verify_sources(state, project, &native, evidence, plan.duration_frames).await?;
    let saved = tempfile::tempdir_in(dir)?;
    let mut hashes = [String::new(), String::new(), String::new()];
    for ((name, _), hash) in FILES.into_iter().zip(&mut hashes) {
        let path = saved.path().join(name);
        fs::rename(work.path().join(name), &path).await?;
        *hash = verified_hash(&path).await?;
    }
    let plan_sha256 = format!("{:x}", Sha256::digest(serde_json::to_vec_pretty(plan)?));
    atomic_json(&saved.path().join("receipt.json"), &Preview { plan_sha256, hashes, cut, quality, bytes }).await?;
    fs::rename(saved.path(), preview_dir(dir, key)).await?;
    Ok(())
}

async fn receipt(dir: &Path, key: Uuid) -> anyhow::Result<Preview> {
    Ok(crate::store::read_json_or_default::<Option<Preview>>(&preview_dir(dir, key).join("receipt.json"))
        .await?.ok_or(RoughCutError::Missing)?)
}

pub async fn movie(state: &AppState, id: Uuid, key: Uuid) -> anyhow::Result<PathBuf> {
    let dir = root(state).join(id.to_string());
    let saved = receipt(&dir, key).await?;
    let evidence = read_evidence(&dir, id).await?;
    let parent = evidence.local_parent().ok_or(RoughCutError::Missing)?;
    let project = state.store.project(parent.project_id).await?;
    if let Some(revision) = published_revision(state, &evidence, &project).await? {
        return Ok(history::export_at(&state.store, project.id, revision, &saved.hashes[2]).await?.ok_or(RoughCutError::SourceChanged)?);
    }
    let path = preview_dir(&dir, key).join("final.mp4");
    if verified_hash(&path).await.ok().as_deref() != Some(&saved.hashes[2]) { return Err(RoughCutError::SourceChanged.into()); }
    Ok(path)
}

pub(super) async fn commit(state: &AppState, dir: &Path, evidence: &Evidence, key: Uuid, auditioned: bool)
    -> anyhow::Result<ProjectManifest> {
    let parent = evidence.local_parent().ok_or(RoughCutError::Missing)?;
    let mut project = state.store.ready_project_at(ProjectTarget {
        project_id: parent.project_id, expected_revision: parent.revision,
    }).await?;
    let saved = receipt(dir, key).await?;
    let plan = read_plan(dir, evidence.run_id).await?.ok_or(RoughCutError::Missing)?;
    if verified_hash(&dir.join("plan.json")).await? != saved.plan_sha256 {
        return Err(RoughCutError::SourceChanged.into());
    }
    let targets = files(state, &project).await?;
    let work = tempfile::tempdir_in(state.store.project_dir(project.id))?;
    let mut replacements = Vec::new();
    let preview = preview_dir(dir, key);
    for (((name, _), hash), target) in FILES.into_iter().zip(&saved.hashes).zip(&targets) {
        let staged = work.path().join(name);
        fs::copy(preview.join(name), &staged).await?;
        if &verified_hash(&staged).await? != hash { return Err(RoughCutError::SourceChanged.into()); }
        replacements.push((staged, target.clone()));
    }
    verify_sources(state, &project, &targets[0], evidence, saved.cut.duration_frames).await?;
    review::check(state, parent).await?;
    project.duration_ticks = saved.cut.duration_ticks;
    let payload = json!({"run_id":evidence.run_id,"expected_revision":parent.revision,"parent":parent,
        "planner":plan.planner,"execution_mode":ExecutionMode::Confirm,"authorized_by":Actor::Human,"confirmed_by":Actor::Human,"auditioned":auditioned,
        "native_sha256":saved.hashes[0],"movie_sha256":saved.hashes[2],"plan_sha256":saved.plan_sha256,
        "quality":saved.quality,"result":saved.cut,"export_bytes":saved.bytes,"encoding":evidence.encoding,"frame_rate":evidence.frame_rate,
        "delivery":plan.edit.delivery,"delivery_check":plan.delivery_check,"output":plan.edit.output,
        "clips":plan.edit.clips,"music":plan.edit.music,"titles":plan.edit.titles,"voice":plan.edit.voice});
    state.store.record_with_replacements(project, Actor::Human, KIND, "已提交并验收局部修改".into(), payload, &replacements).await?;
    for (name, _) in FILES { let _ = fs::remove_file(preview.join(name)).await; }
    state.store.project(parent.project_id).await
}
