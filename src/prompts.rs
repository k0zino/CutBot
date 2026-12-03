//! Local, reusable text. Saving a prompt never runs it or changes a project.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::store::Store;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose { Planning, Subtitles, General, Skill }

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct SkillRef {
    pub id: Uuid,
    pub revision: u64,
}

/// Never auto-include a library entry. Freeze exactly the revisions the user chose.
pub async fn selected(store: &Store, refs: &[SkillRef]) -> anyhow::Result<Vec<Entry>> {
    if refs.is_empty() { return Ok(Vec::new()); }
    let entries = store.prompts().await?;
    let mut result = Vec::<Entry>::new();
    let mut size = 0;
    for item in refs {
        let entry = &entries[checked_index(&entries, item.id, item.revision)?];
        size += entry.draft.body.len();
        if !matches!(entry.draft.purpose, Purpose::Skill) || result.iter().any(|e| e.id == item.id)
            || refs.len() > 4 || size > 16 * 1024 {
            return Err(PromptError::Selection.into());
        }
        result.push(entry.clone());
    }
    Ok(result)
}

pub fn guidance(skills: &[Entry]) -> String {
    if skills.is_empty() { return String::new(); }
    let mut text = String::from("\n本次用户选用的剪辑经验。遇到冲突，以用户这次的具体要求为准。");
    for item in skills {
        text.push_str(&format!("\n【{}】\n{}", item.draft.title, item.draft.body));
    }
    text
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    pub title: String,
    pub purpose: Purpose,
    pub body: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Entry {
    pub id: Uuid,
    pub revision: u64,
    pub updated_at: DateTime<Utc>,
    pub draft: Draft,
}

#[derive(Debug, thiserror::Error)]
pub enum PromptError {
    #[error("请选择最多 4 项不同的剪辑技能，合计不超过 16 KiB。")]
    Selection,
    #[error("提示词不存在，可能已被删除。")]
    Missing,
    #[error("提示词已更新到 R{current}。当前草稿未覆盖已保存内容。")]
    Conflict { current: u64 },
    #[error("请输入 1–64 字符的标题和非空正文（最多 12 KiB）。")]
    Invalid,
    #[error("本机提示词库已满（256 条）。请先删除不再使用的条目。")]
    Full,
}

pub async fn save(store: &Store, target: Option<(Uuid, u64)>, mut draft: Draft) -> anyhow::Result<Entry> {
    draft.title = draft.title.trim().to_owned();
    if !(1..=64).contains(&draft.title.chars().count()) || draft.title.chars().any(char::is_control)
        || draft.body.trim().is_empty() || draft.body.len() > 12 * 1024 || draft.body.contains('\0') {
        return Err(PromptError::Invalid.into());
    }
    let _guard = store.lock_writes().await?;
    let mut entries = store.prompts().await?;
    let entry = if let Some((id, expected)) = target {
        let index = checked_index(&entries, id, expected)?;
        let entry = &mut entries[index];
        entry.draft = draft;
        entry.updated_at = Utc::now();
        entry.revision = entry.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("prompt revision limit"))?;
        entry.clone()
    } else {
        if entries.len() >= 256 { return Err(PromptError::Full.into()); }
        let entry = Entry { id: Uuid::new_v4(), revision: 1, updated_at: Utc::now(), draft };
        entries.push(entry.clone());
        entry
    };
    store.save_prompts(&entries).await?;
    Ok(entry)
}

pub async fn delete(store: &Store, id: Uuid, expected: u64) -> anyhow::Result<()> {
    let _guard = store.lock_writes().await?;
    let mut entries = store.prompts().await?;
    let index = checked_index(&entries, id, expected)?;
    entries.remove(index);
    store.save_prompts(&entries).await
}

fn checked_index(entries: &[Entry], id: Uuid, expected: u64) -> Result<usize, PromptError> {
    let index = entries.iter().position(|entry| entry.id == id).ok_or(PromptError::Missing)?;
    let current = entries[index].revision;
    if current != expected { return Err(PromptError::Conflict { current }); }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_prompts_survive_reopen_and_reject_stale_edits_and_deletes() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path().into());
        let draft = Draft { title: "字幕校对".into(), purpose: Purpose::Subtitles, body: "核对数字和专名。\n有疑问时保留听写。".into() };
        let original = save(&store, None, draft.clone()).await.unwrap();
        let reopened = Store::new(root.path().into());
        assert_eq!(reopened.prompts().await.unwrap()[0].draft.body, draft.body);
        let updated = save(&reopened, Some((original.id, 1)), Draft { title: "校对规则".into(), ..draft.clone() }).await.unwrap();
        assert_eq!(updated.revision, 2);
        assert!(save(&store, Some((original.id, 1)), draft).await.unwrap_err().is::<PromptError>());
        assert!(delete(&store, original.id, 1).await.unwrap_err().is::<PromptError>());
        assert_eq!(store.prompts().await.unwrap()[0].draft.title, "校对规则");
        delete(&reopened, original.id, 2).await.unwrap();
        assert!(store.prompts().await.unwrap().is_empty());
    }
}
