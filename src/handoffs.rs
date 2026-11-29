use std::{path::{Path, PathBuf}, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{fs, time::timeout};

use crate::{
    adapters::{filmcraft, process::run_json},
    config::Config,
    domain::{ProjectManifest, ProjectTarget},
    store::{Store, atomic_write},
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    PremiereXml,
    AfterEffectsAep,
    AfterEffectsAlpha,
    CapcutMp4,
}

impl Format {
    pub fn filename(self) -> &'static str {
        match self {
            Self::PremiereXml => "cutbot-timeline.xml",
            Self::AfterEffectsAep => "cutbot-compositions.aep",
            Self::AfterEffectsAlpha => "cutbot-title-alpha.mov",
            Self::CapcutMp4 => "cutbot-final.mp4",
        }
    }

    fn artifact_role(self) -> Option<&'static str> {
        match self {
            Self::AfterEffectsAlpha => Some("title_alpha"),
            Self::CapcutMp4 => Some("preview_video"),
            _ => None,
        }
    }

    pub fn path(self, store: &Store, project: &ProjectManifest) -> anyhow::Result<PathBuf> {
        if let Some(role) = self.artifact_role() {
            return project.artifact(role).map(|artifact| artifact.path.clone())
                .ok_or_else(|| anyhow::anyhow!("handoff media not found"));
        }
        Ok(store.project_dir(project.id).join("handoffs")
            .join(format!("revision-{}", project.revision)).join(self.filename()))
    }
}

#[derive(Serialize)]
pub struct Prepared {
    pub filename: &'static str,
    pub warnings: Vec<String>,
}

pub async fn prepare(
    config: &Config, store: &Store, target: ProjectTarget, format: Format,
) -> anyhow::Result<Prepared> {
    let _guard = store.lock_reads().await?;
    let project = store.ready_project_at(target).await?;
    let destination = format.path(store, &project)?;
    let warnings = if format.artifact_role().is_some() {
        anyhow::ensure!(destination.is_file(), "handoff media not found");
        vec![]
    } else {
        let staging = tempfile::Builder::new().prefix(".handoff-").tempdir_in(store.project_dir(project.id))?;
        let output = staging.path().join(format.filename());
        let warnings = timeout(Duration::from_secs(60), async {
            match format {
                Format::PremiereXml => premiere(config, &project, &output, staging.path()).await,
                Format::AfterEffectsAep => after_effects(config, &project, &output).await,
                _ => unreachable!("media uses the registered artifact"),
            }
        }).await.map_err(|_| anyhow::anyhow!("编辑器交接超时"))??;
        atomic_write(&destination, &fs::read(&output).await?).await?;
        warnings
    };
    Ok(Prepared { filename: format.filename(), warnings })
}

async fn premiere(
    config: &Config, project: &ProjectManifest, output: &Path, staging: &Path,
) -> anyhow::Result<Vec<String>> {
    let native = project.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project not found"))?;
    let cli = config.filmcraft_cli()?;
    let original = filmcraft::inspect(config, &native.path).await?;
    let receipt = run_json(cli, &[
        "--project".into(), native.path.to_string_lossy().into_owned(), "exec".into(),
        "file.exportInterchange".into(), json!({"path": output, "format": "xml"}).to_string(),
    ]).await?;
    check_file(output, &receipt).await?;
    let mut warnings = serde_json::from_value::<Vec<String>>(receipt["report"].clone())?;

    let roundtrip = staging.join("readback.fcproj");
    let imported = run_json(cli, &[
        "--save-as".into(), roundtrip.to_string_lossy().into_owned(), "import".into(),
        output.to_string_lossy().into_owned(),
    ]).await?;
    let document = &imported["documents"][0];
    anyhow::ensure!(document["format"] == "Final Cut Pro XML" && empty_array(&imported["errors"])
        && empty_array(&document["offlineMedia"]), "FCP 7 XML 回读失败或包含离线素材");
    let verified = filmcraft::inspect(config, &roundtrip).await?;
    anyhow::ensure!(original["durationFrames"].is_u64() && original["settings"]["frame_rate"].is_object()
        && original["durationFrames"] == verified["durationFrames"]
        && original["settings"]["frame_rate"] == verified["settings"]["frame_rate"],
        "FCP 7 XML 回读的帧率或时长发生变化");
    if ["video", "audio"].into_iter().any(|kind| cuts(&original[kind]) != cuts(&verified[kind])) {
        warnings.push("回读时部分轨道或剪切点发生变化。请在 Premiere Pro 核对时间线。".into());
    }
    Ok(warnings)
}

fn cuts(tracks: &Value) -> Vec<Vec<[&Value; 5]>> {
    tracks.as_array().into_iter().flatten().map(|track| {
        track["items"].as_array().into_iter().flatten().map(|clip| {
            ["name", "startFrame", "endFrame", "sourceIn", "sourceOut"].map(|field| &clip[field])
        }).collect()
    }).collect()
}

async fn after_effects(config: &Config, project: &ProjectManifest, output: &Path) -> anyhow::Result<Vec<String>> {
    let native = project.native.effectcraft.as_ref().ok_or_else(|| anyhow::anyhow!("EffectCraft project not found"))?;
    let cli = config.effectcraft_cli()?;
    let receipt = run_json(cli, &[
        "--project".into(), native.path.to_string_lossy().into_owned(), "exec".into(),
        "file.exportAep".into(), "--params".into(), json!({"path": output, "allowLosses": false}).to_string(),
        "--json".into(),
    ]).await?;
    check_file(output, &receipt).await?;
    let readback = run_json(cli, &[
        "--empty".into(), "exec".into(), "file.importAep".into(), "--params".into(),
        json!({"path": output, "dryRun": true}).to_string(), "--json".into(),
    ]).await?;
    anyhow::ensure!(empty_array(&receipt["report"]["losses"]) && empty_array(&readback["report"]["losses"])
        && empty_array(&readback["report"]["missingFootage"])
        && ["compositions", "layers"].into_iter().all(|field| {
            let count = receipt["report"]["exported"][field].as_u64();
            count.is_some() && count == readback["report"]["imported"][field].as_u64()
        }), "AEP 回读发现转换损失、缺失素材或图层数量变化");
    let mut warnings = serde_json::from_value::<Vec<String>>(receipt["report"]["limitations"].clone())?;
    let missing_fonts = readback["report"]["missingFonts"].as_array();
    if missing_fonts.is_some_and(|fonts| !fonts.is_empty()) {
        warnings.push(format!("AEP 回读发现缺失字体：{}", readback["report"]["missingFonts"]));
    }
    Ok(warnings)
}

fn empty_array(value: &Value) -> bool {
    value.as_array().is_some_and(Vec::is_empty)
}

async fn check_file(path: &Path, receipt: &Value) -> anyhow::Result<()> {
    let size = fs::metadata(path).await?.len();
    anyhow::ensure!(size > 0 && receipt["bytes"].as_u64() == Some(size), "交接文件大小与引擎回执不符");
    Ok(())
}
