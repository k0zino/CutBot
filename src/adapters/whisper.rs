use std::{ffi::OsStr, path::Path, process::{Output, Stdio}, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{fs, process::Command, time::timeout};

use crate::config::Config;

pub const SAMPLE_RATE: u32 = 16_000;
pub const MAX_SECONDS: i64 = 300;
pub const MAX_UPLOAD: usize = 64 * 1024 * 1024;
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability { CliMissing, ModelMissing, Configured }

#[derive(Serialize)]
pub struct Status {
    pub state: Availability,
    pub model: Option<String>,
}

pub fn status(config: &Config) -> Status {
    let cli = config.whisper_cli.as_deref().filter(|p| p.is_file());
    let model = config.whisper_model.as_deref().filter(|p| p.is_file());
    Status {
        state: match (cli, model) {
            (None, _) => Availability::CliMissing,
            (_, None) => Availability::ModelMissing,
            _ => Availability::Configured,
        },
        model: model.map(model_label),
    }
}

fn model_label(path: &Path) -> String {
    path.file_stem().and_then(OsStr::to_str).unwrap_or("Whisper")
        .chars().filter(|c| !c.is_control()).take(80).collect()
}

pub struct LocalWhisper<'a> {
    cli: &'a Path,
    model: &'a Path,
}

impl<'a> LocalWhisper<'a> {
    pub fn configured(config: &'a Config) -> Option<Self> {
        Some(Self {
            cli: config.whisper_cli.as_deref().filter(|p| p.is_file())?,
            model: config.whisper_model.as_deref().filter(|p| p.is_file())?,
        })
    }

    pub fn model_label(&self) -> String { model_label(self.model) }

    pub async fn transcribe(&self, wave: &Path, dir: &Path, language: &str) -> Result<Speech, Failure> {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let stem = dir.join("whisper");
        let mut cmd = Command::new(self.cli);
        cmd.arg("-m").arg(self.model).arg("-f").arg(wave)
            .args(["-l", language, "-ojf", "-of"]).arg(&stem)
            .arg("-t").arg(threads.to_string()).args(["--no-prints", "--no-gpu"])
            .stdout(Stdio::null());
        run(cmd, 180, Failure::AsrFailed).await?;
        let json = stem.with_extension("json");
        if fs::metadata(&json).await.map_err(|_| Failure::AsrFailed)?.len() > MAX_JSON_BYTES {
            return Err(Failure::AsrFailed);
        }
        let bytes = fs::read(&json).await.map_err(|_| Failure::AsrFailed)?;
        fs::remove_file(&json).await.map_err(|_| Failure::Storage)?;
        parse_speech(&bytes)
    }
}

fn parse_speech(bytes: &[u8]) -> Result<Speech, Failure> {
    // JSON-full in whisper.cpp 1.8.3 can put an incomplete UTF-8 sequence in
    // an individual BPE token (seen with Chinese). The joined segment text is
    // valid. Tolerate those byte fragments; token text is never exported.
    serde_json::from_str(&String::from_utf8_lossy(bytes)).map_err(|_| Failure::AsrFailed)
}

#[derive(Deserialize)]
pub struct Speech {
    pub result: Language,
    pub transcription: Vec<Segment>,
}
#[derive(Deserialize)]
pub struct Language { pub language: String }
#[derive(Deserialize)]
pub struct Segment {
    pub offsets: Offsets,
    pub text: String,
    #[serde(default)]
    pub tokens: Vec<Token>,
}
#[derive(Deserialize)]
pub struct Offsets { pub from: i64, pub to: i64 }
#[derive(Deserialize)]
pub struct Token { pub text: String, pub p: Option<f32> }

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error("读不到第一条音轨。请选择本地音频或带音频的视频文件。")]
    BadAudio,
    #[error("音轨超过 5 分钟。请先裁出需要转写的片段；不会截断后提交。")]
    TooLong,
    #[error("本机音频提取或转写超时；请改用较短的片段。")]
    Timeout,
    #[error("本机转写未返回有效结果。请检查 whisper-cli 版本和模型文件。")]
    AsrFailed,
    #[error("无法保存本机听审音频。请检查数据目录权限与空间。")]
    Storage,
}

/// Decode the first audio track onto a zero-based PCM clock. Padding to the
/// stream's timestamps also keeps an audio track that starts late in sync with
/// the start of its video container. No manifests, network sources, or URLs.
pub async fn extract_audio(config: &Config, input: &Path, wave: &Path) -> Result<Vec<u8>, Failure> {
    let mut cmd = Command::new(&config.ffmpeg);
    cmd.args([
        "-hide_banner", "-loglevel", "error", "-nostdin",
        "-protocol_whitelist", "file",
        "-format_whitelist", "aac,flac,matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,mp3,ogg,wav",
        "-i",
    ]).arg(input).args([
        "-map", "0:a:0", "-vn", "-sn", "-dn", "-ac", "1",
        "-af", "aresample=16000:async=1:first_pts=0", "-ar", "16000", "-c:a", "pcm_s16le", "-t",
    ]).arg((MAX_SECONDS + 1).to_string()).args(["-f", "s16le", "pipe:1"]);
    let pcm = run(cmd, 45, Failure::BadAudio).await?.stdout;
    if pcm.len() < 32 || !pcm.len().is_multiple_of(2) { return Err(Failure::BadAudio); }
    if pcm.len() / 2 > (MAX_SECONDS as usize) * (SAMPLE_RATE as usize) { return Err(Failure::TooLong); }

    let mut data = Vec::with_capacity(44 + pcm.len());
    let size = pcm.len() as u32;
    let rate = SAMPLE_RATE;
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(36 + size).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&16u32.to_le_bytes()); // PCM format chunk size
    data.extend_from_slice(&[1, 0, 1, 0]); // PCM, mono
    data.extend_from_slice(&rate.to_le_bytes());
    data.extend_from_slice(&(2 * rate).to_le_bytes());
    data.extend_from_slice(&[2, 0, 16, 0]); // bytes per frame, bits per sample
    data.extend_from_slice(b"data");
    data.extend_from_slice(&size.to_le_bytes());
    data.extend_from_slice(&pcm);
    fs::write(wave, data).await.map_err(|_| Failure::Storage)?;
    Ok(pcm)
}

async fn run(mut cmd: Command, seconds: u64, failed: Failure) -> Result<Output, Failure> {
    // Do not send the program's paths, transcript, or diagnostics to API clients.
    cmd.stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    match timeout(Duration::from_secs(seconds), cmd.output()).await {
        Ok(Ok(output)) if output.status.success() => Ok(output),
        Ok(_) => Err(failed),
        Err(_) => Err(Failure::Timeout),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_segment_survives_partial_utf8_inside_token() {
        let mut json = r#"{"result":{"language":"zh"},"transcription":[{"text":"一块金锭","offsets":{"from":0,"to":1500},"tokens":[{"p":0.8,"text":""#.as_bytes().to_vec();
        json.extend_from_slice(&[0xe9, 0x87]); // first two bytes of one UTF-8 character
        json.extend_from_slice(br#""}]}]}"#);
        let speech = parse_speech(&json).unwrap();
        assert_eq!(speech.transcription[0].text, "一块金锭");
        assert_eq!(speech.transcription[0].offsets.to, 1500);
    }
}
