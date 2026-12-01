use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;

const SCHEMA_VERSION: i64 = 5;

#[derive(Clone)]
pub struct Database {
    path: PathBuf,
}

impl Database {
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join("cutbot.sqlite3"),
        }
    }

    pub async fn run<T: Send + 'static>(
        &self,
        query: impl FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let mut connection = Connection::open(path)?;
            connection.busy_timeout(Duration::from_secs(5))?;
            connection.pragma_update(None, "foreign_keys", true)?;
            query(&mut connection)
        })
        .await?
    }

    pub async fn migrate(
        &self,
        projects: PathBuf,
        legacy_selection: PathBuf,
    ) -> anyhow::Result<()> {
        self.run(move |connection| {
            if schema_version(connection)? == SCHEMA_VERSION {
                return Ok(());
            }
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version = schema_version(&transaction)?;
            anyhow::ensure!(
                version <= SCHEMA_VERSION,
                "unsupported CutBot database version {version}"
            );
            if version == 0 {
                transaction.execute_batch(
                    "CREATE TABLE projects (id TEXT PRIMARY KEY NOT NULL);
                     CREATE TABLE project_selection (
                         slot INTEGER PRIMARY KEY CHECK (slot = 1),
                         project_id TEXT NOT NULL REFERENCES projects(id)
                     );",
                )?;
                let mut insert =
                    transaction.prepare("INSERT OR IGNORE INTO projects (id) VALUES (?1)")?;
                for entry in fs::read_dir(projects)? {
                    let entry = entry?;
                    if !entry.file_type()?.is_dir() {
                        continue;
                    }
                    if let Some(id) = entry
                        .file_name()
                        .to_str()
                        .and_then(|name| Uuid::parse_str(name).ok())
                    {
                        insert.execute([id.to_string()])?;
                    }
                }
                let selected = match fs::read_to_string(legacy_selection) {
                    Ok(text) => Uuid::parse_str(text.trim()).ok(),
                    Err(error) if error.kind() == ErrorKind::NotFound => None,
                    Err(error) => return Err(error.into()),
                };
                if let Some(id) = selected {
                    transaction.execute(
                        "INSERT INTO project_selection (slot, project_id)
                         SELECT 1, id FROM projects WHERE id = ?1",
                        [id.to_string()],
                    )?;
                }
            }
            if version < 2 {
                transaction.execute_batch(
                    "CREATE TABLE qa_jobs (
                         id TEXT PRIMARY KEY NOT NULL,
                         project_id TEXT NOT NULL REFERENCES projects(id),
                         request TEXT NOT NULL,
                         state TEXT NOT NULL CHECK (state IN ('queued','running','succeeded','failed','cancelled','timed_out')),
                         created_at_ms INTEGER NOT NULL,
                         started_at_ms INTEGER,
                         finished_at_ms INTEGER,
                         cancel_requested INTEGER NOT NULL DEFAULT 0,
                         report TEXT,
                         error TEXT
                     );
                     CREATE INDEX qa_jobs_pending ON qa_jobs (state, created_at_ms);
                     CREATE TABLE qa_audio_cache (key TEXT PRIMARY KEY NOT NULL, result TEXT NOT NULL);",
                )?;
            }
            if version < 3 {
                transaction.execute_batch(
                    "ALTER TABLE qa_jobs RENAME TO project_jobs;
                     ALTER TABLE project_jobs ADD COLUMN kind TEXT NOT NULL DEFAULT 'qa'
                         CHECK (kind IN ('qa','timeline_render'));
                     ALTER TABLE project_jobs ADD COLUMN native_revision TEXT;
                     ALTER TABLE project_jobs ADD COLUMN publishing INTEGER NOT NULL DEFAULT 0;
                     CREATE INDEX project_jobs_by_kind ON project_jobs (project_id, kind, created_at_ms);",
                )?;
            }
            if version < 5 {
                let effectcraft_revision = if version == 4 { "effectcraft_revision" } else { "NULL" };
                transaction.execute_batch(&format!(
                    "ALTER TABLE project_jobs RENAME TO previous_project_jobs;
                     CREATE TABLE project_jobs (
                         id TEXT PRIMARY KEY NOT NULL,
                         project_id TEXT NOT NULL REFERENCES projects(id),
                         request TEXT NOT NULL,
                         state TEXT NOT NULL CHECK (state IN ('queued','running','succeeded','failed','cancelled','timed_out')),
                         created_at_ms INTEGER NOT NULL,
                         started_at_ms INTEGER,
                         finished_at_ms INTEGER,
                         cancel_requested INTEGER NOT NULL DEFAULT 0,
                         report TEXT,
                         error TEXT,
                         kind TEXT NOT NULL,
                         native_revision TEXT,
                         publishing INTEGER NOT NULL DEFAULT 0,
                         effectcraft_revision TEXT
                     );
                     INSERT INTO project_jobs
                     SELECT id, project_id, request, state, created_at_ms, started_at_ms, finished_at_ms,
                            cancel_requested, report, error, kind, native_revision, publishing, {effectcraft_revision}
                     FROM previous_project_jobs ORDER BY rowid;
                     DROP TABLE previous_project_jobs;
                     CREATE INDEX project_jobs_pending ON project_jobs (state, created_at_ms);
                     CREATE INDEX project_jobs_by_kind ON project_jobs (project_id, kind, created_at_ms);",
                ))?;
            }
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            transaction.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn register_project(&self, id: Uuid) -> anyhow::Result<()> {
        self.run(move |connection| {
            connection.execute(
                "INSERT OR IGNORE INTO projects (id) VALUES (?1)",
                [id.to_string()],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn project_ids(&self) -> anyhow::Result<Vec<Uuid>> {
        self.run(|connection| {
            let mut statement = connection.prepare("SELECT id FROM projects ORDER BY id")?;
            let ids = statement.query_map([], |row| row.get::<_, String>(0))?;
            ids.map(|id| Ok(Uuid::parse_str(&id?)?)).collect()
        })
        .await
    }

    pub async fn selected_project(&self) -> anyhow::Result<Option<Uuid>> {
        self.run(|connection| {
            let id: Option<String> = connection
                .query_row(
                    "SELECT project_id FROM project_selection WHERE slot = 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(id.map(|id| Uuid::parse_str(&id)).transpose()?)
        })
        .await
    }

    pub async fn select_project(&self, id: Uuid) -> anyhow::Result<()> {
        self.run(move |connection| {
            connection.execute(
                "INSERT INTO project_selection (slot, project_id) VALUES (1, ?1)
                 ON CONFLICT (slot) DO UPDATE SET project_id = excluded.project_id",
                [id.to_string()],
            )?;
            Ok(())
        })
        .await
    }
}

fn schema_version(connection: &Connection) -> rusqlite::Result<i64> {
    connection.pragma_query_value(None, "user_version", |row| row.get(0))
}
