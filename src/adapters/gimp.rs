use std::path::Path;

use serde::Serialize;
use tokio::fs;

use crate::{
    adapters::{cover_media::{Failure, HEIGHT, MAX_NATIVE_BYTES, WIDTH, output}, process::headless},
    config::Config,
};

const UNAVAILABLE: Failure = Failure::Unavailable("带 Python-Fu 的 GIMP 3");
const NATIVE: Failure = Failure::Native("GIMP");

#[derive(Serialize)]
struct Composition<'a> {
    background: &'a Path,
    background_name: &'a str,
    title: &'a str,
}

#[derive(Serialize)]
struct Batch<'a> {
    document: &'a Path,
    png: &'a Path,
    width: i64,
    height: i64,
    create: Option<Composition<'a>>,
}

pub async fn compose_and_export(
    config: &Config,
    background: &Path,
    document: &Path,
    title: &str,
    background_name: &str,
    png: &Path,
) -> Result<(), Failure> {
    batch(config, document, png, Some(Composition { background, background_name, title })).await
}

pub async fn export(config: &Config, document: &Path, png: &Path) -> Result<(), Failure> {
    let meta = fs::symlink_metadata(document).await.map_err(|_| NATIVE)?;
    if !meta.is_file() || meta.len() > MAX_NATIVE_BYTES { return Err(NATIVE); }
    batch(config, document, png, None).await
}

async fn batch(config: &Config, document: &Path, png: &Path, composition: Option<Composition<'_>>) -> Result<(), Failure> {
    let cli = config.gimp.cli().map_err(|_| UNAVAILABLE)?;
    let input = serde_json::to_string(&Batch { document, png, width: WIDTH, height: HEIGHT, create: composition })
        .map_err(|_| NATIVE)?;
    let mut command = headless(cli);
    command.args([
        "--new-instance", "--no-interface", "--console-messages",
        "--batch-interpreter=python-fu-eval", "--batch", include_str!("gimp_cover.py"), "--quit",
    ]).env("CUTBOT_GIMP_COVER_INPUT", input);
    let report = output(command, 45, NATIVE).await?;
    match std::str::from_utf8(&report).map_err(|_| NATIVE)?.lines().map(str::trim)
        .find(|line| line.starts_with("cutbot-cover:")) {
        Some("cutbot-cover:ok") => Ok(()),
        Some("cutbot-cover:text-layout") => Err(Failure::TextLayout),
        Some("cutbot-cover:dimensions") => Err(Failure::Image),
        _ => Err(NATIVE),
    }
}
