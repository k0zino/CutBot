use std::path::Path;

use serde_json::{json, Value};

use crate::{adapters::process::{run, run_json, run_json_lines}, config::Config, domain::{Artifact, AudioItem, MarkerRequest, StylePreset, TICKS_PER_SECOND}};

pub struct FilmCraftInput<'a> {
    pub project_dir: &'a Path,
    pub name: &'a str,
    pub preset: &'a StylePreset,
    pub source: &'a Path,
    pub title_movie: &'a Path,
    pub music: &'a AudioItem,
    pub sfx: &'a AudioItem,
    pub cutecube_movie: Option<&'a Path>,
    pub cutecube_duration_ticks: Option<i64>,
}

pub struct FilmCraftOutput {
    pub project: Artifact,
    pub preview: Artifact,
    pub export: Artifact,
    pub clip_count: usize,
}

pub async fn create_project(config: &Config, input: FilmCraftInput<'_>) -> anyhow::Result<FilmCraftOutput> {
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
    if let Some(path) = input.cutecube_movie { imports.push(path.to_path_buf()); }
    let mut import_args = strings(&["--project", &fcproj.to_string_lossy(), "--save", "import"]);
    import_args.extend(imports.iter().map(|path| path.to_string_lossy().into_owned()));
    let imported = run_json(cli, &import_args).await?;
    let items = imported["items"].as_array().cloned().unwrap_or_default();
    if items.len() != imports.len() {
        anyhow::bail!("FilmCraft imported {} items, expected {}", items.len(), imports.len());
    }

    let duration = input.preset.duration_ticks();
    let title_duration = 4 * TICKS_PER_SECOND;
    let cutecube_start = 3 * TICKS_PER_SECOND;
    let mut steps = vec![
        json!({"id":"timeline.place","params":{"item":items[0],"track":"V1","audioTrack":"A1","seconds":0,"duration":duration,"matchSequence":false}}),
        json!({"id":"timeline.place","params":{"item":items[1],"track":"V2","seconds":0,"duration":title_duration,"audio":false}}),
        json!({"id":"timeline.place","params":{"item":items[2],"track":"A2","seconds":0,"video":false}}),
        json!({"id":"timeline.place","params":{"item":items[3],"track":"A3","seconds":0.5,"video":false}}),
        json!({"id":"markers.add","params":{"target":"program","time":0,"name":"EffectCraft 片头","comment":"打开 title.ecproj 可继续编辑文字、关键帧与效果","color":input.preset.title.accent,"author":"CutBot"}}),
    ];
    if input.cutecube_movie.is_some() {
        let cutecube_duration = input.cutecube_duration_ticks.unwrap_or(duration - cutecube_start).min(duration - cutecube_start);
        steps.push(json!({"id":"timeline.place","params":{"item":items[4],"track":"V3","seconds":3,"duration":cutecube_duration,"audio":false}}));
        steps.push(json!({"id":"markers.add","params":{"target":"program","time":cutecube_start,"name":"CuteCube 动效","comment":"由 CuteCube MCP 渲染的透明动效素材","color":"#59D9FF","author":"CutBot"}}));
    }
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

    refresh_outputs(config, &fcproj, &preview, &export).await?;
    let sequence = run_json(cli, &strings(&["--project", &fcproj.to_string_lossy(), "inspect", "sequence"])).await?;
    let clip_count = sequence["video"].as_array().into_iter().flatten()
        .chain(sequence["audio"].as_array().into_iter().flatten())
        .filter_map(|track| track["items"].as_array().map(Vec::len)).sum();

    Ok(FilmCraftOutput {
        project: Artifact {
            role: "filmcraft".into(), provider: "filmcraft".into(), path: fcproj,
            metadata: [("sequence".into(), "Main".into())].into_iter().collect(),
        },
        preview: Artifact { role: "preview_image".into(), provider: "filmcraft".into(), path: preview, metadata: Default::default() },
        export: Artifact { role: "preview_video".into(), provider: "filmcraft".into(), path: export, metadata: Default::default() },
        clip_count,
    })
}

pub async fn inspect(config: &Config, project: &Path) -> anyhow::Result<Value> {
    let cli = config.filmcraft_cli()?;
    run_json(cli, &strings(&["--project", &project.to_string_lossy(), "inspect", "sequence"])).await
}

pub async fn refresh_outputs(config: &Config, project: &Path, preview: &Path, export: &Path) -> anyhow::Result<()> {
    let cli = config.filmcraft_cli()?;
    run(cli, &strings(&[
        "--project", &project.to_string_lossy(), "render", "--seconds", "1.5", "--scale", "1",
        "--out", &preview.to_string_lossy(),
    ])).await?;
    run_json(cli, &strings(&[
        "--project", &project.to_string_lossy(), "export", &export.to_string_lossy(),
        "--format", "h264", "--scale", "1", "--quality", "75",
    ])).await?;
    Ok(())
}

pub async fn add_marker(config: &Config, project: &Path, marker: &MarkerRequest) -> anyhow::Result<Value> {
    let cli = config.filmcraft_cli()?;
    run_json(cli, &strings(&[
        "--project", &project.to_string_lossy(), "--save", "exec", "markers.add",
        &json!({"target":"program","time":marker.ticks,"name":marker.name,"comment":marker.comment,"author":"CutBot Human Review","color":"#FFB86C"}).to_string(),
    ])).await
}

fn strings(args: &[&str]) -> Vec<String> { args.iter().map(|arg| (*arg).to_owned()).collect() }
