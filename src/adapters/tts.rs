//! Pinned local voices. Only the explicit installation action uses the network.
mod catalog;

use std::{collections::BTreeMap, io::{self, ErrorKind, Read}, path::{Component, Path, PathBuf}, process::Stdio, time::Duration};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::{fs, io::AsyncWriteExt, sync::Semaphore, time::timeout};

use crate::{adapters::process::headless, config::Config, store::{Store, verified_hash}, time::{RationalRate, TICKS_PER_SECOND}};

pub use catalog::ModelId;
use catalog::{File, Model, MODELS, Package, Speaker};

pub const RUNTIME_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.12.39";
const RELEASES: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models";
static INSTALLER: Semaphore = Semaphore::const_new(1);
static SYNTHESIZER: Semaphore = Semaphore::const_new(1);
const SAMPLE_RATE: u32 = 48_000;
const SAMPLE_TICKS: i64 = TICKS_PER_SECOND / SAMPLE_RATE as i64;
const MAX_SECONDS: usize = 120;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("请先安装 sherpa-onnx 推理程序和选中的模型。模型校验失败时请重新下载。")]
    Unavailable,
    #[error("该模型没有这个音色，请从音色列表选择。")]
    Speaker,
    #[error("当前音色只读英文。含中文的文稿请选择普通话音色。")]
    Language,
    #[error("已有本机配音或模型安装任务，请稍后再试。")]
    Busy,
    #[error("模型下载或校验失败，请重试，也可按安装说明手动准备模型。")]
    Install,
    #[error("本机语音合成失败。请检查 sherpa-onnx 版本或缩短这一段文稿。")]
    Synthesis,
    #[error("合成结果没有可听语音或超过 2 分钟，请检查文稿并分段。")]
    Audio,
    #[error("本机语音合成超时，请缩短这一段文稿。")]
    Timeout,
}

#[derive(Serialize)]
pub struct Status {
    pub runtime: bool,
    pub runtime_url: &'static str,
    // Keep the original Melo status fields for existing clients.
    pub model: bool,
    pub managed: bool,
    pub download_bytes: u64,
    pub model_url: &'static str,
    pub models: Vec<ModelStatus>,
}

#[derive(Serialize)]
pub struct ModelStatus {
    pub id: ModelId,
    pub name: &'static str,
    pub installed: bool,
    pub managed: bool,
    pub download_bytes: u64,
    pub source_url: &'static str,
    pub license: &'static str,
    pub speakers: &'static [Speaker],
}

fn override_dir(config: &Config, model: ModelId) -> Option<&Path> {
    // Preserve the original single-model override. Other models use sibling
    // named folders under the CutBot data directory.
    if model == ModelId::Melo { config.tts_model_dir.as_deref() } else { None }
}

fn model_dir(config: &Config, model: ModelId) -> PathBuf {
    override_dir(config, model).map(Path::to_owned)
        .unwrap_or_else(|| config.data_dir.join("models").join(model.spec().slug))
}

pub async fn status(config: &Config) -> Status {
    let mut models = Vec::new();
    for id in MODELS {
        let spec = id.spec();
        let directory = model_dir(config, id);
        let installed = match &spec.package {
            Package::Files { files, .. } => {
                let mut present = true;
                for file in *files {
                    present &= has_file(&directory, file.name, file.bytes).await;
                }
                present
            }
            Package::Archive { .. } => has_file(&directory, spec.primary.0, spec.primary.1).await
                && fs::metadata(directory.join("voices.bin")).await.is_ok_and(|meta| meta.is_file())
                && fs::metadata(directory.join("espeak-ng-data")).await.is_ok_and(|meta| meta.is_dir()),
        };
        models.push(ModelStatus {
            id, name: spec.name, installed, managed: override_dir(config, id).is_none(),
            download_bytes: spec.download_bytes(), source_url: spec.source_url, license: spec.license, speakers: spec.speakers,
        });
    }
    let default = &models[0];
    Status {
        runtime: config.tts_cli.as_deref().is_some_and(crate::engines::is_executable),
        runtime_url: RUNTIME_URL, model: default.installed, managed: default.managed,
        download_bytes: default.download_bytes, model_url: default.source_url, models,
    }
}

async fn has_file(directory: &Path, name: &str, bytes: u64) -> bool {
    fs::symlink_metadata(directory.join(name)).await.is_ok_and(|meta| meta.is_file() && meta.len() == bytes)
}

async fn verified(spec: &'static Model, directory: &Path) -> bool {
    match &spec.package {
        Package::Files { files, .. } => {
            for file in *files {
                let path = directory.join(file.name);
                if !has_file(directory, file.name, file.bytes).await
                    || !verified_hash(&path).await.is_ok_and(|hash| hash == file.sha256) {
                    return false;
                }
            }
            true
        }
        Package::Archive { files, expanded_bytes, tree_sha256, .. } => {
            let directory = directory.to_owned();
            let (files, bytes, expected) = (*files, *expanded_bytes, *tree_sha256);
            tokio::task::spawn_blocking(move || verify_tree(&directory, files, bytes, expected).is_ok()).await.unwrap_or(false)
        }
    }
}

pub async fn install(config: &Config, store: &Store, id: ModelId) -> anyhow::Result<Status> {
    if override_dir(config, id).is_some() { return Err(Error::Unavailable.into()); }
    let _permit = INSTALLER.try_acquire().map_err(|_| Error::Busy)?;
    let spec = id.spec();
    let directory = model_dir(config, id);
    if !verified(spec, &directory).await {
        let parent = directory.parent().unwrap();
        fs::create_dir_all(parent).await?;
        let work = tempfile::tempdir_in(parent)?;
        let files = work.path().join("model");
        fs::create_dir(&files).await?;
        download(spec, work.path(), &files).await.map_err(|error| {
            eprintln!("cutbot: TTS package {}: {error:#}", spec.slug);
            Error::Install
        })?;
        if !verified(spec, &files).await {
            eprintln!("cutbot: TTS package {} failed verification after extraction", spec.slug);
            return Err(Error::Install.into());
        }
        let _guard = store.lock_writes().await?;
        if !verified(spec, &directory).await {
            let previous = work.path().join("previous");
            match fs::rename(&directory, &previous).await {
                Ok(()) => (),
                Err(error) if error.kind() == ErrorKind::NotFound => (),
                Err(error) => return Err(error.into()),
            }
            if let Err(error) = fs::rename(&files, &directory).await {
                if previous.exists() { fs::rename(&previous, &directory).await?; }
                return Err(error.into());
            }
        }
    }
    Ok(status(config).await)
}

async fn download(spec: &'static Model, work: &Path, directory: &Path) -> anyhow::Result<()> {
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(240)).https_only(true).build()?;
    match &spec.package {
        Package::Files { base, files } => {
            for file in *files { download_file(&client, base, directory, file).await?; }
        }
        Package::Archive { file, files, expanded_bytes, .. } => {
            download_file(&client, RELEASES, work, file).await?;
            let package = work.join(file.name);
            let out = directory.to_owned();
            let (files, bytes) = (*files, *expanded_bytes);
            tokio::task::spawn_blocking(move || unpack(&package, &out, spec.slug, files, bytes)).await??;
        }
    }
    Ok(())
}

async fn download_file(client: &reqwest::Client, base: &str, directory: &Path, file: &File) -> anyhow::Result<()> {
    let mut response = client.get(format!("{base}/{}", file.name)).send().await
        .and_then(reqwest::Response::error_for_status).map_err(reqwest::Error::without_url)?;
    let mut output = fs::File::create(directory.join(file.name)).await?;
    let mut hash = Sha256::new();
    let mut size = 0;
    while let Some(bytes) = response.chunk().await.map_err(reqwest::Error::without_url)? {
        size += bytes.len() as u64;
        anyhow::ensure!(size <= file.bytes, "model exceeds expected size");
        hash.update(&bytes);
        output.write_all(&bytes).await?;
    }
    anyhow::ensure!(size == file.bytes && format!("{:x}", hash.finalize()) == file.sha256, "model fingerprint differs");
    output.sync_all().await?;
    Ok(())
}

fn unpack(package: &Path, directory: &Path, root: &str, files: usize, max_bytes: u64) -> anyhow::Result<()> {
    let source = bzip2::read::BzDecoder::new(std::fs::File::open(package)?);
    let mut archive = tar::Archive::new(source);
    let mut count = 0;
    let mut bytes = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let relative = path.strip_prefix(root)?;
        anyhow::ensure!(relative.components().all(|part| matches!(part, Component::Normal(_))), "invalid package path");
        let target = directory.join(relative);
        let ty = entry.header().entry_type();
        if ty.is_dir() {
            std::fs::create_dir_all(target)?;
        } else {
            anyhow::ensure!(ty.is_file() && !relative.as_os_str().is_empty() && count < files, "invalid model member");
            bytes += entry.size();
            anyhow::ensure!(bytes <= max_bytes, "model exceeds expected disk usage");
            std::fs::create_dir_all(target.parent().unwrap())?;
            let mut file = std::fs::File::create_new(target)?;
            io::copy(&mut entry, &mut file)?;
            count += 1;
        }
    }
    anyhow::ensure!(count == files && bytes == max_bytes, "model package is incomplete");
    Ok(())
}

fn verify_tree(directory: &Path, expected_files: usize, expected_bytes: u64, expected_hash: &str) -> anyhow::Result<()> {
    anyhow::ensure!(std::fs::symlink_metadata(directory)?.is_dir(), "invalid model directory");
    let mut pending = vec![directory.to_owned()];
    let mut files = BTreeMap::new();
    let mut bytes = 0_u64;
    let mut seen = 0;
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            seen += 1;
            anyhow::ensure!(seen <= expected_files * 2, "too many package entries");
            let path = entry.path();
            let ty = entry.file_type()?;
            if ty.is_dir() {
                pending.push(path);
            } else {
                anyhow::ensure!(ty.is_file() && files.len() < expected_files, "invalid model file");
                let size = entry.metadata()?.len();
                bytes = bytes.saturating_add(size);
                anyhow::ensure!(bytes <= expected_bytes, "model exceeds expected disk usage");
                let name = path.strip_prefix(directory)?.to_str().ok_or_else(|| anyhow::anyhow!("invalid model filename"))?
                    .replace(std::path::MAIN_SEPARATOR, "/");
                files.insert(name, (path, size));
            }
        }
    }
    anyhow::ensure!(files.len() == expected_files && bytes == expected_bytes, "model files are incomplete");
    let mut tree = Sha256::new();
    for (name, (path, size)) in files {
        let mut hash = Sha256::new();
        let copied = io::copy(&mut std::fs::File::open(path)?.take(size + 1), &mut hash)?;
        anyhow::ensure!(copied == size, "model file changed during verification");
        // NUL-delimited UTF-8 relative path, followed by its raw 32-byte SHA-256.
        tree.update(name.as_bytes());
        tree.update([0]);
        tree.update(hash.finalize());
    }
    anyhow::ensure!(format!("{:x}", tree.finalize()) == expected_hash, "model directory fingerprint differs");
    Ok(())
}

pub struct Audio {
    pub speech_ticks: i64,
    pub clip_ticks: i64,
}

pub async fn synthesize(
    config: &Config, voice: (ModelId, u16), text: &str, speed: u16, rate: RationalRate, work: &Path,
) -> anyhow::Result<Audio> {
    let (model, speaker_id) = voice;
    let spec = model.spec();
    let speaker = spec.speakers.iter().find(|voice| voice.id == speaker_id).ok_or(Error::Speaker)?;
    if speaker.language.starts_with("en") && text.chars().any(|ch| matches!(ch,
        '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')) {
        return Err(Error::Language.into());
    }
    let _permit = SYNTHESIZER.try_acquire().map_err(|_| Error::Busy)?;
    let cli = config.tts_cli.as_deref().filter(|path| crate::engines::is_executable(path)).ok_or(Error::Unavailable)?;
    let directory = model_dir(config, model);
    if !verified(spec, &directory).await { return Err(Error::Unavailable.into()); }
    let work = fs::canonicalize(work).await?;
    let source = work.join("sherpa.wav");
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let mut command = headless(cli);
    command.current_dir(directory).args(spec.args);
    if model == ModelId::Kokoro {
        match speaker.language {
            "en-us" => command.arg("--kokoro-lang=en-us"),
            "en-gb" => command.arg("--kokoro-lang=en"),
            _ => command.args(["--kokoro-lexicon=lexicon-us-en.txt,lexicon-zh.txt",
                "--tts-rule-fsts=date-zh.fst,phone-zh.fst,number-zh.fst"]),
        };
    }
    let render = command.arg("--provider=cpu")
        .arg(format!("--sid={speaker_id}"))
        .arg(format!("--num-threads={threads}"))
        .arg(format!("--speed={}.{:02}", speed / 100, speed % 100))
        .arg(format!("--output-filename={}", source.display()))
        // The leading space keeps text starting with '--' positional on older CLIs.
        .arg(format!(" {text}")).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let result = timeout(Duration::from_secs(150), render).await.map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Synthesis)?;
    if !result.success() { return Err(Error::Synthesis.into()); }
    let decode = headless(&config.ffmpeg).args(["-v", "error", "-xerror", "-protocol_whitelist", "file",
        "-format_whitelist", "wav", "-i"]).arg(&source)
        .args(["-map", "0:a:0", "-t", "121", "-ac", "1", "-ar", "48000", "-f", "s16le", "pipe:1"])
        .stderr(Stdio::null()).output();
    let result = timeout(Duration::from_secs(25), decode).await.map_err(|_| Error::Timeout)?.map_err(|_| Error::Audio)?;
    let mut pcm = result.stdout;
    if !result.status.success() || pcm.len() > MAX_SECONDS * SAMPLE_RATE as usize * 2 || pcm.len() % 2 != 0
        || !pcm.chunks_exact(2).any(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() >= 32) {
        return Err(Error::Audio.into());
    }
    let speech_ticks = (pcm.len() / 2) as i64 * SAMPLE_TICKS;
    let frames = rate.frame_at_tick(speech_ticks)?;
    let clip_ticks = if rate.ticks_for_frames(frames)? == speech_ticks { speech_ticks }
        else { rate.ticks_for_frames(frames + 1)? };
    // FilmCraft places at frame boundaries. Pad the source before import so rounding
    // never shaves off the last samples of a line.
    let padded_samples = (clip_ticks + SAMPLE_TICKS - 1) / SAMPLE_TICKS;
    pcm.resize(padded_samples as usize * 2, 0);
    let size = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(2 * SAMPLE_RATE).to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(&pcm);
    fs::write(work.join("voice.wav"), wav).await?;
    Ok(Audio { speech_ticks, clip_ticks })
}
