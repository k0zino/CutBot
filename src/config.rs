use std::{env, path::{Path, PathBuf}};

use serde::Serialize;

use crate::engines::{self, CraftHealth, InstalledCraft, Locations};

#[derive(Clone)]
pub struct Config {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    pub filmcraft: InstalledCraft,
    pub effectcraft: InstalledCraft,
    pub photocraft: InstalledCraft,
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
    pub filmcraft: CraftHealth,
    pub effectcraft: CraftHealth,
    pub photocraft: CraftHealth,
    pub cutecube: CuteCubeHealth,
}

impl Config {
    pub async fn from_env() -> anyhow::Result<Self> {
        let root = env::var_os("CUTBOT_ROOT").map(PathBuf::from)
            .unwrap_or(env::current_dir()?).canonicalize()?;
        let data_dir = env::var_os("CUTBOT_DATA_DIR").map(PathBuf::from)
            .unwrap_or_else(|| root.join("data"));
        let locations = Locations::from_env();
        let ffmpeg = locations.executable("FFMPEG", "ffmpeg").unwrap_or_else(|| PathBuf::from("ffmpeg"));
        let ffprobe = locations.executable("FFPROBE", "ffprobe").unwrap_or_else(|| PathBuf::from("ffprobe"));
        let whisper_cli = locations.executable("CUTBOT_WHISPER_CLI", "whisper-cli");
        let (filmcraft, effectcraft, photocraft) = tokio::join!(
            engines::discover(&root, &locations, engines::FILM),
            engines::discover(&root, &locations, engines::EFFECT),
            engines::discover(&root, &locations, engines::PHOTO),
        );
        let whisper_model = env::var_os("CUTBOT_WHISPER_MODEL").map(PathBuf::from);
        let cutecube = CuteCubeConfig::from_env(&root);
        Ok(Self { root, data_dir, ffmpeg, ffprobe, filmcraft, effectcraft, photocraft, whisper_cli, whisper_model, cutecube })
    }

    pub fn health(&self) -> Health {
        Health {
            core: format!("Rust {} · exact ticks · native projects", env!("CARGO_PKG_VERSION")),
            ffmpeg: adapter_health(&self.ffmpeg, "FFmpeg generates and extracts media"),
            ffprobe: adapter_health(&self.ffprobe, "FFprobe verifies exported media"),
            filmcraft: self.filmcraft.health.clone(),
            effectcraft: self.effectcraft.health.clone(),
            photocraft: self.photocraft.health.clone(),
            cutecube: if self.cutecube.is_some() { CuteCubeStatus::Unchecked } else { CuteCubeStatus::NotConfigured }.into(),
        }
    }

    pub fn filmcraft_cli(&self) -> anyhow::Result<&Path> { self.filmcraft.cli() }

    pub fn effectcraft_cli(&self) -> anyhow::Result<&Path> { self.effectcraft.cli() }
}

fn adapter_health(path: &Path, detail: &str) -> AdapterHealth {
    let available = path.is_absolute() && engines::is_executable(path);
    AdapterHealth { available, path: path.is_absolute().then(|| path.to_owned()), detail: detail.into() }
}
