use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    adapters::filmcraft,
    app::AppState,
    domain::{ProjectTarget, StateError},
    native_state, subtitles,
    time::{RationalRate, TICKS_PER_SECOND},
};

const DEFAULT_LIMIT: usize = 20;
pub const MAX_RESULTS: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub expected_revision: u64,
    query: Option<String>,
    start_ticks: Option<i64>,
    end_ticks: Option<i64>,
    subtitle_id: Option<Uuid>,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    DEFAULT_LIMIT
}

#[derive(Serialize)]
pub struct ResultSet {
    project_id: Uuid,
    revision: u64,
    native_revision: String,
    sequence_id: u64,
    duration_ticks: i64,
    ticks_per_second: i64,
    frame_rate: RationalRate,
    subtitle_revision: Option<u64>,
    total: usize,
    moments: Vec<Moment>,
}

#[derive(Serialize)]
struct Moment {
    kind: &'static str,
    id: u64,
    label: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    track: Option<String>,
    start_ticks: i64,
    end_ticks: i64,
}

impl Moment {
    fn matches(&self, terms: &[String], start: i64, end: i64) -> bool {
        if self.start_ticks < 0 || self.end_ticks < self.start_ticks {
            return false;
        }
        let overlaps = if self.start_ticks == self.end_ticks {
            (start..=end).contains(&self.start_ticks)
        } else {
            self.start_ticks < end && self.end_ticks > start
        };
        if !overlaps {
            return false;
        }
        let text = format!(
            "{} {} {}",
            self.label,
            self.text,
            self.track.as_deref().unwrap_or("")
        )
        .to_lowercase();
        terms.iter().all(|word| text.contains(word))
    }

    fn compact(&mut self) {
        self.label = self.label.chars().take(120).collect();
        self.text = self.text.chars().take(240).collect();
    }
}

pub async fn search(
    state: &AppState,
    project_id: Uuid,
    request: Search,
) -> anyhow::Result<ResultSet> {
    use StateError::InvalidMomentSearch;
    let query = request.query.as_deref().unwrap_or("");
    anyhow::ensure!(
        query.len() <= 300 && (1..=MAX_RESULTS).contains(&request.limit),
        InvalidMomentSearch("query must fit 300 bytes and limit must be between 1 and 100")
    );
    let _guard = state.store.lock_reads().await?;
    let project = state
        .store
        .ready_project_at(ProjectTarget {
            project_id,
            expected_revision: request.expected_revision,
        })
        .await?;
    let native = project
        .native
        .filmcraft
        .as_ref()
        .context("FilmCraft project is missing")?;
    let native_revision = native_state::file_revision(&native.path)
        .await?
        .context("FilmCraft project is missing")?;
    let sequence = filmcraft::inspect(&state.config, &native.path).await?;
    let (spec, duration_ticks) = filmcraft::sequence_spec(&sequence)?;
    let sequence_id = sequence["id"]
        .as_u64()
        .context("FilmCraft sequence ID is missing")?;
    let start = request.start_ticks.unwrap_or(0);
    let end = request.end_ticks.unwrap_or(duration_ticks);
    anyhow::ensure!(
        start >= 0 && start < end && end <= duration_ticks,
        InvalidMomentSearch("the tick range must lie inside the native sequence")
    );
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    let mut moments = Vec::new();

    for marker in sequence["markers"].as_array().into_iter().flatten() {
        let (Some(id), Some(ticks)) = (marker["id"].as_u64(), marker["start"].as_i64()) else {
            continue;
        };
        let end_ticks = marker["duration"]
            .as_i64()
            .and_then(|length| ticks.checked_add(length))
            .unwrap_or(ticks);
        collect(
            &mut moments,
            Moment {
                kind: "marker",
                id,
                label: string(marker, "name"),
                text: string(marker, "comment"),
                track: None,
                start_ticks: ticks,
                end_ticks,
            },
            &terms,
            start,
            end,
        );
    }
    for (kind, prefix) in [("video", "V"), ("audio", "A")] {
        for (index, track) in sequence[kind].as_array().into_iter().flatten().enumerate() {
            let name = format!("{prefix}{}", index + 1);
            for clip in track["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|clip| clip["enabled"] == true)
            {
                let (Some(id), Some(from), Some(to)) = (
                    clip["clip"].as_u64(),
                    clip["start"].as_i64(),
                    clip["end"].as_i64(),
                ) else {
                    continue;
                };
                collect(
                    &mut moments,
                    Moment {
                        kind: "clip",
                        id,
                        label: string(clip, "name"),
                        text: String::new(),
                        track: Some(name.clone()),
                        start_ticks: from,
                        end_ticks: to,
                    },
                    &terms,
                    start,
                    end,
                );
            }
        }
    }
    let subtitle_revision = if let Some(id) = request.subtitle_id {
        let review = subtitles::get(&state.store, id).await?;
        for (index, cue) in review.cues.into_iter().enumerate() {
            collect(
                &mut moments,
                Moment {
                    kind: "subtitle",
                    id: (index + 1) as u64,
                    label: String::new(),
                    text: cue.text,
                    track: None,
                    start_ticks: cue.start_ticks,
                    end_ticks: cue.end_ticks,
                },
                &terms,
                start,
                end,
            );
        }
        Some(review.info.revision)
    } else {
        None
    };
    anyhow::ensure!(
        native_state::file_revision(&native.path).await?.as_deref()
            == Some(native_revision.as_str()),
        StateError::NativeFileChanged
    );
    moments.sort_by_key(|item| (item.start_ticks, item.end_ticks, item.kind, item.id));
    let total = moments.len();
    moments.truncate(request.limit);
    Ok(ResultSet {
        project_id,
        revision: project.revision,
        native_revision,
        sequence_id,
        duration_ticks,
        ticks_per_second: TICKS_PER_SECOND,
        frame_rate: spec.rate,
        subtitle_revision,
        total,
        moments,
    })
}

fn collect(result: &mut Vec<Moment>, mut moment: Moment, terms: &[String], start: i64, end: i64) {
    if moment.matches(terms, start, end) {
        moment.compact();
        result.push(moment);
    }
}

fn string(object: &Value, field: &str) -> String {
    object[field].as_str().unwrap_or_default().to_owned()
}
