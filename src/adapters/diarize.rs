use std::{ffi::OsStr, path::Path, process::Stdio, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::{process::Command, time::timeout};

use crate::config::Config;

const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const TIMEOUT_SECONDS: u64 = 300;

/// How the console reports the local diarization tool.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability { CliMissing, ModelMissing, Configured }

#[derive(Serialize)]
pub struct Status {
    pub state: Availability,
    pub model: Option<String>,
}

pub fn status(config: &Config) -> Status {
    let cli = config.diarize_cli.as_deref().filter(|p| p.is_file());
    let model = config.diarize_model.as_deref().filter(|p| p.exists());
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
    path.file_stem().and_then(OsStr::to_str).unwrap_or("diarization")
        .chars().filter(|c| !c.is_control()).take(80).collect()
}

/// One stretch of audio attributed to one voice.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Turn {
    pub start_ms: i64,
    pub end_ms: i64,
    pub speaker: u32,
}

pub struct LocalDiarizer<'a> {
    cli: &'a Path,
    model: &'a Path,
}

impl<'a> LocalDiarizer<'a> {
    pub fn configured(config: &'a Config) -> Option<Self> {
        Some(Self {
            cli: config.diarize_cli.as_deref().filter(|p| p.is_file())?,
            model: config.diarize_model.as_deref().filter(|p| p.exists())?,
        })
    }

    /// Runs `<cli> <model> <wav>` and reads JSON turns from stdout.
    ///
    /// The contract is deliberately tiny so any local tool can satisfy it:
    /// either `[{"start_ms":0,"end_ms":900,"speaker":0}]` or the same array
    /// under `segments` / `turns`. `scripts/diarize.py` is a working example.
    pub async fn diarize(&self, wave: &Path) -> Result<Vec<Turn>, Failure> {
        let mut cmd = Command::new(self.cli);
        cmd.arg(self.model).arg(wave).stdin(Stdio::null()).stderr(Stdio::null());
        let output = timeout(Duration::from_secs(TIMEOUT_SECONDS), cmd.output())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Unavailable)?;
        if !output.status.success() { return Err(Failure::Unavailable); }
        if output.stdout.len() > MAX_JSON_BYTES { return Err(Failure::Output); }
        parse(&output.stdout)
    }
}

fn parse(bytes: &[u8]) -> Result<Vec<Turn>, Failure> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| Failure::Output)?;
    let array = match &value {
        serde_json::Value::Array(_) => &value,
        serde_json::Value::Object(map) => map
            .get("segments")
            .or_else(|| map.get("turns"))
            .ok_or(Failure::Output)?,
        _ => return Err(Failure::Output),
    };
    let turns: Vec<Turn> = serde_json::from_value(array.clone()).map_err(|_| Failure::Output)?;
    Ok(turns.into_iter().filter(|turn| turn.end_ms > turn.start_ms && turn.start_ms >= 0).collect())
}

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    #[error("本机说话人分离没有在限定时间内完成。")]
    Timeout,
    #[error("本机说话人分离无法运行。请检查 CUTBOT_DIARIZE_CLI 和模型。")]
    Unavailable,
    #[error("本机说话人分离返回的结果无法读取。")]
    Output,
}
