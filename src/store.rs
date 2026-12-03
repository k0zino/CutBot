use std::{fs::{File, TryLockError}, io::ErrorKind, path::{Path, PathBuf}};

use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use tokio::fs;
use uuid::Uuid;

use crate::{domain::{Actor, AudioItem, DemoRequest, NativeProjects, Operation, ProjectManifest, ProjectStatus, ProjectTarget, StateError}, time::TICKS_PER_SECOND};

#[derive(Debug)]
pub struct FileLock(pub(crate) File);

impl Drop for FileLock {
    fn drop(&mut self) {
        // Closing alone can leave a Unix flock held briefly by a concurrent fork,
        // until its close-on-exec descriptors are closed. Release it here instead.
        let _ = self.0.unlock();
    }
}

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self { Self { root } }

    pub fn projects_dir(&self) -> PathBuf { self.root.join("projects") }
    pub fn media_dir(&self) -> PathBuf { self.root.join("media") }
    pub fn uploads_dir(&self) -> PathBuf { self.root.join("uploads") }
    pub fn live_dir(&self) -> PathBuf { self.root.join(".filmcraft-live") }
    pub fn subtitles_dir(&self) -> PathBuf { self.root.join("subtitles") }
    fn library_file(&self) -> PathBuf { self.root.join("library.json") }
    fn current_file(&self) -> PathBuf { self.root.join("current-project") }

    pub async fn init(&self) -> anyhow::Result<()> {
        fs::create_dir_all(self.projects_dir()).await?;
        fs::create_dir_all(self.media_dir()).await?;
        fs::create_dir_all(self.uploads_dir()).await?;
        Ok(())
    }

    /// Hold this guard from reading the write preconditions through committing the result.
    /// Web, CLI and MCP can be separate processes using the same data directory.
    pub async fn lock_writes(&self) -> anyhow::Result<FileLock> {
        let file = self.open_lock().await?;
        Self::locked(file.try_lock(), file)
    }

    /// Native readouts and revision polling must not report a half-installed render.
    pub async fn lock_reads(&self) -> anyhow::Result<FileLock> {
        let file = self.open_lock().await?;
        Self::locked(file.try_lock_shared(), file)
    }

    pub async fn lock_rough_cut_plans(&self) -> anyhow::Result<FileLock> {
        let file = self.open_named_lock(".rough-cut-plan.lock").await?;
        Self::locked(file.try_lock(), file)
    }

    pub async fn lock_assistant(&self, id: Uuid) -> anyhow::Result<FileLock> {
        let file = self.open_named_lock(&format!("projects/{id}/.assistant.lock")).await?;
        Self::locked(file.try_lock(), file)
    }

    async fn open_lock(&self) -> anyhow::Result<File> {
        self.open_named_lock(".cutbot-write.lock").await
    }

    async fn open_named_lock(&self, name: &str) -> anyhow::Result<File> {
        Ok(fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(self.root.join(name)).await?.into_std().await)
    }

    fn locked(result: Result<(), TryLockError>, file: File) -> anyhow::Result<FileLock> {
        match result {
            Ok(()) => Ok(FileLock(file)),
            Err(TryLockError::WouldBlock) => Err(StateError::Busy.into()),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub async fn library(&self) -> anyhow::Result<Vec<AudioItem>> {
        read_json_or_default(&self.library_file()).await
    }

    pub async fn save_library(&self, items: &[AudioItem]) -> anyhow::Result<()> {
        atomic_json(&self.library_file(), items).await
    }

    pub async fn prompts(&self) -> anyhow::Result<Vec<crate::prompts::Entry>> {
        read_json_or_default(&self.root.join("prompt-library.json")).await
    }

    pub async fn save_prompts(&self, items: &[crate::prompts::Entry]) -> anyhow::Result<()> {
        atomic_json(&self.root.join("prompt-library.json"), items).await
    }

    pub async fn create_project(&self, request: &DemoRequest, duration_ticks: i64) -> anyhow::Result<ProjectManifest> {
        let now = Utc::now();
        let id = Uuid::new_v4();
        let manifest = ProjectManifest {
            format: "cutbot.project".into(),
            schema_version: 1,
            id,
            revision: 1,
            status: ProjectStatus::Draft,
            error: None,
            name: request.name.clone(),
            brief: request.brief.clone(),
            preset_id: request.preset_id.clone(),
            ticks_per_second: TICKS_PER_SECOND,
            duration_ticks,
            native: NativeProjects { filmcraft: None, effectcraft: None },
            artifacts: vec![],
            created_at: now,
            updated_at: now,
        };
        fs::create_dir_all(self.project_dir(id)).await?;
        if manifest.is_blank() {
            return self.publish_new(
                ProjectManifest { revision: 0, ..manifest }, Actor::Human, "project.create",
                "新建工程".into(), serde_json::json!({}),
            ).await;
        }
        self.save_project(&manifest).await?;
        Ok(manifest)
    }

    pub fn project_dir(&self, id: Uuid) -> PathBuf { self.projects_dir().join(id.to_string()) }
    pub fn project_file(&self, id: Uuid) -> PathBuf { self.project_dir(id).join("project.json") }
    pub fn operations_file(&self, id: Uuid) -> PathBuf { self.project_dir(id).join("operations.jsonl") }

    pub async fn save_project(&self, manifest: &ProjectManifest) -> anyhow::Result<()> {
        atomic_json(&self.project_file(manifest.id), manifest).await
    }

    pub async fn project(&self, id: Uuid) -> anyhow::Result<ProjectManifest> {
        let bytes = match fs::read(self.project_file(id)).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Err(StateError::ProjectNotFound(id).into()),
            Err(error) => return Err(error.into()),
        };
        let project: ProjectManifest = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(project.id == id, "project manifest ID does not match its directory: {id}");
        if let Some(revision) = project.revision.checked_add(1) {
            // A batch publishes its manifest last. After an interruption do not edit
            // or report a mixture of the old manifest and the staged artifacts.
            if fs::try_exists(self.history_dir(id, revision).join(".edit-pending")).await? {
                return Err(StateError::EditRecoveryRequired { project_id: id, revision }.into());
            }
        }
        Ok(project)
    }

    pub async fn project_or_current(&self, id: Option<Uuid>) -> anyhow::Result<Option<ProjectManifest>> {
        if let Some(id) = id { return Ok(Some(self.project(id).await?)); }
        match fs::read_to_string(self.current_file()).await {
            Ok(id) => Ok(Some(self.project(Uuid::parse_str(id.trim())?).await?)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Check under the appropriate data-directory lock before reading or changing native state.
    pub async fn ready_project_at(&self, target: ProjectTarget) -> anyhow::Result<ProjectManifest> {
        let project = self.project(target.project_id).await?;
        if project.revision != target.expected_revision {
            return Err(StateError::RevisionConflict {
                project_id: project.id, expected: target.expected_revision, current: project.revision,
            }.into());
        }
        if project.status != ProjectStatus::Ready { return Err(StateError::ProjectNotReady(project.id).into()); }
        Ok(project)
    }

    pub async fn projects(&self) -> anyhow::Result<Vec<ProjectManifest>> {
        let mut projects = Vec::new();
        let mut entries = fs::read_dir(self.projects_dir()).await?;
        while let Some(entry) = entries.next_entry().await? {
            if !entry.file_type().await?.is_dir() { continue; }
            let Some(id) = entry.file_name().to_str().and_then(|name| Uuid::parse_str(name).ok()) else { continue; };
            match self.project(id).await {
                Ok(project) => projects.push(project),
                // A new directory can exist before its first manifest is published.
                Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::ProjectNotFound(_))) => (),
                Err(error) => return Err(error),
            }
        }
        projects.sort_by_key(|project| std::cmp::Reverse(project.created_at));
        Ok(projects)
    }

    pub async fn set_current(&self, id: Uuid) -> anyhow::Result<()> {
        atomic_write(&self.current_file(), id.to_string().as_bytes()).await
    }

    pub async fn record(
        &self,
        mut manifest: ProjectManifest,
        actor: Actor,
        kind: impl Into<String>,
        summary: impl Into<String>,
        payload: serde_json::Value,
    ) -> anyhow::Result<(ProjectManifest, Operation)> {
        let operation = advance(&mut manifest, actor, kind.into(), summary.into(), payload)?;
        self.save_project(&manifest).await?;
        append_operation(&self.operations_file(manifest.id), &operation).await?;
        Ok((manifest, operation))
    }

    /// Publish a new project after its staged artifacts have passed verification.
    /// Readers discover the project only once the manifest is in place.
    pub async fn publish_new(
        &self,
        mut manifest: ProjectManifest,
        actor: Actor,
        kind: &str,
        summary: String,
        payload: serde_json::Value,
    ) -> anyhow::Result<ProjectManifest> {
        let operation = advance(&mut manifest, actor, kind.into(), summary, payload)?;
        let mut line = serde_json::to_vec(&operation)?;
        line.push(b'\n');
        atomic_write(&self.operations_file(manifest.id), &line).await?;
        self.save_project(&manifest).await?;
        Ok(manifest)
    }

    /// Publish a verified batch under the data-directory write lock. Keep the previous
    /// files in history, roll back I/O failures, and publish the new revision last.
    /// An interrupted (rather than failed) commit requires recovery, not another edit.
    pub async fn record_with_replacements(
        &self,
        mut manifest: ProjectManifest,
        actor: Actor,
        kind: &str,
        summary: String,
        payload: serde_json::Value,
        replacements: &[(PathBuf, PathBuf)],
    ) -> anyhow::Result<()> {
        let operation = advance(&mut manifest, actor, kind.into(), summary, payload)?;
        let dir = self.project_dir(manifest.id);
        let log = self.operations_file(manifest.id);
        let staged_log = tempfile::Builder::new().prefix(".edit-log-").tempfile_in(&dir)?.into_temp_path();
        fs::copy(&log, &staged_log).await?;
        append_operation(&staged_log, &operation).await?;

        let history = self.history_dir(manifest.id, manifest.revision);
        let history_root = dir.join("history");
        fs::create_dir_all(&history_root).await?;
        // Older render rollbacks can leave an empty directory for this revision.
        match fs::remove_dir(&history).await {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(anyhow::Error::new(error).context("could not reserve next revision's history")),
        }
        let backup_dir = tempfile::Builder::new().prefix(".edit-backup-").tempdir_in(&history_root)?;
        let mut files = Vec::new();
        let replacements = replacements.iter().map(|(staged, target)| (staged.as_path(), target.as_path()))
            .chain(std::iter::once((&*staged_log, log.as_path())));
        for (staged, target) in replacements {
            let name = target.file_name().ok_or_else(|| anyhow::anyhow!("replacement has no filename"))?;
            let backup = backup_dir.path().join(name);
            anyhow::ensure!(!fs::try_exists(&backup).await?, "duplicate EditOp replacement filename");
            fs::copy(target, &backup).await?;
            files.push((staged, target, history.join(name)));
        }
        // The recovery marker is visible only when every pre-edit file is backed up.
        fs::write(backup_dir.path().join(".edit-pending"), b"").await?;
        fs::rename(backup_dir.path(), &history).await?;
        let mut installed = 0;
        let published = async {
            for (staged, target, _) in &files {
                fs::rename(staged, target).await?;
                installed += 1;
            }
            self.save_project(&manifest).await
        }.await;
        if let Err(error) = published {
            for (_, target, backup) in files[..installed].iter().rev() {
                if let Err(restore) = fs::copy(backup, target).await {
                    return Err(error.context(format!("EditOp rollback failed ({restore}); backups at {}", history.display())));
                }
            }
            fs::remove_dir_all(&history).await?;
            return Err(error);
        }
        let _ = fs::remove_file(history.join("operations.jsonl")).await;
        let _ = fs::remove_file(history.join(".edit-pending")).await;
        Ok(())
    }

    fn history_dir(&self, id: Uuid, revision: u64) -> PathBuf {
        self.project_dir(id).join("history").join(format!("revision-{revision}"))
    }

    pub async fn operations(&self, id: Uuid) -> anyhow::Result<Vec<Operation>> {
        let source = match fs::read_to_string(self.operations_file(id)).await {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(error) => return Err(error.into()),
        };
        source.lines().filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).map_err(Into::into)).collect()
    }
}

fn advance(manifest: &mut ProjectManifest, actor: Actor, kind: String, summary: String, payload: serde_json::Value) -> anyhow::Result<Operation> {
    manifest.revision = manifest.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("project revision exhausted"))?;
    manifest.updated_at = Utc::now();
    Ok(Operation {
        id: Uuid::new_v4(), project_id: manifest.id, revision: manifest.revision, actor, kind, summary,
        payload, created_at: manifest.updated_at,
    })
}

async fn append_operation(path: &Path, operation: &Operation) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;

    let mut line = serde_json::to_vec(operation)?;
    line.push(b'\n');
    let mut file = fs::OpenOptions::new().create(true).append(true).open(path).await?;
    file.write_all(&line).await?;
    file.sync_all().await?;
    Ok(())
}

pub async fn atomic_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    atomic_write(path, &bytes).await
}

pub async fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).await?;
    }
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    fs::write(&temporary, bytes).await?;
    fs::rename(&temporary, path).await?;
    Ok(())
}

pub async fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> anyhow::Result<T> {
    match fs::read(path).await {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::DemoRequest;

    #[tokio::test]
    async fn project_and_operation_survive_reopening() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let mut project = store.create_project(&DemoRequest::default(), 1_524_096_000_000).await.unwrap();
        assert!(store.project_or_current(None).await.unwrap().is_none());
        project.status = ProjectStatus::Ready;
        let (project, _) = store.record(project, Actor::System, "test", "test write", serde_json::json!({"ok":true})).await.unwrap();
        let (project, _) = store.record(project, Actor::Human, "test.second", "second write", serde_json::json!({"ok":true})).await.unwrap();
        store.set_current(project.id).await.unwrap();
        let reopened = store.project_or_current(None).await.unwrap().unwrap();
        assert_eq!(reopened.revision, 3);
        assert_eq!(reopened.id, project.id);
        let stale = ProjectTarget { project_id: project.id, expected_revision: 2 };
        assert!(matches!(store.ready_project_at(stale).await.unwrap_err().downcast_ref::<StateError>(),
            Some(StateError::RevisionConflict { current: 3, .. })));
        let operations = store.operations(project.id).await.unwrap();
        assert_eq!(operations.len(), 2);
        assert_eq!(operations[0].revision, 2);
        assert_eq!(operations[1].revision, 3);
    }

    #[tokio::test]
    async fn failed_publication_restores_files_without_advancing_revision() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let _guard = store.lock_writes().await.unwrap();
        let project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        let (project, _) = store.record(project, Actor::System, "test.seed", "test", serde_json::json!({})).await.unwrap();
        let dir = store.project_dir(project.id);
        let native = dir.join("timeline.fcproj");
        let staged = dir.join("staged.fcproj");
        let export = dir.join("final.mp4");
        fs::write(&native, b"before").await.unwrap();
        fs::write(&staged, b"after").await.unwrap();
        fs::write(&export, b"before media").await.unwrap();
        let id = project.id;
        let log = fs::read(store.operations_file(id)).await.unwrap();
        let result = store.record_with_replacements(project, Actor::Human, "test", "test".into(), serde_json::json!({}), &[
            (staged, native.clone()), (dir.join("no-staged-file"), export.clone()),
        ]).await;
        assert!(result.is_err());
        assert_eq!(fs::read(native).await.unwrap(), b"before");
        assert_eq!(fs::read(export).await.unwrap(), b"before media");
        assert_eq!(store.project(id).await.unwrap().revision, 2);
        assert_eq!(fs::read(store.operations_file(id)).await.unwrap(), log);
        assert!(!store.history_dir(id, 3).exists());
    }

    #[tokio::test]
    async fn interrupted_replacement_blocks_access_until_recovered() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        let history = store.history_dir(project.id, 2);
        fs::create_dir_all(&history).await.unwrap();
        fs::write(history.join(".edit-pending"), b"").await.unwrap();
        let error = store.project(project.id).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<StateError>(), Some(StateError::EditRecoveryRequired { revision: 2, .. })));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn guard_releases_lock_even_if_a_fork_still_holds_the_descriptor() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        let guard = store.lock_writes().await.unwrap();
        let inherited = guard.0.try_clone().unwrap();
        drop(guard);
        assert!(store.lock_writes().await.is_ok());
        drop(inherited);
    }

    #[tokio::test]
    async fn write_lock_is_shared_by_independent_stores() {
        let directory = tempfile::tempdir().unwrap();
        let first = Store::new(directory.path().to_path_buf());
        let second = first.clone();
        let guard = first.lock_writes().await.unwrap();
        assert!(matches!(second.lock_writes().await.unwrap_err().downcast_ref::<StateError>(), Some(StateError::Busy)));
        assert!(matches!(second.lock_reads().await.unwrap_err().downcast_ref::<StateError>(), Some(StateError::Busy)));
        drop(guard);
        let snapshot = second.lock_reads().await.unwrap();
        assert!(first.lock_reads().await.is_ok());
        assert!(matches!(first.lock_writes().await.unwrap_err().downcast_ref::<StateError>(), Some(StateError::Busy)));
        drop(snapshot);
        assert!(second.lock_writes().await.is_ok());
    }
}
