//! FilmCraft's headless EditOp adapter. Translate only allowlisted operations and
//! verify the saved sequence independently of the command receipts.

use std::{collections::{BTreeMap, BTreeSet}, ops::Range, path::Path};

use anyhow::Context;
use async_trait::async_trait;
use cutbot_harness::edit_ops::{EditBatch, EditOp, VerifiedOp};
use serde_json::{Value, json};
use tokio::fs;

use crate::{
    adapters::{filmcraft, process::run_json_lines},
    config::Config,
    domain::Actor,
    edits::{Adapter, Clip, EditError, StageInput, StagedEdit, Timeline},
    time::RationalRate,
};

const TRACK_KINDS: [&str; 2] = ["video", "audio"];
const MARKER: &str = "markers.add";
const TRIM: &str = "timeline.trim";
const RAZOR: &str = "timeline.razor";
const LINKED_SELECTION: &str = "sequence.linkedSelection";
const SAVE_COPY: &str = "file.saveCopy";

pub struct FilmCraft;

#[async_trait]
impl Adapter for FilmCraft {
    fn id(&self) -> &'static str { "filmcraft" }
    fn supported_ops(&self) -> &'static [&'static str] {
        &["add_marker", "trim_clip_end", "split_clip", "trim_clip_start"]
    }

    async fn inspect(&self, config: &Config, path: &Path) -> anyhow::Result<Timeline> {
        timeline(&filmcraft::inspect(config, path).await?)
    }

    async fn stage(&self, config: &Config, input: StageInput<'_>) -> anyhow::Result<StagedEdit> {
        let cli = config.filmcraft_cli()?;
        let directory = input.original.parent().context("FilmCraft project has no parent directory")?;
        // Keep both copies next to the original, so relative footage paths still resolve.
        let sibling = || tempfile::Builder::new().prefix(".cutbot-edit-").suffix(".fcproj")
            .tempfile_in(directory).map(|file| file.into_temp_path());
        let base = sibling()?;
        fs::write(&base, input.original_bytes).await?;
        let plan = Plan::prepare(filmcraft::inspect(config, &base).await?, input.batch, input.actor)?;
        let native = sibling()?;
        let script = input.scratch.join("commands.jsonl");
        let destination = arg(&native)?;
        let mut lines = Vec::new();
        let mut write_step = |id: &str, params: &Value| -> anyhow::Result<()> {
            serde_json::to_writer(&mut lines, &json!({"id":id,"params":params}))?;
            lines.push(b'\n');
            Ok(())
        };
        let has_split = plan.has_split();
        if has_split {
            // The razor otherwise follows linked audio/video. This changes only the
            // temporary CLI session, not a preference or the stored project view.
            write_step(LINKED_SELECTION, &json!({"on":false}))?;
        }
        for step in &plan.steps { write_step(step.id, &step.params)?; }
        // Unlike --save-as, Save a Copy preserves the project's original name.
        write_step(SAVE_COPY, &json!({"path":destination}))?;
        fs::write(&script, lines).await?;
        let receipts = run_json_lines(cli, &[
            "--project".into(), arg(&base)?, "run".into(), arg(&script)?,
        ]).await.context("FilmCraft could not apply the staged EditOps")?;
        let first = usize::from(has_split);
        let save_line = first + plan.steps.len();
        anyhow::ensure!(receipts.len() == save_line + 1, "FilmCraft returned an incomplete EditOp receipt");
        if has_split {
            let setup = step_receipt(&receipts[0], LINKED_SELECTION, 1)?;
            anyhow::ensure!(setup["linkedSelection"] == false, "FilmCraft did not isolate the razor to one clip");
        }
        let saved = step_receipt(&receipts[save_line], SAVE_COPY, save_line + 1)?;
        let bytes = fs::metadata(&native).await?.len();
        anyhow::ensure!(bytes > 0 && saved["bytes"] == bytes && saved["path"] == destination, "FilmCraft did not save the staged project copy");
        let after = filmcraft::inspect(config, &native).await?;
        let (duration_ticks, results) = plan.verify(&after, &receipts[first..save_line], first)?;
        let media = if results.iter().any(|result| !matches!(result, VerifiedOp::AddMarker { .. })) {
            let preview = input.scratch.join("preview.png");
            let export = input.scratch.join("final.mp4");
            let rendered_ticks = filmcraft::refresh_outputs(config, &native, &preview, &export).await
                .context("FilmCraft could not render and verify the edited sequence")?;
            anyhow::ensure!(rendered_ticks == duration_ticks, "FilmCraft sequence changed during rendering");
            Some([preview, export])
        } else { None };
        let warnings = if media.is_some() { coverage_warnings(&after)? } else { Vec::new() };
        Ok(StagedEdit { native, media, duration_ticks, results, warnings })
    }
}

// Structural warnings only. Empty timeline intervals may be intentional.
fn coverage_warnings(sequence: &Value) -> anyhow::Result<Vec<String>> {
    let mut warnings = Vec::new();
    let mut ranges = Vec::new();
    let mut links = BTreeMap::new();
    for kind in TRACK_KINDS {
        for track in tracks(sequence, kind)? {
            for clip in items(track)? {
                let span = (tick(clip,"start")?, tick(clip,"end")?);
                if kind == "video" && track["enabled"] == true && clip["enabled"] == true {
                    ranges.push(span);
                }
                if let Some(link) = clip["link"].as_u64() {
                    if links.insert(link, span).is_some_and(|previous| previous != span) {
                        warnings.push(format!("关联组 #{link} 的片段边界不一致，请检查原声是否需要一起裁剪"));
                    }
                }
            }
        }
    }
    let end = duration(sequence)?;
    ranges.push((end,end));
    ranges.sort_unstable();
    let mut cursor = 0;
    for (start,end) in ranges {
        if start > cursor { warnings.push(format!("时间线 [{cursor}, {start}) ticks 没有启用的视频片段，请检查黑屏")); }
        cursor = cursor.max(end);
    }
    Ok(warnings)
}

fn arg(path: &Path) -> anyhow::Result<String> {
    Ok(path.to_str().context("FilmCraft requires a Unicode project path")?.into())
}

fn duration(sequence: &Value) -> anyhow::Result<i64> {
    sequence["duration"].as_i64().filter(|&ticks| ticks > 0).context("FilmCraft returned no sequence duration")
}

fn items(track: &Value) -> anyhow::Result<&[Value]> {
    track["items"].as_array().map(Vec::as_slice).context("FilmCraft returned no track items")
}

fn tracks<'a>(sequence: &'a Value, kind: &str) -> anyhow::Result<&'a [Value]> {
    sequence[kind].as_array().map(Vec::as_slice).context("FilmCraft returned no tracks for this sequence")
}

fn id(value: &Value) -> anyhow::Result<u64> {
    value.as_u64().filter(|&n| n > 0).context("FilmCraft returned an invalid native ID")
}

fn timeline(sequence: &Value) -> anyhow::Result<Timeline> {
    let mut clips = Vec::new();
    for kind in TRACK_KINDS {
        for track in tracks(sequence, kind)? {
            let track_id = id(&track["id"])?.to_string();
            let track_name = track["name"].as_str().context("FilmCraft returned an unnamed track")?;
            let track_locked = track["locked"].as_bool().context("FilmCraft did not report track lock state")?;
            for clip in items(track)? {
                clips.push(Clip {
                    clip_id: id(&clip["clip"])?.to_string(), track_id: track_id.clone(), track_name: track_name.into(), track_locked,
                    name: clip["name"].as_str().context("FilmCraft returned an unnamed clip")?.into(),
                    start_ticks: tick(clip, "start")?, end_ticks: tick(clip, "end")?,
                });
            }
        }
    }
    Ok(Timeline {
        sequence_id: id(&sequence["id"])?.to_string(),
        frame_rate: serde_json::from_value(sequence["settings"]["frame_rate"].clone())?,
        duration_ticks: duration(sequence)?, clips,
    })
}

fn tick(value: &Value, field: &str) -> anyhow::Result<i64> {
    value[field].as_i64().filter(|&ticks| ticks >= 0).with_context(|| format!("FilmCraft returned invalid {field} ticks"))
}

struct Plan {
    expected: Value,
    steps: Vec<Step>,
}

struct Step {
    id: &'static str,
    params: Value,
    check: Check,
}

enum Check {
    Marker,
    Trim(VerifiedOp),
    Split { clip_id: String, at_ticks: i64, source_cut_ticks: i64 },
}

impl Plan {
    fn has_split(&self) -> bool {
        self.steps.iter().any(|step| matches!(&step.check, Check::Split { .. }))
    }

    fn prepare(mut expected: Value, batch: &EditBatch, actor: Actor) -> anyhow::Result<Self> {
        let info = timeline(&expected)?;
        if info.sequence_id != batch.sequence_id { return Err(EditError::NativeChanged("active sequence ID differs").into()); }
        let author = match actor { Actor::Human => "CutBot", Actor::Ai => "CutBot Agent", Actor::System => "CutBot System" };
        let mut steps = Vec::with_capacity(batch.ops.len());
        for (offset, op) in batch.ops.iter().enumerate() {
            let index = offset + 1;
            let step = match op {
                EditOp::AddMarker { ticks, name, comment } => {
                    if *ticks > info.duration_ticks { return Err(invalid(index, "marker is outside the sequence")); }
                    Step {
                        id: MARKER, check: Check::Marker,
                        params: json!({"target":"program","time":ticks,"name":name,"comment":comment,"author":author,"color":"#FFB86C"}),
                    }
                }
                EditOp::TrimClipEnd { clip_id, expected_end_ticks, end_ticks } => {
                    plan_trim(&mut expected, info.frame_rate, index, clip_id, *expected_end_ticks, *end_ticks)?
                }
                EditOp::TrimClipStart { clip_id, expected_start_ticks, start_ticks } => {
                    plan_trim_start(&mut expected, info.frame_rate, index, clip_id, *expected_start_ticks, *start_ticks)?
                }
                EditOp::SplitClip { clip_id, expected_start_ticks, expected_end_ticks, at_ticks } => {
                    plan_split(&mut expected, info.frame_rate, index, clip_id, *expected_start_ticks..*expected_end_ticks, *at_ticks)?
                }
            };
            steps.push(step);
        }
        Ok(Self { expected, steps })
    }

    fn verify(mut self, after: &Value, receipts: &[Value], prefix_lines: usize) -> anyhow::Result<(i64, Vec<VerifiedOp>)> {
        let mut split_ids = if self.has_split() { bind_split_ids(&mut self.expected, after)? } else { BTreeMap::new() };
        for field in ["id", "name", "settings", "video", "audio", "captions"] {
            anyhow::ensure!(after[field] == self.expected[field], "FilmCraft readback does not match the expected {field}");
        }
        let after_info = timeline(after)?;
        let after_duration = after_info.duration_ticks;
        anyhow::ensure!(after_duration <= duration(&self.expected)? && after_info.clips.iter().all(|clip| clip.end_ticks <= after_duration),
            "FilmCraft returned an unexpected sequence duration");
        anyhow::ensure!(receipts.len() == self.steps.len(), "FilmCraft returned an incomplete EditOp receipt");
        let mut markers = markers(after)?;
        let mut results = Vec::with_capacity(self.steps.len());
        for (offset, (step, receipt)) in self.steps.into_iter().zip(receipts).enumerate() {
            let index = offset + 1;
            let ack = step_receipt(receipt, step.id, prefix_lines + index)?;
            results.push(match step.check {
                Check::Trim(result) => {
                    anyhow::ensure!(ack["delta"] == step.params["delta"], "FilmCraft clamped the requested trim");
                    result
                }
                Check::Split { clip_id, at_ticks, source_cut_ticks } => {
                    anyhow::ensure!(ack["cuts"] == 1, "FilmCraft did not split exactly one clip");
                    let right = split_ids.remove(&index).context("FilmCraft did not save the right-hand clip")?;
                    VerifiedOp::SplitClip { left_clip_id: clip_id.clone(), clip_id, right_clip_id: right.to_string(), at_ticks, source_cut_ticks }
                }
                Check::Marker => {
                    let marker_id = id(&ack["marker"])?;
                    let marker = markers.remove(&marker_id).context("FilmCraft did not save the new marker")?;
                    let ticks = tick(marker, "start")?;
                    if ticks > after_duration { return Err(invalid(index, "marker is past the end after trimming")); }
                    anyhow::ensure!(marker["start"] == step.params["time"] && marker["duration"] == 0
                        && ["name", "comment", "author", "color"].iter().all(|&field| marker[field] == step.params[field]),
                        "FilmCraft readback does not match the requested marker");
                    VerifiedOp::AddMarker { marker_id: marker_id.to_string(), ticks }
                }
            });
        }
        anyhow::ensure!(markers == self::markers(&self.expected)?, "FilmCraft changed existing markers");
        if !results.iter().any(|op| matches!(op, VerifiedOp::TrimClipEnd { .. })) {
            anyhow::ensure!(after_duration == duration(&self.expected)?, "FilmCraft changed the duration without an end trim");
        }
        Ok((after_duration, results))
    }
}

fn step_receipt<'a>(receipt: &'a Value, command: &str, line: usize) -> anyhow::Result<&'a Value> {
    anyhow::ensure!(receipt["ok"] == true && receipt["id"] == command && receipt["line"] == line,
        "FilmCraft did not acknowledge {command} on line {line}");
    Ok(&receipt["result"])
}

// The razor returns a cut count, not the allocated IDs. Bind the new right-hand IDs
// from their expected track positions, then compare the entire timeline projection.
fn bind_split_ids(expected: &mut Value, after: &Value) -> anyhow::Result<BTreeMap<usize, u64>> {
    let mut split_ids = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut links = BTreeMap::<u64, usize>::new();
    let mut right_links = Vec::new();
    for kind in TRACK_KINDS {
        let found = tracks(after, kind)?;
        let wanted = expected[kind].as_array_mut().context("missing planned tracks")?;
        anyhow::ensure!(found.len() == wanted.len(), "FilmCraft changed the track count during the split");
        for (want, got) in wanted.iter_mut().zip(found) {
            let found = items(got)?;
            let wanted = want["items"].as_array_mut().context("missing planned track items")?;
            anyhow::ensure!(found.len() == wanted.len(), "FilmCraft split the wrong number of clips on a track");
            for (want, got) in wanted.iter_mut().zip(found) {
                let got_id = id(&got["clip"])?;
                anyhow::ensure!(ids.insert(got_id), "FilmCraft reused an existing clip ID");
                if let Some(link) = got["link"].as_u64() { *links.entry(link).or_default() += 1; }
                if let Some(index) = want["clip"].as_str() {
                    let index = index.parse::<usize>()?;
                    anyhow::ensure!(split_ids.insert(index, got_id).is_none(), "duplicate right-hand clip for one split");
                    want["clip"] = json!(got_id);
                    if want["link"].is_string() {
                        let link = id(&got["link"])?;
                        right_links.push(link);
                        want["link"] = json!(link);
                    }
                }
            }
        }
    }
    anyhow::ensure!(right_links.iter().all(|link| links.get(link) == Some(&1) && !ids.contains(link)),
        "FilmCraft linked a right-hand clip to another clip");
    Ok(split_ids)
}

fn markers(sequence: &Value) -> anyhow::Result<BTreeMap<u64, &Value>> {
    let mut markers = BTreeMap::new();
    for marker in sequence["markers"].as_array().context("FilmCraft returned no marker list")? {
        anyhow::ensure!(markers.insert(id(&marker["id"])?, marker).is_none(), "FilmCraft returned duplicate marker IDs");
    }
    Ok(markers)
}

fn invalid(index: usize, reason: &str) -> anyhow::Error {
    EditError::Invalid(format!("EditOp #{index}: {reason}")).into()
}

fn edit_target<'a>(sequence: &'a mut Value, index: usize, clip_id: &str) -> anyhow::Result<(u64, &'a mut Vec<Value>, usize)> {
    let native_id = clip_id.parse::<u64>().ok().filter(|id| id.to_string() == clip_id && *id > 0)
        .ok_or_else(|| invalid(index, "use the clip ID from the edit context"))?;
    let mut location = None;
    for kind in TRACK_KINDS {
        for (track_index, track) in tracks(sequence, kind)?.iter().enumerate() {
            for (clip_index, clip) in items(track)?.iter().enumerate() {
                if clip["clip"] == native_id {
                    anyhow::ensure!(location.replace((kind, track_index, clip_index)).is_none(), "FilmCraft returned duplicate clip IDs");
                }
            }
        }
    }
    let (kind, track_index, clip_index) = location.ok_or(EditError::NativeChanged("clip ID no longer exists"))?;
    let track = &mut sequence[kind][track_index];
    if track["locked"] != false { return Err(invalid(index, "clip track is locked")); }
    if !track["transitions"].as_array().is_some_and(Vec::is_empty) {
        return Err(invalid(index, "v1 does not trim or split tracks with transitions"));
    }
    let items = track["items"].as_array_mut().context("missing planned track items")?;
    Ok((native_id, items, clip_index))
}

fn unit_speed_source(clip: &Value, index: usize, span: &Range<i64>) -> anyhow::Result<Range<i64>> {
    if clip["speed"].as_f64() != Some(1.0) || clip["reverse"] != false {
        return Err(invalid(index, "v1 only trims or splits clips at normal forward speed"));
    }
    let source = tick(clip, "sourceIn")?..tick(clip, "sourceOut")?;
    if source.end - source.start != span.end - span.start || tick(clip, "duration")? != span.end - span.start {
        return Err(invalid(index, "source span differs from the timeline span"));
    }
    Ok(source)
}

fn frame_at(rate: RationalRate, index: usize, ticks: i64) -> anyhow::Result<i64> {
    rate.frames_for_ticks(ticks).map_err(|_| invalid(index, "edit points must align exactly to sequence frames"))
}

// Only the expected geometry changes here; all other inspected properties are
// compared to the saved readback, including clips on other tracks.
fn set_span(clip: &mut Value, timeline: Range<i64>, frames: Range<i64>, source: Range<i64>) {
    clip["start"] = json!(timeline.start);
    clip["end"] = json!(timeline.end);
    clip["duration"] = json!(timeline.end - timeline.start);
    clip["startFrame"] = json!(frames.start);
    clip["endFrame"] = json!(frames.end);
    clip["durationFrames"] = json!(frames.end - frames.start);
    clip["sourceIn"] = json!(source.start);
    clip["sourceOut"] = json!(source.end);
}

fn plan_trim(sequence: &mut Value, rate: RationalRate, index: usize, clip_id: &str, before_end: i64, end: i64) -> anyhow::Result<Step> {
    let (native_id, clips, position) = edit_target(sequence, index, clip_id)?;
    let clip = &mut clips[position];
    if tick(clip, "end")? != before_end { return Err(EditError::NativeChanged("clip end differs from expected_end_ticks").into()); }
    let start = tick(clip, "start")?;
    if !(start < end && end < before_end) { return Err(invalid(index, "clip must retain a positive duration")); }
    let start_frame = frame_at(rate, index, start)?;
    frame_at(rate, index, before_end)?;
    let end_frame = frame_at(rate, index, end)?;
    let source = unit_speed_source(clip, index, &(start..before_end))?;
    let delta = end - before_end;
    let new_source_out = source.end + delta;
    set_span(clip, start..end, start_frame..end_frame, source.start..new_source_out);
    Ok(Step {
        id: TRIM, params: json!({"clip":native_id,"edge":"out","mode":"regular","linked":false,"delta":delta}),
        check: Check::Trim(VerifiedOp::TrimClipEnd {
            clip_id: clip_id.into(), before_end_ticks: before_end, end_ticks: end, source_out_ticks: new_source_out,
        }),
    })
}

fn plan_trim_start(
    sequence: &mut Value,
    rate: RationalRate,
    index: usize,
    clip_id: &str,
    before_start: i64,
    start: i64,
) -> anyhow::Result<Step> {
    let (native_id, clips, position) = edit_target(sequence, index, clip_id)?;
    let clip = &mut clips[position];
    if tick(clip, "start")? != before_start {
        return Err(EditError::NativeChanged("clip start differs from expected_start_ticks").into());
    }
    let end = tick(clip, "end")?;
    if !(before_start < start && start < end) {
        return Err(invalid(index, "clip must retain a positive duration"));
    }
    frame_at(rate, index, before_start)?;
    let start_frame = frame_at(rate, index, start)?;
    let end_frame = frame_at(rate, index, end)?;
    let source = unit_speed_source(clip, index, &(before_start..end))?;
    let delta = start - before_start;
    let source_in = source.start + delta;
    set_span(clip, start..end, start_frame..end_frame, source_in..source.end);
    Ok(Step {
        id: TRIM,
        params: json!({"clip":native_id,"edge":"in","mode":"regular","linked":false,"delta":delta}),
        check: Check::Trim(VerifiedOp::TrimClipStart {
            clip_id: clip_id.into(),
            before_start_ticks: before_start,
            start_ticks: start,
            source_in_ticks: source_in,
        }),
    })
}

fn plan_split(sequence: &mut Value, rate: RationalRate, index: usize, clip_id: &str, span: Range<i64>, at: i64) -> anyhow::Result<Step> {
    let (native_id, clips, position) = edit_target(sequence, index, clip_id)?;
    let left = &mut clips[position];
    if tick(left, "start")? != span.start || tick(left, "end")? != span.end {
        return Err(EditError::NativeChanged("clip bounds differ from the expected split range").into());
    }
    if !(span.start < at && at < span.end) { return Err(invalid(index, "split must be strictly inside the clip")); }
    let start_frame = frame_at(rate, index, span.start)?;
    let cut_frame = frame_at(rate, index, at)?;
    let end_frame = frame_at(rate, index, span.end)?;
    let source = unit_speed_source(left, index, &span)?;
    let source_cut = source.start + (at - span.start);
    let mut right = left.clone();
    // Native IDs are numeric. Tag the as-yet unknown IDs with the operation's
    // index until the staged readback supplies them (even after another split).
    right["clip"] = json!(index.to_string());
    if !right["link"].is_null() {
        id(&right["link"])?;
        right["link"] = right["clip"].clone();
    }
    set_span(left, span.start..at, start_frame..cut_frame, source.start..source_cut);
    set_span(&mut right, at..span.end, cut_frame..end_frame, source_cut..source.end);
    clips.insert(position + 1, right);
    Ok(Step {
        id: RAZOR, params: json!({"clip":native_id,"time":at}),
        check: Check::Split { clip_id: clip_id.into(), at_ticks: at, source_cut_ticks: source_cut },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cutbot_harness::edit_ops::SCHEMA_VERSION;
    use uuid::Uuid;

    const FRAME: i64 = crate::time::TICKS_PER_SECOND / 24;

    fn fixture() -> (Value, EditBatch) {
        let clip = json!({
            "clip":11,"name":"source.mp4","start":FRAME,"end":10*FRAME,"duration":9*FRAME,
            "startFrame":1,"endFrame":10,"durationFrames":9,"sourceIn":2*FRAME,"sourceOut":11*FRAME,
            "speed":1.0,"reverse":false,"link":15,
        });
        let mut audio = clip.clone();
        audio["clip"] = json!(12);
        let sequence = json!({
            "id":6,"name":"Main","duration":10*FRAME,"settings":{"frame_rate":{"num":24,"den":1}},"markers":[],
            "video":[{"id":1,"name":"V1","locked":false,"items":[clip],"transitions":[]}],
            "audio":[{"id":2,"name":"A1","locked":false,"items":[audio],"transitions":[]}],
        });
        let batch = EditBatch {
            schema_version: SCHEMA_VERSION, project_id: Uuid::new_v4(), expected_revision: 2, idempotency_key: Uuid::new_v4(),
            sequence_id: "6".into(), ops: vec![EditOp::TrimClipEnd { clip_id:"11".into(), expected_end_ticks:10*FRAME, end_ticks:8*FRAME }],
        };
        (sequence, batch)
    }

    #[test]
    fn translates_and_checks_the_exact_non_ripple_trim() {
        let (sequence, batch) = fixture();
        let plan = Plan::prepare(sequence.clone(), &batch, Actor::Human).unwrap();
        assert_eq!(plan.steps[0].params, json!({"clip":11,"edge":"out","mode":"regular","linked":false,"delta":-2*FRAME}));
        let after = plan.expected.clone();
        assert_eq!(after["audio"], sequence["audio"]);
        assert_eq!(after["video"][0]["items"][0]["sourceOut"], 9*FRAME);
        let receipts = [json!({"line":1,"ok":true,"id":TRIM,"result":{"delta":-2*FRAME}})];
        assert!(plan.verify(&after, &receipts, 0).is_ok());
        let plan = Plan::prepare(sequence.clone(), &batch, Actor::Human).unwrap();
        assert!(plan.verify(&sequence, &receipts, 0).is_err()); // a successful exit is not proof
        let plan = Plan::prepare(sequence, &batch, Actor::Human).unwrap();
        let mut shifted = after;
        shifted["audio"][0]["items"][0]["start"] = json!(2*FRAME);
        assert!(plan.verify(&shifted, &receipts, 0).is_err());
    }

    #[test]
    fn rejects_stale_locked_and_subframe_trim_targets() {
        let (mut sequence, mut batch) = fixture();
        batch.sequence_id = "7".into();
        assert!(Plan::prepare(sequence.clone(), &batch, Actor::Human).is_err());
        batch.sequence_id = "6".into();
        sequence["video"][0]["locked"] = json!(true);
        assert!(Plan::prepare(sequence.clone(), &batch, Actor::Human).is_err());
        sequence["video"][0]["locked"] = json!(false);
        batch.ops[0] = EditOp::TrimClipEnd { clip_id:"11".into(), expected_end_ticks:9*FRAME, end_ticks:8*FRAME };
        assert!(Plan::prepare(sequence.clone(), &batch, Actor::Human).is_err());
        batch.ops[0] = EditOp::TrimClipEnd { clip_id:"11".into(), expected_end_ticks:10*FRAME, end_ticks:8*FRAME+1 };
        assert!(Plan::prepare(sequence, &batch, Actor::Human).is_err());
    }

    fn split(expected_end: i64, at: i64) -> EditOp {
        EditOp::SplitClip { clip_id: "11".into(), expected_start_ticks: FRAME, expected_end_ticks: expected_end, at_ticks: at }
    }

    #[test]
    fn maps_each_razor_receipt_to_the_verified_new_clip() {
        let (sequence, mut batch) = fixture();
        // The second split inserts a new clip before the first split's right part.
        batch.ops = vec![split(10*FRAME, 7*FRAME), split(7*FRAME, 4*FRAME)];
        let plan = Plan::prepare(sequence.clone(), &batch, Actor::Human).unwrap();
        assert!(plan.has_split());
        assert_eq!(plan.steps[0].params, json!({"clip":11,"time":7*FRAME}));
        let mut after = plan.expected.clone();
        let clips = after["video"][0]["items"].as_array_mut().unwrap();
        for (pos, clip_id, link) in [(1, 22, 23), (2, 20, 21)] {
            clips[pos]["clip"] = json!(clip_id);
            clips[pos]["link"] = json!(link);
        }
        assert_eq!(clips[0]["sourceOut"], 5*FRAME);
        assert_eq!(clips[1]["sourceIn"], 5*FRAME);
        assert_eq!(clips[1]["sourceOut"], 8*FRAME);
        assert_eq!(clips[2]["sourceIn"], 8*FRAME);
        assert_eq!(clips[2]["sourceOut"], 11*FRAME);
        assert_eq!(after["audio"], sequence["audio"]);
        let receipts = [
            json!({"line":2,"id":RAZOR,"ok":true,"result":{"cuts":1}}),
            json!({"line":3,"id":RAZOR,"ok":true,"result":{"cuts":1}}),
        ];
        let (duration, results) = plan.verify(&after, &receipts, 1).unwrap();
        assert_eq!(duration, 10*FRAME);
        assert!(matches!(&results[0], VerifiedOp::SplitClip { left_clip_id, right_clip_id, source_cut_ticks, .. }
            if left_clip_id == "11" && right_clip_id == "20" && *source_cut_ticks == 8*FRAME));
        assert!(matches!(&results[1], VerifiedOp::SplitClip { right_clip_id, source_cut_ticks, .. }
            if right_clip_id == "22" && *source_cut_ticks == 5*FRAME));

        let verify = |after: &Value| Plan::prepare(sequence.clone(), &batch, Actor::Human).unwrap().verify(after, &receipts, 1);
        assert!(verify(&sequence).is_err()); // The receipt alone cannot prove a split.
        for (field, value) in [("sourceIn", json!(6*FRAME)), ("clip", json!(11)), ("link", json!(15))] {
            let mut bad = after.clone();
            bad["video"][0]["items"][1][field] = value;
            assert!(verify(&bad).is_err(), "must reject bad {field}");
        }
        let mut shifted = after;
        shifted["audio"][0]["items"][0]["start"] = json!(2*FRAME);
        assert!(verify(&shifted).is_err());
    }

    #[test]
    fn refuses_invalid_split_points_and_stale_bounds() {
        let (mut sequence, mut batch) = fixture();
        for at in [FRAME, 10*FRAME, 5*FRAME+1] {
            batch.ops = vec![split(10*FRAME, at)];
            assert!(Plan::prepare(sequence.clone(), &batch, Actor::Human).is_err());
        }
        batch.ops = vec![split(9*FRAME, 4*FRAME)];
        assert!(matches!(Plan::prepare(sequence.clone(), &batch, Actor::Human).err().unwrap().downcast_ref::<EditError>(),
            Some(EditError::NativeChanged(_))));
        batch.ops = vec![split(10*FRAME, 4*FRAME)];
        sequence["video"][0]["locked"] = json!(true);
        assert!(Plan::prepare(sequence, &batch, Actor::Human).is_err());
    }
}
