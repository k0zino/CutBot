use std::path::Path;

use serde_json::{json, Value};

use crate::{
    adapters::{media::{self, ExportSpec}, process::{run, run_json, run_json_lines}},
    config::Config,
    domain::{Artifact, AudioItem, MarkerRequest, StylePreset},
    motion::HIGHLIGHT_START,
    time::TICKS_PER_SECOND,
};

pub struct FilmCraftInput<'a> {
    pub project_dir: &'a Path,
    pub name: &'a str,
    pub preset: &'a StylePreset,
    pub source: &'a Path,
    pub title_movie: &'a Path,
    pub music: &'a AudioItem,
    pub sfx: &'a AudioItem,
    pub highlight: Option<HighlightClip<'a>>,
}

pub struct HighlightClip<'a> {
    pub artifact: &'a Artifact,
    pub duration_ticks: Option<i64>,
    pub require_exact_duration: bool,
}

pub struct FilmCraftOutput {
    pub project: Artifact,
    pub preview: Artifact,
    pub export: Artifact,
    pub clip_count: usize,
    pub highlight: Option<Value>,
}

pub async fn create_project(config: &Config, input: FilmCraftInput<'_>) -> anyhow::Result<FilmCraftOutput> {
    let duration = input.preset.duration_ticks()?;
    let cli = config.filmcraft_cli()?;
    let fcproj = input.project_dir.join("timeline.fcproj");
    let preview = input.project_dir.join("preview.png");
    let export = input.project_dir.join("final.mp4");
    let commands_path = input.project_dir.join("filmcraft-commands.jsonl");
    let fps = input.preset.canvas.frame_rate.as_f64();

    run_json(cli, &strings(&[
        "--save-as", &fcproj.to_string_lossy(), "exec", "file.newProject", &format!("name={}", input.name),
    ])).await?;
    run_json(cli, &strings(&[
        "--project", &fcproj.to_string_lossy(), "--save", "exec", "file.newSequence",
        "name=Main", &format!("width={}", input.preset.canvas.width),
        &format!("height={}", input.preset.canvas.height), &format!("fps={fps}"),
        "video=3", "audio=3",
    ])).await?;

    let mut imports = vec![input.source.to_path_buf(), input.title_movie.to_path_buf(), input.music.path.clone(), input.sfx.path.clone()];
    if let Some(clip) = &input.highlight { imports.push(clip.artifact.path.clone()); }
    let mut import_args = strings(&["--project", &fcproj.to_string_lossy(), "--save", "import"]);
    import_args.extend(imports.iter().map(|path| path.to_string_lossy().into_owned()));
    let imported = run_json(cli, &import_args).await?;
    let items = imported["items"].as_array().cloned().unwrap_or_default();
    if items.len() != imports.len() {
        anyhow::bail!("FilmCraft imported {} items, expected {}", items.len(), imports.len());
    }

    let media = run_json(cli, &strings(&["--project", &fcproj.to_string_lossy(), "inspect", "project"])).await?;
    let title_duration = (4 * TICKS_PER_SECOND).min(duration);
    let sfx_start = TICKS_PER_SECOND / 2;
    let music_duration = bounded_duration(&media, &items[2], 0, duration)?;
    let sfx_duration = bounded_duration(&media, &items[3], sfx_start, duration)?;
    let mut steps = vec![
        json!({"id":"timeline.place","params":{"item":items[0],"track":"V1","audioTrack":"A1","time":0,"duration":duration,"matchSequence":false}}),
        json!({"id":"timeline.place","params":{"item":items[1],"track":"V2","time":0,"duration":title_duration,"audio":false}}),
        json!({"id":"timeline.place","params":{"item":items[2],"track":"A2","time":0,"duration":music_duration,"video":false}}),
        json!({"id":"timeline.place","params":{"item":items[3],"track":"A3","time":sfx_start,"duration":sfx_duration,"video":false}}),
        json!({"id":"markers.add","params":{"target":"program","time":0,"name":"EffectCraft 片头","comment":"打开 title.ecproj 可继续编辑文字、关键帧与效果","color":input.preset.title.accent,"author":"CutBot"}}),
    ];
    let highlight_duration = if let Some(clip) = &input.highlight {
        let available = bounded_duration(&media, &items[4], HIGHLIGHT_START, duration)?;
        let span = clip.duration_ticks.unwrap_or(available).min(available);
        anyhow::ensure!(span > 0, "highlight clip is empty");
        anyhow::ensure!(!clip.require_exact_duration || clip.duration_ticks == Some(span), "highlight does not fit the confirmed timeline range");
        let (name, comment) = if clip.artifact.provider == "cutecube" {
            ("CuteCube 动效", "由 CuteCube MCP 渲染的透明动效素材")
        } else {
            ("EffectCraft 亮点", "打开 title.ecproj 中的 CutBot Highlight 合成继续编辑")
        };
        steps.push(json!({"id":"timeline.place","params":{"item":items[4],"track":"V3","time":HIGHLIGHT_START,"duration":span,"audio":false}}));
        steps.push(json!({"id":"markers.add","params":{"target":"program","time":HIGHLIGHT_START,"name":name,"comment":comment,"color":"#59D9FF","author":"CutBot"}}));
        Some(span)
    } else { None };
    steps.push(json!({"id":"file.save","params":{}}));
    let source = steps.iter().map(|step| serde_json::to_string(step).unwrap()).collect::<Vec<_>>().join("\n") + "\n";
    tokio::fs::write(&commands_path, source).await?;
    let lines = run_json_lines(cli, &strings(&[
        "--project", &fcproj.to_string_lossy(), "--save", "run", &commands_path.to_string_lossy(),
    ])).await?;
    let base_clips = lines.first().and_then(|line| line["result"]["clips"].as_array()).cloned().unwrap_or_default();
    let music_clips = lines.get(2).and_then(|line| line["result"]["clips"].as_array()).cloned().unwrap_or_default();
    let sfx_clips = lines.get(3).and_then(|line| line["result"]["clips"].as_array()).cloned().unwrap_or_default();
    let mut gain_steps = vec![];
    if let Some(clip) = base_clips.get(1) {
        gain_steps.push(json!({"id":"clip.audioGain","params":{"clips":[clip],"mode":"set","db":-24}}));
    }
    if let Some(clip) = music_clips.first() {
        gain_steps.push(json!({"id":"clip.audioGain","params":{"clips":[clip],"mode":"set","db":input.preset.edit.music_gain_db}}));
    }
    if let Some(clip) = sfx_clips.first() {
        gain_steps.push(json!({"id":"clip.audioGain","params":{"clips":[clip],"mode":"set","db":input.preset.edit.sfx_gain_db}}));
    }
    if !gain_steps.is_empty() {
        let gain_path = input.project_dir.join("filmcraft-gain.jsonl");
        let source = gain_steps.iter().map(|step| serde_json::to_string(step).unwrap()).collect::<Vec<_>>().join("\n") + "\n";
        tokio::fs::write(&gain_path, source).await?;
        run(cli, &strings(&["--project", &fcproj.to_string_lossy(), "--save", "run", &gain_path.to_string_lossy()])).await?;
    }

    let sequence = inspect(config, &fcproj).await?;
    let (spec, native_duration) = sequence_spec(&sequence)?;
    let expected = ExportSpec {
        width: input.preset.canvas.width, height: input.preset.canvas.height,
        rate: input.preset.canvas.frame_rate, frames: input.preset.duration_frames,
    };
    anyhow::ensure!(spec == expected && native_duration == duration,
        "FilmCraft sequence does not match preset: expected {expected:?}, found {spec:?}");
    let clip_count: usize = sequence["video"].as_array().into_iter().flatten()
        .chain(sequence["audio"].as_array().into_iter().flatten())
        .filter_map(|track| track["items"].as_array().map(Vec::len)).sum();
    let expected_clips = if highlight_duration.is_some() { 6 } else { 5 };
    anyhow::ensure!(clip_count == expected_clips, "FilmCraft sequence has {clip_count} clips, expected {expected_clips}");
    let highlight = if let Some(span) = highlight_duration {
        let track = sequence["video"][2]["items"].as_array().ok_or_else(|| anyhow::anyhow!("FilmCraft did not report V3"))?;
        let clip = track.iter().find(|clip| clip["item"] == items[4] && clip["start"] == HIGHLIGHT_START
            && clip["end"] == HIGHLIGHT_START + span && clip["enabled"] == true)
            .ok_or_else(|| anyhow::anyhow!("FilmCraft did not place the expected highlight on V3"))?;
        Some(json!({"track":"V3","clip":clip["clip"],"start_ticks":clip["start"],"end_ticks":clip["end"]}))
    } else { None };
    render_outputs(config, &fcproj, &preview, &export, spec, native_duration).await?;

    Ok(FilmCraftOutput {
        project: Artifact {
            role: "filmcraft".into(), provider: "filmcraft".into(), path: fcproj,
            metadata: [("sequence".into(), "Main".into())].into_iter().collect(),
        },
        preview: Artifact { role: "preview_image".into(), provider: "filmcraft".into(), path: preview, metadata: Default::default() },
        export: Artifact { role: "preview_video".into(), provider: "filmcraft".into(), path: export, metadata: Default::default() },
        clip_count,
        highlight,
    })
}

pub async fn inspect(config: &Config, project: &Path) -> anyhow::Result<Value> {
    let cli = config.filmcraft_cli()?;
    run_json(cli, &strings(&["--project", &project.to_string_lossy(), "inspect", "sequence"])).await
}

fn bounded_duration(project: &Value, item: &Value, start: i64, end: i64) -> anyhow::Result<i64> {
    let source = project["root"]["children"].as_array().into_iter().flatten()
        .find(|node| &node["item"] == item)
        .and_then(|node| node["duration"].as_i64())
        .ok_or_else(|| anyhow::anyhow!("FilmCraft did not report the duration of imported item {item}"))?;
    let duration = source.min(end - start);
    anyhow::ensure!(duration > 0, "imported item {item} has no duration inside the preset timeline");
    Ok(duration)
}

pub(super) fn sequence_spec(sequence: &Value) -> anyhow::Result<(ExportSpec, i64)> {
    let settings = &sequence["settings"];
    let spec = (|| Some(ExportSpec {
        width: u32::try_from(settings["width"].as_u64()?).ok()?,
        height: u32::try_from(settings["height"].as_u64()?).ok()?,
        rate: serde_json::from_value(settings["frame_rate"].clone()).ok()?,
        frames: sequence["durationFrames"].as_i64()?,
    }))().ok_or_else(|| anyhow::anyhow!("FilmCraft inspect returned incomplete sequence settings"))?;
    let duration = sequence["duration"].as_i64().unwrap_or_default();
    anyhow::ensure!(duration > 0 && spec.frames > 0 && spec.width > 0 && spec.height > 0
        && spec.rate.num > 0 && spec.rate.den > 0, "FilmCraft sequence is empty or has invalid settings");
    Ok((spec, duration))
}

pub async fn refresh_outputs(config: &Config, project: &Path, preview: &Path, export: &Path) -> anyhow::Result<i64> {
    let (spec, duration) = sequence_spec(&inspect(config, project).await?)?;
    render_outputs(config, project, preview, export, spec, duration).await?;
    Ok(duration)
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Encoding {
    #[default]
    Legacy,
    Publish,
    Compact,
    Master,
    Limit { mib:u32 },
}

pub(super) async fn render_outputs(config: &Config, project: &Path, preview: &Path, export: &Path, spec: ExportSpec, duration: i64) -> anyhow::Result<()> {
    render_encoded(config,project,preview,export,spec,duration,Encoding::Legacy).await
}

pub(super) async fn render_encoded(config:&Config, project:&Path, preview:&Path, export:&Path,
    spec:ExportSpec, duration:i64, encoding:Encoding) -> anyhow::Result<()> {
    let cli = config.filmcraft_cli()?;
    let preview_time = if duration > 3 * TICKS_PER_SECOND / 2 { "1.5" } else { "0" };
    run(cli, &strings(&[
        "--project", &project.to_string_lossy(), "render", "--seconds", preview_time, "--scale", "1",
        "--out", &preview.to_string_lossy(),
    ])).await?;
    anyhow::ensure!(tokio::fs::metadata(preview).await?.len() > 0, "FilmCraft produced an empty preview");
    if matches!(encoding,Encoding::Legacy) {
        run_json(cli, &strings(&[
            "--project", &project.to_string_lossy(), "export", &export.to_string_lossy(),
            "--format", "h264", "--range", "entire", "--scale", "1", "--quality", "75",
        ])).await?;
    } else {
        let mut params = json!({"path":export,"format":"h264","range":"entire",
            "hardwareEncoding":"off","wait":true,"audio":true});
        if let Encoding::Limit{mib} = encoding {
            // Budget for muxing overhead and AAC. The actual bytes are the hard gate.
            let total = i128::from(mib)*1048576*8*i128::from(TICKS_PER_SECOND)/i128::from(duration)/1000;
            params["bitrateMode"]=json!("vbr2Pass");
            params["bitrateKbps"]=json!((total*90/100-384).clamp(64,100_000) as u32);
        } else {
            params["bitrateMode"]=json!("crf");
            params["crf"]=json!(match encoding { Encoding::Compact=>24,Encoding::Master=>14,_=>18 });
        }
        run_json(cli,&strings(&["--project",&project.to_string_lossy(),"exec","file.exportMedia",&params.to_string()])).await?;
    }
    media::verify_export(config, export, spec).await
}

pub async fn add_marker(config: &Config, project: &Path, marker: &MarkerRequest, author: &str) -> anyhow::Result<Value> {
    let cli = config.filmcraft_cli()?;
    let result = run_json(cli, &strings(&[
        "--project", &project.to_string_lossy(), "--save", "exec", "markers.add",
        &json!({"target":"program","time":marker.ticks,"name":marker.name,"comment":marker.comment,"author":author,"color":"#FFB86C"}).to_string(),
    ])).await?;
    let id = result["marker"].as_u64().ok_or_else(|| anyhow::anyhow!("FilmCraft did not return a marker ID"))?;
    let sequence = inspect(config, project).await?;
    let saved = sequence["markers"].as_array().into_iter().flatten().find(|saved| saved["id"] == id)
        .filter(|saved| saved["name"] == marker.name && saved["start"] == marker.ticks)
        .ok_or_else(|| anyhow::anyhow!("FilmCraft did not save the requested review marker"))?;
    Ok(saved.clone())
}

fn strings(args: &[&str]) -> Vec<String> { args.iter().map(|arg| (*arg).to_owned()).collect() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_music_and_sfx_without_padding_short_media() {
        let media = json!({"root":{"children":[
            {"item":2,"duration":9 * TICKS_PER_SECOND},
            {"item":3,"duration":TICKS_PER_SECOND / 4},
        ]}});
        let end = 6 * TICKS_PER_SECOND;
        let sfx = TICKS_PER_SECOND / 2;
        assert_eq!(bounded_duration(&media, &json!(2), 0, end).unwrap(), end);
        assert_eq!(bounded_duration(&media, &json!(2), sfx, end).unwrap(), end - sfx);
        assert_eq!(bounded_duration(&media, &json!(3), sfx, end).unwrap(), TICKS_PER_SECOND / 4);
        assert!(bounded_duration(&media, &json!(3), end, end).is_err());
    }
}
