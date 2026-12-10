//! Restorable revisions.
//!
//! Every journaled commit keeps the manifest it replaced and the fingerprints of the
//! files it changed. That is enough to reconstruct an older revision and to prove the
//! reconstruction is the one that was published, so rollback never has to trust a copy.
//! It is also what makes larger edits safe to offer: an operation can be as coarse as
//! the verification and the undo path behind it.

use std::{collections::BTreeSet, path::{Path, PathBuf}};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use tokio::fs;
use uuid::Uuid;

use crate::{
    domain::{Actor, Operation, ProjectManifest, ProjectStatus, ProjectTarget},
    store::{managed_paths, recoverable, verified_hash, Store},
};

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error("回退前请保存并关闭原生工程")]
    ConfirmNativeClosed,
    #[error("R{0} 不是这个工程更早的版本")]
    NotOlder(u64),
    #[error("R{0} 没有保留清单快照；先回退到更近的版本，再继续")]
    NoSnapshot(u64),
    #[error("R{0} 无法回退：{1}")]
    Unrestorable(u64, String),
    #[error("{0}")]
    Conflict(String),
}

#[derive(Debug, Serialize)]
pub struct RevisionView {
    pub revision: u64,
    pub kind: String,
    pub summary: String,
    pub actor: Actor,
    pub created_at: DateTime<Utc>,
    pub restorable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Cheap listing: whether a revision can be restored is decided from the recorded
/// snapshots and fingerprints, never by hashing media.
pub async fn list(store: &Store, project_id: Uuid) -> anyhow::Result<Vec<RevisionView>> {
    let project = store.project(project_id).await?;
    let operations = store.operations(project_id).await?;
    let dir = fs::canonicalize(store.project_dir(project_id)).await?;
    let fingerprinted = fingerprinted_names(&dir, &project, &operations).await?;
    let mut views = Vec::new();
    for operation in operations.iter().filter(|operation| operation.revision <= project.revision) {
        let reason = if operation.revision == project.revision {
            Some("当前版本".to_owned())
        } else {
            match snapshot(store, project_id, operation.revision).await {
                None => Some("缺少清单快照".to_owned()),
                Some(snapshot) if snapshot.status != ProjectStatus::Ready => Some("目标版本尚未通过验收".to_owned()),
                Some(_) if !fingerprinted => Some("缺少文件指纹".to_owned()),
                Some(_) => None,
            }
        };
        views.push(RevisionView {
            revision: operation.revision, kind: operation.kind.clone(), summary: operation.summary.clone(),
            actor: operation.actor, created_at: operation.created_at,
            restorable: reason.is_none(), reason,
        });
    }
    Ok(views)
}

/// The manifest as it stood before the commit that produced `revision + 1`.
async fn snapshot(store: &Store, project_id: Uuid, revision: u64) -> Option<ProjectManifest> {
    let next = revision.checked_add(1)?;
    let bytes = fs::read(store.history_dir(project_id, next).join("project.json")).await.ok()?;
    let manifest: ProjectManifest = serde_json::from_slice(&bytes).ok()?;
    (manifest.id == project_id && manifest.revision == revision).then_some(manifest)
}

async fn managed_names(dir: &Path, manifest: &ProjectManifest) -> anyhow::Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for path in managed_paths(manifest) {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
        if !recoverable(name) { continue; }
        let Some(parent) = path.parent() else { continue };
        if fs::canonicalize(parent).await.ok().as_deref() != Some(dir) { continue; }
        names.insert(name.to_owned());
    }
    Ok(names)
}

/// Every managed file of the current revision must have a recorded fingerprint,
/// otherwise a rollback could not tell a CutBot write from a desktop save.
async fn fingerprinted_names(dir: &Path, project: &ProjectManifest, operations: &[Operation]) -> anyhow::Result<bool> {
    Ok(managed_names(dir, project).await?.iter()
        .all(|name| state_at(operations, project.revision, name).is_some()))
}

/// The fingerprint of `name` as of `revision`, from the recorded commit chain.
/// `Some(None)` means the file did not exist then; `None` means it was never recorded.
fn state_at(operations: &[Operation], revision: u64, name: &str) -> Option<Option<String>> {
    let entry = |operation: &Operation| operation.payload.get("files")?.get(name).cloned();
    let after = |value: serde_json::Value| value["after"].as_str().map(str::to_owned);
    let before = |value: serde_json::Value| value["before"].as_str().map(str::to_owned);
    if let Some(value) = operations.iter().find(|operation| operation.revision == revision).and_then(entry) {
        return Some(after(value));
    }
    if let Some((_, value)) = operations.iter().filter(|operation| operation.revision > revision)
        .filter_map(|operation| Some((operation.revision, entry(operation)?)))
        .min_by_key(|(revision, _)| *revision) {
        return Some(before(value));
    }
    operations.iter().filter(|operation| operation.revision <= revision)
        .filter_map(|operation| Some((operation.revision, entry(operation)?)))
        .max_by_key(|(revision, _)| *revision).map(|(_, value)| after(value))
}

async fn find_backup(store: &Store, id: Uuid, from: u64, to: u64, name: &str, want: &str) -> anyhow::Result<Option<PathBuf>> {
    for revision in from.saturating_add(1)..=to {
        let candidate = store.history_dir(id, revision).join(name);
        if fs::symlink_metadata(&candidate).await.is_ok_and(|meta| meta.is_file())
            && verified_hash(&candidate).await? == want {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Resolve an export by its verified fingerprint, including when a later commit
/// moved it into history. The media handler keeps the read lock until it opens it.
pub async fn export_at(store: &Store, id: Uuid, revision: u64, want: &str) -> anyhow::Result<Option<PathBuf>> {
    let project = store.project(id).await?;
    if revision > project.revision { return Ok(None); }
    if let Some(movie) = project.artifact("preview_video")
        && verified_hash(&movie.path).await.ok().as_deref() == Some(want) {
        return Ok(Some(movie.path.clone()));
    }
    find_backup(store, id, revision, project.revision, "final.mp4", want).await
}

/// Restore the project's files and manifest to `to_revision` as a new revision.
/// Nothing is overwritten unless the current file still matches what CutBot last
/// published, so a desktop save is never silently discarded.
pub async fn rollback(
    store: &Store, target: ProjectTarget, to_revision: u64, confirm_native_closed: bool,
) -> anyhow::Result<ProjectManifest> {
    if !confirm_native_closed { return Err(HistoryError::ConfirmNativeClosed.into()); }
    let _guard = store.lock_writes().await?;
    let project = store.ready_project_at(target).await?;
    if to_revision >= project.revision { return Err(HistoryError::NotOlder(to_revision).into()); }
    let dir = fs::canonicalize(store.project_dir(project.id)).await?;
    let snapshot = snapshot(store, project.id, to_revision).await.ok_or(HistoryError::NoSnapshot(to_revision))?;
    if snapshot.status != ProjectStatus::Ready {
        return Err(HistoryError::Unrestorable(to_revision, "目标版本尚未通过验收".into()).into());
    }
    // A re-imported or renamed asset cannot be reconstructed from file history alone.
    for artifact in &project.artifacts {
        if let Some(previous) = snapshot.artifact(&artifact.role) && previous.path != artifact.path {
            return Err(HistoryError::Unrestorable(to_revision, format!("素材 {} 的路径已变化", artifact.role)).into());
        }
    }
    let operations = store.operations(project.id).await?;
    let current_names = managed_names(&dir, &project).await?;
    let target_names = managed_names(&dir, &snapshot).await?;
    let orphans: Vec<&str> = current_names.difference(&target_names).map(String::as_str).collect();
    if !orphans.is_empty() {
        return Err(HistoryError::Unrestorable(to_revision, format!("当前版本多出工程文件 {}", orphans.join("、"))).into());
    }
    let mut replacements = Vec::new();
    let mut restored = Vec::new();
    for name in &target_names {
        let Some(expected_now) = state_at(&operations, project.revision, name) else {
            return Err(HistoryError::Unrestorable(to_revision, format!("{name} 缺少当前版本指纹")).into());
        };
        let actual = verified_hash(&dir.join(name)).await.ok();
        if actual != expected_now {
            return Err(HistoryError::Conflict(format!("{name} 与已登记的版本不一致，可能被原生编辑器保存过")).into());
        }
        let Some(Some(want)) = state_at(&operations, to_revision, name) else {
            return Err(HistoryError::Unrestorable(to_revision, format!("{name} 在目标版本不存在或缺少指纹")).into());
        };
        if actual.as_deref() == Some(want.as_str()) { continue; }
        let source = find_backup(store, project.id, to_revision, project.revision, name, &want).await?
            .ok_or_else(|| HistoryError::Unrestorable(to_revision, format!("{name} 在历史中没有匹配的备份")))?;
        let staged = dir.join(format!(".rollback-{}-{name}", Uuid::new_v4()));
        fs::copy(&source, &staged).await?;
        if verified_hash(&staged).await? != want {
            let _ = fs::remove_file(&staged).await;
            return Err(HistoryError::Unrestorable(to_revision, format!("{name} 的历史备份与登记指纹不符")).into());
        }
        replacements.push((staged, dir.join(name)));
        restored.push(name.clone());
    }
    // Commit against the current revision so the rollback itself can be rolled back.
    let manifest = ProjectManifest { revision: project.revision, ..snapshot };
    let summary = format!("回退到 R{to_revision}，恢复 {} 个文件", restored.len());
    store.record_with_replacements(manifest, Actor::Human, "project.rollback", summary,
        json!({"to_revision": to_revision, "from_revision": project.revision, "restored": restored}),
        &replacements).await?;
    store.project(project.id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Artifact, DemoRequest, ProjectStatus};
    use crate::time::TICKS_PER_SECOND;

    async fn ready_project(store: &Store) -> ProjectManifest {
        let mut project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        project.status = ProjectStatus::Ready;
        store.record(project, Actor::System, "test.seed", "seed", json!({})).await.unwrap().0
    }

    fn with_files(project: &ProjectManifest, dir: &Path) -> ProjectManifest {
        let mut project = project.clone();
        project.native.filmcraft = Some(Artifact {
            role: "filmcraft".into(), provider: "filmcraft".into(), path: dir.join("timeline.fcproj"),
            metadata: Default::default(),
        });
        project.artifacts = vec![
            Artifact { role: "preview_image".into(), provider: "filmcraft".into(), path: dir.join("preview.png"), metadata: Default::default() },
            Artifact { role: "preview_video".into(), provider: "filmcraft".into(), path: dir.join("final.mp4"), metadata: Default::default() },
        ];
        project
    }

    #[tokio::test]
    async fn rollback_restores_files_and_verifies_fingerprints() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let project = ready_project(&store).await;
        let dir = store.project_dir(project.id);
        let manifest = with_files(&project, &dir);
        for name in ["timeline.fcproj", "preview.png", "final.mp4"] {
            fs::write(dir.join(name), format!("v1 {name}")).await.unwrap();
        }
        let (manifest, _) = store.record(manifest, Actor::Human, "test.seed", "seed", json!({})).await.unwrap();
        // A second revision replaces every managed file.
        let mut staged = Vec::new();
        for name in ["timeline.fcproj", "preview.png", "final.mp4"] {
            let path = dir.join(format!(".staged-{name}"));
            fs::write(&path, format!("v2 {name}")).await.unwrap();
            staged.push((path, dir.join(name)));
        }
        store.record_with_replacements(manifest.clone(), Actor::Human, "test.edit", "edit".into(), json!({}), &staged).await.unwrap();
        let current = store.project(project.id).await.unwrap();
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"v2 final.mp4");

        let views = list(&store, project.id).await.unwrap();
        let target = views.iter().find(|view| view.revision == manifest.revision).unwrap();
        assert!(target.restorable, "{:?}", target.reason);

        let rolled = rollback(&store, ProjectTarget { project_id: project.id, expected_revision: current.revision },
            manifest.revision, true).await.unwrap();
        assert_eq!(rolled.revision, current.revision + 1);
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"v1 final.mp4");
        assert_eq!(fs::read(dir.join("timeline.fcproj")).await.unwrap(), b"v1 timeline.fcproj");
        // The rollback is itself a reversible revision.
        let again = rollback(&store, ProjectTarget { project_id: project.id, expected_revision: rolled.revision },
            current.revision, true).await.unwrap();
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"v2 final.mp4");
        assert_eq!(again.revision, rolled.revision + 1);
    }

    #[tokio::test]
    async fn rollback_refuses_external_modification_and_unconfirmed_requests() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let project = ready_project(&store).await;
        let dir = store.project_dir(project.id);
        let manifest = with_files(&project, &dir);
        for name in ["timeline.fcproj", "preview.png", "final.mp4"] {
            fs::write(dir.join(name), format!("v1 {name}")).await.unwrap();
        }
        let (manifest, _) = store.record(manifest, Actor::Human, "test.seed", "seed", json!({})).await.unwrap();
        let mut staged = Vec::new();
        for name in ["timeline.fcproj", "preview.png", "final.mp4"] {
            let path = dir.join(format!(".staged-{name}"));
            fs::write(&path, format!("v2 {name}")).await.unwrap();
            staged.push((path, dir.join(name)));
        }
        store.record_with_replacements(manifest.clone(), Actor::Human, "test.edit", "edit".into(), json!({}), &staged).await.unwrap();
        let current = store.project(project.id).await.unwrap();
        let target = ProjectTarget { project_id: project.id, expected_revision: current.revision };

        assert!(matches!(rollback(&store, target, manifest.revision, false).await.unwrap_err()
            .downcast_ref::<HistoryError>(), Some(HistoryError::ConfirmNativeClosed)));
        assert!(matches!(rollback(&store, target, current.revision, true).await.unwrap_err()
            .downcast_ref::<HistoryError>(), Some(HistoryError::NotOlder(_))));

        fs::write(dir.join("final.mp4"), b"desktop save").await.unwrap();
        let error = rollback(&store, target, manifest.revision, true).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<HistoryError>(), Some(HistoryError::Conflict(_))), "{error}");
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"desktop save");
        assert_eq!(store.project(project.id).await.unwrap().revision, current.revision);
    }

    #[tokio::test]
    async fn an_unverified_or_snapshot_free_revision_is_reported_instead_of_guessed() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let project = ready_project(&store).await;
        let views = list(&store, project.id).await.unwrap();
        // Revision 1 was never verified, so it must not be offered as a restore point.
        assert!(views.iter().all(|view| !view.restorable), "{views:?}");
        let current = store.project(project.id).await.unwrap();
        let error = rollback(&store, ProjectTarget { project_id: project.id, expected_revision: current.revision }, 1, true)
            .await.unwrap_err();
        assert!(matches!(error.downcast_ref::<HistoryError>(), Some(HistoryError::Unrestorable(1, _))), "{error}");
    }
}
