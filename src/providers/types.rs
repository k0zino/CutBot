use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaData {
    pub media_type: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text { text: String },
    ImageUrl { url: String },
    ImageBase64(MediaData),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

impl Message {
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: Role::User, content: vec![ContentBlock::Text { text: text.into() }] }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self { role: Role::System, content: vec![ContentBlock::Text { text: text.into() }] }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReasoningConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub tools: Vec<ToolDefinition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl ModelRequest {
    pub fn prompt(model: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            model: Some(model.into()),
            instructions: None,
            messages: vec![Message::user(prompt)],
            tools: vec![],
            response_schema: None,
            max_output_tokens: None,
            temperature: None,
            reasoning: None,
            cache_key: None,
            extra: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<(), crate::providers::ProviderError> {
        if self.messages.is_empty() {
            return Err(crate::providers::ProviderError::InvalidRequest("messages cannot be empty".into()));
        }
        if self.messages.len() > 200 || self.tools.len() > 128 {
            return Err(crate::providers::ProviderError::InvalidRequest("too many messages or tools".into()));
        }
        let encoded_size = serde_json::to_vec(self).map_err(|error| crate::providers::ProviderError::InvalidRequest(error.to_string()))?.len();
        if encoded_size > 64 * 1024 * 1024 {
            return Err(crate::providers::ProviderError::InvalidRequest("model request exceeds 64 MiB".into()));
        }
        if self.max_output_tokens == Some(0) {
            return Err(crate::providers::ProviderError::InvalidRequest("max_output_tokens must be positive".into()));
        }
        if self.temperature.is_some_and(|value| !value.is_finite() || !(0.0..=2.0).contains(&value)) {
            return Err(crate::providers::ProviderError::InvalidRequest("temperature must be between 0 and 2".into()));
        }
        for tool in &self.tools {
            if tool.name.is_empty() || tool.name.len() > 128 || !tool.parameters.is_object() {
                return Err(crate::providers::ProviderError::InvalidRequest("tool names and object parameter schemas are required".into()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GenerationUsage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
}

impl GenerationUsage {
    pub fn total_tokens(&self) -> Option<u64> {
        match (self.input_tokens, self.output_tokens) {
            (Some(input), Some(output)) => Some(input + output),
            _ => None,
        }
    }

    pub fn add(&mut self, other: &Self) {
        fn add(target: &mut Option<u64>, value: Option<u64>) {
            if let Some(value) = value { *target = Some(target.unwrap_or(0) + value); }
        }
        add(&mut self.input_tokens, other.input_tokens);
        add(&mut self.output_tokens, other.output_tokens);
        add(&mut self.cached_input_tokens, other.cached_input_tokens);
        add(&mut self.reasoning_tokens, other.reasoning_tokens);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelResponse {
    pub provider: String,
    pub model: String,
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: GenerationUsage,
    pub finish_reason: Option<String>,
    pub request_id: Option<String>,
}

impl ModelResponse {
    /// Parse a JSON-only response or the first structured tool call.
    pub fn structured_payload(&self) -> Result<Value, serde_json::Error> {
        if let Some(call) = self.tool_calls.first() {
            return Ok(call.arguments.clone());
        }
        let trimmed = self.text.trim();
        let json = trimmed.strip_prefix("```json").or_else(|| trimmed.strip_prefix("```"))
            .and_then(|text| text.strip_suffix("```")).unwrap_or(trimmed).trim();
        serde_json::from_str(json)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunBudget {
    #[serde(default = "default_max_provider_calls")]
    pub max_provider_calls: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_total_tokens: Option<u64>,
}

fn default_max_provider_calls() -> u32 { 3 }

impl RunBudget {
    pub fn single_call(max_output_tokens: u32) -> Self {
        Self { max_provider_calls: 1, max_output_tokens: Some(max_output_tokens), max_total_tokens: None }
    }
}

impl Default for RunBudget {
    fn default() -> Self {
        Self { max_provider_calls: 3, max_output_tokens: Some(16_384), max_total_tokens: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_payload_accepts_tool_calls_and_json_fences() {
        let mut response = ModelResponse {
            provider: "test".into(), model: "test".into(), text: "```json\n{\"ops\":[]}\n```".into(),
            tool_calls: vec![], usage: GenerationUsage::default(), finish_reason: None, request_id: None,
        };
        assert_eq!(response.structured_payload().unwrap(), serde_json::json!({"ops":[]}));
        response.tool_calls.push(ToolCall { id: "1".into(), name: "edit".into(), arguments: serde_json::json!({"ops":[1]}) });
        assert_eq!(response.structured_payload().unwrap(), serde_json::json!({"ops":[1]}));
    }

    #[test]
    fn usage_does_not_invent_missing_token_counts() {
        assert_eq!(GenerationUsage::default().total_tokens(), None);
    }
}
