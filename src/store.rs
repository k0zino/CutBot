use std::{fs::{File, TryLockError}, io::ErrorKind, path::{Path, PathBuf}};

use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use tokio::fs;
use uuid::Uuid;

use crate::{
    database::Database,
    domain::{Actor, AudioItem, DemoRequest, NativeProjects, Operation, ProjectManifest, ProjectPackage, ProjectStatus, ProjectTarget, StateError},
    time::TICKS_PER_SECOND,
};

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
    pub database: Database,
}

impl Store {
    pub fn new(root: PathBuf) -> Self { Self { database: Database::new(&root), root } }

    pub fn projects_dir(&self) -> PathBuf { self.root.join("projects") }
    pub fn media_dir(&self) -> PathBuf { self.root.join("media") }
    pub fn uploads_dir(&self) -> PathBuf { self.root.join("uploads") }
    pub fn live_dir(&self) -> PathBuf { self.root.join(".filmcraft-live") }
    pub fn subtitles_dir(&self) -> PathBuf { self.root.join("subtitles") }
    fn library_file(&self) -> PathBuf { self.root.join("library.json") }

    pub async fn init(&self) -> anyhow::Result<()> {
        fs::create_dir_all(self.projects_dir()).await?;
        fs::create_dir_all(self.media_dir()).await?;
        fs::create_dir_all(self.uploads_dir()).await?;
        self.database.migrate(self.projects_dir(), self.root.join("current-project")).await?;
        Ok(())
    }

    /// Hold this guard from reading the write preconditions through committing the result.
    /// Web, CLI and MCP can be separate processes using the same data directory.
    pub async fn lock_writes(&self) -> anyhow::Result<FileLock> {
        let file = self.open_lock().await?;
        let guard = Self::locked(file.try_lock(), file)?;
        if fs::try_exists(self.filmcraft_edit_dir()).await? {
            let store = self.clone();
            // Keep the lock even if a client times out while recovery is in progress.
            return tokio::spawn(async move {
                store.finish_filmcraft_edit().await?;
                Ok(guard)
            }).await?;
        }
        Ok(guard)
    }

    /// Native readouts and revision polling must not report a half-installed render.
    pub async fn lock_reads(&self) -> anyhow::Result<FileLock> {
        let file = self.open_lock().await?;
        let guard = Self::locked(file.try_lock_shared(), file)?;
        if fs::try_exists(self.filmcraft_edit_dir()).await? {
            drop(guard);
            return self.lock_writes().await;
        }
        Ok(guard)
    }

    async fn open_lock(&self) -> anyhow::Result<File> {
        self.open_named_lock(".cutbot-write.lock").await
    }

    pub async fn lock_qa_worker(&self) -> anyhow::Result<FileLock> {
        let file = self.open_named_lock(".cutbot-qa-worker.lock").await?;
        Self::locked(file.try_lock(), file)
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
        // A crash here can leave an empty indexed directory. A manifest always has a row.
        self.database.register_project(id).await?;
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
        match self.database.selected_project().await? {
            Some(id) => Ok(Some(self.project(id).await?)),
            None => Ok(None),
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
        for id in self.database.project_ids().await? {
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
        self.database.select_project(id).await
    }

    pub async fn project_package(&self, id: Uuid) -> anyhow::Result<ProjectPackage> {
        let _guard = self.lock_reads().await?;
        let project = self.project(id).await?;
        let operations = self.committed_operations(&project).await?;
        Ok(ProjectPackage { format: "cutbot.project-package", schema_version: 1, project, operations })
    }

    pub fn next_operation(
        manifest: &mut ProjectManifest,
        actor: Actor,
        kind: impl Into<String>,
        summary: impl Into<String>,
        payload: serde_json::Value,
    ) -> anyhow::Result<Operation> {
        manifest.revision = manifest.revision.checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("project revision exhausted"))?;
        manifest.updated_at = Utc::now();
        Ok(Operation {
            id: Uuid::new_v4(),
            project_id: manifest.id,
            revision: manifest.revision,
            actor,
            kind: kind.into(),
            summary: summary.into(),
            payload,
            created_at: manifest.updated_at,
        })
    }

    pub async fn record(
        &self,
        mut manifest: ProjectManifest,
        actor: Actor,
        kind: impl Into<String>,
        summary: impl Into<String>,
        payload: serde_json::Value,
    ) -> anyhow::Result<(ProjectManifest, Operation)> {
        let operation = Self::next_operation(&mut manifest, actor, kind, summary, payload)?;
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

    fn filmcraft_edit_dir(&self) -> PathBuf {
        self.root.join(".cutbot-filmcraft-edit")
    }

    /// Publish a verified FilmCraft edit under the data-directory write lock.
    pub async fn commit_filmcraft_edit(
        &self, manifest: &ProjectManifest, operation: &Operation, original: &[u8], edited: &[u8],
    ) -> anyhow::Result<()> {
        self.prepare_filmcraft_edit(manifest, operation, original, edited).await?;
        self.finish_filmcraft_edit().await
    }

    async fn prepare_filmcraft_edit(
        &self, manifest: &ProjectManifest, operation: &Operation, original: &[u8], edited: &[u8],
    ) -> anyhow::Result<()> {
        let staged = tempfile::tempdir_in(&self.root)?;
        let mut log = match fs::read(self.operations_file(manifest.id)).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        if !log.is_empty() && !log.ends_with(b"\n") {
            log.push(b'\n');
        }
        serde_json::to_writer(&mut log, operation)?;
        log.push(b'\n');
        fs::write(staged.path().join("operations.jsonl"), log).await?;
        fs::write(staged.path().join("project.json"), serde_json::to_vec_pretty(manifest)?).await?;
        fs::write(staged.path().join("original.fcproj"), original).await?;
        fs::write(staged.path().join("edited.fcproj"), edited).await?;

        let native = manifest.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
        anyhow::ensure!(fs::read(&native.path).await? == original, StateError::FilmCraftConflict);
        // A visible journal always contains the complete, verified edit and audit entry.
        fs::rename(staged.path(), self.filmcraft_edit_dir()).await?;
        Ok(())
    }

    async fn finish_filmcraft_edit(&self) -> anyhow::Result<()> {
        let pending = self.filmcraft_edit_dir();
        let manifest: ProjectManifest = serde_json::from_slice(&fs::read(pending.join("project.json")).await?)?;
        let current = self.project(manifest.id).await?;
        if current.revision != manifest.revision {
            anyhow::ensure!(current.revision.checked_add(1) == Some(manifest.revision), StateError::FilmCraftConflict);
            let native = manifest.native.filmcraft.as_ref().ok_or_else(|| anyhow::anyhow!("FilmCraft project is missing"))?;
            anyhow::ensure!(current.native.filmcraft.as_ref().map(|artifact| &artifact.path) == Some(&native.path),
                StateError::FilmCraftConflict);
            let installed = fs::read(&native.path).await?;
            let edited = fs::read(pending.join("edited.fcproj")).await?;
            let log = fs::read(pending.join("operations.jsonl")).await?;
            if installed != edited {
                let original = fs::read(pending.join("original.fcproj")).await?;
                anyhow::ensure!(installed == original, StateError::FilmCraftConflict);
                atomic_write(&native.path, &edited).await?;
            }
            atomic_write(&self.operations_file(manifest.id), &log).await?;
            // Publish the revision last. Readers only show audit entries through this revision.
            self.save_project(&manifest).await?;
        }
        let cleanup = tempfile::tempdir_in(&self.root)?;
        fs::rename(pending, cleanup.path().join("committed")).await?;
        Ok(())
    }

    pub async fn committed_operations(&self, project: &ProjectManifest) -> anyhow::Result<Vec<Operation>> {
        Ok(self.operations(project.id).await?.into_iter()
            .filter(|operation| operation.revision <= project.revision).collect())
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
    use crate::domain::{Artifact, DemoRequest};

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
    async fn sqlite_index_imports_legacy_projects_and_default_once() {
        let source = tempfile::tempdir().unwrap();
        let archives = tempfile::tempdir().unwrap();
        let original = Store::new(source.path().to_path_buf());
        original.init().await.unwrap();
        let project = original.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        let (project, operation) = original.record(project, Actor::System, "test", "compiled", serde_json::json!({})).await.unwrap();

        let migrated = Store::new(archives.path().to_path_buf());
        fs::create_dir_all(migrated.project_dir(project.id)).await.unwrap();
        fs::copy(original.project_file(project.id), migrated.project_file(project.id)).await.unwrap();
        fs::copy(original.operations_file(project.id), migrated.operations_file(project.id)).await.unwrap();
        let legacy_pointer = archives.path().join("current-project");
        fs::write(&legacy_pointer, project.id.to_string()).await.unwrap();
        let other_process = migrated.clone();
        tokio::try_join!(migrated.init(), other_process.init()).unwrap();

        assert_eq!(migrated.projects().await.unwrap().len(), 1);
        assert_eq!(migrated.project_or_current(None).await.unwrap().unwrap().id, project.id);
        let package = migrated.project_package(project.id).await.unwrap();
        assert_eq!(package.project.revision, project.revision);
        assert_eq!(package.operations[0].id, operation.id);
        let next = migrated.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        migrated.set_current(next.id).await.unwrap();
        other_process.init().await.unwrap();
        assert_eq!(other_process.project_or_current(None).await.unwrap().unwrap().id, next.id);
        assert_eq!(fs::read_to_string(legacy_pointer).await.unwrap(), project.id.to_string());
    }

    #[tokio::test]
    async fn filmcraft_edit_recovers_after_native_install() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let guard = store.lock_writes().await.unwrap();
        let mut project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        let native = store.project_dir(project.id).join("timeline.fcproj");
        fs::write(&native, b"original timeline").await.unwrap();
        project.native.filmcraft = Some(Artifact {
            role: "filmcraft".into(), provider: "filmcraft".into(), path: native.clone(), metadata: Default::default(),
        });
        project.status = ProjectStatus::Ready;
        let (mut project, initial) = store.record(project, Actor::System, "project.compile", "compiled", serde_json::json!({})).await.unwrap();
        let operation = Store::next_operation(&mut project, Actor::Ai, "timeline.marker.batch", "verified", serde_json::json!({})).unwrap();
        store.prepare_filmcraft_edit(&project, &operation, b"original timeline", b"verified timeline").await.unwrap();
        atomic_write(&native, b"verified timeline").await.unwrap();
        assert_eq!(store.project(project.id).await.unwrap().revision, initial.revision);
        drop(guard);

        let reopened = Store::new(directory.path().to_path_buf());
        let read = reopened.lock_reads().await.unwrap();
        assert!(!fs::try_exists(store.filmcraft_edit_dir()).await.unwrap());
        assert_eq!(reopened.project(project.id).await.unwrap().revision, operation.revision);
        assert_eq!(fs::read(&native).await.unwrap(), b"verified timeline");
        let operations = reopened.operations(project.id).await.unwrap();
        assert_eq!(operations.iter().map(|entry| entry.id).collect::<Vec<_>>(), [initial.id, operation.id]);
        drop(read);
        let _write = reopened.lock_writes().await.unwrap();
        assert_eq!(reopened.operations(project.id).await.unwrap().len(), 2);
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
