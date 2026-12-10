use std::{fs::{File, TryLockError}, io::ErrorKind, path::{Path, PathBuf}};

use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use tokio::fs;
use uuid::Uuid;

use crate::{domain::{Actor, AudioItem, DemoRequest, NativeProjects, Operation, ProjectManifest, ProjectStatus, ProjectTarget, StateError}, time::TICKS_PER_SECOND};

/// Files a journaled commit may replace. Recovery and rollback accept only these
/// names, so a new caller cannot create a journal that `recover-edit` will refuse.
pub const RECOVERABLE: &[&str] = &[
    "operations.jsonl", "timeline.fcproj", "title.ecproj",
    "preview.png", "final.mp4", "title-alpha.mov", "title-preview.png", "highlight-alpha.mov",
];

pub fn recoverable(name: &str) -> bool { RECOVERABLE.contains(&name) }

/// Registered files that live directly in the project directory. Media outside it
/// (library audio, uploads, imported assets) is immutable input, never replaced.
pub(crate) fn managed_paths(manifest: &ProjectManifest) -> impl Iterator<Item = &Path> {
    manifest.native.filmcraft.iter().map(|artifact| artifact.path.as_path())
        .chain(manifest.native.effectcraft.iter().map(|artifact| artifact.path.as_path()))
        .chain(manifest.artifacts.iter().map(|artifact| artifact.path.as_path()))
}

#[derive(serde::Deserialize, Serialize)]
struct PendingFile {
    name: String,
    before: Option<String>,
    after: String,
}

#[derive(serde::Deserialize, Serialize)]
struct PendingEdit {
    manifest_hash: String,
    files: Vec<PendingFile>,
}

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

    pub async fn lock_cut_task(&self, id: Uuid) -> anyhow::Result<FileLock> {
        let file = self.open_named_lock(&format!("projects/{id}/.cut-task.lock")).await?;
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
        let project = self.project_at(target).await?;
        if project.status != ProjectStatus::Ready { return Err(StateError::ProjectNotReady(project.id).into()); }
        Ok(project)
    }

    /// Revision precondition without the readiness requirement, for manifest-only writes.
    pub async fn project_at(&self, target: ProjectTarget) -> anyhow::Result<ProjectManifest> {
        let project = self.project(target.project_id).await?;
        if project.revision != target.expected_revision {
            return Err(StateError::RevisionConflict {
                project_id: project.id, expected: target.expected_revision, current: project.revision,
            }.into());
        }
        Ok(project)
    }

    pub async fn projects(&self) -> anyhow::Result<Vec<ProjectManifest>> {
        Ok(self.projects_with_warnings().await?.0)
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
        mut payload: serde_json::Value,
    ) -> anyhow::Result<(ProjectManifest, Operation)> {
        let next = manifest.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("project revision exhausted"))?;
        // Keep the manifest this write replaces, plus the fingerprints of the files it
        // leaves in place, so an older revision can be reconstructed and verified.
        let previous = fs::read(self.project_file(manifest.id)).await?;
        let fingerprints = self.managed_fingerprints(&manifest).await?;
        if let Some(map) = payload.as_object_mut() { map.insert("files".into(), fingerprints); }
        let operation = advance(&mut manifest, actor, kind.into(), summary.into(), payload)?;
        atomic_write(&self.history_dir(manifest.id, next).join("project.json"), &previous).await?;
        self.save_project(&manifest).await?;
        append_operation(&self.operations_file(manifest.id), &operation).await?;
        Ok((manifest, operation))
    }

    async fn managed_fingerprints(&self, manifest: &ProjectManifest) -> anyhow::Result<serde_json::Value> {
        let dir = fs::canonicalize(self.project_dir(manifest.id)).await?;
        let mut files = serde_json::Map::new();
        for path in managed_paths(manifest) {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            if !recoverable(name) { continue; }
            let Some(parent) = path.parent() else { continue };
            if fs::canonicalize(parent).await.ok().as_deref() != Some(dir.as_path()) { continue; }
            let Ok(hash) = verified_hash(path).await else { continue };
            files.insert(name.to_owned(), serde_json::json!({"before": hash, "after": hash}));
        }
        Ok(serde_json::Value::Object(files))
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
        mut payload: serde_json::Value,
        replacements: &[(PathBuf, PathBuf)],
    ) -> anyhow::Result<()> {
        let next = manifest.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("project revision exhausted"))?;
        let dir = self.project_dir(manifest.id);
        let log = self.operations_file(manifest.id);
        let manifest_path = self.project_file(manifest.id);
        let previous = fs::read(&manifest_path).await?;
        let initializes_timeline = manifest.status == ProjectStatus::Ready
            && serde_json::from_slice::<ProjectManifest>(&previous)?.is_blank();
        let history = self.history_dir(manifest.id, next);
        let history_root = dir.join("history");
        fs::create_dir_all(&history_root).await?;
        self.reserve_history(&history).await?;
        let backup_dir = tempfile::Builder::new().prefix(".edit-backup-").tempdir_in(&history_root)?;

        // Back up and fingerprint every target before anything is published.
        let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut journal = PendingEdit { manifest_hash: verified_hash(&manifest_path).await?, files: Vec::new() };
        let mut fingerprints = serde_json::Map::new();
        for (staged, target) in replacements {
            let name = target.file_name().and_then(|name| name.to_str())
                .ok_or_else(|| anyhow::anyhow!("replacement has no filename"))?;
            anyhow::ensure!(recoverable(name), "journaled commits only replace registered project files: {name}");
            let backup = backup_dir.path().join(name);
            anyhow::ensure!(!fs::try_exists(&backup).await?, "duplicate EditOp replacement filename");
            let before = if initializes_timeline && name != "operations.jsonl" {
                match fs::symlink_metadata(target).await {
                    Err(error) if error.kind() == ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                    Ok(_) => anyhow::bail!("草稿里已有同名文件，未覆盖"),
                }
            } else {
                fs::copy(target, &backup).await?;
                Some(verified_hash(&backup).await?)
            };
            let after = verified_hash(staged).await?;
            journal.files.push(PendingFile { name: name.to_owned(), before: before.clone(), after: after.clone() });
            fingerprints.insert(name.to_owned(), serde_json::json!({"before": before, "after": after}));
            files.push((staged.clone(), target.clone()));
        }
        let log_backup = backup_dir.path().join("operations.jsonl");
        fs::copy(&log, &log_backup).await?;
        let log_before = verified_hash(&log_backup).await?;
        if let Some(map) = payload.as_object_mut() { map.insert("files".into(), serde_json::Value::Object(fingerprints)); }
        let operation = advance(&mut manifest, actor, kind.into(), summary, payload)?;
        // The log is replaced with the rest of the batch, so an interrupted commit never
        // leaves a published operation without its manifest.
        let staged_log = tempfile::Builder::new().prefix(".edit-log-").tempfile_in(&dir)?.into_temp_path();
        fs::copy(&log, &staged_log).await?;
        append_operation(&staged_log, &operation).await?;
        journal.files.push(PendingFile {
            name: "operations.jsonl".into(), before: Some(log_before), after: verified_hash(&staged_log).await?,
        });
        files.push((staged_log.to_path_buf(), log.clone()));

        // The recovery marker is visible only when every pre-edit file is backed up.
        atomic_json(&backup_dir.path().join(".edit-pending"), &journal).await?;
        atomic_write(&backup_dir.path().join("project.json"), &previous).await?;
        fs::rename(backup_dir.path(), &history).await?;
        let published = async {
            for (staged, target) in &files {
                fs::rename(staged, target).await?;
            }
            self.save_project(&manifest).await
        }.await;
        if let Err(error) = published {
            if let Err(restore) = self.restore_pending(manifest.id, manifest.revision - 1).await {
                return Err(error.context(format!("EditOp rollback failed ({restore}); backups at {}", history.display())));
            }
            return Err(error);
        }
        let _ = fs::remove_file(history.join("operations.jsonl")).await;
        let _ = fs::remove_file(history.join(".edit-pending")).await;
        Ok(())
    }

    /// A directory for the next revision may only be reused when no interrupted
    /// commit still needs its backups.
    async fn reserve_history(&self, history: &Path) -> anyhow::Result<()> {
        if !fs::try_exists(history).await? { return Ok(()); }
        anyhow::ensure!(!fs::try_exists(history.join(".edit-pending")).await?,
            "下一次版本的历史目录留有未恢复的提交：{}", history.display());
        fs::remove_dir_all(history).await?;
        Ok(())
    }

    /// Start a commit that must install some files before the rest can be produced
    /// (for example a re-rendered title that FilmCraft reads at its registered path).
    /// Every install is journaled first, so an interruption is recoverable and a
    /// handled failure can be rolled back in process.
    pub async fn begin_edit(&self, manifest: &ProjectManifest) -> anyhow::Result<EditSession> {
        let revision = manifest.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("project revision exhausted"))?;
        let history = self.history_dir(manifest.id, revision);
        anyhow::ensure!(!fs::try_exists(history.join(".edit-pending")).await?,
            "上一次提交尚未恢复：{}", history.display());
        fs::create_dir_all(&history).await?;
        let log = self.operations_file(manifest.id);
        let log_backup = history.join("operations.jsonl");
        fs::copy(&log, &log_backup).await?;
        let previous = fs::read(self.project_file(manifest.id)).await?;
        atomic_write(&history.join("project.json"), &previous).await?;
        let journal = PendingEdit {
            manifest_hash: verified_hash(&self.project_file(manifest.id)).await?,
            files: vec![PendingFile {
                name: "operations.jsonl".into(), before: Some(verified_hash(&log_backup).await?), after: String::new(),
            }],
        };
        atomic_json(&history.join(".edit-pending"), &journal).await?;
        Ok(EditSession {
            store: self.clone(), id: manifest.id, revision, history, journal,
            fingerprints: serde_json::Map::new(), installed: Vec::new(),
        })
    }

    /// Explicit recovery only with the editor closed. Never overwrite a third state.
    pub async fn recover_edit(&self, target: ProjectTarget) -> anyhow::Result<()> {
        let _guard = self.lock_writes().await?;
        self.restore_pending(target.project_id,target.expected_revision).await
    }

    async fn restore_pending(&self, id: Uuid, revision: u64) -> anyhow::Result<()> {
        use anyhow::{Context, ensure};
        let dir = self.project_dir(id);
        let manifest = self.project_file(id);
        let p: ProjectManifest = serde_json::from_slice(&fs::read(&manifest).await?)?;
        ensure!(p.id == id && p.revision == revision, "工程已发布或版本不匹配，拒绝恢复");
        let history = self.history_dir(id, revision.checked_add(1).context("revision overflow")?);
        let bytes = fs::read(history.join(".edit-pending")).await.context("没有待恢复的提交")?;
        let journal: PendingEdit = serde_json::from_slice(&bytes).context("缺少完整恢复清单，需人工检查备份")?;
        ensure!(journal.manifest_hash == verified_hash(&manifest).await?, "工程清单已变化");
        let mut names = std::collections::BTreeSet::new();
        let mut changed = Vec::new();
        for entry in &journal.files {
            let name = entry.name.as_str();
            ensure!(recoverable(name) && names.insert(name), "恢复清单文件名不合法");
            if let Some(hash) = &entry.before {
                ensure!(verified_hash(&history.join(name)).await? == *hash, "备份校验失败");
            } else {
                ensure!(p.is_blank() && name != "operations.jsonl", "缺少备份");
            }
            let current = match verified_hash(&dir.join(name)).await {
                Ok(hash) => Some(hash),
                Err(err) if err.kind() == ErrorKind::NotFound => None,
                Err(err) => return Err(err.into()),
            };
            if current != entry.before {
                // An empty `after` marks a journaled step that has not run yet.
                ensure!(!entry.after.is_empty() && current.as_ref() == Some(&entry.after), "文件有外部修改，拒绝覆盖");
                changed.push(entry);
            }
        }
        ensure!(names.contains("operations.jsonl"), "缺少操作日志备份");
        for entry in changed {
            let target = dir.join(&entry.name);
            ensure!(verified_hash(&target).await? == entry.after, "恢复期间文件有变化");
            if let Some(hash) = &entry.before {
                let tmp = tempfile::NamedTempFile::new_in(&dir)?.into_temp_path();
                fs::copy(history.join(&entry.name), &tmp).await?;
                ensure!(verified_hash(&tmp).await? == *hash, "备份在恢复中发生变化");
                fs::rename(&tmp,target).await?;
            } else {
                fs::rename(target, history.join(&entry.name)).await?;
            }
        }
        // One rename unblocks the old revision. Keep the journal and backups for inspection.
        fs::rename(&history, history.with_file_name(format!(".recovered-{}",Uuid::new_v4()))).await?;
        Ok(())
    }

    pub fn history_dir(&self, id: Uuid, revision: u64) -> PathBuf {
        self.project_dir(id).join("history").join(format!("revision-{revision}"))
    }

    pub async fn rename_project(&self, target: ProjectTarget, name: &str) -> anyhow::Result<ProjectManifest> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty() && name.chars().count() <= 120 && !name.chars().any(char::is_control),
            "请填写 1 至 120 个字的工程名称");
        let _guard = self.lock_writes().await?;
        let mut project = self.project_at(target).await?;
        project.name = name.to_owned();
        let (project, _) = self.record(project, Actor::Human, "project.rename",
            format!("重命名为「{name}"), serde_json::json!({"name": name})).await?;
        Ok(project)
    }

    /// Remove a project and its derived media. `project()` still refuses while an
    /// interrupted commit needs its backups, so recovery data is never discarded.
    pub async fn delete_project(&self, target: ProjectTarget) -> anyhow::Result<()> {
        let _guard = self.lock_writes().await?;
        let project = self.project_at(target).await?;
        fs::remove_dir_all(self.project_dir(project.id)).await?;
        let current = fs::read_to_string(self.current_file()).await.ok();
        if current.as_deref().map(str::trim) == Some(project.id.to_string().as_str()) {
            let _ = fs::remove_file(self.current_file()).await;
        }
        Ok(())
    }

    /// Skip unreadable projects instead of failing the whole listing. The caller
    /// reports them so a damaged directory never hides every other project.
    pub async fn projects_with_warnings(&self) -> anyhow::Result<(Vec<ProjectManifest>, Vec<String>)> {
        let mut projects = Vec::new();
        let mut warnings = Vec::new();
        let mut entries = fs::read_dir(self.projects_dir()).await?;
        while let Some(entry) = entries.next_entry().await? {
            if !entry.file_type().await?.is_dir() { continue; }
            let Some(id) = entry.file_name().to_str().and_then(|name| Uuid::parse_str(name).ok()) else { continue; };
            match self.project(id).await {
                Ok(project) => projects.push(project),
                // A new directory can exist before its first manifest is published.
                Err(error) if matches!(error.downcast_ref::<StateError>(), Some(StateError::ProjectNotFound(_))) => (),
                Err(error) => warnings.push(format!("工程 {id} 无法读取：{error}")),
            }
        }
        projects.sort_by_key(|project| std::cmp::Reverse(project.created_at));
        Ok((projects, warnings))
    }

    pub async fn operations(&self, id: Uuid) -> anyhow::Result<Vec<Operation>> {
        Ok(self.operations_with_warnings(id).await?.0)
    }

    /// A torn or hand-edited line must not hide the rest of the audit trail.
    pub async fn operations_with_warnings(&self, id: Uuid) -> anyhow::Result<(Vec<Operation>, Vec<String>)> {
        let source = match fs::read_to_string(self.operations_file(id)).await {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], vec![])),
            Err(error) => return Err(error.into()),
        };
        let mut operations = Vec::new();
        let mut warnings = Vec::new();
        for (index, line) in source.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(operation) => operations.push(operation),
                Err(error) => warnings.push(format!("操作日志第 {} 行无法解析：{error}", index + 1)),
            }
        }
        Ok((operations, warnings))
    }
}

/// A commit that must install some files before the rest can be produced. Every
/// install is journaled before it happens, so an interruption leaves a recoverable
/// marker and a handled failure can be undone in process.
pub struct EditSession {
    store: Store,
    id: Uuid,
    revision: u64,
    history: PathBuf,
    journal: PendingEdit,
    fingerprints: serde_json::Map<String, serde_json::Value>,
    installed: Vec<(PathBuf, Option<PathBuf>)>,
}

impl EditSession {
    /// Replace a registered project file. The backup, the fingerprints and the
    /// recovery marker are written before the file is swapped.
    pub async fn install(&mut self, staged: &Path, target: &Path) -> anyhow::Result<()> {
        let name = target.file_name().and_then(|name| name.to_str())
            .ok_or_else(|| anyhow::anyhow!("replacement has no filename"))?;
        anyhow::ensure!(recoverable(name), "journaled commits only replace registered project files: {name}");
        anyhow::ensure!(!self.journal.files.iter().any(|file| file.name == name), "duplicate replacement filename");
        let backup = self.history.join(name);
        anyhow::ensure!(!fs::try_exists(&backup).await?, "history already contains {name}");
        let before = if fs::try_exists(target).await? {
            fs::copy(target, &backup).await?;
            Some(verified_hash(&backup).await?)
        } else { None };
        let after = verified_hash(staged).await?;
        self.journal.files.push(PendingFile { name: name.to_owned(), before: before.clone(), after: after.clone() });
        self.fingerprints.insert(name.to_owned(), serde_json::json!({"before": before, "after": after}));
        atomic_json(&self.history.join(".edit-pending"), &self.journal).await?;
        if let Err(error) = fs::rename(staged, target).await {
            if before.is_some() { let _ = fs::rename(&backup, target).await; }
            return Err(error.into());
        }
        self.installed.push((target.to_path_buf(), before.map(|_| backup)));
        Ok(())
    }

    pub async fn commit(
        mut self, mut manifest: ProjectManifest, actor: Actor, kind: &str, summary: String, mut payload: serde_json::Value,
    ) -> anyhow::Result<ProjectManifest> {
        anyhow::ensure!(manifest.id == self.id && manifest.revision.checked_add(1) == Some(self.revision),
            "staged commit does not match the project revision");
        if let Some(map) = payload.as_object_mut() {
            map.insert("files".into(), serde_json::Value::Object(std::mem::take(&mut self.fingerprints)));
        }
        let operation = advance(&mut manifest, actor, kind.into(), summary, payload)?;
        let dir = self.store.project_dir(self.id);
        let log = self.store.operations_file(self.id);
        let staged_log = tempfile::Builder::new().prefix(".edit-log-").tempfile_in(&dir)?.into_temp_path();
        fs::copy(&log, &staged_log).await?;
        append_operation(&staged_log, &operation).await?;
        if let Some(entry) = self.journal.files.iter_mut().find(|file| file.name == "operations.jsonl") {
            entry.after = verified_hash(&staged_log).await?;
        }
        atomic_json(&self.history.join(".edit-pending"), &self.journal).await?;
        fs::rename(&staged_log, &log).await?;
        self.store.save_project(&manifest).await?;
        let _ = fs::remove_file(self.history.join(".edit-pending")).await;
        let _ = fs::remove_file(self.history.join("operations.jsonl")).await;
        Ok(manifest)
    }

    /// Undo every install this session performed and clear the recovery marker.
    pub async fn rollback(self) -> anyhow::Result<()> {
        for (target, backup) in self.installed.into_iter().rev() {
            match backup {
                Some(backup) => fs::rename(&backup, &target).await?,
                None => { let _ = fs::remove_file(&target).await; }
            }
        }
        let _ = fs::remove_dir_all(&self.history).await;
        Ok(())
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

pub async fn verified_hash(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;
    if !fs::symlink_metadata(path).await?.is_file() {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "material is not a regular file"));
    }
    let mut file = fs::File::open(path).await?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let size = file.read(&mut buffer).await?;
        if size == 0 { break; }
        hash.update(&buffer[..size]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub async fn atomic_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    atomic_write(path, &bytes).await
}

pub async fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).await?;
    }
    let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = fs::File::create(&temporary).await?;
    file.write_all(bytes).await?;
    // The manifest is only durable once both the bytes and the rename reach the disk.
    // Without this the recovery journal can outlive the files it describes.
    file.sync_all().await?;
    drop(file);
    fs::rename(&temporary, path).await?;
    if let Some(parent) = path.parent() { sync_directory(parent).await; }
    Ok(())
}

/// Make a rename durable. Opening a directory is not portable, so failures are ignored.
async fn sync_directory(directory: &Path) {
    if let Ok(file) = fs::File::open(directory).await {
        let _ = file.sync_all().await;
    }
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

    #[tokio::test]
    async fn recovery_checks_all_files_before_restoring_and_keeps_revision() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let p = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        let target = ProjectTarget {project_id:p.id, expected_revision:p.revision};
        let dir = store.project_dir(p.id);
        let history = store.history_dir(p.id,p.revision+1);
        fs::create_dir_all(&history).await.unwrap();
        let mut pending = PendingEdit {
            manifest_hash:verified_hash(&store.project_file(p.id)).await.unwrap(), files:Vec::new(),
        };
        for name in ["timeline.fcproj","final.mp4","operations.jsonl"] {
            fs::write(history.join(name), b"old").await.unwrap();
            fs::write(dir.join(name), b"replacement").await.unwrap();
            pending.files.push(PendingFile {
                name:name.into(), before:Some(verified_hash(&history.join(name)).await.unwrap()),
                after:verified_hash(&dir.join(name)).await.unwrap(),
            });
        }
        atomic_json(&history.join(".edit-pending"), &pending).await.unwrap();
        fs::write(dir.join("operations.jsonl"), b"external").await.unwrap();
        assert!(store.recover_edit(target).await.is_err());
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"replacement");
        fs::write(dir.join("operations.jsonl"), b"old").await.unwrap();
        store.recover_edit(target).await.unwrap();
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"old");
        assert_eq!(store.project(p.id).await.unwrap().revision,p.revision);
        assert!(store.recover_edit(target).await.is_err());
    }

    #[tokio::test]
    async fn a_staged_session_journals_each_install_and_supports_recovery() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let mut project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        project.status = ProjectStatus::Ready;
        let (project, _) = store.record(project, Actor::System, "test.seed", "seed", serde_json::json!({})).await.unwrap();
        let dir = store.project_dir(project.id);
        fs::write(dir.join("final.mp4"), b"old").await.unwrap();
        let staged = dir.join(".staged.mp4");
        fs::write(&staged, b"new").await.unwrap();

        let mut session = store.begin_edit(&project).await.unwrap();
        session.install(&staged, &dir.join("final.mp4")).await.unwrap();
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"new");
        // An interrupted session must block the project instead of serving a mixture.
        let error = store.project(project.id).await.unwrap_err();
        assert!(matches!(error.downcast_ref::<StateError>(), Some(StateError::EditRecoveryRequired { .. })));
        drop(session);
        store.recover_edit(ProjectTarget { project_id: project.id, expected_revision: project.revision }).await.unwrap();
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"old");
        assert_eq!(store.project(project.id).await.unwrap().revision, project.revision);
    }

    #[tokio::test]
    async fn a_failed_staged_session_restores_every_install_and_clears_the_marker() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let mut project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        project.status = ProjectStatus::Ready;
        let (project, _) = store.record(project, Actor::System, "test.seed", "seed", serde_json::json!({})).await.unwrap();
        let dir = store.project_dir(project.id);
        fs::write(dir.join("preview.png"), b"old preview").await.unwrap();
        let staged = dir.join(".staged.png");
        fs::write(&staged, b"new preview").await.unwrap();

        let mut session = store.begin_edit(&project).await.unwrap();
        session.install(&staged, &dir.join("preview.png")).await.unwrap();
        session.rollback().await.unwrap();
        assert_eq!(fs::read(dir.join("preview.png")).await.unwrap(), b"old preview");
        assert_eq!(store.project(project.id).await.unwrap().revision, project.revision);
        assert!(!store.history_dir(project.id, project.revision + 1).exists());
    }

    #[tokio::test]
    async fn a_committed_session_records_fingerprints_and_the_replaced_manifest() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let mut project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        project.status = ProjectStatus::Ready;
        let (project, _) = store.record(project, Actor::System, "test.seed", "seed", serde_json::json!({})).await.unwrap();
        let dir = store.project_dir(project.id);
        fs::write(dir.join("final.mp4"), b"old").await.unwrap();
        let staged = dir.join(".staged.mp4");
        fs::write(&staged, b"new").await.unwrap();
        let before_manifest = fs::read(store.project_file(project.id)).await.unwrap();

        let mut session = store.begin_edit(&project).await.unwrap();
        session.install(&staged, &dir.join("final.mp4")).await.unwrap();
        let committed = session.commit(project.clone(), Actor::Human, "test.render", "render".into(), serde_json::json!({}))
            .await.unwrap();
        assert_eq!(committed.revision, project.revision + 1);
        assert_eq!(fs::read(dir.join("final.mp4")).await.unwrap(), b"new");
        let snapshot = fs::read(store.history_dir(project.id, committed.revision).join("project.json")).await.unwrap();
        assert_eq!(snapshot, before_manifest);
        let operation = store.operations(project.id).await.unwrap().into_iter().last().unwrap();
        assert_eq!(operation.payload["files"]["final.mp4"]["before"].as_str().unwrap(),
            verified_hash(&store.history_dir(project.id, committed.revision).join("final.mp4")).await.unwrap());
        assert!(!fs::try_exists(store.history_dir(project.id, committed.revision).join(".edit-pending")).await.unwrap());
    }

    #[tokio::test]
    async fn projects_can_be_renamed_and_deleted_under_a_revision_precondition() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::new(directory.path().to_path_buf());
        store.init().await.unwrap();
        let project = store.create_project(&DemoRequest::default(), TICKS_PER_SECOND).await.unwrap();
        store.set_current(project.id).await.unwrap();
        let stale = ProjectTarget { project_id: project.id, expected_revision: project.revision + 1 };
        assert!(store.rename_project(stale, "新名字").await.is_err());

        let renamed = store.rename_project(ProjectTarget { project_id: project.id, expected_revision: project.revision }, "新名字")
            .await.unwrap();
        assert_eq!(renamed.name, "新名字");
        assert_eq!(renamed.revision, project.revision + 1);
        assert!(store.rename_project(ProjectTarget { project_id: project.id, expected_revision: renamed.revision }, "  ").await.is_err());

        store.delete_project(ProjectTarget { project_id: project.id, expected_revision: renamed.revision }).await.unwrap();
        assert!(matches!(store.project(project.id).await.unwrap_err().downcast_ref::<StateError>(),
            Some(StateError::ProjectNotFound(_))));
        assert!(store.project_or_current(None).await.unwrap().is_none());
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
