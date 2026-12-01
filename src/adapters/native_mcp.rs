use std::{path::Path, process::Stdio, time::Duration};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

use super::process::headless;

const PROTOCOL: &str = "2025-06-18";
const MAX_MESSAGE: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    #[default]
    Cli,
    Mcp,
}

impl Transport {
    pub fn is_cli(&self) -> bool {
        *self == Self::Cli
    }
}

pub async fn call(
    cli: &Path,
    project: &Path,
    name: &str,
    arguments: Value,
) -> anyhow::Result<Value> {
    tokio::time::timeout(Duration::from_secs(12), async move {
        let mut child = headless(cli)
            .arg("--project")
            .arg(project)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("could not start the headless MCP adapter")?;
        let mut rpc = Session {
            input: child.stdin.take().context("native MCP stdin is missing")?,
            output: BufReader::new(
                child
                    .stdout
                    .take()
                    .context("native MCP stdout is missing")?,
            ),
        };
        let initialized = rpc
            .request(
                1,
                "initialize",
                json!({
                    "protocolVersion":PROTOCOL,
                    "capabilities":{},
                    "clientInfo":{"name":"cutbot","version":env!("CARGO_PKG_VERSION")},
                }),
            )
            .await?;
        anyhow::ensure!(
            matches!(
                initialized["protocolVersion"].as_str(),
                Some("2025-06-18" | "2025-11-25")
            ) && initialized["capabilities"]["tools"].is_object(),
            "the native MCP adapter did not negotiate a supported tools protocol"
        );
        rpc.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await?;
        let catalog = rpc.request(2, "tools/list", json!({})).await?;
        anyhow::ensure!(
            catalog["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name)),
            "the native MCP adapter does not expose {name}"
        );
        let reply = rpc
            .request(3, "tools/call", json!({"name":name,"arguments":arguments}))
            .await?;
        anyhow::ensure!(reply["isError"] != true, "native MCP tool {name} failed");
        let data = tool_data(reply)?;
        drop(rpc);
        anyhow::ensure!(
            child.wait().await?.success(),
            "the native MCP adapter could not close cleanly"
        );
        Ok(data)
    })
    .await
    .context("native MCP request timed out")?
}

struct Session {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Session {
    async fn send(&mut self, request: &Value) -> anyhow::Result<()> {
        let mut bytes = serde_json::to_vec(request)?;
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        Ok(())
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> anyhow::Result<Value> {
        self.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        for _ in 0..16 {
            let mut line = Vec::new();
            let count = (&mut self.output)
                .take(MAX_MESSAGE + 1)
                .read_until(b'\n', &mut line)
                .await?;
            anyhow::ensure!(
                count > 0 && count as u64 <= MAX_MESSAGE,
                "native MCP reply is missing or too large"
            );
            let mut message: Value =
                serde_json::from_slice(&line).context("invalid native MCP reply")?;
            if message.get("method").is_some() && message.get("id").is_none() {
                continue;
            }
            anyhow::ensure!(
                message["jsonrpc"] == "2.0" && message["id"] == id,
                "unexpected native MCP reply"
            );
            if let Some(error) = message.get("error") {
                anyhow::bail!(
                    "native MCP request {method} failed (code {})",
                    error["code"]
                );
            }
            return message
                .get_mut("result")
                .map(Value::take)
                .context("native MCP result is missing");
        }
        anyhow::bail!("native MCP reply exceeded the notification limit");
    }
}

fn tool_data(mut reply: Value) -> anyhow::Result<Value> {
    if let Some(data) = reply.get_mut("structuredContent") {
        return Ok(data.take());
    }
    let text = reply["content"][0]["text"]
        .as_str()
        .context("native MCP tool returned no JSON data")?;
    serde_json::from_str(text).context("native MCP tool returned invalid JSON data")
}
