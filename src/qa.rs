use std::{collections::BTreeSet, path::Path};

use anyhow::Context;
use rusqlite::OptionalExtension;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    adapters::{effectcraft, filmcraft, media, process},
    app::AppState,
    domain::{ProjectManifest, ProjectTarget, StateError},
    native_state::{self, NativeRevisions},
    subtitles,
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Pass,
    Warning,
    Error,
    Skipped,
}

#[derive(Serialize)]
struct Check {
    code: &'static str,
    outcome: Outcome,
    details: Value,
}

#[derive(Serialize)]
pub struct Report {
    project_id: Uuid,
    revision: u64,
    native_revisions: NativeRevisions,
    passed: bool,
    checks: Vec<Check>,
}

pub async fn inspect(
    state: &AppState,
    target: ProjectTarget,
    subtitle_id: Option<Uuid>,
) -> anyhow::Result<Report> {
    let _guard = state.store.lock_reads().await?;
    let project = state.store.ready_project_at(target).await?;
    let signatures = NativeRevisions::read(&project).await?;
    let film = project
        .native
        .filmcraft
        .as_ref()
        .map(|artifact| artifact.path.as_path());
    let sequence = if let Some(path) = film {
        filmcraft::inspect(&state.config, path).await.ok()
    } else {
        None
    };
    let spec = sequence
        .as_ref()
        .and_then(|sequence| filmcraft::sequence_spec(sequence).ok());

    let mut checks = Vec::new();
    if let Some((spec, duration)) = spec {
        checks.push(Check {
            code: "native_timeline",
            outcome: if duration == project.duration_ticks { Outcome::Pass } else { Outcome::Error },
            details: json!({"frames":spec.frames,"rate":spec.rate,"native_ticks":duration,"registered_ticks":project.duration_ticks}),
        });
    } else {
        checks.push(Check {
            code: "native_timeline",
            outcome: Outcome::Error,
            details: json!({"reason":"sequence_unreadable"}),
        });
    }
    let effect = project
        .native
        .effectcraft
        .as_ref()
        .map(|artifact| artifact.path.as_path());
    checks.push(check_sources(state, film, sequence.as_ref(), effect).await);
    checks.push(check_export(state, &project, spec.map(|(spec, _)| spec)).await);
    checks.push(check_alpha(state, &project).await);
    checks.push(check_loudness(state, &project).await);
    checks.push(check_subtitles(state, &project, subtitle_id).await);
    checks.push(check_export_warnings(&project));
    anyhow::ensure!(
        NativeRevisions::read(&project).await? == signatures,
        StateError::NativeFileChanged
    );
    Ok(Report {
        project_id: project.id,
        revision: project.revision,
        native_revisions: signatures,
        passed: checks.iter().all(|check| check.outcome != Outcome::Error),
        checks,
    })
}

async fn check_sources(
    state: &AppState,
    film: Option<&Path>,
    sequence: Option<&Value>,
    effect: Option<&Path>,
) -> Check {
    let film_result = if let (Some(path), Some(sequence)) = (film, sequence) {
        linked_media(path, sequence).await
    } else {
        Err(anyhow::anyhow!("sequence unavailable"))
    };
    let effect_result = if let Some(path) = effect {
        effectcraft::check_footage(&state.config, path).await.ok()
    } else {
        None
    };
    let film_verified = film_result.is_ok();
    let (offline, unverified) = film_result.unwrap_or_default();
    let effect_missing = effect_result
        .as_ref()
        .and_then(|facts| facts["missing"].as_u64())
        .unwrap_or(0);
    let outcome = if !offline.is_empty() || effect_missing > 0 {
        Outcome::Error
    } else if !film_verified
        || !unverified.is_empty()
        || (effect.is_some() && effect_result.is_none())
    {
        Outcome::Warning
    } else {
        Outcome::Pass
    };
    Check {
        code: "offline_media",
        outcome,
        details: json!({"filmcraft_links_checked":film_verified,"offline_items":offline,
            "unverified_items":unverified,"effectcraft":effect_result}),
    }
}

async fn linked_media(project: &Path, sequence: &Value) -> anyhow::Result<(Vec<Value>, Vec<u64>)> {
    // Inspect the saved file for source links that FilmCraft's sequence readout omits.
    let native: Value = serde_json::from_slice(&tokio::fs::read(project).await?)?;
    anyhow::ensure!(
        native["format"] == "filmcraft.project",
        "unsupported FilmCraft document"
    );
    let items = native["project"]["items"]
        .as_object()
        .context("missing FilmCraft media items")?;
    let directory = project
        .parent()
        .context("missing FilmCraft project directory")?;
    let mut used = BTreeSet::new();
    for kind in ["video", "audio"] {
        for track in sequence[kind]
            .as_array()
            .context("missing FilmCraft tracks")?
        {
            for clip in track["items"]
                .as_array()
                .context("missing FilmCraft clips")?
            {
                if clip["enabled"] == true {
                    used.insert(
                        clip["item"]
                            .as_u64()
                            .context("missing FilmCraft source ID")?,
                    );
                }
            }
        }
    }
    let mut offline = Vec::new();
    let mut unverified = Vec::new();
    for id in used {
        let item = items.get(&id.to_string()).unwrap_or(&Value::Null);
        let media = &item["kind"]["Media"];
        if media["offline"] == true {
            offline.push(json!({"id":id,"name":item["name"],"reason":"marked_offline"}));
        } else if let Some(file) = media["media"]["File"]["path"].as_str() {
            let path = directory.join(file);
            if !tokio::fs::metadata(path)
                .await
                .is_ok_and(|metadata| metadata.is_file())
            {
                offline.push(json!({"id":id,"name":item["name"],"reason":"file_unavailable"}));
            }
        } else {
            unverified.push(id);
        }
    }
    Ok((offline, unverified))
}

async fn check_export(
    state: &AppState,
    project: &ProjectManifest,
    spec: Option<media::ExportSpec>,
) -> Check {
    const CODE: &str = "video_export";
    match (project.artifact("preview_video"), spec) {
        (Some(video), Some(spec)) => {
            let probe = media::probe_streams(&state.config, &video.path).await.ok();
            let verified = probe
                .as_ref()
                .is_some_and(|result| media::verify_streams(result, spec).is_ok());
            Check {
                code: CODE,
                outcome: if verified {
                    Outcome::Pass
                } else {
                    Outcome::Error
                },
                details: json!({"expected_frames":spec.frames,"expected_rate":spec.rate,"expected_size":[spec.width,spec.height],
                    "expected_video":"h264","expected_audio":"aac","observed_streams":probe.and_then(|mut result| result.get_mut("streams").map(Value::take))}),
            }
        }
        _ => Check {
            code: CODE,
            outcome: Outcome::Error,
            details: json!({"reason":"export_or_sequence_missing"}),
        },
    }
}

async fn check_alpha(state: &AppState, project: &ProjectManifest) -> Check {
    let mut overlays = Vec::new();
    let mut passed = true;
    for role in ["title_alpha", "effectcraft_highlight"] {
        if let Some(artifact) = project.artifact(role) {
            let observed = media::inspect_alpha(&state.config, &artifact.path)
                .await
                .ok();
            passed &= observed.is_some();
            overlays.push(json!({"role":role,"observed":observed}));
        }
    }
    let outcome = if overlays.is_empty() {
        Outcome::Skipped
    } else if passed {
        Outcome::Pass
    } else {
        Outcome::Error
    };
    Check {
        code: "alpha",
        outcome,
        details: json!({"overlays":overlays}),
    }
}

async fn check_loudness(state: &AppState, project: &ProjectManifest) -> Check {
    const CODE: &str = "loudness";
    let Some(video) = project.artifact("preview_video") else {
        return Check {
            code: CODE,
            outcome: Outcome::Skipped,
            details: json!({"reason":"export_missing"}),
        };
    };
    match loudness(state, &video.path).await {
        Ok(details) => Check {
            code: CODE,
            outcome: Outcome::Pass,
            details,
        },
        Err(_) => Check {
            code: CODE,
            outcome: Outcome::Error,
            details: json!({"reason":"loudness_unavailable"}),
        },
    }
}

async fn loudness(state: &AppState, path: &Path) -> anyhow::Result<Value> {
    let fingerprint = native_state::file_revision(path)
        .await?
        .context("export missing")?;
    let version = media::ffmpeg_version(&state.config).await?;
    let key = native_state::digest(format!("loudness-v1\n{fingerprint}\n{version}").as_bytes());
    let lookup = key.clone();
    if let Some(cached) = state
        .store
        .database
        .run(move |db| {
            Ok(db
                .query_row(
                    "SELECT result FROM qa_audio_cache WHERE key = ?1",
                    [lookup],
                    |row| row.get::<_, String>(0),
                )
                .optional()?)
        })
        .await?
    {
        return Ok(serde_json::from_str(&cached)?);
    }

    let args = [
        "-hide_banner",
        "-nostdin",
        "-i",
        &path.to_string_lossy(),
        "-vn",
        "-sn",
        "-dn",
        "-af",
        "loudnorm=print_format=json",
        "-f",
        "null",
        "-",
    ]
    .map(str::to_owned);
    let output = process::run(&state.config.ffmpeg, &args).await?;
    let text = String::from_utf8(output.stderr)?;
    let start = text
        .rfind('{')
        .context("loudnorm returned no measurements")?;
    let end = text
        .rfind('}')
        .filter(|end| *end > start)
        .context("loudnorm measurements are truncated")?;
    let raw: Value = serde_json::from_str(&text[start..=end])?;
    let metrics = |name: &str| -> anyhow::Result<Option<f64>> {
        let value = raw[name]
            .as_str()
            .context("missing loudness measurement")?
            .parse::<f64>()?;
        Ok(value.is_finite().then_some(value))
    };
    let result = json!({"integrated_lufs":metrics("input_i")?,"true_peak_dbtp":metrics("input_tp")?,"range_lu":metrics("input_lra")?});
    anyhow::ensure!(
        native_state::file_revision(path).await?.as_deref() == Some(fingerprint.as_str()),
        "export changed during loudness analysis"
    );
    let stored = serde_json::to_string(&result)?;
    state.store.database.run(move |db| {
        let tx = db.transaction()?;
        tx.execute("INSERT OR REPLACE INTO qa_audio_cache (key, result) VALUES (?1, ?2)", [key, stored])?;
        tx.execute("DELETE FROM qa_audio_cache WHERE rowid IN (SELECT rowid FROM qa_audio_cache ORDER BY rowid DESC LIMIT -1 OFFSET 128)", [])?;
        tx.commit()?;
        Ok(())
    }).await?;
    Ok(result)
}

async fn check_subtitles(
    state: &AppState,
    project: &ProjectManifest,
    subtitle_id: Option<Uuid>,
) -> Check {
    const CODE: &str = "subtitle_boundaries";
    let Some(id) = subtitle_id else {
        return Check {
            code: CODE,
            outcome: Outcome::Skipped,
            details: json!({"reason":"subtitle_review_unselected"}),
        };
    };
    let Ok(review) = subtitles::get(&state.store, id).await else {
        return Check {
            code: CODE,
            outcome: Outcome::Error,
            details: json!({"reason":"subtitle_review_unavailable","subtitle_id":id}),
        };
    };
    let mut previous = 0;
    let mut invalid = Vec::new();
    for (index, cue) in review.cues.iter().enumerate() {
        if cue.start_ticks < previous
            || cue.start_ticks >= cue.end_ticks
            || cue.end_ticks > project.duration_ticks
        {
            invalid.push(index + 1);
        }
        previous = previous.max(cue.end_ticks);
    }
    Check {
        code: CODE,
        outcome: if invalid.is_empty() {
            Outcome::Pass
        } else {
            Outcome::Error
        },
        details: json!({"subtitle_id":id,"subtitle_revision":review.info.revision,"cue_count":review.cues.len(),"invalid_cues":invalid}),
    }
}

fn check_export_warnings(project: &ProjectManifest) -> Check {
    const CODE: &str = "export_warnings";
    let counts = project.artifact("preview_video").and_then(|video| {
        Some((
            video
                .metadata
                .get("export_warning_count")?
                .parse::<u64>()
                .ok()?,
            video
                .metadata
                .get("offline_media_count")?
                .parse::<u64>()
                .ok()?,
        ))
    });
    match counts {
        Some((warnings, offline)) => Check {
            code: CODE,
            outcome: if offline > 0 {
                Outcome::Error
            } else if warnings > 0 {
                Outcome::Warning
            } else {
                Outcome::Pass
            },
            details: json!({"warning_count":warnings,"offline_media_count":offline}),
        },
        None => Check {
            code: CODE,
            outcome: Outcome::Skipped,
            details: json!({"reason":"export_warnings_unrecorded"}),
        },
    }
}
