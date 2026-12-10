//! Desktop-managed connections. The public catalog never contains credentials.
use std::{collections::{BTreeMap, BTreeSet}, io::Write, path::PathBuf, sync::{Arc, RwLock}};

use cutbot_harness::providers::{
    magpie::{self, MagpieGateway},
    Protocol, ProviderConfig, ProviderRegistry, ProvidersFile, SecretRef,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{config::Config, store::{atomic_json, read_json_or_default}};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Invalid(pub &'static str);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    name: String,
    vision: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    name: String,
    url: String,
    protocol: Protocol,
    models: Vec<Model>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Saved {
    id: Uuid,
    config: Connection,
    keyed: bool,
}

#[derive(Default, Clone, Deserialize, Serialize)]
struct Catalog {
    revision: u64,
    connections: Vec<Saved>,
    disabled: BTreeSet<String>,
    #[serde(default)]
    imported_models: BTreeMap<String, Vec<Model>>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Add { config: Connection, key: String },
    Models { id: Uuid, models: Vec<Model> },
    Remove { id: Uuid },
    ToggleImported { id: String, enabled: bool },
    ImportedModels { id: String, models: Vec<Model> },
}

pub struct Services {
    path: PathBuf,
    base: ProvidersFile,
    current: RwLock<Current>,
}

struct Current {
    catalog: Catalog,
    magpie: Option<MagpieGateway>,
    registry: Arc<ProviderRegistry>,
}

impl Saved {
    fn model_id(&self, name: &str) -> String {
        let digest = format!("{:x}", Sha256::digest(name.as_bytes()));
        format!("ui-{}-{}", self.id.simple(), &digest[..16])
    }

    // Bind a credential to its original endpoint; never accept a credential path from the UI.
    fn credential(&self) -> anyhow::Result<PathBuf> {
        let root = std::env::var_os(if cfg!(windows) { "LOCALAPPDATA" } else { "XDG_CONFIG_HOME" })
            .map(PathBuf::from).filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
            .ok_or(Invalid("无法定位本机用户配置目录"))?;
        let digest = format!("{:x}", Sha256::digest(self.config.url.as_bytes()));
        Ok(root.join("CutBot").join("credentials").join(format!("{}-{digest}", self.id)))
    }

    fn validate(&self) -> anyhow::Result<()> {
        let c = &self.config;
        let valid = |s: &str, max| !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control);
        let mut names = BTreeSet::new();
        if !valid(&c.name, 192) || !(1..=32).contains(&c.models.len())
            || c.models.iter().any(|m| !valid(&m.name, 200) || !names.insert(m.name.trim()))
        {
            return Err(Invalid("请填写服务名称和 1 至 32 个不重复的模型 ID。").into());
        }
        let bad = || Invalid("请使用 HTTPS 地址或本机 HTTP 地址。地址不能含密钥、查询参数或片段。");
        let url = url::Url::parse(&c.url).map_err(|_| bad())?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
        if !valid(&c.url, 512) || !(url.scheme() == "https" || (url.scheme() == "http" && local))
            || !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(bad().into());
        }
        if !matches!(c.protocol, Protocol::OpenAiCompatible | Protocol::OpenAiResponses
            | Protocol::AnthropicMessages | Protocol::GeminiGenerateContent) {
            return Err(Invalid("不支持这个服务协议。").into());
        }
        if !self.keyed && !(local && c.protocol == Protocol::OpenAiCompatible) {
            return Err(Invalid("这个服务需要 API 密钥。").into());
        }
        Ok(())
    }
}

fn imported_id(base: &str, model: &str) -> String {
    let hash = Sha256::digest(format!("{base}\0{model}").as_bytes());
    format!("ui-{}", &format!("{hash:x}")[..48])
}

fn build(mut file: ProvidersFile, catalog: &Catalog, magpie: Option<&MagpieGateway>) -> anyhow::Result<Arc<ProviderRegistry>> {
    for p in &mut file.providers {
        if catalog.disabled.contains(&p.id) || (p.id == "opencode-go" && catalog.disabled.contains("opencode-go-chat")) {
            p.enabled = false;
        }
    }
    if let Some(gateway) = magpie {
        for group in gateway.groups() {
            if catalog.disabled.contains(&group.id) {
                continue;
            }
            for model in &group.models {
                let provider = model.provider_config(gateway);
                if !file.providers.iter().any(|existing| existing.id == provider.id) {
                    file.providers.push(provider);
                }
            }
        }
    }
    for (id, models) in &catalog.imported_models {
        let Some(base) = file.providers.iter().find(|p| p.id == *id).cloned() else { continue };
        for m in models {
            let mut p = base.clone();
            p.id = imported_id(id, &m.name);
            p.display_name = Some(m.name.clone());
            p.default_model = Some(m.name.clone());
            p.image_generation_model = None;
            p.capabilities.vision = Some(m.vision);
            p.capabilities.structured_output = Some(false);
            p.capabilities.tool_calling = Some(false);
            file.providers.push(p);
        }
    }
    for saved in &catalog.connections {
        saved.validate()?;
        for m in &saved.config.models {
            let mut p = ProviderConfig::new(&saved.model_id(&m.name), saved.config.protocol, &saved.config.url, "");
            p.api_key = if saved.keyed { Some(SecretRef::File(saved.credential()?)) } else { None };
            p.display_name = Some(m.name.clone());
            p.default_model = Some(m.name.clone());
            p.capabilities.vision = Some(m.vision);
            p.capabilities.structured_output = Some(false);
            p.capabilities.tool_calling = Some(false);
            file.providers.push(p);
        }
    }
    Ok(Arc::new(ProviderRegistry::new(file)?))
}

impl Services {
    pub async fn load(config: &Config) -> anyhow::Result<Self> {
        let base = ProviderRegistry::load(&config.root).await?.config();
        let path = config.data_dir.join("model-services.json");
        let catalog = read_json_or_default(&path).await?;
        let magpie = magpie::discover().await;
        let registry = build(base.clone(), &catalog, magpie.as_ref())?;
        Ok(Self { base, path, current: RwLock::new(Current { catalog, magpie, registry }) })
    }

    pub fn registry(&self) -> Arc<ProviderRegistry> {
        self.current.read().unwrap().registry.clone()
    }

    fn magpie(&self) -> Option<MagpieGateway> {
        self.current.read().unwrap().magpie.clone()
    }

    /// Re-read the local Magpie catalog without persisting anything. Called by
    /// the desktop's “refresh status” action so newly signed-in providers show
    /// up without restarting CutBot.
    pub async fn refresh_magpie(&self) -> anyhow::Result<bool> {
        let magpie = magpie::discover().await;
        let available = magpie.is_some();
        let mut current = self.current.write().unwrap();
        let registry = build(self.base.clone(), &current.catalog, magpie.as_ref())?;
        current.magpie = magpie;
        current.registry = registry;
        Ok(available)
    }

    pub fn view(&self, desktop: bool) -> Value {
        let guard = self.current.read().unwrap();
        let Current { catalog, magpie, registry } = &*guard;
        let services: Vec<_> = catalog.connections.iter().map(|c| json!({
            "id":c.id, "config":c.config,
            "providers":c.config.models.iter().map(|m| c.model_id(&m.name)).collect::<Vec<_>>(),
        })).collect();
        let imports: BTreeMap<_,_> = catalog.imported_models.iter()
            .map(|(k, list)| (k, list.iter().map(|m| imported_id(k, &m.name)).collect::<Vec<_>>())).collect();
        let magpie = match magpie {
            Some(gateway) => {
                let groups: Vec<_> = gateway.groups().into_iter().map(|group| json!({
                    "id": group.id,
                    "name": group.name,
                    "providers": group.models.iter().map(|m| m.provider_id()).collect::<Vec<_>>(),
                    "models": group.models.iter().map(|m| json!({
                        "id": m.id, "name": m.name, "vision": m.vision, "kind": m.kind,
                    })).collect::<Vec<_>>(),
                })).collect();
                json!({
                    "available": true,
                    "version": gateway.version,
                    "base_url": gateway.base_url,
                    "groups": groups,
                })
            }
            None => json!({"available": false, "groups": []}),
        };
        json!({"editable":desktop,"revision":catalog.revision,"services":services,"imports":imports,
            "disabled":catalog.disabled, "providers":registry.statuses(), "magpie":magpie})
    }

    // Caller holds the store write lock. A request in flight keeps its original adapter.
    pub async fn change(&self, revision: u64, change: Change) -> anyhow::Result<()> {
        let mut catalog: Catalog = read_json_or_default(&self.path).await?;
        let magpie = self.magpie();
        if revision != catalog.revision {
            let registry = build(self.base.clone(), &catalog, magpie.as_ref())?;
            *self.current.write().unwrap() = Current { catalog, magpie, registry };
            return Err(Invalid("设置已变化。请刷新后再操作。").into());
        }
        let mut added = None;
        let mut removed = None;
        match change {
            Change::Add { config, key } => {
                let key = Zeroizing::new(key);
                let key = key.trim();
                if key.len() > 16_384 || key.chars().any(char::is_control)
                    || (!key.is_empty() && (config.url.contains(key) || config.name.contains(key)
                        || config.models.iter().any(|m| m.name.contains(key)))) {
                    return Err(Invalid("请只在密钥栏填写有效的密钥。").into());
                }
                if catalog.connections.len() >= 32 || catalog.connections.iter().any(|c| c.config.name == config.name) {
                    return Err(Invalid("服务名称重复或已达到 32 项上限。").into());
                }
                let saved = Saved { id: Uuid::new_v4(), config, keyed: !key.is_empty() };
                saved.validate()?;
                if saved.keyed {
                    let path = saved.credential()?;
                    let parent = path.parent().unwrap();
                    let mut dir = std::fs::DirBuilder::new();
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::DirBuilderExt;
                        dir.mode(0o700);
                    }
                    dir.recursive(true).create(parent)?;
                    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
                    tmp.write_all(key.as_bytes())?;
                    tmp.as_file().sync_all()?;
                    added = Some((tmp, path));
                }
                catalog.connections.push(saved);
            }
            Change::Models { id, models } => {
                let item = catalog.connections.iter_mut().find(|c| c.id == id).ok_or(Invalid("找不到服务"))?;
                item.config.models = models;
            }
            Change::Remove { id } => {
                let index = catalog.connections.iter().position(|c| c.id == id).ok_or(Invalid("找不到服务"))?;
                let old = catalog.connections.remove(index);
                if old.keyed { removed = Some(old.credential()?); }
            }
            Change::ToggleImported { id, enabled } => {
                let known = self.base.providers.iter().any(|p| p.id == id)
                    || magpie.as_ref().is_some_and(|gateway| gateway.groups().iter().any(|group| group.id == id));
                if !known { return Err(Invalid("找不到服务").into()); }
                if enabled { catalog.disabled.remove(&id); } else { catalog.disabled.insert(id); }
            }
            Change::ImportedModels { id, models } => {
                let mut names = BTreeSet::new();
                if !self.base.providers.iter().any(|p| p.id == id && p.protocol != Protocol::OpenCodeGoDecision)
                    || !(1..=32).contains(&models.len()) || models.iter().any(|m|
                        m.name.trim().is_empty() || m.name.len() > 200 || m.name.chars().any(char::is_control)
                        || !names.insert(m.name.trim())) {
                    return Err(Invalid("请填写不重复的模型 ID。").into());
                }
                catalog.imported_models.insert(id, models);
            }
        }
        catalog.revision += 1;
        let registry = build(self.base.clone(), &catalog, magpie.as_ref())?;
        let new_path = if let Some((tmp, path)) = added {
            tmp.persist_noclobber(&path)?;
            Some(path)
        } else { None };
        if let Err(error) = atomic_json(&self.path, &catalog).await {
            if let Some(path) = new_path { let _ = std::fs::remove_file(path); }
            return Err(error);
        }
        *self.current.write().unwrap() = Current { catalog, magpie, registry };
        if let Some(path) = removed && path.exists() {
            std::fs::remove_file(path).map_err(|_| Invalid("服务已删除，本机密钥文件未能移除。请检查用户配置目录。"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cutbot_harness::providers::magpie::{MagpieGateway, MagpieKind, MagpieModel};

    fn gateway() -> MagpieGateway {
        MagpieGateway {
            base_url: "http://127.0.0.1:3425/v1".into(),
            version: "test".into(),
            models: vec![
                MagpieModel {
                    id: "qoder-cn/fast".into(),
                    name: "Fast".into(),
                    owner: "qoder-cn".into(),
                    owner_name: "Qoder CN".into(),
                    kind: MagpieKind::Chat,
                    vision: true,
                    tool_calling: true,
                    reasoning: true,
                    context_window: Some(1_000_000),
                    max_output_tokens: None,
                },
                MagpieModel {
                    id: "codex/gpt-image-2".into(),
                    name: "GPT Image".into(),
                    owner: "codex".into(),
                    owner_name: "ChatGPT".into(),
                    kind: MagpieKind::Image,
                    vision: false,
                    tool_calling: false,
                    reasoning: false,
                    context_window: None,
                    max_output_tokens: None,
                },
            ],
        }
    }

    #[test]
    fn magpie_groups_can_be_hidden_and_are_not_duplicated() {
        let base = ProvidersFile { providers: vec![], routing: Default::default() };
        let mut catalog = Catalog::default();
        let registry = build(base.clone(), &catalog, Some(&gateway())).unwrap();
        let statuses = registry.statuses();
        assert_eq!(statuses.len(), 2);
        let chat = statuses.iter().find(|status| status.default_model.as_deref() == Some("qoder-cn/fast")).unwrap();
        assert_eq!(chat.display_name.as_deref(), Some("Fast"));
        assert!(chat.capabilities.vision);
        assert!(chat.capabilities.structured_output);
        assert!(statuses.iter().any(|status| status.image_generation_model.as_deref() == Some("codex/gpt-image-2")));

        catalog.disabled.insert(gateway().groups()[0].id.clone());
        let registry = build(base, &catalog, Some(&gateway())).unwrap();
        let statuses = registry.statuses();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].image_generation_model.as_deref(), Some("codex/gpt-image-2"));
    }
}
