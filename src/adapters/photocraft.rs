use std::{path::Path, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{fs, process::Command, time::timeout};

use crate::{adapters::process::headless, config::Config, time::RationalRate};

pub const WIDTH: i64 = 1280;
pub const HEIGHT: i64 = 720;
const MAX_NATIVE_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error("需要能运行的 PhotoCraft CLI。安装或更新后请重新打开 CutBot。")]
    Unavailable,
    #[error("无法从已验收的 MP4 读出这一帧。请重新导出成片并检查 FFmpeg / FFprobe。")]
    Video,
    #[error("封面选帧位置不在成片内。")]
    Position,
    #[error("PhotoCraft 未能完成工程读写。请检查 CLI 版本、数据目录权限及已保存的工程，旧封面保留。")]
    Native,
    #[error("标题无法在封面内完整排版。请缩短标题或检查本机字体。")]
    TextLayout,
    #[error("封面应为可解码的 1280 × 720 PNG；未替换上次导出的封面。")]
    Image,
}

pub struct Frame {
    pub index: i64,
    pub ticks: i64,
}

pub async fn extract(config: &Config, video: &Path, frame_png: &Path, ticks: i64, duration: i64) -> Result<Frame, Failure> {
    if !(0..=duration).contains(&ticks) { return Err(Failure::Position); }
    let mut probe = headless(&config.ffprobe);
    probe.args([
        "-v", "error", "-protocol_whitelist", "file", "-f", "mov", "-select_streams", "v:0",
        "-show_entries", "stream=codec_name,avg_frame_rate,nb_frames", "-of", "json", "-i",
    ]).arg(video);
    let data = output(probe, 6, Failure::Video).await?;
    let data: Value = serde_json::from_slice(&data).map_err(|_| Failure::Video)?;
    let stream = &data["streams"][0];
    if stream["codec_name"] != "h264" { return Err(Failure::Video); }
    let (num, den) = stream["avg_frame_rate"].as_str().and_then(|s| s.split_once('/')).ok_or(Failure::Video)?;
    let count = stream["nb_frames"].as_str().and_then(|s| s.parse::<i64>().ok()).ok_or(Failure::Video)?;
    let rate = RationalRate { num: num.parse().map_err(|_| Failure::Video)?, den: den.parse().map_err(|_| Failure::Video)? };
    let frame = frame_at(ticks, duration, count, rate)?;
    let mut ffmpeg = headless(&config.ffmpeg);
    ffmpeg.args([
        "-hide_banner", "-loglevel", "error", "-nostdin", "-xerror", "-filter_threads", "2",
        "-threads", "2", "-max_pixels", "33554432", "-protocol_whitelist", "file", "-f", "mov", "-i",
    ]).arg(video).args(["-map", "0:v:0", "-frames:v", "1", "-vf"])
        // A frame index, not a rounded floating-point seek. Center-crop non-16:9 exports.
        .arg(format!("trim=start_frame={},scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=increase:flags=lanczos,crop={WIDTH}:{HEIGHT},setsar=1", frame.index))
        .args(["-pix_fmt", "rgb24", "-c:v", "png", "-threads", "1", "-update", "1", "-n"]).arg(frame_png);
    output(ffmpeg, 25, Failure::Video).await?;
    if !frame_png.is_file() { return Err(Failure::Video); }
    Ok(frame)
}

fn frame_at(ticks: i64, duration: i64, count: i64, rate: RationalRate) -> Result<Frame, Failure> {
    if count <= 0 || rate.floor_ticks_for_frames(count).ok() != Some(duration) { return Err(Failure::Video); }
    // At EOF use the last frame. Each frame owns the interval starting at its floored tick.
    let index = rate.frame_at_tick(ticks).map_err(|_| Failure::Video)?.min(count - 1);
    let ticks = rate.floor_ticks_for_frames(index).map_err(|_| Failure::Video)?;
    Ok(Frame { index, ticks })
}

pub async fn compose(config: &Config, frame: &Path, document: &Path, title: &str) -> Result<(), Failure> {
    let mut command = headless(config.photocraft.cli().map_err(|_| Failure::Unavailable)?);
    command.arg("run").arg(frame).arg("--no-gpu");
    for (id, params) in [
        ("layer.new.layerFromBackground", json!({})),
        ("layer.setProps", json!({"name":"Video frame"})),
        ("layer.newFillLayer.gradient", json!({"from":"#101820","to":"#101820","angle":90,"transparency":[[0,92],[0.46,62],[1,0]]})),
        ("layer.setProps", json!({"name":"Title contrast"})),
        ("type.create", json!({"name":"Cover title","text":title,"x":80,"y":606,"size":59,"color":"#ffffff"})),
    ] {
        command.args(["--cmd", id, "--params"]).arg(params.to_string());
    }
    command.arg("--out").arg(document);
    output(command, 30, Failure::Native).await?;
    // Reopen the actual .pcraft; do not infer success from the command exit code.
    let info = inspect(config, document).await?;
    let layers = info["layers"].as_array().ok_or(Failure::Native)?;
    if layers.len() != 3
        || !layers.iter().zip([("Cover title", "Type"), ("Title contrast", "Fill"), ("Video frame", "Pixel")])
            .all(|(layer, (name, kind))| layer["name"] == name && layer["kind"] == kind && layer["visible"] == true)
        || layers[0]["text"]["text"] != title || layers[2]["bounds"] != json!([0, 0, WIDTH, HEIGHT]) {
        return Err(Failure::Native);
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
    let cli = config.photocraft.cli().map_err(|_| Failure::Unavailable)?;
    let meta = fs::symlink_metadata(document).await.map_err(|_| Failure::Native)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_NATIVE_BYTES { return Err(Failure::Native); }
    let mut command = headless(cli);
    command.args(["info", "--compact"]).arg(document);
    let bytes = output(command, 15, Failure::Native).await?;
    let info: Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Native)?;
    if info["width"] != WIDTH || info["height"] != HEIGHT { return Err(Failure::Image); }
    Ok(info)
}

pub async fn export(config: &Config, document: &Path, image: &Path, inspect_first: bool) -> Result<(), Failure> {
    if inspect_first { inspect(config, document).await?; }
    let mut command = headless(config.photocraft.cli().map_err(|_| Failure::Unavailable)?);
    command.arg("run").arg(document).args(["--no-gpu", "--metadata", "none", "--out"]).arg(image);
    output(command, 30, Failure::Native).await?;
    // Independently decode a full PNG at the expected dimensions, not just its header.
    let mut verify = headless(&config.ffmpeg);
    verify.args([
        "-hide_banner", "-loglevel", "error", "-nostdin", "-xerror", "-max_pixels", "921600",
        "-f", "png_pipe", "-protocol_whitelist", "file", "-err_detect", "explode", "-i",
    ]).arg(image).args([
        "-map", "0:v:0", "-frames:v", "1", "-pix_fmt", "rgb24", "-c:v", "rawvideo", "-threads", "1", "-f", "framemd5", "pipe:1",
    ]);
    let report = output(verify, 8, Failure::Image).await?;
    let report = std::str::from_utf8(&report).map_err(|_| Failure::Image)?;
    let mut frames = report.lines().filter(|line| line.starts_with("0,"));
    if !report.lines().any(|line| line.trim() == "#dimensions 0: 1280x720") || frames.next().is_none() || frames.next().is_some() {
        return Err(Failure::Image);
    }
    Ok(())
}

async fn output(mut command: Command, seconds: u64, failed: Failure) -> Result<Vec<u8>, Failure> {
    use tokio::io::AsyncReadExt;
    let result = timeout(Duration::from_secs(seconds), async {
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut bytes = Vec::new();
        const LIMIT: u64 = 256 * 1024;
        child.stdout.take()?.take(LIMIT).read_to_end(&mut bytes).await.ok()?;
        if bytes.len() as u64 == LIMIT || !child.wait().await.ok()?.success() { return None; }
        Some(bytes)
    }).await;
    result.ok().flatten().ok_or(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_selection_uses_exact_ticks_and_clamps_eof() {
        let count = 300;
        let duration = 2_542_700_160_000; // 300 frames at 30000/1001 fps
        let rate = RationalRate { num: 30_000, den: 1_001 };
        let at = |ticks| frame_at(ticks, duration, count, rate).unwrap();
        assert_eq!(at(0).index, 0);
        assert_eq!(at(8_475_667_199).index, 0);
        assert_eq!(at(8_475_667_200).index, 1);
        assert_eq!(at(duration).index, 299);
        assert_eq!(at(duration).ticks, 2_534_224_492_800);
        assert!(matches!(frame_at(0, duration, count - 1, rate), Err(Failure::Video)));
    }

    #[test]
    fn frame_selection_keeps_the_floored_boundary_for_fractional_ticks() {
        let rate = RationalRate::per_second(29);
        let boundary = 8_759_172_413; // floor of the start of frame 1
        let duration = 17_518_344_827;
        assert_eq!(frame_at(boundary - 1, duration, 2, rate).unwrap().index, 0);
        let frame = frame_at(boundary, duration, 2, rate).unwrap();
        assert_eq!((frame.index, frame.ticks), (1, boundary));
    }
}
