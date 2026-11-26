use std::time::Duration;

use async_trait::async_trait;
use aws_sdk_bedrockruntime::types::{ContentBlock as AwsContentBlock, ConversationRole, InferenceConfiguration, Message as AwsMessage, SystemContentBlock};
use aws_types::request_id::RequestId;

use super::{config::ProviderConfig, types::{ContentBlock, GenerationUsage, ModelRequest, ModelResponse, Role}, ModelProvider, ProviderCapabilities, ProviderError};

pub struct BedrockProvider {
    config: ProviderConfig,
}

impl BedrockProvider {
    pub fn new(config: ProviderConfig) -> Self { Self { config } }
}

#[async_trait]
impl ModelProvider for BedrockProvider {
    fn capabilities(&self) -> ProviderCapabilities { self.config.capabilities() }

    async fn generate(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        request.validate()?;
        if !request.tools.is_empty() || request.response_schema.is_some() || request.reasoning.is_some() || !request.extra.is_empty() {
            return Err(ProviderError::Capability("the initial Bedrock adapter supports text Converse; tools, response_schema, reasoning and extra are not enabled".into()));
        }
        if request.messages.iter().flat_map(|message| &message.content)
            .any(|block| !matches!(block, ContentBlock::Text { .. })) {
            return Err(ProviderError::Capability("the initial Bedrock adapter supports text content only".into()));
        }
        let model = request.model.as_deref().or(self.config.default_model.as_deref())
            .ok_or_else(|| ProviderError::Configuration("aws-bedrock requires a model or inference profile ID".into()))?;
        let region = self.config.region.clone().ok_or_else(|| ProviderError::Configuration("aws-bedrock requires region".into()))?;
        let mut loader = aws_config::defaults(aws_config::BehaviorVersion::latest())
            .region(aws_config::Region::new(region));
        if let Some(profile) = &self.config.aws_profile {
            loader = loader.profile_name(profile);
        }
        let shared = loader.load().await;
        let client = aws_sdk_bedrockruntime::Client::new(&shared);
        let mut call = client.converse().model_id(model);
        for message in &request.messages {
            if message.role == Role::System { continue; }
            let role = if message.role == Role::Assistant { ConversationRole::Assistant } else { ConversationRole::User };
            let text = message.content.iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()), _ => None,
            }).collect::<Vec<_>>().join("\n");
            call = call.messages(AwsMessage::builder()
                .role(role)
                .content(AwsContentBlock::Text(text))
                .build()
                .map_err(|error| ProviderError::InvalidRequest(error.to_string()))?);
        }
        let mut system = Vec::new();
        if let Some(instructions) = &request.instructions {
            system.push(SystemContentBlock::Text(instructions.clone()));
        }
        for message in request.messages.iter().filter(|message| message.role == Role::System) {
            let text = message.content.iter().filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()), _ => None,
            }).collect::<Vec<_>>().join("\n");
            system.push(SystemContentBlock::Text(text));
        }
        if !system.is_empty() { call = call.set_system(Some(system)); }
        let mut inference = InferenceConfiguration::builder();
        if let Some(max_tokens) = request.max_output_tokens {
            inference = inference.max_tokens(i32::try_from(max_tokens).map_err(|_| ProviderError::InvalidRequest("max_output_tokens exceeds Bedrock i32 range".into()))?);
        }
        if let Some(temperature) = request.temperature { inference = inference.temperature(temperature); }
        call = call.inference_config(inference.build());
        let response = tokio::time::timeout(Duration::from_secs(self.config.timeout_seconds), call.send()).await
            .map_err(|_| ProviderError::Network(format!("Bedrock request exceeded {} seconds", self.config.timeout_seconds)))?
            .map_err(|error| {
                let message = error.to_string().chars().take(4_000).collect::<String>();
                let lower = message.to_ascii_lowercase();
                if lower.contains("throttl") || lower.contains("rate") {
                    ProviderError::RateLimit { message, retry_after: None }
                } else if lower.contains("validation") || lower.contains("access denied") || lower.contains("unauthorized") {
                    ProviderError::InvalidRequest(message)
                } else {
                    ProviderError::Server { message, retry_after: None }
                }
            })?;
        let usage = GenerationUsage {
            input_tokens: response.usage.as_ref().map(|usage| usage.input_tokens.max(0) as u64),
            output_tokens: response.usage.as_ref().map(|usage| usage.output_tokens.max(0) as u64),
            cached_input_tokens: response.usage.as_ref().and_then(|usage| usage.cache_read_input_tokens).map(|value| value.max(0) as u64),
            reasoning_tokens: None,
        };
        let finish_reason = Some(response.stop_reason.as_str().to_owned());
        let request_id = response.request_id().map(str::to_owned);
        let output = response.output.ok_or_else(|| ProviderError::Decode("Bedrock returned no output".into()))?;
        let message = output.as_message().map_err(|_| ProviderError::Decode("Bedrock returned an unknown output variant".into()))?;
        let text = message.content.iter().filter_map(|block| block.as_text().ok()).cloned().collect::<Vec<_>>().join("");
        Ok(ModelResponse {
            provider: self.config.id.clone(), model: model.into(), text,
            tool_calls: vec![], usage, finish_reason, request_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{ProviderConfig, Protocol, ProviderRegistry, ProvidersFile, RunBudget, ToolDefinition};
    use std::{collections::BTreeMap, sync::Arc};

    #[tokio::test]
    async fn unsupported_tools_are_rejected_without_aws_credentials() {
        let mut config = ProviderConfig::new("bedrock-test", Protocol::BedrockConverse, "", "UNUSED");
        config.api_key = None;
        config.region = Some("us-east-1".into());
        let registry = Arc::new(ProviderRegistry::new(ProvidersFile {
            providers: vec![config], routing: BTreeMap::new(),
        }).unwrap());
        let mut request = ModelRequest::prompt("model-id", "test");
        request.tools.push(ToolDefinition {
            name: "edit".into(), description: "edit".into(),
            parameters: serde_json::json!({"type":"object"}),
        });
        let error = registry.session("bedrock-test", RunBudget::single_call(10)).unwrap()
            .generate(request).await.unwrap_err();
        assert!(matches!(error, ProviderError::Capability(_)));
    }
}
