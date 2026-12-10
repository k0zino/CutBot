use std::{collections::BTreeSet, path::{Path, PathBuf}};

use anyhow::Context;
use serde_json::{Value, json};
use tokio::fs;

use super::{filmcraft::{self, sequence_spec}, media, process::{run, run_json, run_json_lines}, rough_cut_media};
use crate::{config::Config, time::TICKS_PER_SECOND};

const TRACK: &str = "CutBot AI 旁白";

pub struct Placement {
    pub path: PathBuf,
    pub start: i64,
    pub duration: i64,
}

pub fn saved_sequence(project: &Value, id: u64) -> anyhow::Result<&Value> {
    let sequence = &project["project"]["items"][id.to_string()]["kind"]["Sequence"];
    anyhow::ensure!(sequence["video_tracks"].is_array() && sequence["audio_tracks"].is_array(),
        "无法读取 FilmCraft 时间线以核对旁白");
    Ok(sequence)
}

pub async fn stage(
    config: &Config, native: &Path, movie: &Path, staged: &Path, mixed: &Path, work: &Path,
    placements: &[Placement], owned_track: Option<u64>, owned_files: &BTreeSet<&str>,
) -> anyhow::Result<u64> {
    let cli = config.filmcraft_cli()?;
    let inspect = filmcraft::inspect(config, native).await?;
    let (spec, duration) = sequence_spec(&inspect)?;
    let sequence_id = inspect["id"].as_u64().context("FilmCraft did not return a sequence ID")?;
    let source: Value = serde_json::from_slice(&fs::read(native).await?)?;
    let before = saved_sequence(&source, sequence_id)?;
    let audio = inspect["audio"].as_array().context("FilmCraft did not return audio tracks")?;
    let old_track = owned_track.and_then(|id| audio.iter().find(|track| track["id"] == id));
    let old_clips = if let Some(track) = old_track {
        let items = track["items"].as_array().context("FilmCraft did not return track clips")?;
        anyhow::ensure!(track["name"] == TRACK && track["locked"] == false
            && track["transitions"].as_array().is_some_and(Vec::is_empty)
            && items.iter().all(|c| c["link"].is_null() && c["name"].as_str().is_some_and(|name| owned_files.contains(name))),
            "旁白轨包含人工改动或其他素材。请在 FilmCraft 检查后再试听。");
        items.iter().map(|clip| clip["clip"].as_u64().context("FilmCraft did not return a clip ID"))
            .collect::<anyhow::Result<Vec<_>>>()?
    } else { Vec::new() };
    if !placements.is_empty() {
        anyhow::ensure!(audio.iter().all(|track| track["solo"] != true || Some(&track["id"]) == old_track.map(|t| &t["id"])),
            "有其他音轨处于独奏状态。请在 FilmCraft 取消独奏后更新画面。");
        if let Some(track) = old_track {
            anyhow::ensure!(track["enabled"] == true && track["muted"] == false && track["solo"] == false,
                "请先在 FilmCraft 启用旁白轨并关闭静音或独奏，再更新画面。");
        }
    }

    fs::copy(native, staged).await?;
    let project = unicode_path(staged)?;
    let mut steps = Vec::new();
    let track = if let Some(old) = old_track {
        old["id"].as_u64().context("FilmCraft did not return an audio track ID")?
    } else {
        anyhow::ensure!(!placements.is_empty(), "当前没有可移除的旁白");
        let after = if audio.is_empty() { "first".into() } else { format!("A{}", audio.len()) };
        let params = json!({"video":0,"audio":1,"audioAfter":after});
        let result = run_json(cli, &["--project".into(), project.clone(), "--save".into(), "exec".into(),
            "sequence.addTracks".into(), params.to_string()]).await?;
        let track = result["audio"][0].as_u64().context("FilmCraft did not add an audio track")?;
        steps.push(json!({"id":"timeline.setTrack","params":{"track":track,"name":TRACK}}));
        track
    };
    if !old_clips.is_empty() {
        steps.push(json!({"id":"timeline.delete","params":{"clips":old_clips,"ripple":false}}));
    }
    // Reuse imports when only placement changed or a line was kept from the previous mix.
    let tree = run_json(cli, &["--project".into(), project.clone(), "inspect".into(), "project".into()]).await?;
    let nodes = tree["root"]["children"].as_array().context("FilmCraft did not report the media bin")?;
    let mut expected = Vec::new();
    for placement in placements {
        let name = placement.path.file_name().and_then(|name| name.to_str()).context("Invalid WAV name")?;
        let item = if let Some(node) = nodes.iter().find(|node| node["type"] == "Audio" && node["name"] == name) {
            node["item"].as_u64()
        } else {
            let imported = run_json(cli, &["--project".into(), project.clone(), "--save".into(),
                "import".into(), unicode_path(&placement.path)?]).await?;
            anyhow::ensure!(imported["errors"].as_array().is_some_and(Vec::is_empty), "FilmCraft failed to import narration WAV");
            imported["items"][0].as_u64()
        }.context("FilmCraft did not return an import ID")?;
        expected.push(item);
        steps.push(json!({"id":"timeline.place","params":{"item":item,"track":track,"time":placement.start,
            "sourceIn":0,"duration":placement.duration,"insert":false,"video":false,"audio":true}}));
    }
    anyhow::ensure!(!steps.is_empty(), "当前没有可移除的旁白");
    let script = work.join("voice-placement.jsonl");
    let mut lines = Vec::new();
    for step in &steps {
        serde_json::to_writer(&mut lines, step)?;
        lines.push(b'\n');
    }
    fs::write(&script, lines).await?;
    let receipts = run_json_lines(cli, &["--project".into(), project.clone(), "--save".into(),
        "run".into(), unicode_path(&script)?]).await?;
    anyhow::ensure!(receipts.len() == steps.len() && receipts.iter().all(|line| line["ok"] == true),
        "FilmCraft did not complete each narration command");

    let saved: Value = serde_json::from_slice(&fs::read(staged).await?)?;
    let mut after = saved_sequence(&saved, sequence_id)?.clone();
    let after_tracks = after["audio_tracks"].as_array_mut().context("FilmCraft saved no audio tracks")?;
    let index = after_tracks.iter().position(|entry| entry["id"] == track).context("FilmCraft did not save the narration track")?;
    let mut voice = after_tracks.remove(index);
    let voice_clips = voice["items"].as_array().context("FilmCraft did not save the narration clips")?;
    anyhow::ensure!(voice["name"] == TRACK && voice_clips.len() == placements.len(), "FilmCraft saved the wrong narration track");
    for ((clip, placement), item) in voice_clips.iter().zip(placements).zip(expected) {
        anyhow::ensure!(clip["item"] == item && clip["start"] == placement.start && clip["duration"] == placement.duration
            && clip["source_in"] == 0 && clip["enabled"] == true && clip["link"].is_null(),
            "FilmCraft did not save the complete line at its confirmed position");
        let saved_name = saved["project"]["items"][item.to_string()]["kind"]["Media"]["media"]["File"]["path"]
            .as_str().context("FilmCraft did not save a WAV file reference")?;
        let path = native.parent().context("Missing project directory")?.join(saved_name);
        anyhow::ensure!(fs::canonicalize(path).await? == placement.path, "FilmCraft linked a different voice file");
    }
    if old_track.is_some() {
        voice["items"] = before["audio_tracks"][index]["items"].clone();
        after_tracks.insert(index, voice);
    }
    anyhow::ensure!(&after == before, "FilmCraft changed other video, audio or caption settings");
    anyhow::ensure!(sequence_spec(&filmcraft::inspect(config, staged).await?)? == (spec, duration),
        "FilmCraft changed the duration, frame rate or picture settings");

    render_mix(config, staged, movie, mixed, work).await?;
    Ok(track)
}

pub(super) async fn render_mix(config: &Config, native: &Path, movie: &Path, mixed: &Path, work: &Path) -> anyhow::Result<()> {
    let (spec, duration) = sequence_spec(&filmcraft::inspect(config, native).await?)?;
    let wave = work.join("mixed.wav");
    let rendered = run_json(config.filmcraft_cli()?, &["--project".into(), unicode_path(native)?, "export".into(), unicode_path(&wave)?,
        "--format".into(), "wav".into(), "--range".into(), "entire".into()]).await?;
    anyhow::ensure!(rendered["offlineMedia"].as_array().is_some_and(Vec::is_empty), "FilmCraft reported offline sources");
    let args = [
        "-hide_banner", "-loglevel", "error", "-xerror", "-nostdin", "-i", &unicode_path(movie)?,
        "-i", &unicode_path(&wave)?, "-map", "0:v:0", "-map", "1:a:0", "-map_metadata", "0",
        "-c:v", "copy", "-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart", "-y", &unicode_path(mixed)?,
    ].map(str::to_owned);
    run(&config.ffmpeg, &args).await?;
    media::verify_export(config, mixed, spec).await?;
    let audio = run_json(&config.ffprobe, &[
        "-v".into(), "error".into(), "-select_streams".into(), "a:0".into(),
        "-show_entries".into(), "stream=duration_ts,time_base,start_pts".into(), "-of".into(), "json".into(),
        unicode_path(mixed)?,
    ]).await?;
    let audio = &audio["streams"][0];
    let audio_ticks = rough_cut_media::duration_ticks(audio).context("混音 MP4 未报告有效音频时长")?;
    // Allow one AAC frame for encoder/muxer padding, never a timeline-length mismatch.
    anyhow::ensure!(audio["start_pts"] == 0 && (audio_ticks - duration).abs() <= TICKS_PER_SECOND * 1024 / 44_100,
        "混音 MP4 的音轨和画面长度不一致");
    // An audio-only pass must not modify even one encoded picture packet.
    let hash = |path: &Path| -> anyhow::Result<Vec<String>> {
        Ok(["-v", "error", "-xerror", "-i", &unicode_path(path)?, "-map", "0:v:0", "-c:v", "copy",
            "-f", "hash", "-hash", "sha256", "pipe:1"].map(str::to_owned).into())
    };
    let original_args = hash(movie)?;
    let remuxed_args = hash(mixed)?;
    let (original, remuxed) = tokio::try_join!(run(&config.ffmpeg, &original_args), run(&config.ffmpeg, &remuxed_args))?;
    anyhow::ensure!(original.stdout.starts_with(b"SHA256=") && original.stdout == remuxed.stdout,
        "混音导致成片画面发生变化");
    Ok(())
}

fn unicode_path(path: &Path) -> anyhow::Result<String> {
    Ok(path.to_str().context("FilmCraft requires a Unicode path")?.to_owned())
}
