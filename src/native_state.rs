use std::{io::ErrorKind, path::Path};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::{fs::File, io::AsyncReadExt};

use crate::domain::{Artifact, ProjectManifest};

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct NativeRevisions {
    pub filmcraft: Option<String>,
    pub effectcraft: Option<String>,
}

impl NativeRevisions {
    pub async fn read(project: &ProjectManifest) -> anyhow::Result<Self> {
        let (filmcraft, effectcraft) = tokio::try_join!(
            artifact_revision(project.native.filmcraft.as_ref()),
            artifact_revision(project.native.effectcraft.as_ref()),
        )?;
        Ok(Self {
            filmcraft,
            effectcraft,
        })
    }
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub async fn file_revision(path: &Path) -> anyhow::Result<Option<String>> {
    let mut file = match File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(Some(format!("{:x}", hasher.finalize())))
}

async fn artifact_revision(artifact: Option<&Artifact>) -> anyhow::Result<Option<String>> {
    match artifact {
        Some(entry) => file_revision(&entry.path).await,
        None => Ok(None),
    }
}
