use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("provider configuration error: {0}")]
    Configuration(String),
    #[error("provider authentication is missing or rejected: {0}")]
    Authentication(String),
    #[error("provider capability is unavailable: {0}")]
    Capability(String),
    #[error("invalid model request: {0}")]
    InvalidRequest(String),
    #[error("provider rate limit: {message}")]
    RateLimit { message: String, retry_after: Option<Duration> },
    #[error("provider network error: {0}")]
    Network(String),
    #[error("provider server error: {message}")]
    Server { message: String, retry_after: Option<Duration> },
    #[error("provider response could not be decoded: {0}")]
    Decode(String),
    #[error("generation budget exhausted: {0}")]
    Budget(String),
}

impl ProviderError {
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimit { retry_after, .. } | Self::Server { retry_after, .. } => *retry_after,
            _ => None,
        }
    }

    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::RateLimit { .. } | Self::Server { .. } | Self::Network(_))
    }
}
