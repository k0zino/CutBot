use std::{env, path::{Path, PathBuf}};

use serde::Serialize;

#[derive(Clone)]
pub struct Config {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub filmcraft_cli: Option<PathBuf>,
    pub filmcraft_desktop: Option<PathBuf>,
    pub effectcraft_cli: Option<PathBuf>,
    pub effectcraft_desktop: Option<PathBuf>,
    pub whisper_cli: Option<PathBuf>,
    pub whisper_model: Option<PathBuf>,
    pub cutecube: Option<CuteCubeConfig>,
}

#[derive(Clone)]
pub struct CuteCubeConfig {
    pub url: String,
    token: Option<String>,
    token_file: Option<PathBuf>,
}

impl CuteCubeConfig {
    pub fn from_env(root: &Path) -> Option<Self> {
        let token = env::var("CUTECUBE_MCP_TOKEN").ok();
        let token_file = env::var_os("CUTECUBE_MCP_TOKEN_FILE")
            .map(PathBuf::from)
            .or_else(|| {
                let path = root.join(".runtime/cutecube-data/studio/.mcp-token");
                path.exists().then_some(path)
            });
        let url = env::var("CUTECUBE_MCP_URL").ok()
            .or_else(|| (token.is_some() || token_file.is_some()).then(|| "http://127.0.0.1:8791/mcp".into()))?;
        Some(Self { url, token, token_file })
    }

    pub async fn token(&self) -> anyhow::Result<String> {
        if let Some(token) = &self.token {
            return Ok(token.clone());
        }
        let file = self.token_file.as_ref().ok_or_else(|| anyhow::anyhow!("CuteCube token is not configured"))?;
        let content = tokio::fs::read_to_string(file).await?;
        content.lines().next().map(str::trim).map(str::to_owned)
            .filter(|token| token.len() == 64)
            .ok_or_else(|| anyhow::anyhow!("CuteCube token file is invalid: {}", file.display()))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AdapterHealth {
    pub available: bool,
    pub path: Option<PathBuf>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CuteCubeStatus {
    NotConfigured,
    Unchecked,
    Reachable,
    Unreachable,
}

#[derive(Debug, Clone, Serialize)]
pub struct CuteCubeHealth {
    pub status: CuteCubeStatus,
    pub configured: bool,
    pub available: bool,
    pub detail: &'static str,
}

impl From<CuteCubeStatus> for CuteCubeHealth {
    fn from(status: CuteCubeStatus) -> Self {
        Self {
            status,
            configured: !matches!(status, CuteCubeStatus::NotConfigured),
            available: matches!(status, CuteCubeStatus::Reachable),
            detail: match status {
                CuteCubeStatus::NotConfigured => "Configure CUTECUBE_MCP_URL and a CuteCube token reference",
                CuteCubeStatus::Unchecked => "CuteCube MCP is configured but has not been checked",
                CuteCubeStatus::Reachable => "CuteCube MCP responded to an authenticated ping",
                CuteCubeStatus::Unreachable => "Could not verify CuteCube MCP; check the service and token configuration",
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Health {
    pub core: String,
    pub ffmpeg: AdapterHealth,
    pub ffprobe: AdapterHealth,
    pub filmcraft: AdapterHealth,
    pub effectcraft: AdapterHealth,
    pub cutecube: CuteCubeHealth,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let root = env::var_os("CUTBOT_ROOT").map(PathBuf::from)
            .unwrap_or(env::current_dir()?).canonicalize()?;
        let data_dir = env::var_os("CUTBOT_DATA_DIR").map(PathBuf::from)
            .unwrap_or_else(|| root.join("data"));
        let ffmpeg = executable("FFMPEG", &["ffmpeg"], &[]).unwrap_or_else(|| PathBuf::from("ffmpeg"));
        let ffprobe = executable("FFPROBE", &["ffprobe"], &[]).unwrap_or_else(|| PathBuf::from("ffprobe"));
        let filmcraft_cli = executable("FILMCRAFT_CLI", &["filmcraft-cli", "filmcraft.cli"], &[]);
        let filmcraft_desktop = executable("FILMCRAFT_DESKTOP", &["filmcraft"], &[]);
        let effectcraft_cli = executable(
            "EFFECTCRAFT_CLI",
            &["effectcraft-cli"],
            &[root.join(".runtime/effectcraft/bin/effectcraft-cli")],
        );
        let effectcraft_desktop = executable(
            "EFFECTCRAFT_DESKTOP",
            &["effectcraft"],
            &[root.join(".runtime/effectcraft/bin/effectcraft")],
        );
        let whisper_cli = executable("CUTBOT_WHISPER_CLI", &["whisper-cli", "whisper-cli.exe"], &[]);
        let whisper_model = env::var_os("CUTBOT_WHISPER_MODEL").map(PathBuf::from);
        let cutecube = CuteCubeConfig::from_env(&root);
        Ok(Self { root, data_dir, ffmpeg, ffprobe, filmcraft_cli, filmcraft_desktop, effectcraft_cli,
            effectcraft_desktop, whisper_cli, whisper_model, cutecube })
    }

    pub fn health(&self) -> Health {
        Health {
            core: format!("Rust {} · exact ticks · native projects", env!("CARGO_PKG_VERSION")),
            ffmpeg: adapter_health(&Some(self.ffmpeg.clone()), "FFmpeg generates original demo media"),
            ffprobe: adapter_health(&Some(self.ffprobe.clone()), "FFprobe verifies exported media"),
            filmcraft: adapter_health(&self.filmcraft_cli, "timeline · .fcproj · CLI/MCP"),
            effectcraft: adapter_health(&self.effectcraft_cli, "motion graphics · .ecproj · CLI/MCP"),
            cutecube: if self.cutecube.is_some() { CuteCubeStatus::Unchecked } else { CuteCubeStatus::NotConfigured }.into(),
        }
    }

    pub fn filmcraft_cli(&self) -> anyhow::Result<&Path> {
        self.filmcraft_cli.as_deref().ok_or_else(|| anyhow::anyhow!("FilmCraft CLI not found; set FILMCRAFT_CLI"))
    }

    pub fn effectcraft_cli(&self) -> anyhow::Result<&Path> {
        self.effectcraft_cli.as_deref().ok_or_else(|| anyhow::anyhow!("EffectCraft CLI not found; set EFFECTCRAFT_CLI"))
    }
}

fn adapter_health(path: &Option<PathBuf>, detail: &str) -> AdapterHealth {
    AdapterHealth { available: path.is_some(), path: path.clone(), detail: detail.into() }
}

fn executable(env_name: &str, candidates: &[&str], fallbacks: &[PathBuf]) -> Option<PathBuf> {
    if let Some(configured) = env::var_os(env_name).map(PathBuf::from) {
        return Some(configured);
    }
    for candidate in candidates {
        if let Some(path) = which(candidate) {
            return Some(path);
        }
    }
    fallbacks.iter().find(|path| path.is_file()).cloned()
}

fn which(candidate: &str) -> Option<PathBuf> {
    if candidate.contains('/') {
        return Path::new(candidate).is_file().then(|| PathBuf::from(candidate));
    }
    env::var_os("PATH").into_iter()
        .flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>())
        .map(|folder| folder.join(candidate))
        .find(|path| path.is_file())
}
