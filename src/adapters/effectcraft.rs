use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    adapters::{native_mcp::{self, Transport}, process::{run, run_json}},
    config::Config, domain::{Artifact, StylePreset}, engine_budget::{self, Engine}, store::atomic_json,
};

#[derive(Deserialize, Serialize)]
pub struct EffectCraftOutput {
    pub project: Artifact,
    pub movie: Artifact,
    pub preview: Artifact,
    pub highlight: Option<Artifact>,
}

const HIGHLIGHT_COMP: &str = "CutBot Highlight";
const HIGHLIGHT_LAYER: &str = "Highlight";

pub async fn create_title(
    config: &Config,
    project_dir: &Path,
    preset: &StylePreset,
    requested_title: &str,
    highlight_text: Option<&str>,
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
    if let Some(text) = highlight_text {
        let count = text.chars().count().max(1) as u32;
        let size = (height * 8 / 100).min(width * 82 / 100 / count).max(1);
        commands.extend([
            json!({"command":"comp.new","params":{"name":HIGHLIGHT_COMP,"width":width,"height":height,"frameRate":preset.canvas.frame_rate.as_f64(),"duration":3}}),
            json!({"command":"layer.newText","params":{"name":HIGHLIGHT_LAYER,"text":text,"position":[center_x,height * 79 / 100],"size":size,
                "fill":style.text,"stroke":"#0C1118","strokeWidth":2,"applyStroke":true,"justify":"center","fauxBold":true}}),
            json!({"command":"prop.addKey","params":{"layer":HIGHLIGHT_LAYER,"path":"transform/opacity","time":0,"timeBase":"comp","value":0}}),
            json!({"command":"prop.addKey","params":{"layer":HIGHLIGHT_LAYER,"path":"transform/opacity","time":0.25,"timeBase":"comp","value":100}}),
            json!({"command":"prop.addKey","params":{"layer":HIGHLIGHT_LAYER,"path":"transform/opacity","time":2.75,"timeBase":"comp","value":100}}),
            json!({"command":"prop.addKey","params":{"layer":HIGHLIGHT_LAYER,"path":"transform/opacity","time":3,"timeBase":"comp","value":0}}),
            json!({"command":"comp.open","params":{"comp":TITLE_COMP}}),
        ]);
    }
    commands.push(json!({"command":"file.saveAs","params":{"path":ecproj}}));
    atomic_json(&command_file, &commands).await?;

    run_json(cli, &strings(&[
        "--empty", "run", "--commands", &command_file.to_string_lossy(), "--json",
    ])).await?;
    render_project(config, &ecproj, &movie, &preview).await?;
    let highlight = if let Some(text) = highlight_text {
        let property = run_json(cli, &strings(&["--project", &ecproj.to_string_lossy(), "get", HIGHLIGHT_COMP, HIGHLIGHT_LAYER, TITLE_PROPERTY, "--json"])).await?;
        anyhow::ensure!(property["value"].as_str() == Some(text), "EffectCraft did not save the highlight text");
        let path = project_dir.join("highlight-alpha.mov");
        render_highlight(config, &ecproj, &path).await?;
        Some(Artifact {
            role: "effectcraft_highlight".into(), provider: "effectcraft".into(), path,
            metadata: [("composition".into(), HIGHLIGHT_COMP.into())].into_iter().collect(),
        })
    } else { None };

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
        highlight,
    })
}

pub async fn inspect(config: &Config, project: &Path) -> anyhow::Result<serde_json::Value> {
    let cli = config.effectcraft_cli()?;
    run_json(cli, &strings(&["--project", &project.to_string_lossy(), "info", "--json"])).await
}

pub async fn inspect_via(config: &Config, project: &Path, transport: Transport) -> anyhow::Result<Value> {
    match transport {
        Transport::Cli => inspect(config, project).await,
        Transport::Mcp => native_mcp::call(config.effectcraft_cli()?, project, "doc_inspect", json!({})).await,
    }
}

pub async fn check_footage(config: &Config, project: &Path) -> anyhow::Result<Value> {
    let cli = config.effectcraft_cli()?;
    let result = run_json(cli, &strings(&[
        "--project", &project.to_string_lossy(), "exec", "footage.check", "--params", r#"{"wait":true}"#, "--json",
    ])).await?;
    let checked = result["checked"].as_u64().ok_or_else(|| anyhow::anyhow!("EffectCraft did not report checked footage"))?;
    let missing = result["missing"].as_u64().ok_or_else(|| anyhow::anyhow!("EffectCraft did not report missing footage"))?;
    Ok(json!({"checked":checked,"missing":missing}))
}

const TITLE_COMP: &str = "CutBot Title";
const TITLE_LAYER: &str = "Title";
const TITLE_PROPERTY: &str = "text/sourceText";

/// Limit in-app editing to the unambiguous, non-animated generated title.
pub async fn editable_title(config: &Config, project: &Path, info: &Value, transport: Transport) -> anyhow::Result<Option<String>> {
    let comp = &info["activeComp"];
    let mut matches = comp["layers"].as_array().into_iter().flatten().filter(|layer| layer["name"] == TITLE_LAYER);
    if comp["name"] != TITLE_COMP || !matches.next().is_some_and(|layer| layer["type"] == "Text") || matches.next().is_some() {
        return Ok(None);
    }
    let cli = config.effectcraft_cli()?;
    let property = match transport {
        Transport::Cli => run_json(cli, &strings(&[
            "--project", &project.to_string_lossy(), "get", TITLE_COMP, TITLE_LAYER, TITLE_PROPERTY, "--json",
        ])).await?,
        Transport::Mcp => native_mcp::call(cli, project, "get_property", json!({
            "comp":TITLE_COMP,"layer":TITLE_LAYER,"path":TITLE_PROPERTY
        })).await?,
    };
    Ok((property["animated"] == false && property["expression"].is_null())
        .then(|| property["value"].as_str().map(str::to_owned)).flatten())
}

pub async fn stage_title(config: &Config, source: &Path, staged: &Path, text: &str) -> anyhow::Result<()> {
    run_json(config.effectcraft_cli()?, &strings(&[
        "--project", &source.to_string_lossy(), "--save-as", &staged.to_string_lossy(),
        "exec", "layer.setText", "--params", &json!({"layer":TITLE_LAYER,"text":text}).to_string(), "--json",
    ])).await?;
    let info = inspect(config, staged).await?;
    let saved = editable_title(config, staged, &info, Transport::Cli).await?;
    anyhow::ensure!(saved.as_deref() == Some(text), "EffectCraft did not save the requested title");
    Ok(())
}

async fn render_alpha(config: &Config, ecproj: &Path, comp: &str, movie: &Path) -> anyhow::Result<()> {
    run(config.effectcraft_cli()?, &strings(&[
        "--project", &ecproj.to_string_lossy(), "render", "--comp", comp,
        "--out", &movie.to_string_lossy(), "--format", "prores", "--channels", "rgba",
        "--prores", "4444", "--audio", "off", "--json",
    ])).await?;
    Ok(())
}

pub async fn render_highlight(config: &Config, ecproj: &Path, movie: &Path) -> anyhow::Result<()> {
    engine_budget::render(&config.data_dir, Engine::EffectCraft, render_alpha(config, ecproj, HIGHLIGHT_COMP, movie)).await
}

pub async fn render_project(config: &Config, ecproj: &Path, movie: &Path, preview: &Path) -> anyhow::Result<()> {
    engine_budget::render(&config.data_dir, Engine::EffectCraft, async {
        render_alpha(config, ecproj, TITLE_COMP, movie).await?;
        run(config.effectcraft_cli()?, &strings(&[
            "--project", &ecproj.to_string_lossy(), "render-frame", "--comp", TITLE_COMP,
            "--time", "1.5", "--max-side", "960", "--transparent",
            "--out", &preview.to_string_lossy(), "--json",
        ])).await?;
        Ok(())
    }).await
}

fn strings(args: &[&str]) -> Vec<String> { args.iter().map(|arg| (*arg).to_owned()).collect() }
