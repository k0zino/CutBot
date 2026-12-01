use std::{path::{Path, PathBuf}, time::Duration};

use serde_json::{json, Value};

use crate::{config::CuteCubeConfig, engine_budget::{self, Engine}, time::{RationalRate, TimeError}};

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
    pub fn duration_ticks(&self) -> Result<Option<i64>, TimeError> {
        match (self.frames, self.fps) {
            (Some(frames), Some(fps)) => RationalRate::per_second(fps).ticks_for_frames(frames).map(Some),
            _ => Ok(None),
        }
    }
}

impl CuteCubeClient {
    pub fn new(config: CuteCubeConfig) -> Self {
        Self { config, http: reqwest::Client::new() }
    }

    pub async fn ping(&self) -> anyhow::Result<()> {
        let result = self.rpc("ping", json!({})).await?;
        anyhow::ensure!(result.is_object(), "CuteCube MCP returned an invalid ping response");
        Ok(())
    }

    pub async fn list_animations(&self, query: &str) -> anyhow::Result<Value> {
        self.call("list_animations", json!({"query":query,"limit":20})).await
    }

    pub async fn animation(&self, id: u32) -> anyhow::Result<Value> {
        self.call("get_animation", json!({"id":id})).await
    }

    pub async fn render(&self, workspace: &Path, template_id: u32, height: u32, fps: u32) -> anyhow::Result<RenderedAnimation> {
        engine_budget::render(workspace, Engine::CuteCube, self.render_until_ready(template_id, height, fps)).await
    }

    async fn render_until_ready(&self, template_id: u32, height: u32, fps: u32) -> anyhow::Result<RenderedAnimation> {
        let submitted = self.call("render_animation", json!({
            "id":template_id, "values":{}, "sound":false,
            "export":{"format":"prores","height":height,"fps":fps}
        })).await?;
        let job_id = submitted["jobId"].as_str().ok_or_else(|| anyhow::anyhow!("CuteCube did not return a jobId"))?.to_owned();
        let frames = submitted["frames"].as_i64();
        let fps = submitted["settings"]["fps"].as_u64().and_then(|fps| u32::try_from(fps).ok());
        loop {
            let status = self.call("get_render_status", json!({"jobId":job_id})).await?;
            match status["state"].as_str().unwrap_or("unknown") {
                "ready" => {
                    let path = status["filePath"].as_str().map(PathBuf::from)
                        .ok_or_else(|| anyhow::anyhow!("CuteCube ready job has no filePath"))?;
                    if !path.is_file() { anyhow::bail!("CuteCube output does not exist: {}", path.display()); }
                    return Ok(RenderedAnimation { path, job_id, frames, fps });
                }
                "failed" | "interrupted" | "cancelled" => anyhow::bail!("CuteCube render did not complete"),
                _ => tokio::time::sleep(Duration::from_secs(2)).await,
            }
        }
    }

    async fn call(&self, name: &str, arguments: Value) -> anyhow::Result<Value> {
        let result = self.rpc("tools/call", json!({"name":name,"arguments":arguments})).await?;
        anyhow::ensure!(result["isError"].as_bool() != Some(true), "CuteCube rejected {name}; check the template and authorization");
        if !result["structuredContent"].is_null() {
            return Ok(result["structuredContent"].clone());
        }
        let text = result["content"][0]["text"].as_str().unwrap_or("null");
        Ok(serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into())))
    }

    async fn rpc(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let token = self.config.token().await?;
        let timeout = if method == "ping" { Duration::from_secs(5) } else { Duration::from_secs(30) };
        let response = self.http.post(&self.config.url)
            .bearer_auth(token)
            .timeout(timeout)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send().await.map_err(|error| if error.is_timeout() {
                anyhow::anyhow!("CuteCube MCP request timed out")
            } else {
                anyhow::anyhow!("could not connect to CuteCube MCP")
            })?;
        let status = response.status();
        // Upstream error bodies or request URLs may contain credentials.
        anyhow::ensure!(status.is_success(), "CuteCube MCP returned HTTP {status}");
        let mut body: Value = response.json().await.map_err(|_| anyhow::anyhow!("CuteCube MCP response is not JSON"))?;
        anyhow::ensure!(body["jsonrpc"] == "2.0" && body["id"] == 1, "invalid CuteCube MCP response");
        if let Some(error) = body.get("error") {
            anyhow::bail!("CuteCube MCP error (code {})", error["code"].as_i64().unwrap_or(-32603));
        }
        body.as_object_mut().and_then(|result| result.remove("result"))
            .ok_or_else(|| anyhow::anyhow!("CuteCube MCP response is missing result"))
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
        assert_eq!(rendered.duration_ticks(), Ok(Some(626_572_800_000)));
    }

    #[test]
    fn invalid_timing_is_not_treated_as_missing_metadata() {
        let mut rendered = RenderedAnimation {
            path: PathBuf::new(), job_id: String::new(), frames: Some(74), fps: None,
        };
        assert_eq!(rendered.duration_ticks(), Ok(None));
        rendered.fps = Some(0);
        assert_eq!(rendered.duration_ticks(), Err(TimeError::InvalidRate));
        rendered.fps = Some(30);
        rendered.frames = Some(-1);
        assert_eq!(rendered.duration_ticks(), Err(TimeError::Negative));
    }
}
