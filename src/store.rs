use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use tokio::fs;
use uuid::Uuid;

use crate::domain::{Actor, AudioItem, DemoRequest, NativeProjects, Operation, ProjectManifest, ProjectStatus, TICKS_PER_SECOND};

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self { Self { root } }

    pub fn projects_dir(&self) -> PathBuf { self.root.join("projects") }
    pub fn media_dir(&self) -> PathBuf { self.root.join("media") }
    pub fn uploads_dir(&self) -> PathBuf { self.root.join("uploads") }
    fn library_file(&self) -> PathBuf { self.root.join("library.json") }
    fn current_file(&self) -> PathBuf { self.root.join("current-project") }

    pub async fn init(&self) -> anyhow::Result<()> {
        fs::create_dir_all(self.projects_dir()).await?;
        fs::create_dir_all(self.media_dir()).await?;
        fs::create_dir_all(self.uploads_dir()).await?;
        Ok(())
    }

    pub async fn library(&self) -> anyhow::Result<Vec<AudioItem>> {
        read_json_or_default(&self.library_file()).await
    }

    pub async fn save_library(&self, items: &[AudioItem]) -> anyhow::Result<()> {
        atomic_json(&self.library_file(), items).await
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
        atomic_json(&self.project_file(id), &manifest).await?;
        self.set_current(id).await?;
        Ok(manifest)
    }

    pub fn project_dir(&self, id: Uuid) -> PathBuf { self.projects_dir().join(id.to_string()) }
    pub fn project_file(&self, id: Uuid) -> PathBuf { self.project_dir(id).join("project.json") }
    pub fn operations_file(&self, id: Uuid) -> PathBuf { self.project_dir(id).join("operations.jsonl") }

    pub async fn save_project(&self, manifest: &ProjectManifest) -> anyhow::Result<()> {
        atomic_json(&self.project_file(manifest.id), manifest).await
    }

    pub async fn current_project(&self) -> anyhow::Result<Option<ProjectManifest>> {
        match fs::read_to_string(self.current_file()).await {
            Ok(id) => {
                let id = Uuid::parse_str(id.trim())?;
                Ok(Some(read_json(&self.project_file(id)).await?))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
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

pub async fn read_json<T: DeserializeOwned>(path: &Path) -> anyhow::Result<T> {
    let bytes = fs::read(path).await?;
    Ok(serde_json::from_slice(&bytes)?)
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
        let project = store.create_project(&DemoRequest::default(), 1_524_096_000_000).await.unwrap();
        let (project, _) = store.record(project, Actor::System, "test", "test write", serde_json::json!({"ok":true})).await.unwrap();
        let (project, _) = store.record(project, Actor::Human, "test.second", "second write", serde_json::json!({"ok":true})).await.unwrap();
        let reopened = store.current_project().await.unwrap().unwrap();
        assert_eq!(reopened.revision, 3);
        assert_eq!(reopened.id, project.id);
        let operations = store.operations(project.id).await.unwrap();
        assert_eq!(operations.len(), 2);
        assert_eq!(operations[0].revision, 2);
        assert_eq!(operations[1].revision, 3);
    }
}
