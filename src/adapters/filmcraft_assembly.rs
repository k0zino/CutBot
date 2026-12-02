//! Build a new FilmCraft project from checked placements, never from model commands.

use std::{collections::BTreeSet, path::{Path, PathBuf}};

use anyhow::Context;
use serde::Serialize;
use serde_json::{Value, json};
use tempfile::TempPath;
use tokio::fs;

use super::{
    filmcraft::{self, render_outputs, sequence_spec},
    media::ExportSpec,
    process::{run_json, run_json_lines},
};
use crate::config::Config;

const MUSIC_GAIN: f64 = -18.0;

pub struct Movie {
    pub path: PathBuf,
    pub has_audio: bool,
}

#[derive(Clone, Copy)]
pub struct Placement {
    pub source: usize,
    pub start: i64,
    pub source_in: i64,
    pub duration: i64,
}

pub struct Assembly<'a> {
    pub name: &'a str,
    pub sources: &'a [Movie],
    pub clips: &'a [Placement],
    pub music: Option<(&'a Path, i64)>,
    pub spec: ExportSpec,
}

pub struct StagedCut {
    pub native: TempPath,
    pub preview: PathBuf,
    pub export: PathBuf,
    pub verified: VerifiedCut,
}

#[derive(Serialize)]
pub struct VerifiedCut {
    pub sequence_id: u64,
    pub duration_ticks: i64,
    pub duration_frames: i64,
    pub video_clip_ids: Vec<u64>,
    pub source_audio_clip_ids: Vec<u64>,
    pub music_clip_id: Option<u64>,
}

pub async fn stage(config: &Config, project_dir: &Path, scratch: &Path, input: Assembly<'_>) -> anyhow::Result<StagedCut> {
    let cli = config.filmcraft_cli()?;
    let duration = input.spec.rate.ticks_for_frames(input.spec.frames)?;
    let working = scratch.join("timeline.fcproj");
    let project = path_arg(&working)?;
    run_json(cli, &["--save-as".into(), project.clone(), "exec".into(), "file.newProject".into(),
        json!({"name":input.name}).to_string()]).await?;
    let sequence = run_json(cli, &["--project".into(), project.clone(), "--save".into(), "exec".into(), "file.newSequence".into(),
        json!({"name":"Main","width":input.spec.width,"height":input.spec.height,"fps":input.spec.rate.as_f64(),
            "video":1,"audio":2}).to_string()]).await?;
    let sequence_id = native_id(&sequence["sequence"])?;

    let paths: Vec<_> = input.sources.iter().map(|movie| movie.path.as_path())
        .chain(input.music.map(|(path, _)| path)).collect();
    let mut args = vec!["--project".into(), project.clone(), "--save".into(), "import".into()];
    for path in &paths { args.push(path_arg(path)?); }
    let imported = run_json(cli, &args).await?;
    let ids = imported["items"].as_array().context("FilmCraft returned no import IDs")?;
    anyhow::ensure!(ids.len() == paths.len() && imported["errors"].as_array().is_some_and(Vec::is_empty),
        "FilmCraft did not import each source");
    let tree = run_json(cli, &["--project".into(), project.clone(), "inspect".into(), "project".into()]).await?;
    anyhow::ensure!(tree["activeSequence"] == sequence_id, "new sequence is not active");
    let nodes = tree["root"]["children"].as_array().context("FilmCraft did not return a media bin")?;
    let mut assets = Vec::new();
    for (index, (id, path)) in ids.iter().zip(paths).enumerate() {
        let id = native_id(id)?;
        let item_type = if index < input.sources.len() { "Movie" } else { "Audio" };
        let name = path.file_name().and_then(|name| name.to_str()).context("missing source filename")?;
        let node = nodes.iter().find(|node| node["item"] == id && node["name"] == name && node["type"] == item_type)
            .context("FilmCraft imported the wrong source")?;
        let ticks = node["duration"].as_i64().filter(|&value| value > 0).context("imported source is empty")?;
        assets.push((id, ticks));
    }
    anyhow::ensure!(assets.iter().map(|&(id, _)| id).collect::<BTreeSet<_>>().len() == assets.len(), "duplicate import ID");

    let mut steps = Vec::new();
    let mut expected = Vec::new();
    for clip in input.clips {
        let &(item, available) = assets.get(clip.source).context("unrecognized source")?;
        anyhow::ensure!(clip.source_in + clip.duration <= available, "source is shorter than its planned range in FilmCraft");
        let audio = input.sources[clip.source].has_audio;
        expected.push((clip, item, audio));
        steps.push(("timeline.place", json!({"item":item,"track":"V1","audioTrack":"A1","time":clip.start,
            "sourceIn":clip.source_in,"duration":clip.duration,"audio":audio,"matchSequence":false,"insert":false})));
    }
    let music = input.music.map(|(_, duration)| (assets[input.sources.len()], duration));
    if let Some(((item, available), length)) = music {
        anyhow::ensure!(length > 0 && length <= available && length <= duration, "music is shorter than its planned range in FilmCraft");
        steps.push(("timeline.place", json!({"item":item,"track":"A2","video":false,"time":0,"sourceIn":0,"duration":length})));
    }
    let script = scratch.join("assembly.jsonl");
    let placed = execute(cli, &project, &script, &steps, true).await?;
    let mut video_ids = Vec::new();
    let mut audio_ids = Vec::new();
    for ((_, _, audio), result) in expected.iter().zip(&placed) {
        let clips = result["clips"].as_array().context("FilmCraft did not return placed clips")?;
        anyhow::ensure!(clips.len() == 1 + usize::from(*audio), "FilmCraft returned the wrong number of linked clips");
        video_ids.push(native_id(&clips[0])?);
        audio_ids.push(if *audio { Some(native_id(&clips[1])?) } else { None });
    }
    let music_id = if music.is_some() {
        let clips = placed.last().and_then(|result| result["clips"].as_array()).filter(|clips| clips.len() == 1)
            .context("FilmCraft did not place the music")?;
        Some(native_id(&clips[0])?)
    } else { None };

    // Keep the published copy next to its registered path, so relative footage
    // references resolve identically before and after publication.
    let native = tempfile::Builder::new().prefix(".rough-cut-").suffix(".fcproj").tempfile_in(project_dir)?.into_temp_path();
    let destination = path_arg(&native)?;
    let mut steps = vec![("clip.fitToFrame", json!({"clips":video_ids}))];
    if let Some(clip) = music_id {
        steps.push(("clip.audioGain", json!({"clips":[clip],"mode":"set","db":MUSIC_GAIN})));
    }
    steps.push(("file.saveCopy", json!({"path":destination})));
    let saved = execute(cli, &project, &script, &steps, false).await?;
    let bytes = fs::metadata(&native).await?.len();
    anyhow::ensure!(bytes > 0 && saved.last().is_some_and(|result| result["bytes"] == bytes && result["path"] == destination),
        "FilmCraft did not save a native project copy");
    let sequence = filmcraft::inspect(config, &native).await?;
    anyhow::ensure!(sequence["id"] == sequence_id && sequence_spec(&sequence)? == (input.spec, duration),
        "saved sequence dimensions, rate or duration do not match the plan");
    let video = track_items(&sequence["video"], 1)?;
    let audio = track_items(&sequence["audio"], 2)?;
    anyhow::ensure!(video[0].len() == expected.len() && audio[0].len() == audio_ids.iter().flatten().count()
        && audio[1].len() == usize::from(music_id.is_some()), "saved tracks do not have the expected clips");
    let mut partners = audio[0].iter();
    let scales = saved[0]["clips"].as_array().context("FilmCraft did not report fitted scales")?;
    for (i, &(placement, item, _)) in expected.iter().enumerate() {
        let clip = &video[0][i];
        verify_clip(clip, video_ids[i], item, placement.start, placement.source_in, placement.duration)?;
        let fitted = scales.iter().find(|scale| scale["clip"] == video_ids[i]).and_then(|scale| scale["scale"].as_f64());
        let actual = clip["effects"].as_array().into_iter().flatten().find(|effect| effect["effect"] == "motion")
            .and_then(|effect| effect["params"]["scale"]["value"].as_str())
            .and_then(|value| value.strip_prefix("Float(")?.strip_suffix(')')?.parse::<f64>().ok());
        anyhow::ensure!(fitted.zip(actual).is_some_and(|(fit, saved)| fit > 0.0 && (fit - saved).abs() < 0.01),
            "FilmCraft did not save the fitted clip scale");
        if let Some(id) = audio_ids[i] {
            let audio_clip = partners.next().context("missing source audio")?;
            verify_clip(audio_clip, id, item, placement.start, placement.source_in, placement.duration)?;
            anyhow::ensure!(clip["link"].as_u64().is_some() && clip["link"] == audio_clip["link"], "source audio is not linked");
        } else {
            anyhow::ensure!(clip["link"].is_null(), "silent video has an unexpected linked clip");
        }
    }
    if let (Some(((item, _), length)), Some(id)) = (music, music_id) {
        let clip = &audio[1][0];
        verify_clip(clip, id, item, 0, 0, length)?;
        anyhow::ensure!(clip["gainDb"].as_f64() == Some(MUSIC_GAIN) && clip["link"].is_null(), "music gain or link is incorrect");
    }
    let source_audio_clip_ids = audio_ids.into_iter().flatten().collect::<Vec<_>>();
    let clip_ids = video_ids.iter().chain(&source_audio_clip_ids).copied().chain(music_id);
    anyhow::ensure!(clip_ids.collect::<BTreeSet<_>>().len() == video[0].len() + audio[0].len() + audio[1].len(), "non-unique clip IDs");
    let preview = scratch.join("preview.png");
    let export = scratch.join("final.mp4");
    render_outputs(config, &native, &preview, &export, input.spec, duration).await?;
    Ok(StagedCut { native, preview, export, verified: VerifiedCut {
        sequence_id, duration_ticks: duration, duration_frames: input.spec.frames, video_clip_ids: video_ids,
        source_audio_clip_ids, music_clip_id: music_id,
    } })
}

async fn execute(cli: &Path, project: &str, script: &Path, steps: &[(&str, Value)], save: bool) -> anyhow::Result<Vec<Value>> {
    let mut bytes = Vec::new();
    for (id, params) in steps {
        serde_json::to_writer(&mut bytes, &json!({"id":id,"params":params}))?;
        bytes.push(b'\n');
    }
    fs::write(script, bytes).await?;
    let mut args = vec!["--project".into(), project.into()];
    if save { args.push("--save".into()); }
    args.extend(["run".into(), path_arg(script)?]);
    let receipts = run_json_lines(cli, &args).await?;
    anyhow::ensure!(receipts.len() == steps.len(), "FilmCraft returned incomplete assembly receipts");
    receipts.into_iter().zip(steps).enumerate().map(|(index, (receipt, (id, _)))| {
        anyhow::ensure!(receipt["ok"] == true && receipt["id"] == *id && receipt["line"] == index + 1,
            "FilmCraft did not execute assembly step {}", index + 1);
        receipt.get("result").cloned().context("FilmCraft returned no assembly result")
    }).collect()
}

fn track_items(tracks: &Value, count: usize) -> anyhow::Result<Vec<&[Value]>> {
    let tracks = tracks.as_array().filter(|tracks| tracks.len() == count).context("unexpected track count")?;
    tracks.iter().map(|track| {
        anyhow::ensure!(track["enabled"] == true && track["muted"] == false && track["locked"] == false,
            "saved track is not enabled and editable");
        track["items"].as_array().map(Vec::as_slice).context("FilmCraft did not return track items")
    }).collect()
}

fn verify_clip(clip: &Value, id: u64, item: u64, start: i64, source_in: i64, duration: i64) -> anyhow::Result<()> {
    anyhow::ensure!(clip["clip"] == id && clip["item"] == item && clip["start"] == start && clip["end"] == start + duration
        && clip["sourceIn"] == source_in && clip["sourceOut"] == source_in + duration && clip["enabled"] == true
        && clip["reverse"] == false && clip["speed"].as_f64() == Some(1.0), "saved clip does not match the requested source range");
    Ok(())
}

fn native_id(value: &Value) -> anyhow::Result<u64> {
    value.as_u64().filter(|&id| id > 0).context("invalid FilmCraft ID")
}

fn path_arg(path: &Path) -> anyhow::Result<String> {
    Ok(path.to_str().context("FilmCraft requires a Unicode path")?.into())
}
