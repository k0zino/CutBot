//! Dialogue edits only write through FilmCraft. The saved project is read as
//! an audit projection, never serialized back to a native file. CLI sequence
//! inspection alone omits captions, mixer settings and some clip properties.
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::TempPath;
use tokio::fs;

use super::{filmcraft, filmcraft_assembly::execute, media::ExportSpec};
use crate::{config::Config, dialogue::{Cue, Span}, time::{RationalRate, TICKS_PER_SECOND, floor_millis_for_ticks}};

type Step = (&'static str, Value);
const TRACKS: [&str; 2] = ["video_tracks", "audio_tracks"];

pub struct Snapshot {
    project: Value,
    pub sequence: String,
    pub spec: ExportSpec,
    pub sources: BTreeSet<PathBuf>,
    pub protected: BTreeMap<String, Vec<Span>>,
    pub max_remove: i64,
    pub pairs: Vec<Pair>,
    pub captions: Vec<Cue>,
    pub has_track: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pair {
    pub video: String,
    pub audio: String,
    pub span: Span,
}

fn num(v: &Value) -> Result<i64> {
    v.as_i64().filter(|&n| n >= 0).context("FilmCraft 工程中的时间或 ID 无效")
}

fn list(v: &Value) -> Result<&Vec<Value>> { v.as_array().context("无法核验 FilmCraft 工程结构") }

fn span(rate: RationalRate, v: &Value) -> Result<Span> {
    let start_frame = rate.frames_for_ticks(num(&v["start"])?)?;
    let length = rate.frames_for_ticks(num(&v["duration"])?)?;
    ensure!(length > 0, "片段或字幕为空");
    Ok(Span { start_frame, end_frame: start_frame.checked_add(length).context("帧号溢出")? })
}

fn sequence<'a>(project: &'a Value, key: &str) -> &'a Value {
    &project["items"][key]["kind"]["Sequence"]
}

fn cues(rate: RationalRate, track: &Value, frames: i64) -> Result<Vec<Cue>> {
    let mut out = Vec::new();
    let mut last = 0;
    for caption in list(&track["captions"])? {
        let range = span(rate, caption)?;
        ensure!(range.start_frame >= last && range.end_frame <= frames, "字幕范围重叠或超出画面");
        last = range.end_frame;
        let text = caption["text"].as_str().context("无法读取字幕")?.to_owned();
        out.push(Cue { span: range, text });
    }
    Ok(out)
}

async fn project(path: &Path, key: &str) -> Result<Value> {
    let mut doc: Value = serde_json::from_slice(&fs::read(path).await?).context("无法审核原生工程")?;
    ensure!(num(&doc["view"]["active_sequence"])?.to_string() == key
        && sequence(&doc["project"], key).is_object(), "活动序列或工程格式不匹配");
    Ok(doc["project"].take())
}

pub async fn snapshot(config: &Config, native: &Path) -> Result<Snapshot> {
    let inspected = filmcraft::inspect(config, native).await.context("无法读取 FilmCraft 序列")?;
    let key = num(&inspected["id"])?.to_string();
    let (spec, ticks) = filmcraft::sequence_spec(&inspected)?;
    let rate = spec.rate;
    ensure!(ticks <= 90 * TICKS_PER_SECOND && spec.frames <= 5400 && rate.frames_for_ticks(ticks)? == spec.frames,
        "口播改片限 90 秒、5400 帧以内的整帧序列");
    let p = project(native, &key).await?;
    let s = sequence(&p, &key);
    let mut sources = BTreeSet::new();
    let mut protected = BTreeMap::<String, Vec<Span>>::new();
    let mut remaining = 1;
    let mut ids = BTreeSet::new();
    let mut other_links = BTreeSet::new();
    for (kind, label) in TRACKS.into_iter().zip(["V", "A"]) {
        let tracks = list(&s[kind])?;
        ensure!(!tracks.is_empty(), "需要 V1 画面和 A1 关联原声");
        for (i, track) in tracks.iter().enumerate() {
            let items = list(&track["items"])?;
            ensure!(track["solo"] == false, "请先关闭轨道独奏");
            if i == 0 {
                ensure!(track["locked"] == false && track["muted"] == false && track["enabled"] == true
                    && list(&track["transitions"])?.is_empty(), "V1 和 A1 必须启用、解锁且没有转场");
            }
            for item in items {
                ensure!(ids.insert(num(&item["id"])?), "片段 ID 重复");
                let media = num(&item["item"])?.to_string();
                let file = p["items"][&media]["kind"]["Media"]["media"]["File"]["path"].as_str()
                    .context("口播改片目前仅支持本机文件素材")?;
                sources.insert(native.parent().context("无工程目录")?.join(file));
                if i > 0 {
                    if let Some(link) = item["link"].as_i64() { other_links.insert(link); }
                    let end = num(&item["start"])?.checked_add(num(&item["duration"])?).context("片段过长")?;
                    let end_frame = rate.frame_at_tick(end.saturating_sub(1))? + 1;
                    remaining = remaining.max(end_frame);
                    protected.entry(format!("{label}{}", i + 1)).or_default().push(Span {
                        start_frame:rate.frame_at_tick(num(&item["start"])?)?, end_frame,
                    });
                } else {
                    ensure!(item["enabled"] == true && item["speed"].as_f64() == Some(1.0) && item["reverse"] == false
                        && item["group"].is_null() && item["frame_hold"].is_null(), "仅支持未分组、正常速度正放的口播");
                }
            }
        }
    }
    let v = list(&s[TRACKS[0]][0]["items"])?;
    let a = list(&s[TRACKS[1]][0]["items"])?;
    ensure!(!v.is_empty() && v.len() == a.len() && v.len() <= 256, "需要连续且逐段关联的 V1 画面和 A1 原声");
    let mut pairs = Vec::new();
    let mut last = 0;
    for (video, audio) in v.iter().zip(a) {
        let range = span(rate, video)?;
        let link = num(&video["link"]).context("V1 和 A1 没有关联")?;
        ensure!(other_links.insert(link) && audio["link"] == link && video["item"] == audio["item"]
            && video["source_in"] == audio["source_in"] && range == span(rate, audio)? && range.start_frame == last,
            "音画的关联、来源或边界不一致，或时间线有空档");
        last = range.end_frame;
        pairs.push(Pair { video:num(&video["id"])?.to_string(), audio:num(&audio["id"])?.to_string(), span:range });
    }
    ensure!(last == spec.frames, "画面没有覆盖整条时间线");
    for marker in list(&inspected["markers"])? {
        let end = num(&marker["start"])?.checked_add(num(&marker["duration"])?).context("标记过长")?;
        if end > 0 { remaining = remaining.max(rate.frame_at_tick(end - 1)? + 1); }
    }
    let tracks = list(&s["caption_tracks"])?;
    ensure!(tracks.len() <= 1, "目前只支持一条原生字幕轨");
    let captions = if let Some(track) = tracks.first() {
        ensure!(track["enabled"] == true && track["locked"] == false && track["sync_lock"] == true,
            "字幕轨须启用、解锁并打开同步锁定");
        cues(rate, track, last)?
    } else { Vec::new() };
    let has_track = !tracks.is_empty();
    Ok(Snapshot { project:p, sequence:key, spec, sources, protected, pairs, captions, has_track,
        max_remove:(last - remaining).max(0) })
}

fn sibling(native: &Path) -> Result<TempPath> {
    Ok(tempfile::Builder::new().prefix(".dialogue-").suffix(".fcproj")
        .tempfile_in(native.parent().context("无工程目录")?)?.into_temp_path())
}

async fn commands(config: &Config, path: &Path, dir: &Path, steps: &[Step]) -> Result<Vec<Value>> {
    execute(config.filmcraft_cli()?, path.to_str().context("工程路径无效")?, &dir.join("steps.jsonl"), steps, false)
        .await.context("FilmCraft 未完成口播编辑命令，原件保持不变")
}

pub async fn solo(config: &Config, native: &Path, dir: &Path) -> Result<()> {
    let copy = sibling(native)?;
    fs::copy(native, &copy).await?;
    // This track setting exists only in the disposable CLI session.
    let ack = commands(config, &copy, dir, &[
        ("timeline.setTrack", json!({"track":"A1","solo":true})),
        ("file.exportMedia", json!({"path":dir.join("solo.wav"), "format":"wav", "range":"entire", "wait":true})),
    ]).await?;
    ensure!(list(&ack[1]["offlineMedia"])?.is_empty(), "有离线素材，不能定位对白");
    Ok(())
}

pub fn srt(cues: &[Cue], rate: RationalRate) -> Result<String> {
    let stamp = |frame| -> Result<String> {
        Ok(crate::subtitles::srt_time(floor_millis_for_ticks(rate.ticks_for_frames(frame)?)?))
    };
    let mut out = String::new();
    for (i, cue) in cues.iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, stamp(cue.span.start_frame)?, stamp(cue.span.end_frame)?, cue.text));
    }
    Ok(out)
}

fn set_times(item: &mut Value, rate: RationalRate, start: i64, end: i64) -> Result<()> {
    item["start"] = json!(rate.ticks_for_frames(start)?);
    item["duration"] = json!(rate.ticks_for_frames(end - start)?);
    Ok(())
}

fn advance_source(item: &mut Value, ticks: i64) -> Result<()> {
    item["source_in"] = json!(num(&item["source_in"])?.checked_add(ticks).context("素材入点溢出")?);
    Ok(())
}

async fn save_copy(config: &Config, native: &Path, dir: &Path, mut steps: Vec<Step>) -> Result<TempPath> {
    let result = sibling(native)?;
    steps.push(("file.saveCopy", json!({"path":result.to_str().context("无效路径")?})));
    let receipts = commands(config, native, dir, &steps).await?;
    for ((name, params), receipt) in steps.iter().zip(receipts) {
        match *name {
            "timeline.razor" => ensure!(receipt["cuts"] == 2, "未能同时切开关联的音画"),
            "timeline.trim" => ensure!(receipt["delta"] == params["delta"], "引擎修改了切点"),
            "timeline.move" => ensure!(list(&receipt["overwritten"])?.is_empty(), "移动将覆盖片段"),
            "file.saveCopy" => ensure!(receipt["path"] == params["path"] && num(&receipt["bytes"])? > 0, "未保存副本"),
            _ => (),
        }
    }
    Ok(result)
}

// A razor allocates new clip and link IDs. Bind just those three fresh IDs
// from the readback. Every other persisted property must match our prediction.
fn verify_split(s: &mut Snapshot, index: usize, frame: i64, got: &Value) -> Result<()> {
    let next = num(&s.project["next_id"])?;
    let limit = num(&got["next_id"])?;
    let saved = sequence(got, &s.sequence);
    let mut ids = BTreeSet::new();
    let link = num(&saved[TRACKS[0]][0]["items"][index + 1]["link"])?;
    ids.insert(link);
    let seq = &mut s.project["items"][&s.sequence]["kind"]["Sequence"];
    let rate = s.spec.rate;
    for kind in TRACKS {
        let items = seq[kind][0]["items"].as_array_mut().context("缺少片段")?;
        let left = &mut items[index];
        let range = span(rate, left)?;
        let mut right = left.clone();
        let id = num(&saved[kind][0]["items"][index + 1]["id"])?;
        ensure!(ids.insert(id), "引擎重复分配了 ID");
        right["id"] = json!(id);
        right["link"] = json!(link);
        advance_source(&mut right, rate.ticks_for_frames(frame - range.start_frame)?)?;
        set_times(left, rate, range.start_frame, frame)?;
        set_times(&mut right, rate, frame, range.end_frame)?;
        items.insert(index + 1, right);
    }
    ensure!(ids.iter().all(|id| (next..limit).contains(id)), "切分未生成独立的片段 ID");
    s.project["next_id"] = json!(limit);
    ensure!(s.project == *got, "切分影响了预期之外的内容");
    Ok(())
}

// Regular linked trims followed by explicit moves avoid rippling a
// sync-locked music or overlay track. Compute the expected project independently.
fn plan(s: &mut Snapshot, cut: Span) -> Result<Vec<Step>> {
    let seq = &mut s.project["items"][&s.sequence]["kind"]["Sequence"];
    let mut steps = Vec::new();
    let mut moves = Vec::new();
    let mut deletes = Vec::new();
    let rate = s.spec.rate;
    for (kind, track) in TRACKS.into_iter().zip(["V1", "A1"]) {
        let items = seq[kind][0]["items"].as_array_mut().context("缺少片段")?;
        for mut item in std::mem::take(items) {
            let before = span(rate, &item)?;
            let after = cut.project(before);
            if after.len() == 0 {
                deletes.push(item["id"].clone());
                continue;
            }
            if before.len() > after.len() {
                let shrink = rate.ticks_for_frames(before.len() - after.len())?;
                let head = before.start_frame >= cut.start_frame;
                if head { advance_source(&mut item, shrink)?; }
                if track == "V1" {
                    steps.push(("timeline.trim", json!({"clip":item["id"],"linked":true,"mode":"regular",
                        "edge":if head {"in"} else {"out"},"delta":if head {shrink} else {-shrink}})));
                }
            }
            if before.start_frame >= cut.start_frame {
                moves.push(json!({"clip":item["id"], "track":track, "time":rate.ticks_for_frames(after.start_frame)?}));
            }
            set_times(&mut item, rate, after.start_frame, after.end_frame)?;
            items.push(item);
        }
    }
    if !deletes.is_empty() { steps.push(("timeline.delete", json!({"clips":deletes,"ripple":false}))); }
    if !moves.is_empty() { steps.push(("timeline.move", json!({"moves":moves,"linked":false,"insert":false}))); }
    if s.has_track {
        for caption in seq["caption_tracks"][0]["captions"].as_array_mut().context("缺少字幕")? {
            let before = span(rate, caption)?;
            let after = cut.project(before);
            ensure!(after.len() > 0, "区间覆盖了完整字幕，请缩小范围");
            if after != before {
                set_times(caption, rate, after.start_frame, after.end_frame)?;
                steps.push(("captions.setTimes", json!({"caption":caption["id"],
                    "startTime":caption["start"],"endTime":rate.ticks_for_frames(after.end_frame)?})));
            }
        }
    }
    Ok(steps)
}

pub async fn stage(
    config: &Config, native: &Path, dir: &Path, mut s: Snapshot, cut: Span, import: Option<&[Cue]>,
) -> Result<Snapshot> {
    let mut work = sibling(native)?;
    fs::copy(native, &work).await?;
    if let Some(i) = s.pairs.iter().position(|p| p.span.start_frame < cut.start_frame && cut.end_frame < p.span.end_frame) {
        let id = s.pairs[i].video.parse::<i64>()?;
        work = save_copy(config, &work, dir, vec![
            ("sequence.linkedSelection", json!({"on":true})),
            ("timeline.razor", json!({"clip":id,"time":s.spec.rate.ticks_for_frames(cut.end_frame)?})),
        ]).await?;
        let got = project(&work, &s.sequence).await?;
        verify_split(&mut s, i, cut.end_frame, &got)?;
    }
    let mut steps = plan(&mut s, cut)?;
    if let Some(cues) = import {
        ensure!(!s.has_track && !cues.is_empty(), "不能覆盖已有字幕");
        let path = dir.join("dialogue.srt");
        fs::write(&path, srt(cues, s.spec.rate)?).await?;
        steps.push(("captions.import", json!({"path":path,"name":"口播"})));
    }
    let result = save_copy(config, &work, dir, steps).await?;
    let after = snapshot(config, &result).await?;
    let spec = ExportSpec {frames:s.spec.frames - cut.len(), ..s.spec};
    ensure!(after.sequence == s.sequence && after.spec == spec, "原生序列、时长或帧率不符合方案");
    if let Some(cues) = import {
        ensure!(after.captions == cues && after.has_track, "导入后的字幕文字或时间与方案不同");
        let tracks = &sequence(&after.project, &s.sequence)["caption_tracks"];
        let next = num(&s.project["next_id"])?;
        let limit = num(&after.project["next_id"])?;
        let mut ids = BTreeSet::new();
        for item in std::iter::once(&tracks[0]).chain(list(&tracks[0]["captions"])?) {
            let id = num(&item["id"])?;
            ensure!((next..limit).contains(&id) && ids.insert(id), "字幕 ID 异常");
        }
        s.project["items"][&s.sequence]["kind"]["Sequence"]["caption_tracks"] = tracks.clone();
        s.project["next_id"] = json!(limit);
    }
    ensure!(s.project == after.project, "核验发现未计划的片段、轨道或工程属性变化，已停止");
    filmcraft::render_outputs(config, &result, &dir.join("preview.png"), &dir.join("final.mp4"),
        spec, spec.rate.ticks_for_frames(spec.frames)?).await.context("原生导出或媒体验收失败")?;
    fs::copy(&result, dir.join("timeline.fcproj")).await?;
    Ok(after)
}
