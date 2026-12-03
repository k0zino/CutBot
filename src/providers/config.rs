use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use url::Url;

use super::{ProviderCapabilities, ProviderError, SecretRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    #[serde(rename = "openai-compatible")]
    OpenAiCompatible,
    AnthropicMessages,
    GeminiGenerateContent,
    #[serde(rename = "azure-openai")]
    AzureOpenAi,
    VertexGemini,
    #[serde(rename = "opencode-go-decision")]
    OpenCodeGoDecision,
    Ollama,
    BedrockConverse,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapabilitiesOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calling: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_streaming: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_caching: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_reporting: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub protocol: Protocol,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<SecretRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deployment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aws_profile: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
    #[serde(default = "default_concurrency")]
    pub max_concurrency: usize,
    #[serde(default)]
    pub capabilities: CapabilitiesOverride,
}

fn default_timeout() -> u64 { 120 }
fn default_enabled() -> bool { true }
fn default_concurrency() -> usize { 2 }

impl ProviderConfig {
    pub fn new(id: &str, protocol: Protocol, base_url: &str, api_key_env: &str) -> Self {
        Self {
            id: id.into(), protocol, enabled: true, base_url: Some(base_url.into()),
            default_model: None, api_key: Some(SecretRef::Env(api_key_env.into())),
            access_token: None, api_version: None, deployment: None, project: None,
            location: None, region: None, aws_profile: None, timeout_seconds: 120,
            max_concurrency: 2, capabilities: CapabilitiesOverride::default(),
        }
    }

    pub fn validate(&self) -> Result<(), ProviderError> {
        if self.id.is_empty() || self.id.len() > 64 || !self.id.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_')) {
            return Err(ProviderError::Configuration(format!("invalid provider id {:?}", self.id)));
        }
        if self.timeout_seconds == 0 || self.timeout_seconds > 3_600 {
            return Err(ProviderError::Configuration(format!("{} timeout must be 1–3600 seconds", self.id)));
        }
        if self.max_concurrency == 0 || self.max_concurrency > 128 {
            return Err(ProviderError::Configuration(format!("{} max_concurrency must be 1–128", self.id)));
        }
        if self.capabilities.native_streaming == Some(true) || self.capabilities.audio_input == Some(true) {
            return Err(ProviderError::Configuration(format!("{} cannot enable native_streaming or audio_input in this adapter release", self.id)));
        }
        if let Some(base_url) = self.base_url.as_ref().filter(|url| !url.is_empty()) {
            let url = Url::parse(base_url).map_err(|error| ProviderError::Configuration(format!("{} has invalid base_url: {error}", self.id)))?;
            if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
                return Err(ProviderError::Configuration(format!("{} base_url must be HTTP(S) without embedded credentials", self.id)));
            }
            if url.fragment().is_some() || url.query_pairs().any(|(key, _)| matches!(key.to_ascii_lowercase().as_str(), "api_key" | "apikey" | "key" | "token" | "access_token" | "authorization")) {
                return Err(ProviderError::Configuration(format!("{} base_url cannot contain a fragment or credentials in its query", self.id)));
            }
        }
        match self.protocol {
            Protocol::AzureOpenAi => {
                require(self.base_url.is_some(), &self.id, "base_url")?;
                require(self.deployment.as_ref().is_some_and(|value| !value.is_empty()), &self.id, "deployment")?;
                require(self.api_version.as_ref().is_some_and(|value| !value.is_empty()), &self.id, "api_version")?;
            }
            Protocol::VertexGemini => {
                require(self.project.as_ref().is_some_and(|value| !value.is_empty()), &self.id, "project")?;
                require(self.location.as_ref().is_some_and(|value| !value.is_empty()), &self.id, "location")?;
            }
            Protocol::BedrockConverse => {
                require(self.region.as_ref().is_some_and(|value| !value.is_empty()), &self.id, "region")?;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn base_url(&self) -> &str {
        self.base_url.as_deref().unwrap_or(match self.protocol {
            Protocol::OpenAiResponses => "https://api.openai.com/v1",
            Protocol::OpenAiCompatible | Protocol::AzureOpenAi => "",
            Protocol::AnthropicMessages => "https://api.anthropic.com",
            Protocol::GeminiGenerateContent => "https://generativelanguage.googleapis.com/v1beta",
            Protocol::VertexGemini => "",
            Protocol::OpenCodeGoDecision => "https://opencode.ai/inference/go/systemone/v1",
            Protocol::Ollama => "http://127.0.0.1:11434",
            Protocol::BedrockConverse => "",
        }).trim_end_matches('/')
    }

    pub fn capabilities(&self) -> ProviderCapabilities {
        let native_streaming = false; // This release exposes non-streaming generation only.
        let base = match self.protocol {
            Protocol::OpenAiResponses => ProviderCapabilities { tool_calling: true, structured_output: true, vision: true, audio_input: false, native_streaming, prompt_caching: true, reasoning: true, usage_reporting: true },
            Protocol::OpenAiCompatible | Protocol::AzureOpenAi => ProviderCapabilities { tool_calling: true, structured_output: true, vision: true, audio_input: false, native_streaming, prompt_caching: false, reasoning: true, usage_reporting: true },
            Protocol::AnthropicMessages => ProviderCapabilities { tool_calling: true, structured_output: false, vision: true, audio_input: false, native_streaming, prompt_caching: true, reasoning: true, usage_reporting: true },
            Protocol::GeminiGenerateContent | Protocol::VertexGemini => ProviderCapabilities { tool_calling: true, structured_output: true, vision: true, audio_input: false, native_streaming, prompt_caching: false, reasoning: true, usage_reporting: true },
            Protocol::OpenCodeGoDecision => ProviderCapabilities { tool_calling: false, structured_output: false, vision: true, audio_input: false, native_streaming, prompt_caching: false, reasoning: false, usage_reporting: true },
            Protocol::Ollama => ProviderCapabilities { tool_calling: true, structured_output: true, vision: true, audio_input: false, native_streaming, prompt_caching: false, reasoning: true, usage_reporting: true },
            Protocol::BedrockConverse => ProviderCapabilities { tool_calling: false, structured_output: false, vision: false, audio_input: false, native_streaming, prompt_caching: false, reasoning: false, usage_reporting: true },
        };
        base.merge(&self.capabilities)
    }
}

fn require(condition: bool, id: &str, field: &str) -> Result<(), ProviderError> {
    if condition { Ok(()) } else { Err(ProviderError::Configuration(format!("{id} requires {field}"))) }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteConfig {
    pub providers: Vec<String>,
    #[serde(default)]
    pub allow_fallback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProvidersFile {
    pub providers: Vec<ProviderConfig>,
    #[serde(default)]
    pub routing: BTreeMap<String, RouteConfig>,
}

impl ProvidersFile {
    pub fn validate(&self) -> Result<(), ProviderError> {
        let mut ids = HashSet::new();
        for provider in &self.providers {
            provider.validate()?;
            if !ids.insert(&provider.id) {
                return Err(ProviderError::Configuration(format!("duplicate provider id {}", provider.id)));
            }
        }
        for (task, route) in &self.routing {
            if route.providers.is_empty() {
                return Err(ProviderError::Configuration(format!("route {task} has no providers")));
            }
            for id in &route.providers {
                if !ids.contains(id) {
                    return Err(ProviderError::Configuration(format!("route {task} references unknown provider {id}")));
                }
            }
        }
        Ok(())
    }
}

pub fn default_catalog() -> ProvidersFile {
    let mut providers = Vec::new();
    let mut flash = ProviderConfig::new("opencode-go-chat", Protocol::OpenAiCompatible,
        "https://opencode.ai/inference/go/openai/v1", "OPENCODE_GO_API_KEY");
    flash.default_model = Some("deepseek-v4.1-flash".into());
    flash.capabilities.tool_calling = Some(false);
    flash.capabilities.structured_output = Some(false);
    providers.push(flash);
    let mut go = ProviderConfig::new("opencode-go", Protocol::OpenCodeGoDecision,
        "https://opencode.ai/inference/go/systemone/v1", "OPENCODE_GO_API_KEY");
    go.default_model = Some("gemini-decision-1".into());
    providers.push(go);
    for (id, url, env) in [
        ("openai", "https://api.openai.com/v1", "OPENAI_API_KEY"),
        ("azure-openai", "", "AZURE_OPENAI_API_KEY"),
        ("anthropic", "https://api.anthropic.com", "ANTHROPIC_API_KEY"),
        ("gemini", "https://generativelanguage.googleapis.com/v1beta", "GEMINI_API_KEY"),
        ("vertex-gemini", "", "GOOGLE_OAUTH_ACCESS_TOKEN"),
        ("mistral", "https://api.mistral.ai/v1", "MISTRAL_API_KEY"),
        ("cohere", "https://api.cohere.ai/compatibility/v1", "COHERE_API_KEY"),
        ("xai", "https://api.x.ai/v1", "XAI_API_KEY"),
        ("deepseek", "https://api.deepseek.com/v1", "DEEPSEEK_API_KEY"),
        ("moonshot", "https://api.moonshot.cn/v1", "MOONSHOT_API_KEY"),
        ("zhipu", "https://open.bigmodel.cn/api/paas/v4", "ZHIPUAI_API_KEY"),
        ("qwen", "https://dashscope.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY"),
        ("doubao", "https://ark.cn-beijing.volces.com/api/v3", "ARK_API_KEY"),
        ("minimax", "https://api.minimax.chat/v1", "MINIMAX_API_KEY"),
        ("stepfun", "https://api.stepfun.com/v1", "STEPFUN_API_KEY"),
        ("baichuan", "https://api.baichuan-ai.com/v1", "BAICHUAN_API_KEY"),
        ("yi", "https://api.lingyiwanwu.com/v1", "YI_API_KEY"),
        ("modelscope", "https://api-inference.modelscope.cn/v1", "MODELSCOPE_API_KEY"),
        ("hunyuan", "https://api.hunyuan.cloud.tencent.com/v1", "HUNYUAN_API_KEY"),
        ("qianfan", "https://qianfan.baidubce.com/v2", "QIANFAN_API_KEY"),
        ("openrouter", "https://openrouter.ai/api/v1", "OPENROUTER_API_KEY"),
        ("groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
        ("together", "https://api.together.xyz/v1", "TOGETHER_API_KEY"),
        ("fireworks", "https://api.fireworks.ai/inference/v1", "FIREWORKS_API_KEY"),
        ("siliconflow", "https://api.siliconflow.cn/v1", "SILICONFLOW_API_KEY"),
        ("cerebras", "https://api.cerebras.ai/v1", "CEREBRAS_API_KEY"),
        ("sambanova", "https://api.sambanova.ai/v1", "SAMBANOVA_API_KEY"),
        ("deepinfra", "https://api.deepinfra.com/v1/openai", "DEEPINFRA_API_KEY"),
        ("perplexity", "https://api.perplexity.ai", "PERPLEXITY_API_KEY"),
        ("github-models", "https://models.github.ai/inference", "GITHUB_TOKEN"),
        ("nvidia-nim", "https://integrate.api.nvidia.com/v1", "NVIDIA_API_KEY"),
        ("lm-studio", "http://127.0.0.1:1234/v1", "LM_STUDIO_API_KEY"),
        ("vllm", "http://127.0.0.1:8000/v1", "VLLM_API_KEY"),
        ("llama-cpp", "http://127.0.0.1:8080/v1", "LLAMA_CPP_API_KEY"),
        ("localai", "http://127.0.0.1:8081/v1", "LOCALAI_API_KEY"),
    ] {
        let protocol = match id {
            "openai" => Protocol::OpenAiResponses,
            "anthropic" => Protocol::AnthropicMessages,
            "gemini" => Protocol::GeminiGenerateContent,
            "azure-openai" => Protocol::AzureOpenAi,
            "vertex-gemini" => Protocol::VertexGemini,
            _ => Protocol::OpenAiCompatible,
        };
        let mut config = ProviderConfig::new(id, protocol, url, env);
        if matches!(protocol, Protocol::AzureOpenAi) {
            config.access_token = config.api_key.clone();
            config.api_key = None;
            config.base_url = Some("https://REPLACE_WITH_RESOURCE.openai.azure.com".into());
            config.deployment = Some("REPLACE_WITH_DEPLOYMENT".into());
            config.api_version = Some("2024-10-21".into());
        }
        if id == "vertex-gemini" {
            config.access_token = Some(SecretRef::Env("GOOGLE_OAUTH_ACCESS_TOKEN".into()));
            config.api_key = None;
            config.project = Some("REPLACE_WITH_GCP_PROJECT".into());
            config.location = Some("us-central1".into());
        }
        if matches!(id, "lm-studio" | "vllm" | "llama-cpp" | "localai") {
            config.api_key = None;
        }
        providers.push(config);
    }
    let mut ollama = ProviderConfig::new("ollama", Protocol::Ollama, "http://127.0.0.1:11434", "OLLAMA_API_KEY");
    ollama.api_key = None;
    providers.push(ollama);
    let mut bedrock = ProviderConfig::new("aws-bedrock", Protocol::BedrockConverse, "", "AWS_ACCESS_KEY_ID");
    bedrock.api_key = None;
    bedrock.region = Some("us-east-1".into());
    providers.push(bedrock);
    let routing = [
        ("planner".into(), RouteConfig { providers: vec!["openai".into()], allow_fallback: false }),
        ("vision_qa".into(), RouteConfig { providers: vec!["gemini".into()], allow_fallback: false }),
        ("local_planner".into(), RouteConfig { providers: vec!["ollama".into()], allow_fallback: false }),
    ].into_iter().collect();
    ProvidersFile { providers, routing }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_contains_common_cloud_and_local_providers() {
        let catalog = default_catalog();
        catalog.validate().unwrap();
        for id in ["openai", "anthropic", "gemini", "aws-bedrock", "deepseek", "qwen", "doubao", "stepfun", "baichuan", "yi", "modelscope", "nvidia-nim", "openrouter", "ollama", "vllm"] {
            assert!(catalog.providers.iter().any(|provider| provider.id == id), "missing {id}");
        }
    }

    #[test]
    fn example_config_is_valid_and_contains_no_literal_keys() {
        let file: ProvidersFile = toml::from_str(include_str!("../../providers.example.toml")).unwrap();
        file.validate().unwrap();
        assert!(!include_str!("../../providers.example.toml").contains("sk-"));
    }

    #[test]
    fn rejects_urls_with_credentials() {
        let mut provider = ProviderConfig::new("test", Protocol::OpenAiCompatible, "https://key@example.com/v1", "TEST_KEY");
        assert!(provider.validate().is_err());
        provider.base_url = Some("https://example.com/v1?api_key=secret".into());
        assert!(provider.validate().is_err());
        provider.base_url = Some("https://example.com/v1".into());
        provider.validate().unwrap();
    }
}
