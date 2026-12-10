use std::{collections::{BTreeMap, VecDeque}, sync::Arc};

use axum::{body::{Body, Bytes}, extract::{Request, State}, http::{HeaderMap, StatusCode}, response::Response, routing::any, Router};
use serde_json::{json, Value};
use tokio::{net::TcpListener, sync::Mutex, task::JoinHandle};

use super::*;

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    uri: String,
    headers: HeaderMap,
    body: Value,
}

#[derive(Debug, Clone)]
struct MockReply {
    status: StatusCode,
    body: Value,
}

struct MockState {
    replies: Mutex<VecDeque<MockReply>>,
    requests: Mutex<Vec<RecordedRequest>>,
}

struct MockServer {
    url: String,
    state: Arc<MockState>,
    task: JoinHandle<()>,
}

impl MockServer {
    async fn start(replies: Vec<MockReply>) -> Self {
        let state = Arc::new(MockState { replies: Mutex::new(replies.into()), requests: Mutex::new(vec![]) });
        let app = Router::new().fallback(any(mock_handler)).with_state(state.clone());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });
        Self { url, state, task }
    }

    async fn requests(&self) -> Vec<RecordedRequest> { self.state.requests.lock().await.clone() }
}

impl Drop for MockServer {
    fn drop(&mut self) { self.task.abort(); }
}

async fn mock_handler(State(state): State<Arc<MockState>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024).await.unwrap_or(Bytes::new());
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    state.requests.lock().await.push(RecordedRequest {
        method: parts.method.to_string(), uri: parts.uri.to_string(), headers: parts.headers, body,
    });
    let reply = state.replies.lock().await.pop_front().unwrap_or(MockReply {
        status: StatusCode::INTERNAL_SERVER_ERROR, body: json!({"error":"no mock reply"}),
    });
    Response::builder()
        .status(reply.status)
        .header("content-type", "application/json")
        .header("retry-after", "0")
        .header("x-request-id", "mock-request-1")
        .body(Body::from(reply.body.to_string())).unwrap()
}

fn reply(status: StatusCode, body: Value) -> MockReply { MockReply { status, body } }

fn secret_file(contents: &str) -> (tempfile::TempDir, SecretRef) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("api-key");
    std::fs::write(&path, contents).unwrap();
    (directory, SecretRef::File(path))
}

fn registry(config: ProviderConfig) -> Arc<ProviderRegistry> {
    Arc::new(ProviderRegistry::new(ProvidersFile { providers: vec![config], routing: BTreeMap::new() }).unwrap())
}

fn tool() -> ToolDefinition {
    ToolDefinition {
        name: "apply_edit_ops".into(), description: "Apply timeline operations".into(),
        parameters: json!({"type":"object","properties":{"ops":{"type":"array"}},"required":["ops"]}),
    }
}

#[tokio::test]
async fn openai_responses_protocol_tools_schema_cache_and_usage() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "status":"completed",
        "output":[
            {"type":"message","content":[{"type":"output_text","text":"已生成计划"}]},
            {"type":"function_call","call_id":"call-1","name":"apply_edit_ops","arguments":"{\"ops\":[]}"}
        ],
        "usage":{"input_tokens":100,"output_tokens":20,"input_tokens_details":{"cached_tokens":64},"output_tokens_details":{"reasoning_tokens":7}}
    }))]).await;
    let (_directory, secret) = secret_file("openai-test-secret");
    let mut config = ProviderConfig::new("test", Protocol::OpenAiResponses, &server.url, "UNUSED");
    config.api_key = Some(secret);
    let registry = registry(config);
    let mut request = ModelRequest::prompt("model-x", "生成片头");
    request.instructions = Some("只输出剪辑操作".into());
    request.tools = vec![tool()];
    request.response_schema = Some(json!({"type":"object"}));
    request.cache_key = Some("project-1-revision-2".into());
    request.max_output_tokens = Some(500);
    let response = registry.session("test", RunBudget::single_call(500)).unwrap().generate(request).await.unwrap();
    assert_eq!(response.text, "已生成计划");
    assert_eq!(response.tool_calls[0].arguments, json!({"ops":[]}));
    assert_eq!(response.usage.cached_input_tokens, Some(64));
    assert_eq!(response.usage.reasoning_tokens, Some(7));
    assert_eq!(response.request_id.as_deref(), Some("mock-request-1"));
    let requests = server.requests().await;
    assert_eq!(requests[0].uri, "/responses");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].headers["authorization"], "Bearer openai-test-secret");
    assert_eq!(requests[0].body["instructions"], "只输出剪辑操作");
    assert_eq!(requests[0].body["max_output_tokens"], 500);
    assert_eq!(requests[0].body["text"]["format"]["type"], "json_schema");
    assert_eq!(requests[0].body["prompt_cache_key"], "project-1-revision-2");
    assert_eq!(requests[0].body["tools"][0]["name"], "apply_edit_ops");
}

#[tokio::test]
async fn openai_compatible_chat_supports_images_tools_and_token_usage() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "choices":[{"message":{"content":"ok","tool_calls":[{"id":"1","function":{"name":"apply_edit_ops","arguments":"{\"ops\":[1]}"}}]},"finish_reason":"tool_calls"}],
        "usage":{"prompt_tokens":40,"completion_tokens":10,"prompt_tokens_details":{"cached_tokens":8}}
    }))]).await;
    let (_directory, secret) = secret_file("compatible-secret");
    let mut config = ProviderConfig::new("test", Protocol::OpenAiCompatible, &server.url, "UNUSED");
    config.api_key = Some(secret);
    let registry = registry(config);
    let mut request = ModelRequest::prompt("model-x", "描述画面");
    request.messages[0].content.push(ContentBlock::ImageBase64(MediaData { media_type: "image/png".into(), data: "AAEC".into() }));
    request.tools = vec![tool()];
    request.max_output_tokens = Some(100);
    let response = registry.session("test", RunBudget::single_call(100)).unwrap().generate(request).await.unwrap();
    assert_eq!(response.tool_calls[0].arguments, json!({"ops":[1]}));
    assert_eq!(response.usage.total_tokens(), Some(50));
    let requests = server.requests().await;
    assert_eq!(requests[0].uri, "/chat/completions");
    assert_eq!(requests[0].body["max_tokens"], 100);
    assert_eq!(requests[0].body["messages"][0]["content"][1]["image_url"]["url"], "data:image/png;base64,AAEC");
    assert_eq!(requests[0].body["tools"][0]["type"], "function");
}

#[tokio::test]
async fn openai_compatible_allows_anonymous_local_endpoint() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "choices":[{"message":{"content":"local ok"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":7,"completion_tokens":4}
    }))]).await;
    let mut config = ProviderConfig::new("local", Protocol::OpenAiCompatible, &server.url, "UNUSED");
    config.api_key = None;
    let response = registry(config).session("local", RunBudget::single_call(32)).unwrap()
        .generate(ModelRequest::prompt("local-model", "test")).await.unwrap();
    assert_eq!(response.text, "local ok");
    assert!(server.requests().await[0].headers.get("authorization").is_none());
}

#[tokio::test]
async fn magpie_discovered_provider_identifies_cutbot_without_a_secret() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "choices":[{"message":{"content":"qoder ok"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":7,"completion_tokens":4}
    }))]).await;
    let mut config = ProviderConfig::new("magpie-qoder-cn-fast-0123456789ab", Protocol::OpenAiCompatible, &server.url, "");
    config.api_key = None;
    config.default_model = Some("qoder-cn/fast".into());
    let registry = registry(config);
    let mut request = ModelRequest::prompt("qoder-cn/fast", "test");
    request.cache_key = Some("project-session-1".into());
    let response = registry.session("magpie-qoder-cn-fast-0123456789ab", RunBudget::single_call(32)).unwrap()
        .generate(request).await.unwrap();
    assert_eq!(response.text, "qoder ok");
    let requests = server.requests().await;
    assert_eq!(requests[0].headers["authorization"], "Bearer magpie-cutbot");
    assert_eq!(requests[0].headers["x-magpie-session"], "project-session-1");
    assert!(requests[0].headers["user-agent"].to_str().unwrap().starts_with("CutBot/"));
}

#[tokio::test]
async fn magpie_image_provider_uses_the_images_endpoint_and_caller_label() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "data":[{"b64_json":"iVBORw0KGgo="}]
    }))]).await;
    let mut config = ProviderConfig::new("magpie-codex-image-test", Protocol::OpenAiCompatible, &server.url, "");
    config.api_key = None;
    config.default_model = None;
    config.image_generation_model = Some("codex/gpt-image-2".into());
    let registry = registry(config);
    let png = registry.generate_image("magpie-codex-image-test", "codex/gpt-image-2", "cover").await.unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let requests = server.requests().await;
    assert_eq!(requests[0].uri, "/images/generations");
    assert_eq!(requests[0].headers["authorization"], "Bearer magpie-cutbot");
    assert_eq!(requests[0].body["model"], "codex/gpt-image-2");
}

#[tokio::test]
async fn anthropic_native_headers_tools_and_cache_usage() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "content":[{"type":"text","text":"可以"},{"type":"tool_use","id":"tool-1","name":"apply_edit_ops","input":{"ops":[]}}],
        "stop_reason":"tool_use",
        "usage":{"input_tokens":90,"output_tokens":11,"cache_read_input_tokens":50}
    }))]).await;
    let (_directory, secret) = secret_file("anthropic-secret");
    let mut config = ProviderConfig::new("test", Protocol::AnthropicMessages, &server.url, "UNUSED");
    config.api_key = Some(secret);
    let registry = registry(config);
    let mut request = ModelRequest::prompt("claude-x", "制作片头");
    request.instructions = Some("剪辑导演".into());
    request.cache_key = Some("shared-system".into());
    request.tools = vec![tool()];
    let response = registry.session("test", RunBudget::single_call(200)).unwrap().generate(request).await.unwrap();
    assert_eq!(response.tool_calls[0].name, "apply_edit_ops");
    assert_eq!(response.usage.cached_input_tokens, Some(50));
    let requests = server.requests().await;
    assert_eq!(requests[0].uri, "/v1/messages");
    assert_eq!(requests[0].headers["x-api-key"], "anthropic-secret");
    assert_eq!(requests[0].headers["anthropic-version"], "2023-06-01");
    assert_eq!(requests[0].body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(requests[0].body["max_tokens"], 200);
    assert_eq!(requests[0].body["tools"][0]["input_schema"]["type"], "object");
}

#[tokio::test]
async fn gemini_native_function_call_schema_and_usage() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "candidates":[{"content":{"parts":[{"text":"收到"},{"functionCall":{"name":"apply_edit_ops","args":{"ops":[]}}}]},"finishReason":"STOP"}],
        "usageMetadata":{"promptTokenCount":30,"candidatesTokenCount":9,"cachedContentTokenCount":12,"thoughtsTokenCount":3}
    }))]).await;
    let (_directory, secret) = secret_file("gemini-secret");
    let mut config = ProviderConfig::new("test", Protocol::GeminiGenerateContent, &server.url, "UNUSED");
    config.api_key = Some(secret);
    let registry = registry(config);
    let mut request = ModelRequest::prompt("gemini-x", "分析镜头");
    request.tools = vec![tool()];
    request.response_schema = Some(json!({"type":"OBJECT"}));
    let response = registry.session("test", RunBudget::single_call(100)).unwrap().generate(request).await.unwrap();
    assert_eq!(response.tool_calls.len(), 1);
    assert_eq!(response.usage.reasoning_tokens, Some(3));
    let requests = server.requests().await;
    assert_eq!(requests[0].uri, "/models/gemini-x:generateContent");
    assert_eq!(requests[0].headers["x-goog-api-key"], "gemini-secret");
    assert_eq!(requests[0].body["generationConfig"]["responseSchema"]["type"], "OBJECT");
    assert!(requests[0].body["generationConfig"]["maxOutputTokens"].as_u64().is_some());
    assert_eq!(requests[0].body["tools"][0]["functionDeclarations"][0]["name"], "apply_edit_ops");
}

#[tokio::test]
async fn ollama_native_schema_and_tool_arguments() {
    let server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "message":{"role":"assistant","content":"本地完成","tool_calls":[{"function":{"name":"apply_edit_ops","arguments":{"ops":[]}}}]},
        "done_reason":"stop","prompt_eval_count":12,"eval_count":8
    }))]).await;
    let mut config = ProviderConfig::new("test", Protocol::Ollama, &server.url, "UNUSED");
    config.api_key = None;
    let registry = registry(config);
    let mut request = ModelRequest::prompt("local-model", "本地规划");
    request.tools = vec![tool()];
    request.response_schema = Some(json!({"type":"object"}));
    let response = registry.session("test", RunBudget::single_call(100)).unwrap().generate(request).await.unwrap();
    assert_eq!(response.text, "本地完成");
    assert_eq!(response.tool_calls[0].arguments, json!({"ops":[]}));
    let requests = server.requests().await;
    assert_eq!(requests[0].uri, "/api/chat");
    assert!(requests[0].headers.get("authorization").is_none());
    assert_eq!(requests[0].body["stream"], false);
    assert_eq!(requests[0].body["options"]["num_predict"], 100);
    assert_eq!(requests[0].body["format"]["type"], "object");
}

#[tokio::test]
async fn azure_and_vertex_use_their_own_resource_paths_and_auth() {
    let azure_server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "choices":[{"message":{"content":"azure"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}
    }))]).await;
    let (_directory, secret) = secret_file("azure-secret");
    let mut azure = ProviderConfig::new("azure", Protocol::AzureOpenAi, &azure_server.url, "UNUSED");
    azure.api_key = None;
    azure.access_token = Some(secret);
    azure.deployment = Some("editor-deployment".into());
    azure.api_version = Some("2024-10-21".into());
    registry(azure).session("azure", RunBudget::single_call(50)).unwrap()
        .generate(ModelRequest::prompt("ignored-deployment", "test")).await.unwrap();
    let requests = azure_server.requests().await;
    assert_eq!(requests[0].uri, "/openai/deployments/editor-deployment/chat/completions?api-version=2024-10-21");
    assert_eq!(requests[0].headers["api-key"], "azure-secret");

    let vertex_server = MockServer::start(vec![reply(StatusCode::OK, json!({
        "candidates":[{"content":{"parts":[{"text":"vertex"}]},"finishReason":"STOP"}],
        "usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":1}
    }))]).await;
    let (_directory, secret) = secret_file("vertex-token");
    let mut vertex = ProviderConfig::new("vertex", Protocol::VertexGemini, &vertex_server.url, "UNUSED");
    vertex.api_key = None;
    vertex.access_token = Some(secret);
    vertex.project = Some("project-a".into());
    vertex.location = Some("europe-west4".into());
    registry(vertex).session("vertex", RunBudget::single_call(50)).unwrap()
        .generate(ModelRequest::prompt("gemini-x", "test")).await.unwrap();
    let requests = vertex_server.requests().await;
    assert_eq!(requests[0].uri, "/v1/projects/project-a/locations/europe-west4/publishers/google/models/gemini-x:generateContent");
    assert_eq!(requests[0].headers["authorization"], "Bearer vertex-token");
}

#[tokio::test]
async fn retry_and_output_budget_are_bounded() {
    let server = MockServer::start(vec![
        reply(StatusCode::TOO_MANY_REQUESTS, json!({"error":"slow down"})),
        reply(StatusCode::OK, json!({"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}})),
    ]).await;
    let (_directory, secret) = secret_file("retry-secret");
    let mut config = ProviderConfig::new("test", Protocol::OpenAiCompatible, &server.url, "UNUSED");
    config.api_key = Some(secret);
    let registry = registry(config);
    let mut request = ModelRequest::prompt("model-x", "test");
    request.max_output_tokens = Some(500);
    let response = registry.session("test", RunBudget { max_provider_calls: 2, max_output_tokens: Some(32), max_total_tokens: None }).unwrap()
        .generate(request).await.unwrap();
    assert_eq!(response.text, "ok");
    let requests = server.requests().await;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].body["max_tokens"], 32);
}

#[tokio::test]
async fn fallback_is_opt_in_and_total_usage_is_checked() {
    let first = MockServer::start(vec![reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":"down"}))]).await;
    let second = MockServer::start(vec![reply(StatusCode::OK, json!({"choices":[{"message":{"content":"second"},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":3}}))]).await;
    let (_directory, secret1) = secret_file("first-secret");
    let (_directory2, secret2) = secret_file("second-secret");
    let mut one = ProviderConfig::new("one", Protocol::OpenAiCompatible, &first.url, "UNUSED");
    one.api_key = Some(secret1.clone());
    let mut two = ProviderConfig::new("two", Protocol::OpenAiCompatible, &second.url, "UNUSED");
    two.api_key = Some(secret2.clone());
    let registry = Arc::new(ProviderRegistry::new(ProvidersFile {
        providers: vec![one, two],
        routing: [("planner".into(), RouteConfig { providers: vec!["one".into(), "two".into()], allow_fallback: false })].into_iter().collect(),
    }).unwrap());
    let error = registry.router().generate("planner", ModelRequest::prompt("model", "test"), RunBudget::default()).await.unwrap_err();
    assert!(matches!(error, ProviderError::Server { .. }));
    assert_eq!(second.requests().await.len(), 0);

    let first = MockServer::start(vec![
        reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":"down"})),
        reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":"down"})),
        reply(StatusCode::INTERNAL_SERVER_ERROR, json!({"error":"down"})),
    ]).await;
    let mut one = ProviderConfig::new("one", Protocol::OpenAiCompatible, &first.url, "UNUSED");
    one.api_key = Some(secret1);
    let mut two = ProviderConfig::new("two", Protocol::OpenAiCompatible, &second.url, "UNUSED");
    two.api_key = Some(secret2);
    let registry = Arc::new(ProviderRegistry::new(ProvidersFile {
        providers: vec![one, two],
        routing: [("planner".into(), RouteConfig { providers: vec!["one".into(), "two".into()], allow_fallback: true })].into_iter().collect(),
    }).unwrap());
    let error = registry.router().generate("planner", ModelRequest::prompt("model", "test"), RunBudget {
        max_provider_calls: 4, max_output_tokens: None, max_total_tokens: Some(4),
    }).await.unwrap_err();
    assert!(matches!(error, ProviderError::Budget(_)), "unexpected error: {error:?}");
}

#[tokio::test]
async fn unsupported_capabilities_fail_before_network() {
    let server = MockServer::start(vec![]).await;
    let mut config = ProviderConfig::new("test", Protocol::OpenAiCompatible, &server.url, "UNUSED");
    config.api_key = None;
    config.capabilities.tool_calling = Some(false);
    let registry = registry(config);
    let mut request = ModelRequest::prompt("model", "test");
    request.tools = vec![tool()];
    let error = registry.session("test", RunBudget::single_call(10)).unwrap().generate(request).await.unwrap_err();
    assert!(matches!(error, ProviderError::Capability(_)));
    assert_eq!(server.requests().await.len(), 0);
}

#[tokio::test]
async fn provider_errors_redact_credentials() {
    let server = MockServer::start(vec![reply(StatusCode::UNAUTHORIZED, json!({"error":"bad key secret-never-log"}))]).await;
    let (_directory, secret) = secret_file("secret-never-log");
    let mut config = ProviderConfig::new("test", Protocol::OpenAiCompatible, &server.url, "UNUSED");
    config.api_key = Some(secret);
    let error = registry(config).session("test", RunBudget::single_call(10)).unwrap()
        .generate(ModelRequest::prompt("model", "test")).await.unwrap_err();
    assert!(!error.to_string().contains("secret-never-log"));
    assert!(error.to_string().contains("[redacted]"));
}
