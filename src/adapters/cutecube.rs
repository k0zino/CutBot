use std::{path::PathBuf, time::Duration};

use serde_json::{json, Value};

use crate::config::CuteCubeConfig;

#[derive(Clone)]
pub struct CuteCubeClient {
    config: CuteCubeConfig,
    http: reqwest::Client,
}

pub struct RenderedAnimation {
    pub path: PathBuf,
    pub job_id: String,
    pub frames: Option<i64>,
    pub fps: Option<u32>,
}

impl RenderedAnimation {
    pub fn duration_ticks(&self) -> Option<i64> {
        match (self.frames, self.fps) {
            (Some(frames), Some(fps)) if frames >= 0 && fps > 0 => {
                Some(frames * crate::domain::TICKS_PER_SECOND / fps as i64)
            }
            _ => None,
        }
    }
}

impl CuteCubeClient {
    pub fn new(config: CuteCubeConfig) -> Self {
        Self { config, http: reqwest::Client::new() }
    }

    pub async fn list_animations(&self, query: &str) -> anyhow::Result<Value> {
        self.call("list_animations", json!({"query":query,"limit":20})).await
    }

    pub async fn render(&self, template_id: u32, height: u32, fps: u32) -> anyhow::Result<RenderedAnimation> {
        let submitted = self.call("render_animation", json!({
            "id":template_id, "values":{}, "sound":false,
            "export":{"format":"prores","height":height,"fps":fps}
        })).await?;
        let job_id = submitted["jobId"].as_str().ok_or_else(|| anyhow::anyhow!("CuteCube did not return a jobId"))?.to_owned();
        let frames = submitted["frames"].as_i64();
        let fps = submitted["settings"]["fps"].as_u64().and_then(|fps| u32::try_from(fps).ok());
        for _ in 0..300 {
            let status = self.call("get_render_status", json!({"jobId":job_id})).await?;
            match status["state"].as_str().unwrap_or("unknown") {
                "ready" => {
                    let path = status["filePath"].as_str().map(PathBuf::from)
                        .ok_or_else(|| anyhow::anyhow!("CuteCube ready job has no filePath"))?;
                    if !path.is_file() { anyhow::bail!("CuteCube output does not exist: {}", path.display()); }
                    return Ok(RenderedAnimation { path, job_id, frames, fps });
                }
                "failed" | "interrupted" | "cancelled" => {
                    anyhow::bail!("CuteCube render failed: {}", status["error"].as_str().unwrap_or("unknown error"));
                }
                _ => tokio::time::sleep(Duration::from_secs(2)).await,
            }
        }
        anyhow::bail!("CuteCube render timed out after ten minutes")
    }

    async fn call(&self, name: &str, arguments: Value) -> anyhow::Result<Value> {
        let token = self.config.token().await?;
        let response = self.http.post(&self.config.url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}}))
            .send().await?;
        let status = response.status();
        let body: Value = response.json().await?;
        if !status.is_success() {
            anyhow::bail!("CuteCube HTTP {status}: {body}");
        }
        if let Some(error) = body.get("error") {
            anyhow::bail!("CuteCube RPC error: {error}");
        }
        let result = &body["result"];
        if result["isError"].as_bool() == Some(true) {
            anyhow::bail!("CuteCube tool error: {}", result["structuredContent"]);
        }
        if !result["structuredContent"].is_null() {
            return Ok(result["structuredContent"].clone());
        }
        let text = result["content"][0]["text"].as_str().unwrap_or("null");
        Ok(serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_duration_uses_exact_frame_math() {
        let rendered = RenderedAnimation {
            path: PathBuf::new(), job_id: String::new(), frames: Some(74), fps: Some(30),
        };
        assert_eq!(rendered.duration_ticks(), Some(626_572_800_000));
    }
}
