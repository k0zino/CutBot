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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_generation_model: Option<String>,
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
            display_name: None, default_model: None, image_generation_model: None, api_key: Some(SecretRef::Env(api_key_env.into())),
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
        if let Some(name) = &self.display_name {
            if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                return Err(ProviderError::Configuration(format!("{} has an invalid display_name", self.id)));
            }
        }
        if self.max_concurrency == 0 || self.max_concurrency > 128 {
            return Err(ProviderError::Configuration(format!("{} max_concurrency must be 1–128", self.id)));
        }
        if self.capabilities.native_streaming == Some(true) || self.capabilities.audio_input == Some(true) {
            return Err(ProviderError::Configuration(format!("{} cannot enable native_streaming or audio_input in this adapter release", self.id)));
        }
        if let Some(model) = &self.image_generation_model {
            require(matches!(self.protocol, Protocol::OpenAiResponses | Protocol::OpenAiCompatible)
                && !self.base_url().is_empty(), &self.id, "an OpenAI Images endpoint for image_generation_model")?;
            require(!model.is_empty() && model.len() <= 200 && !model.starts_with("REPLACE_WITH_")
                && !model.chars().any(|character| character.is_control() || character.is_whitespace()),
                &self.id, "a valid image_generation_model")?;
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
    flash.display_name = Some("OpenCode Go".into());
    flash.default_model = Some("deepseek-v4.1-flash".into());
    flash.capabilities.tool_calling = Some(false);
    flash.capabilities.structured_output = Some(false);
    providers.push(flash);
    let mut go = ProviderConfig::new("opencode-go", Protocol::OpenCodeGoDecision,
        "https://opencode.ai/inference/go/systemone/v1", "OPENCODE_GO_API_KEY");
    go.display_name = Some("OpenCode Go Decision".into());
    go.default_model = Some("gemini-decision-1".into());
    providers.push(go);
    for (id, name, url, env) in [
        ("openai", "OpenAI", "https://api.openai.com/v1", "OPENAI_API_KEY"),
        ("azure-openai", "Azure OpenAI", "", "AZURE_OPENAI_API_KEY"),
        ("anthropic", "Anthropic", "https://api.anthropic.com", "ANTHROPIC_API_KEY"),
        ("gemini", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta", "GEMINI_API_KEY"),
        ("vertex-gemini", "Google Vertex AI", "", "GOOGLE_OAUTH_ACCESS_TOKEN"),
        ("mistral", "Mistral", "https://api.mistral.ai/v1", "MISTRAL_API_KEY"),
        ("cohere", "Cohere", "https://api.cohere.ai/compatibility/v1", "COHERE_API_KEY"),
        ("xai", "xAI", "https://api.x.ai/v1", "XAI_API_KEY"),
        ("meta", "Meta Model API", "https://api.meta.ai/v1", "META_API_KEY"),
        ("deepseek", "DeepSeek", "https://api.deepseek.com/v1", "DEEPSEEK_API_KEY"),
        ("moonshot", "Kimi (China)", "https://api.moonshot.cn/v1", "MOONSHOT_API_KEY"),
        ("moonshot-global", "Kimi", "https://api.moonshot.ai/v1", "MOONSHOT_API_KEY"),
        ("kimi-code", "Kimi Code", "https://api.kimi.ai/coding/v1", "KIMI_CODE_API_KEY"),
        ("kimi-code-cn", "Kimi Code (China)", "https://api.kimi.com/coding/v1", "KIMI_CODE_CN_API_KEY"),
        ("zhipu", "Zhipu GLM", "https://open.bigmodel.cn/api/paas/v4", "ZHIPUAI_API_KEY"),
        ("zhipu-coding", "Zhipu GLM Coding Plan", "https://open.bigmodel.cn/api/coding/paas/v4", "ZHIPUAI_API_KEY"),
        ("zai", "Z.ai", "https://api.z.ai/api/paas/v4", "ZAI_API_KEY"),
        ("zai-coding", "Z.ai Coding Plan", "https://api.z.ai/api/coding/paas/v4", "ZAI_API_KEY"),
        ("qwen", "Qwen (China)", "https://dashscope.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY"),
        ("qwen-intl", "Qwen", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "DASHSCOPE_API_KEY"),
        ("qwen-token-plan", "Qwen Token Plan", "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1", "QWEN_TOKEN_PLAN_API_KEY"),
        ("bailian-token-plan", "Bailian Token Plan", "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1", "BAILIAN_TOKEN_PLAN_API_KEY"),
        ("alibaba-token-plan", "Alibaba Cloud Token Plan", "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1", "ALIBABA_TOKEN_PLAN_API_KEY"),
        ("doubao", "Volcengine Ark", "https://ark.cn-beijing.volces.com/api/v3", "ARK_API_KEY"),
        ("volcengine-coding", "Volcengine Ark Coding Plan", "https://ark.cn-beijing.volces.com/api/coding/v3", "ARK_API_KEY"),
        ("volcengine-agent", "Volcengine Ark Agent Plan", "https://ark.cn-beijing.volces.com/api/plan/v3", "ARK_API_KEY"),
        ("minimax", "MiniMax", "https://api.minimax.io/v1", "MINIMAX_API_KEY"),
        ("minimax-cn", "MiniMax (China)", "https://api.minimaxi.com/v1", "MINIMAX_API_KEY"),
        ("stepfun", "StepFun (China)", "https://api.stepfun.com/v1", "STEPFUN_API_KEY"),
        ("stepfun-global", "StepFun", "https://api.stepfun.ai/v1", "STEPFUN_API_KEY"),
        ("baichuan", "Baichuan", "https://api.baichuan-ai.com/v1", "BAICHUAN_API_KEY"),
        ("yi", "Yi (01.AI)", "https://api.lingyiwanwu.com/v1", "YI_API_KEY"),
        ("modelscope", "ModelScope", "https://api-inference.modelscope.cn/v1", "MODELSCOPE_API_KEY"),
        ("hunyuan", "Tencent Hunyuan", "https://api.hunyuan.cloud.tencent.com/v1", "HUNYUAN_API_KEY"),
        ("tencent-cloud", "Tencent Cloud TokenHub", "https://tokenhub.tencentmaas.com/v1", "TENCENT_MAAS_API_KEY"),
        ("tencent-cloud-plan", "Tencent Cloud Plan", "https://tokenhub.tencentmaas.com/plan/v3", "TENCENT_MAAS_API_KEY"),
        ("qianfan", "Baidu Qianfan", "https://qianfan.baidubce.com/v2", "QIANFAN_API_KEY"),
        ("qianfan-token-personal", "Baidu Qianfan Token Plan", "https://qianfan.baidubce.com/v2/tokenplan/personal", "QIANFAN_API_KEY"),
        ("qianfan-token-team", "Baidu Qianfan Enterprise Plan", "https://qianfan.baidubce.com/v2/tokenplan/team", "QIANFAN_API_KEY"),
        ("huaweicloud", "Huawei Cloud MaaS", "https://api.modelarts-maas.com/openai/v1", "HUAWEI_MAAS_API_KEY"),
        ("huaweicloud-plan", "Huawei Cloud Token Plan", "https://api.modelarts-maas.com/plan/v2", "HUAWEI_MAAS_API_KEY"),
        ("xiaomi", "Xiaomi MiMo", "https://api.xiaomimimo.com/v1", "XIAOMI_MIMO_API_KEY"),
        ("longcat", "LongCat", "https://api.longcat.chat/openai/v1", "LONGCAT_API_KEY"),
        ("teleai", "TeleAI", "https://api-maas.teleai.com.cn/v1", "TELEAI_API_KEY"),
        ("openrouter", "OpenRouter", "https://openrouter.ai/api/v1", "OPENROUTER_API_KEY"),
        ("vercel", "Vercel AI Gateway", "https://ai-gateway.vercel.sh/v1", "AI_GATEWAY_API_KEY"),
        ("groq", "Groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
        ("together", "Together AI", "https://api.together.xyz/v1", "TOGETHER_API_KEY"),
        ("fireworks", "Fireworks", "https://api.fireworks.ai/inference/v1", "FIREWORKS_API_KEY"),
        ("siliconflow", "SiliconFlow (China)", "https://api.siliconflow.cn/v1", "SILICONFLOW_API_KEY"),
        ("siliconflow-intl", "SiliconFlow", "https://api.siliconflow.com/v1", "SILICONFLOW_API_KEY"),
        ("cerebras", "Cerebras", "https://api.cerebras.ai/v1", "CEREBRAS_API_KEY"),
        ("sambanova", "SambaNova", "https://api.sambanova.ai/v1", "SAMBANOVA_API_KEY"),
        ("deepinfra", "DeepInfra", "https://api.deepinfra.com/v1/openai", "DEEPINFRA_API_KEY"),
        ("perplexity", "Perplexity", "https://api.perplexity.ai", "PERPLEXITY_API_KEY"),
        ("github-models", "GitHub Models", "https://models.github.ai/inference", "GITHUB_TOKEN"),
        ("nvidia-nim", "NVIDIA NIM", "https://integrate.api.nvidia.com/v1", "NVIDIA_API_KEY"),
        ("ollama-cloud", "Ollama Cloud", "https://ollama.com/v1", "OLLAMA_API_KEY"),
        ("nous-portal", "Nous Portal", "https://inference-api.nousresearch.com/v1", "NOUS_API_KEY"),
        ("gmi-cloud", "GMI Cloud", "https://api.gmi-serving.com/v1", "GMI_API_KEY"),
        ("nebius", "Nebius Token Factory", "https://api.tokenfactory.nebius.com/v1", "NEBIUS_API_KEY"),
        ("synthetic", "Synthetic", "https://api.synthetic.new/openai/v1", "SYNTHETIC_API_KEY"),
        ("aiand", "ai&", "https://api.aiand.com/v1", "AIAND_API_KEY"),
        ("clinepass", "ClinePass", "https://api.cline.bot/api/v1", "CLINE_API_KEY"),
        ("opencode-zen", "OpenCode Zen", "https://opencode.ai/zen/v1", "OPENCODE_ZEN_API_KEY"),
        ("kilo", "Kilo Gateway", "https://api.kilo.ai/api/openrouter", "KILO_API_KEY"),
        ("commandcode", "Command Code", "https://api.commandcode.ai/provider/v1", "COMMANDCODE_API_KEY"),
        ("aihubmix", "AiHubMix", "https://aihubmix.com/v1", "AIHUBMIX_API_KEY"),
        ("pipellm", "PipeLLM", "https://api.pipellm.ai/openai/v1", "PIPELLM_API_KEY"),
        ("302ai", "302.AI", "https://api.302.ai/v1", "AI302_API_KEY"),
        ("cherryin", "CherryIN", "https://open.cherryin.ai/v1", "CHERRYIN_API_KEY"),
        ("aigocode", "AIGoCode", "https://api.aigocode.dev/v1", "AIGOCODE_API_KEY"),
        ("lm-studio", "LM Studio", "http://127.0.0.1:1234/v1", "LM_STUDIO_API_KEY"),
        ("vllm", "vLLM", "http://127.0.0.1:8000/v1", "VLLM_API_KEY"),
        ("llama-cpp", "llama.cpp", "http://127.0.0.1:8080/v1", "LLAMA_CPP_API_KEY"),
        ("localai", "LocalAI", "http://127.0.0.1:8081/v1", "LOCALAI_API_KEY"),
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
        config.display_name = Some(name.into());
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
        if matches!(id, "lm-studio" | "vllm" | "llama-cpp" | "localai" | "opencode-zen" | "kilo") {
            config.api_key = None;
        }
        providers.push(config);
    }
    let mut ollama = ProviderConfig::new("ollama", Protocol::Ollama, "http://127.0.0.1:11434", "OLLAMA_API_KEY");
    ollama.display_name = Some("Ollama".into());
    ollama.api_key = None;
    providers.push(ollama);
    let mut bedrock = ProviderConfig::new("aws-bedrock", Protocol::BedrockConverse, "", "AWS_ACCESS_KEY_ID");
    bedrock.display_name = Some("Amazon Bedrock".into());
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
        assert!(catalog.providers.len() >= 80, "built-in catalog lost providers");
        for id in ["openai", "anthropic", "gemini", "aws-bedrock", "deepseek", "kimi-code", "zai", "qwen-intl", "qwen-token-plan", "volcengine-coding", "minimax-cn", "xiaomi", "tencent-cloud", "huaweicloud", "longcat", "vercel", "nebius", "opencode-zen", "ollama-cloud", "nvidia-nim", "openrouter", "ollama", "vllm"] {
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
