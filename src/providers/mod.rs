mod anthropic;
mod config;
mod error;
mod gemini;
mod http;
pub mod magpie;
mod opencode_go;
mod ollama;
mod openai;
mod registry;
mod secrets;
mod types;

#[cfg(test)]
mod tests;

#[cfg(feature = "provider-bedrock")]
mod bedrock;

pub use config::{CapabilitiesOverride, Protocol, ProviderConfig, ProvidersFile, RouteConfig};
pub use error::ProviderError;
pub use magpie::{MagpieGateway, MagpieGroup, MagpieKind, MagpieModel};
pub use opencode_go::supports_decision_vision;
pub use registry::{ProviderRegistry, ProviderRouter, ProviderSession, ProviderStatus};
pub use secrets::SecretRef;
pub use types::{
    ContentBlock, GenerationUsage, MediaData, Message, ModelRequest, ModelResponse,
    ReasoningConfig, Role, RunBudget, ToolCall, ToolDefinition,
};

use std::sync::Arc;

use async_trait::async_trait;

#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn capabilities(&self) -> ProviderCapabilities;
    async fn generate(&self, request: &ModelRequest) -> Result<ModelResponse, ProviderError>;
    async fn generate_image(&self, _model: &str, _prompt: &str) -> Result<Vec<u8>, ProviderError> {
        Err(ProviderError::Capability("this adapter does not support image generation".into()))
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ProviderCapabilities {
    pub tool_calling: bool,
    pub structured_output: bool,
    pub vision: bool,
    pub audio_input: bool,
    pub native_streaming: bool,
    pub prompt_caching: bool,
    pub reasoning: bool,
    pub usage_reporting: bool,
}

impl ProviderCapabilities {
    pub fn merge(self, overrides: &CapabilitiesOverride) -> Self {
        Self {
            tool_calling: overrides.tool_calling.unwrap_or(self.tool_calling),
            structured_output: overrides.structured_output.unwrap_or(self.structured_output),
            vision: overrides.vision.unwrap_or(self.vision),
            audio_input: overrides.audio_input.unwrap_or(self.audio_input),
            native_streaming: overrides.native_streaming.unwrap_or(self.native_streaming),
            prompt_caching: overrides.prompt_caching.unwrap_or(self.prompt_caching),
            reasoning: overrides.reasoning.unwrap_or(self.reasoning),
            usage_reporting: overrides.usage_reporting.unwrap_or(self.usage_reporting),
        }
    }
}

pub type SharedProvider = Arc<dyn ModelProvider>;
