use std::path::Path;

use serde_json::json;

use crate::{adapters::process::{run, run_json}, config::Config, domain::{Artifact, StylePreset}, store::atomic_json};

pub struct EffectCraftOutput {
    pub project: Artifact,
    pub movie: Artifact,
    pub preview: Artifact,
}

pub async fn create_title(
    config: &Config,
    project_dir: &Path,
    preset: &StylePreset,
    requested_title: &str,
) -> anyhow::Result<EffectCraftOutput> {
    let cli = config.effectcraft_cli()?;
    let ecproj = project_dir.join("title.ecproj");
    let movie = project_dir.join("title-alpha.mov");
    let preview = project_dir.join("title-preview.png");
    let command_file = project_dir.join("effectcraft-commands.json");
    let title = if requested_title.trim().is_empty() { &preset.title.title } else { requested_title };
    let style = &preset.title;
    let width = preset.canvas.width;
    let height = preset.canvas.height;
    let center_x = width / 2;
    let title_y = (height as f64 * 0.46) as u32;
    let subtitle_y = (height as f64 * 0.63) as u32;
    let mut commands = vec![
        json!({"command":"comp.new","params":{
            "name":"CutBot Title", "width":width, "height":height,
            "frameRate":preset.canvas.frame_rate.as_f64(), "duration":4, "background":"#101527"
        }}),
        json!({"command":"layer.newText","params":{
            "name":"Title", "text":title, "position":[center_x,title_y], "size":style.title_size,
            "fill":style.accent, "justify":"center", "fauxBold":true
        }}),
        json!({"command":"layer.newText","params":{
            "name":"Subtitle", "text":style.subtitle, "position":[center_x,subtitle_y],
            "size":style.subtitle_size, "fill":style.text, "justify":"center", "tracking":80
        }}),
        json!({"command":"prop.addKey","params":{"layer":"Title","path":"transform/opacity","time":0,"timeBase":"comp","value":0}}),
        json!({"command":"prop.addKey","params":{"layer":"Title","path":"transform/opacity","time":0.5,"timeBase":"comp","value":100}}),
        json!({"command":"prop.addKey","params":{"layer":"Title","path":"transform/scale","time":0,"timeBase":"comp","value":[80,80]}}),
        json!({"command":"prop.addKey","params":{"layer":"Title","path":"transform/scale","time":0.8,"timeBase":"comp","value":[100,100]}}),
        json!({"command":"prop.addKey","params":{"layer":"Subtitle","path":"transform/opacity","time":0.3,"timeBase":"comp","value":0}}),
        json!({"command":"prop.addKey","params":{"layer":"Subtitle","path":"transform/opacity","time":1.0,"timeBase":"comp","value":100}}),
    ];
    if style.glow {
        commands.push(json!({"command":"effect.apply","params":{"layers":["Title"],"effect":"Glow"}}));
    }
    commands.push(json!({"command":"file.saveAs","params":{"path":ecproj}}));
    atomic_json(&command_file, &commands).await?;

    run_json(cli, &strings(&[
        "--empty", "run", "--commands", &command_file.to_string_lossy(), "--json",
    ])).await?;
    render_project(config, &ecproj, &movie, &preview).await?;

    Ok(EffectCraftOutput {
        project: Artifact {
            role: "effectcraft".into(), provider: "effectcraft".into(), path: ecproj,
            metadata: [("composition".into(), "CutBot Title".into())].into_iter().collect(),
        },
        movie: Artifact {
            role: "title_alpha".into(), provider: "effectcraft".into(), path: movie,
            metadata: [("channels".into(), "rgba".into()), ("codec".into(), "prores_4444".into())].into_iter().collect(),
        },
        preview: Artifact {
            role: "title_preview".into(), provider: "effectcraft".into(), path: preview,
            metadata: Default::default(),
        },
    })
}

pub async fn inspect(config: &Config, project: &Path) -> anyhow::Result<serde_json::Value> {
    let cli = config.effectcraft_cli()?;
    run_json(cli, &strings(&["--project", &project.to_string_lossy(), "info", "--json"])).await
}

pub async fn render_project(config: &Config, ecproj: &Path, movie: &Path, preview: &Path) -> anyhow::Result<()> {
    let cli = config.effectcraft_cli()?;
    run(cli, &strings(&[
        "--project", &ecproj.to_string_lossy(), "render", "--comp", "CutBot Title",
        "--out", &movie.to_string_lossy(), "--format", "prores", "--channels", "rgba",
        "--prores", "4444", "--audio", "off", "--json",
    ])).await?;
    run(cli, &strings(&[
        "--project", &ecproj.to_string_lossy(), "render-frame", "--comp", "CutBot Title",
        "--time", "1.5", "--max-side", "960", "--transparent",
        "--out", &preview.to_string_lossy(), "--json",
    ])).await?;
    Ok(())
}

fn strings(args: &[&str]) -> Vec<String> { args.iter().map(|arg| (*arg).to_owned()).collect() }
