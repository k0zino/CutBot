//! Minimal stdio MCP server for external agents such as Codex.
//!
//! This is the "external agent" path: Codex owns planning and model credentials;
//! CutBot owns project state, native engine execution, revision logging and
//! validation. It deliberately does not expose arbitrary shell commands or raw
//! project JSON writes.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use crate::{
    adapters::native_mcp::Transport,
    app::AppState,
    domain::{Actor, AudioKind, MarkerRequest, ProjectTarget, StateError},
    edit_ops,
    moments,
};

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
        "instructions": "CutBot 是剪辑控制面。先调用 get_project_context 获取工程 ID 与 revision；用同一个 project_id 检查原生状态。所有工程写入必须传 project_id 和 expected_revision；遇到冲突先重读，不要盲目重试。调用原生写入或回同步前，必须保存并关闭对应桌面工程。模型 Provider 密钥不通过此接口暴露。"
    }))
}

async fn call_tool(state: &Arc<AppState>, params: &Value) -> Result<Value, (i64, String)> {
    let name = params.get("name").and_then(Value::as_str)
        .ok_or((-32602, "tools/call requires name".into()))?;
    let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let arguments = arguments.as_object().ok_or((-32602, "arguments must be an object".into()))?.clone();
    let result = match dispatch(state, name, arguments).await {
        Ok(result) => result,
        Err(error) => {
            let message = error.to_string();
            let mut result = json!({"content": [{"type": "text", "text": message}], "isError": true});
            if let Some(state) = error.downcast_ref::<StateError>() {
                let mut details = json!({"code":state.code()});
                if let StateError::RevisionConflict { current, .. } = state { details["current_revision"] = (*current).into(); }
                result["structuredContent"] = details;
            }
            return Ok(result);
        }
    };
    Ok(json!({
        "content": [{"type": "text", "text": serde_json::to_string(&result).unwrap_or_else(|_| "{\"error\":\"unserializable result\"}".into())}],
        "structuredContent": result,
        "isError": false,
    }))
}

async fn dispatch(state: &Arc<AppState>, name: &str, mut arguments: Map<String, Value>) -> anyhow::Result<Value> {
    match name {
        "get_project_context" => {
            check_keys(&arguments, &["project_id"])?;
            state.context(project_id(&arguments)?).await
        }
        "list_audio_library" => {
            check_keys(&arguments, &["kind", "query", "limit"])?;
            let kind = arguments.get("kind").and_then(Value::as_str).unwrap_or("all");
            anyhow::ensure!(matches!(kind, "all" | "music" | "sfx"), "invalid arguments: kind must be all, music or sfx");
            let query = arguments.get("query").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let limit = integer(&arguments, "limit", 20, 1, 100)? as usize;
            let library = state.audio_library().await?;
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
        "inspect_filmcraft_timeline" | "inspect_effectcraft_project" => {
            check_keys(&arguments, &["project_id", "transport"])?;
            let project = project_id(&arguments)?;
            let transport: Transport = arguments.remove("transport").map(serde_json::from_value).transpose()?.unwrap_or_default();
            if name == "inspect_filmcraft_timeline" {
                state.inspect_filmcraft(project, transport).await
            } else {
                state.inspect_effectcraft(project, transport).await
            }
        }
        "add_timeline_marker" => {
            check_keys(&arguments, &["project_id", "expected_revision", "name", "comment", "ticks"])?;
            let target = write_target(&arguments)?;
            let name = required_string(&arguments, "name", 1, 200)?;
            let comment = optional_string(&arguments, "comment", 2_000)?.unwrap_or_default();
            let ticks = arguments.get("ticks").and_then(Value::as_i64)
                .ok_or_else(|| anyhow::anyhow!("invalid arguments: ticks must be an integer"))?;
            anyhow::ensure!(ticks >= 0, "invalid arguments: ticks must be nonnegative");
            let manifest = state.add_marker_as(target, Actor::Ai, MarkerRequest { name, comment, ticks }).await?;
            Ok(json!({"project_id": manifest.id, "revision": manifest.revision, "status": manifest.status}))
        }
        "search_moments" => {
            let target = write_target(&arguments)?;
            arguments.remove("project_id");
            let request = serde_json::from_value(Value::Object(arguments))?;
            let result = tokio::time::timeout(std::time::Duration::from_secs(15), moments::search(state, target.project_id, request))
                .await.map_err(|_| anyhow::anyhow!("moment search timed out"))??;
            Ok(serde_json::to_value(result)?)
        }
        "apply_edit_batch" => {
            let target = write_target(&arguments)?;
            arguments.remove("project_id");
            let request = serde_json::from_value(Value::Object(arguments))?;
            let receipt = edit_ops::apply(state, target.project_id, Actor::Ai, request).await?;
            Ok(serde_json::to_value(receipt)?)
        }
        "refresh_timeline_outputs" => {
            check_keys(&arguments, &["project_id", "expected_revision"])?;
            let manifest = state.refresh_timeline_outputs_as(write_target(&arguments)?, Actor::Ai).await?;
            Ok(json!({
                "project_id": manifest.id, "revision": manifest.revision,
                "preview": manifest.artifact("preview_image").map(|artifact| &artifact.path),
                "video": manifest.artifact("preview_video").map(|artifact| &artifact.path),
            }))
        }
        "sync_effectcraft" => {
            check_keys(&arguments, &["project_id", "expected_revision"])?;
            let manifest = state.sync_effectcraft_as(write_target(&arguments)?, Actor::Ai).await?;
            Ok(json!({
                "project_id": manifest.id, "revision": manifest.revision,
                "native": manifest.native, "video": manifest.artifact("preview_video").map(|artifact| &artifact.path),
            }))
        }
        "set_effectcraft_title" => {
            check_keys(&arguments, &["project_id", "expected_revision", "expected_title", "title"])?;
            let before = required_string(&arguments, "expected_title", 0, 8_000)?;
            let after = required_string(&arguments, "title", 1, 160)?;
            let manifest = state.set_effectcraft_title_as(write_target(&arguments)?, Actor::Ai, &before, &after).await?;
            Ok(json!({"project_id": manifest.id, "revision": manifest.revision, "before": before, "after": after}))
        }
        "search_cutecube_animations" => {
            check_keys(&arguments, &["query"])?;
            let query = required_string(&arguments, "query", 1, 120)?;
            state.cutecube_animations(&query).await
        }
        "list_model_providers" => {
            check_keys(&arguments, &[])?;
            Ok(serde_json::to_value(state.provider_statuses())?)
        }
        "get_operation_log" => {
            check_keys(&arguments, &["project_id", "limit"])?;
            let limit = integer(&arguments, "limit", 20, 1, 100)? as usize;
            let project = state.store.project_or_current(project_id(&arguments)?).await?
                .ok_or_else(|| anyhow::anyhow!("no current project"))?;
            let operations = state.store.committed_operations(&project).await?;
            let items = operations.into_iter().rev().take(limit).map(|operation| json!({
                "revision": operation.revision, "actor": operation.actor,
                "kind": operation.kind, "summary": operation.summary, "created_at": operation.created_at,
            })).collect::<Vec<_>>();
            Ok(json!({"project_id": project.id, "operations": items}))
        }
        _ => anyhow::bail!("unknown tool: {name}"),
    }
}

fn project_id(arguments: &Map<String, Value>) -> anyhow::Result<Option<Uuid>> {
    arguments.get("project_id").map(|value| {
        value.as_str().and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| anyhow::anyhow!("invalid arguments: project_id must be a UUID"))
    }).transpose()
}

fn write_target(arguments: &Map<String, Value>) -> anyhow::Result<ProjectTarget> {
    let project_id = project_id(arguments)?.ok_or_else(|| anyhow::anyhow!("invalid arguments: project_id is required"))?;
    let expected_revision = arguments.get("expected_revision").and_then(Value::as_u64).filter(|&revision| revision > 0)
        .ok_or_else(|| anyhow::anyhow!("invalid arguments: expected_revision must be a positive integer"))?;
    Ok(ProjectTarget { project_id, expected_revision })
}

fn check_keys(arguments: &Map<String, Value>, allowed: &[&str]) -> anyhow::Result<()> {
    for key in arguments.keys() {
        anyhow::ensure!(allowed.contains(&key.as_str()), "invalid arguments: unknown key {key}; expected: {}", allowed.join(", "));
    }
    Ok(())
}

fn integer(arguments: &Map<String, Value>, key: &str, default: i64, minimum: i64, maximum: i64) -> anyhow::Result<i64> {
    let value = arguments.get(key).map(|value| value.as_i64().ok_or_else(|| anyhow::anyhow!("invalid arguments: {key} must be an integer")))
        .transpose()?.unwrap_or(default);
    anyhow::ensure!((minimum..=maximum).contains(&value), "invalid arguments: {key} must be between {minimum} and {maximum}");
    Ok(value)
}

fn required_string(arguments: &Map<String, Value>, key: &str, minimum: usize, maximum: usize) -> anyhow::Result<String> {
    let value = arguments.get(key).and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("invalid arguments: {key} must be a string"))?;
    anyhow::ensure!((minimum..=maximum).contains(&value.len()), "invalid arguments: {key} must contain {minimum}–{maximum} bytes");
    Ok(value.to_owned())
}

fn optional_string(arguments: &Map<String, Value>, key: &str, maximum: usize) -> anyhow::Result<Option<String>> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.len() <= maximum => Ok(Some(value.clone())),
        _ => anyhow::bail!("invalid arguments: {key} must be a string of at most {maximum} bytes"),
    }
}

fn project_schema(mut properties: Value, write_required: Option<&[&str]>) -> Value {
    properties["project_id"] = json!({"type":"string","format":"uuid"});
    let mut schema = json!({"type":"object","additionalProperties":false,"properties":properties});
    if let Some(required) = write_required {
        schema["properties"]["expected_revision"] = json!({"type":"integer","minimum":1});
        schema["required"] = json!([&["project_id", "expected_revision"][..], required].concat());
    }
    schema
}

fn tools() -> Vec<Value> {
    let inspection = project_schema(json!({"transport":{"type":"string","enum":["cli","mcp"],"default":"cli"}}), None);
    vec![
        tool("get_project_context", "读取指定或当前 CutBot 工程、revision、最近操作、引擎状态和 Provider 摘要。只读，不调用模型。", project_schema(json!({}), None), true, false),
        tool("list_audio_library", "按类型和关键词检索本机配乐/音效库。只读。", json!({
            "type":"object","additionalProperties":false,
            "properties":{
                "kind":{"type":"string","enum":["all","music","sfx"],"default":"all"},
                "query":{"type":"string","maxLength":200},
                "limit":{"type":"integer","minimum":1,"maximum":100,"default":20}
            }
        }), true, false),
        tool("inspect_filmcraft_timeline", "通过 CLI 或引擎 stdio MCP 读取 .fcproj 的活动序列、轨道、片段、标记与帧率。只读。", inspection.clone(), true, false),
        tool("inspect_effectcraft_project", "通过 CLI 或引擎 stdio MCP 读取 .ecproj 的合成和图层，返回可编辑的原生片头文字。只读。", inspection, true, false),
        tool("search_moments", "按关键词和整数 ticks 检索指定 revision 的片段、审阅标记和所选字幕。返回原生指纹和限量证据。只读。", project_schema(json!({
            "query":{"type":"string","maxLength":300},
            "start_ticks":{"type":"integer","minimum":0},
            "end_ticks":{"type":"integer","minimum":1},
            "subtitle_id":{"type":"string","format":"uuid"},
            "limit":{"type":"integer","minimum":1,"maximum":moments::MAX_RESULTS},
        }), Some(&[])), true, false),
        tool("add_timeline_marker", "向指定工程 .fcproj 写入审阅标记。ticks 使用 254016000000 ticks/s；成功后 revision 增加。写入前先保存并关闭 FilmCraft 桌面工程。", project_schema(json!({
            "name":{"type":"string","minLength":1,"maxLength":200},
            "comment":{"type":"string","maxLength":2000},
            "ticks":{"type":"integer","minimum":0}
        }), Some(&["name", "ticks"])), false, false),
        tool("apply_edit_batch", "批量写入并回读指定 FilmCraft sequence 的审阅标记。先保存并关闭桌面工程。同一个幂等键、原始 revision 和相同参数可重试并取回原回执。", project_schema(json!({
            "schema_version":{"type":"integer","const":edit_ops::SCHEMA_VERSION},
            "sequence_id":{"type":"integer","minimum":1},
            "idempotency_key":{"type":"string","format":"uuid"},
            "expected_native_revision":{"type":"string","pattern":"^[0-9a-f]{64}$"},
            "transport":{"type":"string","enum":["cli","mcp"],"default":"cli"},
            "operations":{
                "type":"array","minItems":1,"maxItems":edit_ops::MAX_OPERATIONS,
                "items":{
                    "type":"object","additionalProperties":false,"required":["op","name","ticks"],
                    "properties":{
                        "op":{"type":"string","const":"add_review_marker"},
                        "name":{"type":"string","minLength":1,"maxLength":200},
                        "comment":{"type":"string","maxLength":2000},
                        "ticks":{"type":"integer","minimum":0}
                    }
                }
            }
        }), Some(&["schema_version", "sequence_id", "idempotency_key", "operations"])), false, false),
        tool("refresh_timeline_outputs", "从指定 .fcproj 重新生成、验收并替换 preview.png 与 final.mp4，旧媒体写入 history。", project_schema(json!({}), Some(&[])), false, false),
        tool("sync_effectcraft", "从已保存的 .ecproj 重渲透明动效并更新 FilmCraft 成片，旧媒体写入 history。调用前必须保存并关闭两个桌面工程，避免并发写同一文件。", project_schema(json!({}), Some(&[])), false, true),
        tool("set_effectcraft_title", "改写 CutBot Title 合成中唯一、无动画的 Title 文字层，读回原生文字并重新验收成片。先保存并关闭 FilmCraft 和 EffectCraft 中的此工程。expected_title 必须与原生文字一致。", project_schema(json!({
            "expected_title":{"type":"string","maxLength":8000},
            "title":{"type":"string","minLength":1,"maxLength":160}
        }), Some(&["expected_title", "title"])), false, true),
        tool("search_cutecube_animations", "通过本机 CuteCube MCP 搜索动画模板。只读。", json!({
            "type":"object","additionalProperties":false,"required":["query"],
            "properties":{"query":{"type":"string","minLength":1,"maxLength":120}}
        }), true, true),
        tool("list_model_providers", "列出本机模型 Provider 的配置状态和能力。不返回密钥，不发起模型请求。", json!({"type":"object","additionalProperties":false,"properties":{}}), true, false),
        tool("get_operation_log", "读取指定或当前工程最近的操作日志、revision 和人工/AI 操作来源。只读。", project_schema(json!({
            "limit":{"type":"integer","minimum":1,"maximum":100,"default":20}
        }), None), true, false),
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
            "idempotentHint": read_only || name == "apply_edit_batch",
            "openWorldHint": name == "search_cutecube_animations",
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn tool_catalog_has_unique_names_and_strict_schemas() {
        let tools = tools();
        let names = tools.iter().filter_map(|tool| tool["name"].as_str()).collect::<BTreeSet<_>>();
        assert_eq!(names.len(), tools.len());
        assert!(tools.iter().all(|tool| tool["inputSchema"]["type"] == "object"));
        assert!(tools.iter().all(|tool| tool["inputSchema"]["additionalProperties"] == false));
        assert!(names.contains("get_project_context"));
        for name in ["add_timeline_marker", "apply_edit_batch", "refresh_timeline_outputs", "sync_effectcraft"] {
            let schema = &tools.iter().find(|tool| tool["name"] == name).unwrap()["inputSchema"];
            let required = schema["required"].as_array().unwrap();
            assert!(required.contains(&json!("project_id")) && required.contains(&json!("expected_revision")));
        }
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
