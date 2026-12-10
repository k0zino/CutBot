//! Deterministic first timeline for a blank project. No provider or AI actor.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::fs;

use crate::{
    adapters::{filmcraft_assembly::{self, Assembly, Movie, Placement}, media::ExportSpec, rough_cut_media, process},
    app::AppState, domain::{Actor, Artifact, ProjectStatus, ProjectTarget, StateError}, store::verified_hash,
    time::RationalRate,
};
use super::{FILES, invalid};

pub async fn create(state: &AppState, target: ProjectTarget, role: String) -> Result<Value> {
    let _guard = state.store.lock_writes().await?;
    let mut p = state.store.project(target.project_id).await?;
    if p.revision != target.expected_revision {
        return Err(StateError::RevisionConflict{project_id:p.id,expected:target.expected_revision,current:p.revision}.into());
    }
    if !p.is_blank() { return Err(invalid("只有空白草稿能创建口播时间线")); }
    let dir = fs::canonicalize(state.store.project_dir(p.id)).await?;
    let item = p.artifact(&role).filter(|a| a.role.starts_with("asset_") && a.metadata.get("kind").is_some_and(|k| k=="video"))
        .ok_or_else(|| invalid("请从本工程选一条口播视频"))?;
    let path = &item.path;
    let checksum = role.strip_prefix("asset_").context("素材 ID 无效")?;
    let config = &state.config;
    ensure!(verified_hash(path).await? == checksum, "原素材已变化");
    let probe = rough_cut_media::probe(config, path, false).await.context("需要不超过 90 秒的 MP4 或 MOV 视频")?;
    if !probe.has_audio { return Err(invalid("口播视频需要原声音轨")); }
    let data = process::run_json(&config.ffprobe,&[
        "-v".into(),"error".into(), "-protocol_whitelist".into(),"file".into(), "-format_whitelist".into(),"mov".into(),
        "-select_streams".into(),"v:0".into(), "-show_entries".into(),
        "stream=width,height,time_base,duration_ts,avg_frame_rate,r_frame_rate,nb_frames,sample_aspect_ratio:stream_side_data=rotation".into(),
        "-of".into(),"json".into(),"-i".into(),path.to_string_lossy().to_string(),
    ]).await.context("无法读取原素材帧率")?;
    let v = &data["streams"][0];
    let unsupported = || invalid("请使用 1080p 以内、固定帧率、无旋转元数据的视频。其他素材可先用 AI 粗剪");
    let size = |field:&str| v[field].as_u64().filter(|n| (2..=1920).contains(n) && n % 2 == 0).map(|n| n as u32).ok_or_else(unsupported);
    let (width,height) = (size("width")?,size("height")?);
    if width.min(height) > 1080 || v["avg_frame_rate"] != v["r_frame_rate"]
        || v["sample_aspect_ratio"].as_str().is_some_and(|s| s != "1:1")
        || v["side_data_list"].as_array().into_iter().flatten().any(|s| s["rotation"].as_i64().is_some_and(|n| n != 0)) {
        return Err(unsupported());
    }
    let (num,den) = v["avg_frame_rate"].as_str().and_then(|s| s.split_once('/')).ok_or_else(unsupported)?;
    let rate = RationalRate{num:num.parse()?,den:den.parse()?};
    let duration = rough_cut_media::duration_ticks(v).ok_or_else(unsupported)?;
    let frames = rate.frames_for_ticks(duration).map_err(|_| unsupported())?;
    if duration>90*crate::time::TICKS_PER_SECOND || !(2..=5400).contains(&frames) || v["nb_frames"].as_str().and_then(|v| v.parse().ok()) != Some(frames)
        || rate.ticks_for_frames(1).is_err() { return Err(unsupported()); }
    let spec = ExportSpec{width,height,rate,frames};
    let tmp = tempfile::tempdir_in(&dir)?;
    let movies = [Movie{path:path.clone(),has_audio:true,width,height}];
    let clips = [Placement{source:0,start:0,source_in:0,duration}];
    let assembly = Assembly{pans:&[],encoding:Default::default(),name:&p.name,sources:&movies,clips:&clips,voice:None,music:&[],titles:&[],layouts:&[filmcraft_assembly::Layout::centered(filmcraft_assembly::Framing::Fit)],spec};
    let cut = tokio::time::timeout(std::time::Duration::from_secs(300),filmcraft_assembly::stage(config,&dir,tmp.path(),assembly))
        .await.context("创建口播时间线超时")?.context("FilmCraft 未能按原始画幅、帧率和长度建立工程")?;
    super::engine::snapshot(config,&cut.native).await?;
    ensure!(verified_hash(path).await? == checksum, "原素材已变化");
    let mut files = Vec::new();
    for (name,staged) in FILES.into_iter().zip([cut.native.to_path_buf(),cut.preview,cut.export]) {
        files.push((staged,dir.join(name)));
    }
    let artifact = |role:&str,index:usize| Artifact{role:role.into(),provider:"filmcraft".into(),
        path:dir.join(FILES[index]), metadata:Default::default()};
    p.native.filmcraft = Some(artifact("filmcraft",0));
    p.artifacts.extend([artifact("preview_image",1),artifact("preview_video",2)]);
    p.status = ProjectStatus::Ready;
    p.preset_id = "dialogue".into();
    p.duration_ticks = duration;
    state.store.record_with_replacements(p,Actor::Human,"dialogue.seed","从口播原片建立时间线".into(),
        json!({"source":role,"rate":rate,"result":cut.verified}),&files).await?;
    Ok(json!({"revision":target.expected_revision + 1}))
}
