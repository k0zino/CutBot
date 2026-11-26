//! Minimal stdio MCP server for external agents such as Codex.
//!
//! This is the "external agent" path: Codex owns planning and model credentials;
//! CutBot owns project state, native engine execution, revision logging and
//! validation. It deliberately does not expose arbitrary shell commands or raw
//! project JSON writes.

use std::{collections::BTreeSet, sync::Arc};

use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{app::AppState, domain::{Actor, AudioKind, MarkerRequest}};

const LATEST_PROTOCOL: &str = "2025-11-25";
const SUPPORTED_PROTOCOLS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

pub async fn serve(state: Arc<AppState>) -> anyhow::Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() { continue; }
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(error) => {
                write_message(&mut stdout, &json!({
                    "jsonrpc": "2.0", "id": Value::Null,
                    "error": {"code": -32700, "message": format!("Parse error: {error}")}
                })).await?;
                continue;
            }
        };
        let id = message.get("id").cloned();
        let method = match message.get("method").and_then(Value::as_str) {
            Some(method) => method,
            None => {
                if id.is_some() {
                    write_message(&mut stdout, &error_response(id, -32600, "Invalid Request")).await?;
                }
                continue;
            }
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let response = match method {
            "initialize" => Some(initialize(&params)),
            "notifications/initialized" | "notifications/cancelled" => None,
            "ping" => Some(Ok(json!({}))),
            "tools/list" => Some(Ok(json!({"tools": tools()}))),
            "tools/call" => Some(call_tool(&state, &params).await),
            "resources/list" => Some(Ok(json!({"resources": []}))),
            "prompts/list" => Some(Ok(json!({"prompts": []}))),
            _ => Some(Err((-32601, format!("Method not found: {method}")))),
        };
        if let (Some(id), Some(response)) = (id, response) {
            let message = match response {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err((code, message)) => error_response(Some(id), code, &message),
            };
            write_message(&mut stdout, &message).await?;
        }
    }
    Ok(())
}

async fn write_message(stdout: &mut tokio::io::Stdout, message: &Value) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    stdout.write_all(&bytes).await?;
    stdout.flush().await?;
    Ok(())
}

fn error_response(id: Option<Value>, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id.unwrap_or(Value::Null),"error":{"code":code,"message":message}})
}

fn initialize(params: &Value) -> Result<Value, (i64, String)> {
    let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(LATEST_PROTOCOL);
    let protocol = if SUPPORTED_PROTOCOLS.contains(&requested) { requested } else { LATEST_PROTOCOL };
    Ok(json!({
        "protocolVersion": protocol,
        "capabilities": {"tools": {"listChanged": false}},
        "serverInfo": {"name": "cutbot", "version": env!("CARGO_PKG_VERSION")},
        "instructions": "CutBot 是剪辑控制面。先调用 get_project_context 读取当前工程与 revision；用 inspect_filmcraft_timeline / inspect_effectcraft_project 检查原生状态；写入前确认项目 revision。add_timeline_marker 和 refresh_timeline_outputs 会调用原生引擎；sync_effectcraft 会重渲透明动效，调用前必须保存并关闭对应桌面工程。模型 Provider 密钥不通过此接口暴露。"
    }))
}

async fn call_tool(state: &Arc<AppState>, params: &Value) -> Result<Value, (i64, String)> {
    let name = params.get("name").and_then(Value::as_str)
        .ok_or((-32602, "tools/call requires name".into()))?;
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let arguments = arguments.as_object().ok_or((-32602, "arguments must be an object".into()))?.clone();
    let result = match dispatch(state, name, arguments).await {
        Ok(result) => result,
        Err(message) => return Ok(json!({
            "content": [{"type": "text", "text": message}],
            "isError": true,
        })),
    };
    Ok(json!({
        "content": [{"type": "text", "text": serde_json::to_string(&result).unwrap_or_else(|_| "{\"error\":\"unserializable result\"}".into())}],
        "structuredContent": result,
        "isError": false,
    }))
}

async fn dispatch(state: &Arc<AppState>, name: &str, arguments: Map<String, Value>) -> Result<Value, String> {
    match name {
        "get_project_context" => {
            check_keys(&arguments, &[])?;
            state.context().await.map_err(stringify)
        }
        "list_audio_library" => {
            check_keys(&arguments, &["kind", "query", "limit"])?;
            let kind = arguments.get("kind").and_then(Value::as_str).unwrap_or("all");
            if !matches!(kind, "all" | "music" | "sfx") {
                return Err("invalid arguments: kind must be all, music or sfx".into());
            }
            let query = arguments.get("query").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let limit = integer(&arguments, "limit", 20, 1, 100)? as usize;
            let library = state.audio_library().await.map_err(stringify)?;
            let items = library.into_iter()
                .filter(|item| kind == "all" || (kind == "music" && item.kind == AudioKind::Music) || (kind == "sfx" && item.kind == AudioKind::Sfx))
                .filter(|item| query.is_empty() || format!("{} {}", item.name, item.tags.join(" ")).to_lowercase().contains(&query))
                .take(limit)
                .map(|item| json!({
                    "id": item.id, "kind": item.kind, "name": item.name, "tags": item.tags,
                    "built_in": item.built_in, "path": item.path,
                })).collect::<Vec<_>>();
            Ok(json!({"items": items}))
        }
        "inspect_filmcraft_timeline" => {
            check_keys(&arguments, &[])?;
            state.inspect_filmcraft().await.map_err(stringify)
        }
        "inspect_effectcraft_project" => {
            check_keys(&arguments, &[])?;
            state.inspect_effectcraft().await.map_err(stringify)
        }
        "add_timeline_marker" => {
            check_keys(&arguments, &["name", "comment", "ticks"])?;
            let name = required_string(&arguments, "name", 1, 200)?;
            let comment = optional_string(&arguments, "comment", 2_000)?.unwrap_or_default();
            let ticks = arguments.get("ticks").and_then(Value::as_i64)
                .ok_or("invalid arguments: ticks must be an integer")?;
            if !(0..=254_016_000_000_000_000).contains(&ticks) {
                return Err("invalid arguments: ticks is outside the representable range".into());
            }
            let manifest = state.add_marker_as(Actor::Ai, MarkerRequest { name, comment, ticks }).await.map_err(stringify)?;
            Ok(json!({"project_id": manifest.id, "revision": manifest.revision, "status": manifest.status}))
        }
        "refresh_timeline_outputs" => {
            check_keys(&arguments, &[])?;
            let manifest = state.refresh_timeline_outputs_as(Actor::Ai).await.map_err(stringify)?;
            Ok(json!({
                "project_id": manifest.id, "revision": manifest.revision,
                "preview": manifest.artifact("preview_image").map(|artifact| &artifact.path),
                "video": manifest.artifact("preview_video").map(|artifact| &artifact.path),
            }))
        }
        "sync_effectcraft" => {
            check_keys(&arguments, &[])?;
            let manifest = state.sync_effectcraft_as(Actor::Ai).await.map_err(stringify)?;
            Ok(json!({
                "project_id": manifest.id, "revision": manifest.revision,
                "native": manifest.native, "video": manifest.artifact("preview_video").map(|artifact| &artifact.path),
            }))
        }
        "search_cutecube_animations" => {
            check_keys(&arguments, &["query"])?;
            let query = required_string(&arguments, "query", 1, 120)?;
            state.cutecube_animations(&query).await.map_err(stringify)
        }
        "list_model_providers" => {
            check_keys(&arguments, &[])?;
            Ok(serde_json::to_value(state.provider_statuses()).map_err(|error| error.to_string())?)
        }
        "get_operation_log" => {
            check_keys(&arguments, &["limit"])?;
            let limit = integer(&arguments, "limit", 20, 1, 100)? as usize;
            let project = state.store.current_project().await.map_err(stringify)?
                .ok_or("no current project")?;
            let operations = state.store.operations(project.id).await.map_err(stringify)?;
            let items = operations.into_iter().rev().take(limit).map(|operation| json!({
                "revision": operation.revision, "actor": operation.actor,
                "kind": operation.kind, "summary": operation.summary, "created_at": operation.created_at,
            })).collect::<Vec<_>>();
            Ok(json!({"project_id": project.id, "operations": items}))
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn check_keys(arguments: &Map<String, Value>, allowed: &[&str]) -> Result<(), String> {
    let allowed = allowed.iter().copied().collect::<BTreeSet<_>>();
    for key in arguments.keys() {
        if !allowed.contains(key.as_str()) {
            return Err(format!("invalid arguments: unknown key {key}; expected: {}", allowed.iter().copied().collect::<Vec<_>>().join(", ")));
        }
    }
    Ok(())
}

fn integer(arguments: &Map<String, Value>, key: &str, default: i64, minimum: i64, maximum: i64) -> Result<i64, String> {
    let value = arguments.get(key).map(|value| value.as_i64().ok_or_else(|| format!("invalid arguments: {key} must be an integer")))
        .transpose()?.unwrap_or(default);
    if value < minimum || value > maximum {
        return Err(format!("invalid arguments: {key} must be between {minimum} and {maximum}"));
    }
    Ok(value)
}

fn required_string(arguments: &Map<String, Value>, key: &str, minimum: usize, maximum: usize) -> Result<String, String> {
    let value = arguments.get(key).and_then(Value::as_str)
        .ok_or_else(|| format!("invalid arguments: {key} must be a string"))?;
    if value.len() < minimum || value.len() > maximum {
        return Err(format!("invalid arguments: {key} must contain {minimum}–{maximum} bytes"));
    }
    Ok(value.to_owned())
}

fn optional_string(arguments: &Map<String, Value>, key: &str, maximum: usize) -> Result<Option<String>, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.len() <= maximum => Ok(Some(value.clone())),
        _ => Err(format!("invalid arguments: {key} must be a string of at most {maximum} bytes")),
    }
}

fn stringify(error: anyhow::Error) -> String { error.to_string() }

fn tools() -> Vec<Value> {
    vec![
        tool("get_project_context", "读取当前 CutBot 工程、revision、最近操作、引擎状态和 Provider 摘要。只读，不调用模型。", json!({"type":"object","additionalProperties":false,"properties":{}}), true, false),
        tool("list_audio_library", "按类型和关键词检索本机配乐/音效库。只读。", json!({
            "type":"object","additionalProperties":false,
            "properties":{
                "kind":{"type":"string","enum":["all","music","sfx"],"default":"all"},
                "query":{"type":"string","maxLength":200},
                "limit":{"type":"integer","minimum":1,"maximum":100,"default":20}
            }
        }), true, false),
        tool("inspect_filmcraft_timeline", "调用 FilmCraft CLI 读取当前 .fcproj 的活动 sequence，返回真实轨道、clips、标记与帧率。只读。", json!({"type":"object","additionalProperties":false,"properties":{}}), true, false),
        tool("inspect_effectcraft_project", "调用 EffectCraft CLI 读取当前 .ecproj 的合成、图层和引擎信息。只读。", json!({"type":"object","additionalProperties":false,"properties":{}}), true, false),
        tool("add_timeline_marker", "向当前 .fcproj 写入审阅标记。ticks 使用 254016000000 ticks/s；成功后 revision 增加。", json!({
            "type":"object","additionalProperties":false,"required":["name","ticks"],
            "properties":{
                "name":{"type":"string","minLength":1,"maxLength":200},
                "comment":{"type":"string","maxLength":2000},
                "ticks":{"type":"integer","minimum":0}
            }
        }), false, false),
        tool("refresh_timeline_outputs", "从当前 .fcproj 重新生成 preview.png 与 final.mp4。会调用 FilmCraft 渲染，revision 增加。", json!({"type":"object","additionalProperties":false,"properties":{}}), false, false),
        tool("sync_effectcraft", "从已保存的 .ecproj 重渲透明动效并更新 FilmCraft 成片，旧媒体写入 history。调用前必须保存并关闭两个桌面工程，避免并发写同一文件。", json!({"type":"object","additionalProperties":false,"properties":{}}), false, true),
        tool("search_cutecube_animations", "通过本机 CuteCube MCP 搜索动画模板。只读。", json!({
            "type":"object","additionalProperties":false,"required":["query"],
            "properties":{"query":{"type":"string","minLength":1,"maxLength":120}}
        }), true, true),
        tool("list_model_providers", "列出本机模型 Provider 的配置状态和能力。不返回密钥，不发起模型请求。", json!({"type":"object","additionalProperties":false,"properties":{}}), true, false),
        tool("get_operation_log", "读取最近的操作日志，用于确认 revision 和人工/AI 操作来源。只读。", json!({
            "type":"object","additionalProperties":false,
            "properties":{"limit":{"type":"integer","minimum":1,"maximum":100,"default":20}}
        }), true, false),
    ]
}

fn tool(name: &str, description: &str, input_schema: Value, read_only: bool, destructive: bool) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": read_only,
            "openWorldHint": name == "search_cutecube_animations",
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_catalog_has_unique_names_and_strict_schemas() {
        let tools = tools();
        let names = tools.iter().filter_map(|tool| tool["name"].as_str()).collect::<BTreeSet<_>>();
        assert_eq!(names.len(), tools.len());
        assert!(tools.iter().all(|tool| tool["inputSchema"]["type"] == "object"));
        assert!(tools.iter().all(|tool| tool["inputSchema"]["additionalProperties"] == false));
        assert!(names.contains("get_project_context"));
        assert!(names.contains("sync_effectcraft"));
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let mut arguments = Map::new();
        arguments.insert("typo".into(), json!(1));
        assert!(check_keys(&arguments, &["name"]).is_err());
    }

    #[test]
    fn initialize_negotiates_a_supported_version() {
        let result = initialize(&json!({"protocolVersion":"2025-06-18"})).unwrap();
        assert_eq!(result["protocolVersion"], "2025-06-18");
        let result = initialize(&json!({"protocolVersion":"1999-01-01"})).unwrap();
        assert_eq!(result["protocolVersion"], LATEST_PROTOCOL);
    }
}
