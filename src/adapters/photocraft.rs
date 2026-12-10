use std::path::Path;

use serde_json::{Value, json};
use tokio::fs;

use crate::{adapters::{cover_media::{Failure, HEIGHT, MAX_NATIVE_BYTES, WIDTH, output}, process::headless}, config::Config};

const UNAVAILABLE: Failure = Failure::Unavailable("PhotoCraft CLI");
const NATIVE: Failure = Failure::Native("PhotoCraft");

pub async fn compose(config: &Config, background: &Path, document: &Path, title: &str, background_name: &str) -> Result<(), Failure> {
    let mut command = headless(config.photocraft.cli().map_err(|_| UNAVAILABLE)?);
    command.arg("run").arg(background).arg("--no-gpu");
    for (id, params) in [
        ("layer.new.layerFromBackground", json!({})),
        ("layer.setProps", json!({"name":background_name})),
        ("layer.newFillLayer.gradient", json!({"from":"#101820","to":"#101820","angle":90,"transparency":[[0,92],[0.46,62],[1,0]]})),
        ("layer.setProps", json!({"name":"Title contrast"})),
        ("type.create", json!({"name":"Cover title","text":title,"x":80,"y":606,"size":59,"color":"#ffffff"})),
    ] {
        command.args(["--cmd", id, "--params"]).arg(params.to_string());
    }
    command.arg("--out").arg(document);
    output(command, 30, NATIVE).await?;
    // Reopen the actual .pcraft; do not infer success from the command exit code.
    let info = inspect(config, document).await?;
    let layers = info["layers"].as_array().ok_or(NATIVE)?;
    if layers.len() != 3
        || !layers.iter().zip([("Cover title", "Type"), ("Title contrast", "Fill"), (background_name, "Pixel")])
            .all(|(layer, (name, kind))| layer["name"] == name && layer["kind"] == kind && layer["visible"] == true)
        || layers[0]["text"]["text"] != title || layers[2]["bounds"] != json!([0, 0, WIDTH, HEIGHT]) {
        return Err(NATIVE);
    }
    let bounds = layers[0]["bounds"].as_array().and_then(|values| {
        if let [x, y, w, h] = values.as_slice() { Some((x.as_i64()?, y.as_i64()?, w.as_i64()?, h.as_i64()?)) } else { None }
    });
    if !bounds.is_some_and(|(x, y, w, h)| x >= 0 && y >= 0 && x < WIDTH && y < HEIGHT && w > 0 && h > 0 && w <= WIDTH - x && h <= HEIGHT - y) {
        return Err(Failure::TextLayout);
    }
    Ok(())
}

async fn inspect(config: &Config, document: &Path) -> Result<Value, Failure> {
    let cli = config.photocraft.cli().map_err(|_| UNAVAILABLE)?;
    let meta = fs::symlink_metadata(document).await.map_err(|_| NATIVE)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_NATIVE_BYTES { return Err(NATIVE); }
    let mut command = headless(cli);
    command.args(["info", "--compact"]).arg(document);
    let bytes = output(command, 15, NATIVE).await?;
    let info: Value = serde_json::from_slice(&bytes).map_err(|_| NATIVE)?;
    if info["width"] != WIDTH || info["height"] != HEIGHT { return Err(Failure::Image); }
    Ok(info)
}

pub async fn export(config: &Config, document: &Path, image: &Path, inspect_first: bool) -> Result<(), Failure> {
    if inspect_first { inspect(config, document).await?; }
    let mut command = headless(config.photocraft.cli().map_err(|_| UNAVAILABLE)?);
    command.arg("run").arg(document).args(["--no-gpu", "--metadata", "none", "--out"]).arg(image);
    output(command, 30, NATIVE).await?;
    Ok(())
}
