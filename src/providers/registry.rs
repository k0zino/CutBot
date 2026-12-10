use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Arc, time::Duration};

#[cfg(not(feature = "provider-bedrock"))]
use async_trait::async_trait;
use serde::Serialize;
use tokio::sync::{Mutex, Semaphore};

use super::{config::{default_catalog, Protocol, ProviderConfig, ProvidersFile, RouteConfig}, http::HttpProvider, types::{GenerationUsage, ModelRequest, ModelResponse, RunBudget}, ProviderCapabilities, ProviderError, SharedProvider};
#[cfg(not(feature = "provider-bedrock"))]
use super::ModelProvider;

pub struct ProviderRegistry {
    configs: BTreeMap<String, ProviderConfig>,
    adapters: BTreeMap<String, SharedProvider>,
    concurrency: BTreeMap<String, Arc<Semaphore>>,
    routing: BTreeMap<String, RouteConfig>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatus {
    pub id: String,
    pub protocol: Protocol,
    pub enabled: bool,
    pub configured: bool,
    pub credential_present: bool,
    pub adapter_available: bool,
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub default_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_generation_model: Option<String>,
    pub capabilities: ProviderCapabilities,
    pub verification: String,
}

#[derive(Default)]
struct BudgetState {
    calls: u32,
    usage: GenerationUsage,
}

#[derive(Clone)]
struct BudgetTracker {
    budget: RunBudget,
    state: Arc<Mutex<BudgetState>>,
}

impl BudgetTracker {
    fn new(budget: RunBudget) -> Result<Self, ProviderError> {
        if budget.max_provider_calls == 0 || budget.max_output_tokens == Some(0) || budget.max_total_tokens == Some(0) {
            return Err(ProviderError::Budget("budget limits must be positive".into()));
        }
        Ok(Self { budget, state: Arc::new(Mutex::new(BudgetState::default())) })
    }

    async fn reserve(&self) -> Result<(), ProviderError> {
        let mut state = self.state.lock().await;
        if state.calls >= self.budget.max_provider_calls {
            return Err(ProviderError::Budget(format!("maximum provider calls ({}) reached", self.budget.max_provider_calls)));
        }
        state.calls += 1;
        Ok(())
    }

    async fn can_reserve(&self) -> bool {
        let state = self.state.lock().await;
        state.calls < self.budget.max_provider_calls
    }

    async fn record(&self, usage: &GenerationUsage) -> Result<(), ProviderError> {
        let mut state = self.state.lock().await;
        state.usage.add(usage);
        if let Some(maximum) = self.budget.max_total_tokens {
            if state.usage.total_tokens().is_some_and(|total| total > maximum) {
                return Err(ProviderError::Budget(format!("maximum total tokens ({maximum}) exceeded; provider usage has been recorded")));
            }
        }
        Ok(())
    }
}

impl ProviderRegistry {
    pub fn config(&self) -> ProvidersFile {
        ProvidersFile { providers: self.configs.values().cloned().collect(), routing: self.routing.clone() }
    }

    pub async fn load(root: &Path) -> Result<Arc<Self>, ProviderError> {
        let configured = std::env::var_os("CUTBOT_PROVIDERS_CONFIG").map(PathBuf::from)
            .unwrap_or_else(|| root.join("providers.toml"));
        let file = if configured.is_file() {
            let source = tokio::fs::read_to_string(&configured).await
                .map_err(|error| ProviderError::Configuration(format!("cannot read {}: {error}", configured.display())))?;
            toml::from_str::<ProvidersFile>(&source)
                .map_err(|error| ProviderError::Configuration(format!("invalid {}: {error}", configured.display())))?
        } else {
            default_catalog()
        };
        Self::new(file).map(Arc::new)
    }

    pub fn new(file: ProvidersFile) -> Result<Self, ProviderError> {
        file.validate()?;
        let mut configs = BTreeMap::new();
        let mut adapters: BTreeMap<String, SharedProvider> = BTreeMap::new();
        let mut concurrency = BTreeMap::new();
        for config in file.providers {
            let id = config.id.clone();
            let adapter: SharedProvider = match config.protocol {
                Protocol::BedrockConverse => {
                    #[cfg(feature = "provider-bedrock")]
                    { Arc::new(super::bedrock::BedrockProvider::new(config.clone())) }
                    #[cfg(not(feature = "provider-bedrock"))]
                    { Arc::new(UnavailableProvider { config: config.clone() }) }
                }
                _ => Arc::new(HttpProvider::new(config.clone())?),
            };
            concurrency.insert(id.clone(), Arc::new(Semaphore::new(config.max_concurrency)));
            configs.insert(id.clone(), config);
            adapters.insert(id, adapter);
        }
        Ok(Self { configs, adapters, concurrency, routing: file.routing })
    }

    pub fn statuses(&self) -> Vec<ProviderStatus> {
        self.configs.values().map(|config| {
            let credential_present = credentials_present(config);
            let configured = config.enabled && credential_present && !has_placeholder(config);
            ProviderStatus {
                id: config.id.clone(), protocol: config.protocol, enabled: config.enabled,
                configured, credential_present,
                adapter_available: config.protocol != Protocol::BedrockConverse || cfg!(feature = "provider-bedrock"),
                base_url: config.base_url.clone(), default_model: config.default_model.clone(),
                display_name: config.display_name.clone(),
                image_generation_model: config.image_generation_model.clone(),
                capabilities: config.capabilities(),
                verification: "configuration_only; no paid model request sent".into(),
            }
        }).collect()
    }

    pub fn session(self: &Arc<Self>, provider_id: &str, budget: RunBudget) -> Result<ProviderSession, ProviderError> {
        let tracker = BudgetTracker::new(budget)?;
        self.session_with_tracker(provider_id, tracker)
    }

    pub async fn generate_image(&self, provider_id: &str, model: &str, prompt: &str) -> Result<Vec<u8>, ProviderError> {
        let config = self.configs.get(provider_id).filter(|config| config.enabled && !has_placeholder(config))
            .ok_or_else(|| ProviderError::Capability("image provider is unavailable".into()))?;
        if config.image_generation_model.as_deref() != Some(model) {
            return Err(ProviderError::Capability("the selected image model is not declared by this provider".into()));
        }
        let _permit = self.concurrency[provider_id].acquire().await
            .map_err(|_| ProviderError::Configuration("provider semaphore closed".into()))?;
        self.adapters[provider_id].generate_image(model, prompt).await
    }

    fn session_with_tracker(self: &Arc<Self>, provider_id: &str, tracker: BudgetTracker) -> Result<ProviderSession, ProviderError> {
        let config = self.configs.get(provider_id)
            .ok_or_else(|| ProviderError::Configuration(format!("unknown provider {provider_id}")))?;
        if !config.enabled || has_placeholder(config) {
            return Err(ProviderError::Configuration(format!("provider {provider_id} is disabled or still contains placeholder settings")));
        }
        let provider = self.adapters.get(provider_id).cloned().unwrap();
        let semaphore = self.concurrency.get(provider_id).cloned().unwrap();
        Ok(ProviderSession { provider, semaphore, tracker })
    }

    pub fn router(self: &Arc<Self>) -> ProviderRouter {
        ProviderRouter { registry: self.clone() }
    }
}

pub struct ProviderSession {
    provider: SharedProvider,
    semaphore: Arc<Semaphore>,
    tracker: BudgetTracker,
}

impl ProviderSession {
    pub fn capabilities(&self) -> ProviderCapabilities { self.provider.capabilities() }

    pub async fn generate(&self, mut request: ModelRequest) -> Result<ModelResponse, ProviderError> {
        if let Some(limit) = self.tracker.budget.max_output_tokens {
            request.max_output_tokens = Some(request.max_output_tokens.map_or(limit, |value| value.min(limit)));
        }
        let mut attempt = 0u32;
        loop {
            self.tracker.reserve().await?;
            let _permit = self.semaphore.acquire().await
                .map_err(|_| ProviderError::Configuration("provider semaphore closed".into()))?;
            let result = self.provider.generate(&request).await;
            drop(_permit);
            match result {
                Ok(response) => {
                    self.tracker.record(&response.usage).await?;
                    return Ok(response);
                }
                Err(error) if error.is_retryable() && attempt < 2 && self.tracker.can_reserve().await => {
                    attempt += 1;
                    let delay = error.retry_after().unwrap_or_else(|| Duration::from_millis(250 * (1 << attempt)));
                    tokio::time::sleep(delay).await;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

#[derive(Clone)]
pub struct ProviderRouter {
    registry: Arc<ProviderRegistry>,
}

impl ProviderRouter {
    pub async fn generate(&self, task: &str, request: ModelRequest, budget: RunBudget) -> Result<ModelResponse, ProviderError> {
        let route = self.registry.routing.get(task)
            .ok_or_else(|| ProviderError::Configuration(format!("no route configured for task {task}")))?;
        let tracker = BudgetTracker::new(budget)?;
        let mut last_error = None;
        for provider in &route.providers {
            let session = self.registry.session_with_tracker(provider, tracker.clone())?;
            match session.generate(request.clone()).await {
                Ok(response) => return Ok(response),
                Err(error) => {
                    let fallback = route.allow_fallback && error.is_retryable();
                    last_error = Some(error);
                    if !fallback { return Err(last_error.unwrap()); }
                }
            }
        }
        Err(last_error.unwrap_or_else(|| ProviderError::Configuration(format!("route {task} is empty"))))
    }
}

#[cfg(not(feature = "provider-bedrock"))]
struct UnavailableProvider {
    config: ProviderConfig,
}

#[cfg(not(feature = "provider-bedrock"))]
#[async_trait]
impl ModelProvider for UnavailableProvider {
    fn capabilities(&self) -> ProviderCapabilities { self.config.capabilities() }

    async fn generate(&self, _: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        Err(ProviderError::Capability("AWS Bedrock support requires rebuilding with --features provider-bedrock".into()))
    }
}

fn credentials_present(config: &ProviderConfig) -> bool {
    match config.protocol {
        Protocol::Ollama => true,
        Protocol::OpenAiCompatible if config.api_key.is_none() => true,
        Protocol::BedrockConverse => config.aws_profile.is_some() || std::env::var_os("AWS_ACCESS_KEY_ID").is_some() || std::env::var_os("AWS_PROFILE").is_some(),
        Protocol::VertexGemini => config.access_token.as_ref().is_some_and(|secret| secret.is_present()),
        _ => config.api_key.as_ref().or(config.access_token.as_ref()).is_some_and(|secret| secret.is_present()),
    }
}

fn has_placeholder(config: &ProviderConfig) -> bool {
    [
        config.base_url.as_ref(), config.default_model.as_ref(), config.deployment.as_ref(),
        config.project.as_ref(), config.location.as_ref(), config.region.as_ref(),
    ].into_iter().flatten().any(|value| value.starts_with("REPLACE_WITH_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_does_not_send_requests_for_status() {
        let registry = ProviderRegistry::new(default_catalog()).unwrap();
        let statuses = registry.statuses();
        assert!(statuses.iter().all(|status| status.verification.starts_with("configuration_only")));
        let bedrock = statuses.iter().find(|status| status.id == "aws-bedrock").unwrap();
        assert_eq!(bedrock.adapter_available, cfg!(feature = "provider-bedrock"));
    }
}
