//! Discovery of the local Magpie gateway.
//!
//! Magpie (https://usemagpie.ai) signs in to subscriptions such as Qoder CN,
//! Codex/ChatGPT, Copilot and QwenWork, and serves all of them through one
//! OpenAI-compatible gateway on loopback. Reading that gateway gives CutBot
//! every provider the user already signed in to, without copying keys.
//!
//! Discovery only calls `GET /api/hello` and `GET /v1/models`; neither makes a
//! model request or costs anything. CutBot never reads Magpie's key store or
//! sign-in files, only the gateway address in its public config.

use std::{collections::BTreeSet, env, fs, path::PathBuf, time::Duration};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use super::{
    config::{Protocol, ProviderConfig},
    ProviderCapabilities,
};

/// The gateway's default loopback port.
pub const DEFAULT_PORT: u16 = 3425;
/// Magpie counts calls by this caller name; this is not a credential.
pub const CLIENT_NAME: &str = "magpie-cutbot";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MagpieKind {
    Chat,
    Image,
}

#[derive(Debug, Clone, Serialize)]
pub struct MagpieModel {
    /// The id Magpie serves, e.g. `qoder-cn/fast` or `group/my-plans`.
    pub id: String,
    /// The model's own display name, e.g. `Fast`.
    pub name: String,
    /// Magpie's provider id, e.g. `qoder-cn`.
    pub owner: String,
    /// The provider's display name, e.g. `Qoder CN`.
    pub owner_name: String,
    pub kind: MagpieKind,
    pub vision: bool,
    pub tool_calling: bool,
    pub reasoning: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MagpieGroup {
    /// Stable id used by the settings page to hide or restore a provider.
    pub id: String,
    pub name: String,
    pub models: Vec<MagpieModel>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MagpieGateway {
    /// OpenAI-compatible base URL, including `/v1`.
    pub base_url: String,
    pub version: String,
    pub models: Vec<MagpieModel>,
}

impl MagpieGateway {
    /// Providers in the order Magpie lists them, one row per Magpie provider.
    pub fn groups(&self) -> Vec<MagpieGroup> {
        let mut groups: Vec<MagpieGroup> = Vec::new();
        for model in &self.models {
            let id = group_id(&model.owner);
            if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
                group.models.push(model.clone());
            } else {
                groups.push(MagpieGroup {
                    id,
                    name: model.owner_name.clone(),
                    models: vec![model.clone()],
                });
            }
        }
        groups
    }

    pub fn provider_count(&self) -> usize {
        self.models.len()
    }
}

impl MagpieModel {
    /// A provider id that is stable for the model and valid for `ProviderConfig`.
    pub fn provider_id(&self) -> String {
        let cleaned = sanitize(&self.id, 40);
        let digest = digest(&self.id, 12);
        format!("magpie-{cleaned}-{digest}")
    }

    pub fn provider_config(&self, gateway: &MagpieGateway) -> ProviderConfig {
        let mut config = ProviderConfig::new(
            &self.provider_id(),
            Protocol::OpenAiCompatible,
            &gateway.base_url,
            "",
        );
        config.display_name = Some(self.name.clone());
        config.api_key = None;
        config.max_concurrency = if self.kind == MagpieKind::Image { 1 } else { 2 };
        config.timeout_seconds = if self.kind == MagpieKind::Image { 120 } else { 180 };
        match self.kind {
            MagpieKind::Chat => {
                config.default_model = Some(self.id.clone());
                config.capabilities.vision = Some(self.vision);
                config.capabilities.tool_calling = Some(self.tool_calling);
                // Magpie translates response_format and StructuredOutput for
                // providers that do not speak it natively.
                config.capabilities.structured_output = Some(true);
                config.capabilities.reasoning = Some(self.reasoning);
                config.capabilities.prompt_caching = Some(true);
            }
            MagpieKind::Image => {
                config.image_generation_model = Some(self.id.clone());
                config.capabilities.vision = Some(false);
                config.capabilities.tool_calling = Some(false);
                config.capabilities.structured_output = Some(false);
                config.capabilities.reasoning = Some(false);
            }
        }
        config
    }
}

/// Discover Magpie on this machine. Returns `None` when Magpie is not running,
/// is not the service behind that port, or has no models turned on.
pub async fn discover() -> Option<MagpieGateway> {
    if disabled() {
        return None;
    }
    for address in gateway_addresses() {
        if let Some(gateway) = probe(&address).await {
            return Some(gateway);
        }
    }
    None
}

async fn probe(address: &str) -> Option<MagpieGateway> {
    let origin = format!("http://{address}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(1_500))
        .build()
        .ok()?;
    let hello: Hello = client
        .get(format!("{origin}/api/hello"))
        .header(reqwest::header::USER_AGENT, user_agent())
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    if hello.name != "magpie" {
        return None;
    }
    let base_url = format!("{origin}/v1");
    let chat = fetch_models(&client, &base_url, MagpieKind::Chat)
        .await
        .unwrap_or_default();
    let images = fetch_models(&client, &base_url, MagpieKind::Image)
        .await
        .unwrap_or_default();
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for raw in chat.into_iter().chain(images) {
        let model = raw.into_model();
        if let Some(model) = model {
            if seen.insert(model.id.clone()) {
                models.push(model);
            }
        }
    }
    if models.is_empty() {
        return None;
    }
    Some(MagpieGateway {
        base_url,
        version: hello.version,
        models,
    })
}

fn user_agent() -> String {
    format!("CutBot/{}", env!("CARGO_PKG_VERSION"))
}

fn disabled() -> bool {
    env::var("CUTBOT_MAGPIE_DISABLE")
        .ok()
        .is_some_and(|value| !matches!(value.trim().to_ascii_lowercase().as_str(), "" | "0" | "false" | "no" | "off"))
}

async fn fetch_models(client: &reqwest::Client, base_url: &str, kind: MagpieKind) -> Option<Vec<RawModel>> {
    let query = match kind {
        MagpieKind::Chat => "?kind=chat",
        MagpieKind::Image => "?kind=image",
    };
    let response = client
        .get(format!("{base_url}/models{query}"))
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {CLIENT_NAME}"))
        .header(reqwest::header::USER_AGENT, user_agent())
        .send()
        .await
        .ok()?;
    // A Magpie build without `kind` still serves its chat list; only the
    // chat fallback is useful, since image models are a later addition.
    let response = if response.status() == reqwest::StatusCode::NOT_FOUND && kind == MagpieKind::Chat {
        client
            .get(format!("{base_url}/models"))
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {CLIENT_NAME}"))
            .header(reqwest::header::USER_AGENT, user_agent())
            .send()
            .await
            .ok()?
    } else {
        response
    };
    let response = response.error_for_status().ok()?;
    let listing: Listing = response.json().await.ok()?;
    Some(listing.data)
}

fn gateway_addresses() -> Vec<String> {
    let mut addresses = Vec::new();
    if let Ok(value) = env::var("CUTBOT_MAGPIE_URL") {
        if let Some(address) = normalize_address(&value) {
            addresses.push(address);
        }
    }
    if let Ok(value) = env::var("MAGPIE_ADDR") {
        if let Some(address) = normalize_address(&value) {
            addresses.push(address);
        }
    }
    if let Some(directory) = config_directory() {
        for name in ["gateway.json", "settings.json"] {
            let Ok(source) = fs::read_to_string(directory.join(name)) else { continue };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&source) else { continue };
            if let Some(address) = value.get("addr").and_then(serde_json::Value::as_str)
                .and_then(normalize_address)
            {
                addresses.push(address);
            }
            if let Some(port) = value.get("port").and_then(serde_json::Value::as_u64) {
                if let Ok(port) = u16::try_from(port) {
                    addresses.push(format!("127.0.0.1:{port}"));
                }
            }
        }
    }
    addresses.push(format!("127.0.0.1:{DEFAULT_PORT}"));
    let mut seen = BTreeSet::new();
    addresses.retain(|address| seen.insert(address.clone()));
    addresses
}

fn config_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        return env::var_os("APPDATA").map(|root| PathBuf::from(root).join("magpie"));
    }
    #[cfg(target_os = "macos")]
    {
        return env::var_os("HOME").map(|root| PathBuf::from(root).join("Library/Application Support/magpie"));
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|root| PathBuf::from(root).join(".config")))
            .map(|root| root.join("magpie"))
    }
}

fn normalize_address(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let with_scheme = if value.contains("://") { value.to_owned() } else { format!("http://{value}") };
    let url = Url::parse(&with_scheme).ok()?;
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    if !path.is_empty() && path != "/v1" {
        return None;
    }
    let host = match url.host_str()?.trim_start_matches('[').trim_end_matches(']') {
        "localhost" | "0.0.0.0" => "127.0.0.1".to_owned(),
        "::" => "::1".to_owned(),
        host => host.to_owned(),
    };
    if !is_loopback(&host) {
        return None;
    }
    let port = url.port().unwrap_or(DEFAULT_PORT);
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    Some(format!("{host}:{port}"))
}

fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "localhost")
}

fn sanitize(value: &str, limit: usize) -> String {
    let mut out = String::new();
    for character in value.chars() {
        let character = if character.is_ascii_alphanumeric() { character.to_ascii_lowercase() } else { '-' };
        if character == '-' && out.ends_with('-') {
            continue;
        }
        out.push(character);
        if out.len() >= limit {
            break;
        }
    }
    let out = out.trim_matches('-');
    if out.is_empty() { "model".into() } else { out.into() }
}

fn digest(value: &str, length: usize) -> String {
    let digest = format!("{:x}", Sha256::digest(value.as_bytes()));
    digest[..length.min(digest.len())].to_owned()
}

fn group_id(owner: &str) -> String {
    format!("magpie-{}-{}", sanitize(owner, 40), digest(owner, 8))
}

#[derive(Deserialize)]
struct Hello {
    name: String,
    #[serde(default)]
    version: String,
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    data: Vec<RawModel>,
}

#[derive(Deserialize)]
struct RawModel {
    id: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    owned_by: Option<String>,
    #[serde(default)]
    magpie_label: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    modalities: Option<Modalities>,
    #[serde(default)]
    tool_call: Option<bool>,
    #[serde(default)]
    supported_parameters: Vec<String>,
    #[serde(default)]
    reasoning: Option<bool>,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default)]
    max_output_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct Modalities {
    #[serde(default)]
    input: Vec<String>,
}

impl RawModel {
    fn into_model(self) -> Option<MagpieModel> {
        let id = self.id.trim().to_owned();
        if id.is_empty() || id.len() > 200 || id.chars().any(char::is_control) || id.starts_with("REPLACE_WITH_") {
            return None;
        }
        let owner = self.owned_by.as_deref().map(str::trim).filter(|owner| !owner.is_empty())
            .or_else(|| id.split_once('/').map(|(owner, _)| owner))
            .unwrap_or("other")
            .to_owned();
        if owner.len() > 128 || owner.chars().any(char::is_control) {
            return None;
        }
        let owner_name = self.magpie_label.as_deref()
            .and_then(|label| label.rsplit_once(" · ").map(|(_, name)| name.trim()))
            .filter(|name| !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
            .map(str::to_owned)
            .unwrap_or_else(|| pretty_owner(&owner));
        let name = self.display_name.as_deref().map(str::trim).filter(|name| !name.is_empty())
            .unwrap_or(&id).to_owned();
        let name = if name.len() <= 128 && !name.chars().any(char::is_control) { name } else { id.clone() };
        let kind = match self.kind.as_deref() {
            Some("image") => MagpieKind::Image,
            _ => MagpieKind::Chat,
        };
        let vision = self.modalities.as_ref().is_some_and(|modalities| modalities.input.iter().any(|input| input == "image"));
        let tool_calling = self.tool_call.unwrap_or_else(|| self.supported_parameters.iter().any(|parameter| parameter == "tools"));
        Some(MagpieModel {
            id,
            name,
            owner,
            owner_name,
            kind,
            vision,
            tool_calling,
            reasoning: self.reasoning.unwrap_or(false),
            context_window: self.context_window.filter(|value| *value > 0),
            max_output_tokens: self.max_output_tokens.filter(|value| *value > 0),
        })
    }
}

fn pretty_owner(owner: &str) -> String {
    let known = match owner {
        "qoder" => "Qoder",
        "qoder-cn" => "Qoder CN",
        "qoder-team" => "Qoder Teams",
        "qwenwork" => "QwenWork",
        "qwenwork-enterprise" => "QwenWork Enterprise",
        "codex" => "ChatGPT",
        "claude" => "Claude",
        "copilot" => "GitHub Copilot",
        "opencode" => "OpenCode",
        "opencode-go" => "OpenCode Go",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    owner.split('-')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut characters = part.chars();
            match characters.next() {
                Some(first) => first.to_uppercase().collect::<String>() + characters.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Capabilities for a discovered chat model, used by callers that build their
/// own registry instead of the services catalog.
pub fn capabilities(model: &MagpieModel) -> ProviderCapabilities {
    ProviderCapabilities {
        tool_calling: model.tool_calling,
        structured_output: true,
        vision: model.vision,
        audio_input: false,
        native_streaming: false,
        prompt_caching: true,
        reasoning: model.reasoning,
        usage_reporting: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(value: serde_json::Value) -> Vec<RawModel> {
        serde_json::from_value::<Listing>(value).unwrap().data
    }

    #[test]
    fn reads_qoder_cn_models_and_their_real_capabilities() {
        let raw = listing(serde_json::json!({"data": [
            {
                "id": "qoder-cn/fast",
                "display_name": "Fast",
                "owned_by": "qoder-cn",
                "magpie_label": "Fast · Qoder CN",
                "modalities": {"input": ["text", "image"]},
                "tool_call": true,
                "reasoning": true,
                "context_window": 1000000
            },
            {
                "id": "qoder-cn/text-only",
                "display_name": "Text",
                "owned_by": "qoder-cn",
                "modalities": {"input": ["text"]},
                "supported_parameters": ["tools"]
            },
            {"id": "bad\nid", "owned_by": "qoder-cn"},
            {"id": "REPLACE_WITH_MODEL", "owned_by": "qoder-cn"}
        ]}));
        let models: Vec<_> = raw.into_iter().filter_map(RawModel::into_model).collect();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "qoder-cn/fast");
        assert_eq!(models[0].name, "Fast");
        assert_eq!(models[0].owner, "qoder-cn");
        assert_eq!(models[0].owner_name, "Qoder CN");
        assert!(models[0].vision);
        assert!(models[0].tool_calling);
        assert!(models[0].reasoning);
        assert_eq!(models[0].context_window, Some(1_000_000));
        assert!(!models[1].vision);
        assert!(models[1].tool_calling);
        assert!(!models[1].reasoning);
    }

    #[test]
    fn image_models_are_separate_from_chat_models() {
        let raw = listing(serde_json::json!({"data": [{
            "id": "codex/gpt-image-2",
            "display_name": "GPT Image",
            "kind": "image",
            "owned_by": "codex",
            "magpie_label": "GPT Image · ChatGPT",
            "modalities": {"input": ["text"], "output": ["image"]}
        }]}));
        let model = raw.into_iter().next().and_then(RawModel::into_model).unwrap();
        assert_eq!(model.kind, MagpieKind::Image);
        assert!(!model.vision);
        let gateway = MagpieGateway {
            base_url: "http://127.0.0.1:3425/v1".into(),
            version: "test".into(),
            models: vec![model.clone()],
        };
        let config = model.provider_config(&gateway);
        assert_eq!(config.image_generation_model.as_deref(), Some("codex/gpt-image-2"));
        assert!(config.default_model.is_none());
        assert!(config.api_key.is_none());
    }

    #[test]
    fn provider_ids_are_stable_valid_and_unique() {
        let raw = listing(serde_json::json!({"data": [
            {"id": "qoder-cn/fast", "owned_by": "qoder-cn"},
            {"id": "qoder-cn/Fast", "owned_by": "qoder-cn"},
            {"id": "group/a very long model name with spaces and punctuation", "owned_by": "group"}
        ]}));
        let models: Vec<_> = raw.into_iter().filter_map(RawModel::into_model).collect();
        let ids: Vec<_> = models.iter().map(MagpieModel::provider_id).collect();
        assert_eq!(ids[0], models[0].provider_id());
        assert_eq!(ids.len(), 3);
        assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len());
        for id in &ids {
            assert!(id.len() <= 64);
            assert!(id.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_')));
            assert!(id.starts_with("magpie-"));
        }
    }

    #[test]
    fn groups_keep_magpie_provider_names() {
        let raw = listing(serde_json::json!({"data": [
            {"id": "qoder-cn/fast", "owned_by": "qoder-cn", "magpie_label": "Fast · Qoder CN"},
            {"id": "qoder-cn/dmodel", "owned_by": "qoder-cn", "magpie_label": "DeepSeek-V4-Pro · Qoder CN"},
            {"id": "codex/gpt-6", "owned_by": "codex", "magpie_label": "GPT-6 · ChatGPT"}
        ]}));
        let gateway = MagpieGateway {
            base_url: "http://127.0.0.1:3425/v1".into(),
            version: "test".into(),
            models: raw.into_iter().filter_map(RawModel::into_model).collect(),
        };
        let groups = gateway.groups();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "Qoder CN");
        assert_eq!(groups[0].models.len(), 2);
        assert_eq!(groups[0].models[0].provider_id(), gateway.models[0].provider_id());
        assert_eq!(groups[1].name, "ChatGPT");
    }

    #[test]
    fn only_loopback_gateways_are_discovered() {
        assert_eq!(normalize_address("127.0.0.1:3425").as_deref(), Some("127.0.0.1:3425"));
        assert_eq!(normalize_address("localhost").as_deref(), Some("127.0.0.1:3425"));
        assert_eq!(normalize_address("http://[::1]:4000").as_deref(), Some("[::1]:4000"));
        assert_eq!(normalize_address("0.0.0.0:3425").as_deref(), Some("127.0.0.1:3425"));
        assert_eq!(normalize_address("https://magpie.example.com").as_deref(), None);
        assert_eq!(normalize_address("http://127.0.0.1:3425/v1").as_deref(), Some("127.0.0.1:3425"));
        assert_eq!(normalize_address("http://127.0.0.1:3425/admin"), None);
    }
}
