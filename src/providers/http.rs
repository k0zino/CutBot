use std::{collections::BTreeMap, time::Duration};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{header::{HeaderName, HeaderValue}, StatusCode};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{anthropic, config::{Protocol, ProviderConfig}, error::ProviderError, gemini, ollama, openai, opencode_go, secrets::{redact, Secret}, types::{ContentBlock, ModelRequest, ModelResponse}, ModelProvider, ProviderCapabilities};

pub struct HttpProvider {
    config: ProviderConfig,
    client: reqwest::Client,
}

pub struct ResolvedAuth {
    api_key: Option<Secret>,
    access_token: Option<Secret>,
}

impl ResolvedAuth {
    fn resolve(config: &ProviderConfig) -> Result<Self, ProviderError> {
        Ok(Self {
            api_key: config.api_key.as_ref().map(|secret| secret.resolve()).transpose()?,
            access_token: config.access_token.as_ref().map(|secret| secret.resolve()).transpose()?,
        })
    }

    pub fn api_key(&self) -> Result<&str, ProviderError> {
        self.api_key.as_ref().or(self.access_token.as_ref()).map(Secret::expose)
            .ok_or_else(|| ProviderError::Authentication("API key is not configured".into()))
    }

    pub fn optional_api_key(&self) -> Option<&str> {
        self.api_key.as_ref().map(Secret::expose)
    }

    pub fn access_token(&self) -> Result<&str, ProviderError> {
        self.access_token.as_ref().map(Secret::expose)
            .ok_or_else(|| ProviderError::Authentication("OAuth access token is not configured".into()))
    }

    fn secrets(&self) -> Vec<&Secret> {
        [self.api_key.as_ref(), self.access_token.as_ref()].into_iter().flatten().collect()
    }
}

pub struct HttpSpec {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
    pub parser: ResponseParser,
}

#[derive(Debug, Clone, Copy)]
pub enum ResponseParser {
    OpenAiResponses,
    OpenAiChat,
    Anthropic,
    Gemini,
    OpenCodeGoDecision,
    Ollama,
}

impl HttpProvider {
    pub fn new(config: ProviderConfig) -> Result<Self, ProviderError> {
        let local = reqwest::Url::parse(config.base_url()).ok()
            .and_then(|url| url.host_str().map(|host| matches!(host, "127.0.0.1" | "localhost" | "::1")))
            .unwrap_or(false);
        let builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.timeout_seconds))
            .redirect(reqwest::redirect::Policy::none());
        #[cfg(test)]
        let builder = builder.no_proxy();
        let builder = if local { builder.no_proxy() } else { builder };
        let client = builder.build()
            .map_err(|error| ProviderError::Configuration(error.to_string()))?;
        Ok(Self { config, client })
    }
}

#[async_trait]
impl ModelProvider for HttpProvider {
    fn capabilities(&self) -> ProviderCapabilities { self.config.capabilities() }

    async fn generate(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        request.validate()?;
        let capabilities = self.capabilities();
        if !request.tools.is_empty() && !capabilities.tool_calling {
            return Err(ProviderError::Capability(format!("{} does not declare tool calling", self.config.id)));
        }
        if request.response_schema.is_some() && !capabilities.structured_output {
            return Err(ProviderError::Capability(format!("{} does not declare native structured output", self.config.id)));
        }
        let has_image = request.messages.iter().flat_map(|message| &message.content)
            .any(|block| matches!(block, ContentBlock::ImageUrl { .. } | ContentBlock::ImageBase64(_)));
        if has_image && !capabilities.vision {
            return Err(ProviderError::Capability(format!("{} does not declare vision input", self.config.id)));
        }
        if request.reasoning.is_some() && !capabilities.reasoning {
            return Err(ProviderError::Capability(format!("{} does not declare reasoning configuration", self.config.id)));
        }
        let model = request.model.as_deref().or(self.config.default_model.as_deref())
            .filter(|model| !model.is_empty() && !model.starts_with("REPLACE_WITH_"))
            .ok_or_else(|| ProviderError::Configuration(format!("{} requires request.model or default_model", self.config.id)))?;
        if self.config.id.starts_with("ui-") && Some(model) != self.config.default_model.as_deref() {
            return Err(ProviderError::Capability("请在设置里为这个模型单独声明能力".into()));
        }
        let auth = ResolvedAuth::resolve(&self.config)?;
        let spec = match self.config.protocol {
            Protocol::OpenAiResponses | Protocol::OpenAiCompatible | Protocol::AzureOpenAi => openai::build(&self.config, request, model, &auth)?,
            Protocol::AnthropicMessages => anthropic::build(&self.config, request, model, &auth)?,
            Protocol::GeminiGenerateContent | Protocol::VertexGemini => gemini::build(&self.config, request, model, &auth)?,
            Protocol::OpenCodeGoDecision => opencode_go::build(&self.config, request, model, &auth)?,
            Protocol::Ollama => ollama::build(&self.config, request, model, &auth)?,
            Protocol::BedrockConverse => return Err(ProviderError::Configuration("Bedrock is not an HTTP adapter".into())),
        };
        let mut http = self.client.post(&spec.url).json(&spec.body);
        if !spec.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("user-agent")) {
            http = http.header(reqwest::header::USER_AGENT, concat!("CutBot/", env!("CARGO_PKG_VERSION")));
        }
        for (name, value) in &spec.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| ProviderError::Configuration(error.to_string()))?;
            let value = HeaderValue::from_str(value).map_err(|_| ProviderError::Authentication("credential contains invalid HTTP header characters".into()))?;
            http = http.header(name, value);
        }
        let response = http.send().await.map_err(|error| ProviderError::Network(redact(error.to_string(), &secret_refs(&auth))))?;
        let status = response.status();
        let request_id = response.headers().get("x-request-id").or_else(|| response.headers().get("request-id"))
            .and_then(|value| value.to_str().ok()).map(str::to_owned);
        let retry_after = response.headers().get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()).and_then(|value| value.parse::<u64>().ok())
            .map(|seconds| Duration::from_secs(seconds.min(30)));
        let body = response.text().await.map_err(|error| ProviderError::Network(redact(error.to_string(), &secret_refs(&auth))))?;
        if !status.is_success() {
            let message = redact(body, &secret_refs(&auth));
            return Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Authentication(format!("HTTP {status}: {message}")),
                StatusCode::TOO_MANY_REQUESTS => ProviderError::RateLimit { message, retry_after },
                status if status.is_server_error() => ProviderError::Server { message: format!("HTTP {status}: {message}"), retry_after },
                _ => ProviderError::InvalidRequest(format!("HTTP {status}: {message}")),
            });
        }
        let value: Value = serde_json::from_str(&body)
            .map_err(|error| ProviderError::Decode(redact(format!("{error}; body={body}"), &secret_refs(&auth))))?;
        // Do not propagate an echoed credential into a model receipt or chat transcript.
        if secret_refs(&auth).iter().any(|s| s.expose().len() >= 4 &&
            (body.contains(s.expose()) || request_id.as_deref().is_some_and(|id| id.contains(s.expose())))) {
            return Err(ProviderError::Decode("provider echoed a credential".into()));
        }
        let (text, tool_calls, usage, finish_reason) = match spec.parser {
            ResponseParser::OpenAiResponses => openai::parse_responses(&value),
            ResponseParser::OpenAiChat => openai::parse_chat(&value),
            ResponseParser::Anthropic => anthropic::parse(&value),
            ResponseParser::Gemini => gemini::parse(&value),
            ResponseParser::OpenCodeGoDecision => opencode_go::parse(&value),
            ResponseParser::Ollama => ollama::parse(&value),
        }.map_err(|error| match error {
            ProviderError::Decode(message) => ProviderError::Decode(redact(message, &secret_refs(&auth))),
            other => other,
        })?;
        Ok(ModelResponse {
            provider: self.config.id.clone(), model: model.into(), text, tool_calls,
            usage, finish_reason, request_id,
        })
    }

    async fn generate_image(&self, model: &str, prompt: &str) -> Result<Vec<u8>, ProviderError> {
        let mut url = reqwest::Url::parse(self.config.base_url())
            .map_err(|_| ProviderError::Configuration("invalid image endpoint".into()))?;
        url.path_segments_mut().map_err(|_| ProviderError::Configuration("invalid image endpoint".into()))?
            .pop_if_empty().extend(["images", "generations"]);
        let auth = ResolvedAuth::resolve(&self.config)?;
        let request = self.client.post(url).json(&json!({
            "model": model, "prompt": prompt, "n": 1, "size": "1536x1024", "quality": "low",
            "output_format": "png", "background": "opaque",
        }))
        .header(reqwest::header::USER_AGENT, concat!("CutBot/", env!("CARGO_PKG_VERSION")));
        let request = if self.config.protocol == Protocol::OpenAiCompatible && self.config.id.starts_with("magpie-") {
            request.bearer_auth(super::magpie::CLIENT_NAME)
        } else if self.config.protocol == Protocol::OpenAiCompatible && self.config.api_key.is_none() && self.config.access_token.is_none() {
            request
        } else {
            request.bearer_auth(auth.api_key()?)
        };
        let mut response = request.send().await.map_err(|_| ProviderError::Network("image endpoint request failed".into()))?;
        // Keep upstream content out of errors, including any echoed inputs or credentials.
        let status = response.status();
        if !status.is_success() {
            let message = format!("image endpoint returned HTTP {status}");
            return Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ProviderError::Authentication(message),
                StatusCode::TOO_MANY_REQUESTS => ProviderError::RateLimit { message, retry_after: None },
                status if status.is_server_error() => ProviderError::Server { message, retry_after: None },
                _ => ProviderError::InvalidRequest(message),
            });
        }
        const LIMIT: usize = 24 * 1024 * 1024;
        let invalid_image = || ProviderError::Decode("image endpoint did not return one bounded base64 PNG".into());
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ProviderError::Network("image response was interrupted".into()))? {
            if chunk.len() > LIMIT - body.len() { return Err(invalid_image()); }
            body.extend_from_slice(&chunk);
        }
        #[derive(Deserialize)]
        struct Image { b64_json: String }
        #[derive(Deserialize)]
        struct Images { data: [Image; 1] }
        let Images { data: [image] } = serde_json::from_slice(&body).map_err(|_| invalid_image())?;
        let png = STANDARD.decode(image.b64_json).map_err(|_| invalid_image())?;
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") { return Err(invalid_image()); }
        Ok(png)
    }
}

fn secret_refs(auth: &ResolvedAuth) -> Vec<&Secret> {
    // Credentials are carried in headers, never in URLs or request logs.
    auth.secrets()
}

pub fn apply_extra(target: &mut Map<String, Value>, extra: &BTreeMap<String, Value>) -> Result<(), ProviderError> {
    const RESERVED: &[&str] = &[
        "model", "messages", "input", "contents", "tools", "system", "systemInstruction",
        "max_tokens", "max_output_tokens", "maxOutputTokens", "response_format", "text",
    ];
    for (key, value) in extra {
        if RESERVED.contains(&key.as_str()) {
            return Err(ProviderError::InvalidRequest(format!("extra field {key} would override a normalized request field")));
        }
        target.insert(key.clone(), value.clone());
    }
    Ok(())
}
