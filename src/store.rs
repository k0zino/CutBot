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

    async fn open_lock(&self) -> anyhow::Result<File> {
        Ok(fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .open(self.root.join(".cutbot-write.lock")).await?.into_std().await)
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
        manifest.revision += 1;
        manifest.updated_at = Utc::now();
        let operation = Operation {
            id: Uuid::new_v4(),
            project_id: manifest.id,
            revision: manifest.revision,
            actor,
            kind: kind.into(),
            summary: summary.into(),
            payload,
            created_at: manifest.updated_at,
        };
        self.save_project(&manifest).await?;
        let mut line = serde_json::to_vec(&operation)?;
        line.push(b'\n');
        let mut file = fs::OpenOptions::new().create(true).append(true)
            .open(self.operations_file(manifest.id)).await?;
        use tokio::io::AsyncWriteExt;
        file.write_all(&line).await?;
        file.sync_all().await?;
        Ok((manifest, operation))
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
