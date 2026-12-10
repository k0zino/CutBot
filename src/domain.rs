use std::{collections::BTreeMap, path::PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::time::{RationalRate, TimeError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub frame_rate: RationalRate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TitleStyle {
    pub title: String,
    pub subtitle: String,
    pub accent: String,
    pub text: String,
    pub title_size: u32,
    pub subtitle_size: u32,
    pub glow: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditStyle {
    pub pacing: String,
    pub music_gain_db: f64,
    pub sfx_gain_db: f64,
    pub caption_style: String,
    pub music_tags: Vec<String>,
    pub sfx_tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StylePreset {
    pub id: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub canvas: Canvas,
    pub duration_frames: i64,
    pub title: TitleStyle,
    pub edit: EditStyle,
}

impl StylePreset {
    pub fn duration_ticks(&self) -> Result<i64, TimeError> {
        self.canvas.frame_rate.ticks_for_frames(self.duration_frames)
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.id.is_empty(), "preset id is empty");
        anyhow::ensure!(self.canvas.width > 0 && self.canvas.height > 0, "canvas is empty");
        anyhow::ensure!(self.duration_frames > 0, "duration must be positive");
        self.duration_ticks()?;
        anyhow::ensure!(self.title.accent.starts_with('#'), "accent must be a hex color");
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioKind {
    Music,
    Sfx,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioItem {
    pub id: Uuid,
    pub kind: AudioKind,
    pub name: String,
    pub path: PathBuf,
    pub tags: Vec<String>,
    pub built_in: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub role: String,
    pub provider: String,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeProjects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filmcraft: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effectcraft: Option<Artifact>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectStatus {
    Draft,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectManifest {
    pub format: String,
    pub schema_version: u32,
    pub id: Uuid,
    pub revision: u64,
    pub status: ProjectStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub name: String,
    pub brief: String,
    pub preset_id: String,
    pub ticks_per_second: i64,
    pub duration_ticks: i64,
    pub native: NativeProjects,
    pub artifacts: Vec<Artifact>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct ProjectSummary {
    pub id: Uuid,
    pub name: String,
    pub revision: u64,
    pub status: ProjectStatus,
    pub updated_at: DateTime<Utc>,
    pub duration_ticks: i64,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProjectTarget {
    pub project_id: Uuid,
    pub expected_revision: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("project {0} not found")]
    ProjectNotFound(Uuid),
    #[error("project {0} is not ready")]
    ProjectNotReady(Uuid),
    #[error("project {project_id} revision conflict: expected {expected}, current {current}")]
    RevisionConflict { project_id: Uuid, expected: u64, current: u64 },
    #[error("native EffectCraft title changed, or the layer is not editable here")]
    NativeConflict,
    #[error("CutBot data directory is busy; another operation holds the project lock")]
    Busy,
    #[error("project {project_id} has an incomplete EditOp commit for R{revision}; recover the revision backup before editing")]
    EditRecoveryRequired { project_id: Uuid, revision: u64 },
    #[error("audio is used by project {project_id} ({name})")]
    AudioInUse { project_id: Uuid, name: String },
}

impl StateError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::ProjectNotFound(_) => "project_not_found",
            Self::ProjectNotReady(_) => "project_not_ready",
            Self::RevisionConflict { .. } => "revision_conflict",
            Self::NativeConflict => "native_conflict",
            Self::Busy => "data_busy",
            Self::EditRecoveryRequired { .. } => "edit_recovery_required",
            Self::AudioInUse { .. } => "audio_in_use",
        }
    }
}

impl ProjectManifest {
    pub fn is_blank(&self) -> bool {
        self.status == ProjectStatus::Draft && self.preset_id == "blank"
            && self.native.filmcraft.is_none() && self.native.effectcraft.is_none()
    }

    pub fn artifact(&self, role: &str) -> Option<&Artifact> {
        self.artifacts.iter().find(|artifact| artifact.role == role)
            .or_else(|| match role {
                "filmcraft" => self.native.filmcraft.as_ref(),
                "effectcraft" => self.native.effectcraft.as_ref(),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Human,
    Ai,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub id: Uuid,
    pub project_id: Uuid,
    pub revision: u64,
    pub actor: Actor,
    pub kind: String,
    pub summary: String,
    pub payload: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DemoRequest {
        pub name: String,
        pub title: String,
        pub brief: String,
        pub preset_id: String,
        #[serde(default)]
        pub music_id: Option<Uuid>,
        #[serde(default)]
        pub sfx_id: Option<Uuid>,
        #[serde(default)]
        pub use_cutecube: bool,
        #[serde(default = "default_cutecube_template")]
        pub cutecube_template_id: u32,
        #[serde(default)]
        pub motion: Option<crate::motion::Selection>,
}

fn default_cutecube_template() -> u32 { 34 }

impl Default for DemoRequest {
    fn default() -> Self {
        Self {
            name: "CutBot 双人剪辑 Demo".into(),
            title: "CUTBOT".into(),
            brief: "生成一条六秒样片：底片、可编辑动效标题、配乐与音效。所有素材均为本机合成。".into(),
            preset_id: "minecraft-fast".into(),
            music_id: None,
            sfx_id: None,
            use_cutecube: false,
            cutecube_template_id: default_cutecube_template(),
            motion: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkerRequest {
    pub name: String,
    pub comment: String,
    pub ticks: i64,
}

#[derive(Debug, Serialize)]
pub struct Bootstrap {
    pub presets: Vec<StylePreset>,
    pub library: Vec<AudioItem>,
    pub project: Option<ProjectManifest>,
    pub projects: Vec<ProjectSummary>,
    pub operations: Vec<Operation>,
    pub health: crate::config::Health,
    /// Unreadable projects and log lines. One damaged directory must not hide the rest.
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_validation_rejects_unrepresentable_durations() {
        let mut preset = crate::presets::presets().remove(0);
        preset.canvas.frame_rate = RationalRate { num: 30_000, den: 1_001 };
        preset.duration_frames = 108_000;
        assert!(preset.validate().is_ok());
        preset.duration_frames = i64::MAX;
        assert!(matches!(preset.validate().unwrap_err().downcast_ref::<TimeError>(), Some(TimeError::Overflow)));
        preset.canvas.frame_rate = RationalRate::per_second(29);
        preset.duration_frames = 1;
        assert!(matches!(preset.validate().unwrap_err().downcast_ref::<TimeError>(), Some(TimeError::Inexact)));
    }

    #[test]
    fn bundled_presets_are_valid() {
        for preset in crate::presets::presets() {
            preset.validate().unwrap();
        }
    }
}
