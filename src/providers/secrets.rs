use std::{fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use super::ProviderError;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretRef {
    Env(String),
    File(PathBuf),
}

impl fmt::Debug for SecretRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Env(name) => formatter.debug_tuple("Env").field(name).finish(),
            Self::File(path) => formatter.debug_tuple("File").field(path).finish(),
        }
    }
}

impl SecretRef {
    pub fn is_present(&self) -> bool {
        match self {
            Self::Env(name) => std::env::var_os(name).is_some_and(|value| !value.is_empty()),
            Self::File(path) => path.is_file(),
        }
    }

    pub fn resolve(&self) -> Result<Secret, ProviderError> {
        let value = match self {
            Self::Env(name) => std::env::var(name).map_err(|_| ProviderError::Authentication(format!("environment variable {name} is not set")))?,
            Self::File(path) => std::fs::read_to_string(path).map_err(|error| ProviderError::Authentication(format!("cannot read credential file {}: {error}", path.display())))?,
        };
        let value = value.trim().to_owned();
        if value.is_empty() {
            return Err(ProviderError::Authentication("credential is empty".into()));
        }
        if value.len() > 16 * 1024 {
            return Err(ProviderError::Authentication("credential is unexpectedly large".into()));
        }
        Ok(Secret(value))
    }
}

pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str { &self.0 }
}

impl fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[redacted]")
    }
}

impl Drop for Secret {
    fn drop(&mut self) { self.0.zeroize(); }
}

pub fn redact(mut message: String, secrets: &[&Secret]) -> String {
    for secret in secrets {
        if secret.expose().len() >= 4 {
            message = message.replace(secret.expose(), "[redacted]");
        }
    }
    message.chars().take(4_000).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_secret_is_resolved_and_redacted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("credential");
        std::fs::write(&path, "super-secret-token\n").unwrap();
        let secret = SecretRef::File(path).resolve().unwrap();
        assert_eq!(format!("{secret:?}"), "[redacted]");
        let message = redact(format!("failed with super-secret-token"), &[&secret]);
        assert!(!message.contains("super-secret-token"));
    }
}
