# 模型 Provider 子系统

## 已实现范围

Provider 层是独立的 Rust 公共模块（`cutbot_harness::providers`），提供：

- 统一的文本、图片、工具调用、JSON Schema、reasoning 和用量模型；
- OpenAI Responses、OpenAI Chat Completions、Anthropic Messages、Gemini generateContent、Ollama chat 的实际 HTTP 协议映射；
- OpenCode Go 的 DeepSeek Flash 用于工程对话和自主选段，另有 System One 视觉 Decision 接口用于候选快选。
- Azure OpenAI 与 Vertex Gemini 的独立资源路径和鉴权；
- AWS Bedrock Converse 可选原生 SDK 适配器；
- Provider Registry、能力覆盖、按任务路由和显式 fallback；
- 每 Provider 并发限制、超时、有限重试、输出与总 token 预算；
- 环境变量/文件密钥引用、错误脱敏、禁止 URL 内嵌凭据；
- HTTP API、CLI 和 Web 控制台入口；
- 本地 Mock 合约测试，不需要真实付费账户。

已用真实 OpenCode Go 账户和 `deepseek-v4.1-flash`、`gemini-decision-1` 完成合成样片的粗剪联调。另用 Flash 从四段预先整理的空间站实拍视频中选段，剪出 30 秒短片。 [验收记录](VERIFICATION.md#ai-粗剪联调)

## 两种驾驶方式

CutBot 的模型接入分为两条路径，共用同一套工程状态与原生执行：

- **直接 API**：CutBot 读取 `providers.toml`，通过 `ProviderRegistry` / `ProviderRouter` 调用模型，入口是 `/api/model/generate` 或 `cutbot-harness model`；
- **外部 Agent**：Codex、Claude Code 等通过 `cutbot-harness mcp`（stdio MCP）调用 CutBot 的语义工具，模型凭据由外部 Agent 自己管理。详见 [外部 Agent 接入](MCP.md)。

外部 Agent 模式不要求 CutBot 配置任何 Provider；直接 API 模式也不要求安装 Codex。

## 内置 Provider Catalog

没有 `providers.toml` 时使用内置目录。OpenCode Go 有两个独立条目，工程对话只列出能生成文字的模型。

| 协议 | Provider ID |
|---|---|
| `openai-responses` | `openai` |
| `anthropic-messages` | `anthropic` |
| `gemini-generate-content` | `gemini` |
| `azure-openai` | `azure-openai`（需填资源与 deployment） |
| `vertex-gemini` | `vertex-gemini`（需填 project、location 与 OAuth token） |
| `opencode-go-decision` | `opencode-go` |
| `openai-compatible` | `opencode-go-chat` |
| `bedrock-converse` | `aws-bedrock`（需 Cargo feature） |
| `ollama` | `ollama` |
| `openai-compatible` | `mistral`、`cohere`、`xai`、`deepseek`、`moonshot`、`zhipu`、`qwen`、`doubao`、`minimax`、`hunyuan`、`qianfan`、`stepfun`、`baichuan`、`yi`、`modelscope`、`openrouter`、`groq`、`together`、`fireworks`、`siliconflow`、`cerebras`、`sambanova`、`deepinfra`、`perplexity`、`github-models`、`nvidia-nim` |
| OpenAI-compatible 本地/私有端点 | `lm-studio`、`vllm`、`llama-cpp`、`localai` |

其他厂商或企业网关可在 `providers.toml` 中增加 `openai-compatible` 配置，无需修改 Rust 核心。百度千帆、腾讯混元等使用其 OpenAI 兼容端点；如果启用非兼容原生 API，应新增协议适配器，而不是修改请求字段碰运气。

## 配置

```bash
cp providers.example.toml providers.toml
# 编辑 providers.toml；该文件已被 .gitignore 排除
```

示例：

```toml
[[providers]]
id = "openai"
protocol = "openai-responses"
enabled = true
base_url = "https://api.openai.com/v1"
api_key = { env = "OPENAI_API_KEY" }
# default_model = "your-model-id"
max_concurrency = 2
timeout_seconds = 120

[[providers]]
id = "company-gateway"
protocol = "openai-compatible"
enabled = true
base_url = "https://llm-gateway.example.com/v1"
api_key = { file = "/absolute/path/to/credential" }

[routing.planner]
providers = ["openai", "company-gateway"]
allow_fallback = false
```

支持 `api_key = { env = "NAME" }` / `{ file = "PATH" }`，OAuth 使用 `access_token` 的同两种引用。不会把密钥内容存入配置对象、状态 API、工程或操作日志。

`providers.toml` 存在时会替换内置目录，便于企业只暴露允许的 Provider。也可用 `CUTBOT_PROVIDERS_CONFIG=/path/config.toml` 指定其他文件。

## 桌面设置

在「偏好设置 → 模型服务」添加服务，填写接口地址和密钥，再列出可用的模型 ID。只有标为「可看图」的模型会出现在粗剪列表。这是用户对模型能力的声明。设置页不会自动检测、调用或切换到其他服务。

桌面版可以增删服务和管理模型，不必重启。设置保存在数据目录的 `model-services.json`。在界面输入的密钥单独存放在系统用户配置目录的 `CutBot/credentials`，使用文件引用，Unix 权限为 0600，未加密。删除服务会移除这份密钥。移除从环境或配置文件导入的服务只会停用它，不会删除用户原有的凭据。已运行的其他客户端需要重启以读取新设置。浏览器版不开放服务写入接口。

## 通过配置文件接入 OpenCode Go

内置目录从启动进程的 `OPENCODE_GO_API_KEY` 环境变量读取 SecretRef。已有自定义配置时，可以增加对应条目，也可以使用一个位于工作区之外的私有密钥文件。

```toml
[[providers]]
id = "opencode-go-chat"
protocol = "openai-compatible"
base_url = "https://opencode.ai/inference/go/openai/v1"
default_model = "deepseek-v4.1-flash"
api_key = { env = "OPENCODE_GO_API_KEY" }
capabilities = { vision = true, tool_calling = false, structured_output = false }
```

重启后，在「AI 助手」和「AI 粗剪」里选择 `deepseek-v4.1-flash`。其他模型请在设置中单独声明能力。CutBot 使用自己的客户端名称，按工程对话或粗剪任务发送固定会话 ID。Go 主要面向编程助手，服务可用性以账户权限和平台规则为准。 [OpenCode Go 客户端要求](https://opencode.ai/docs/console/go/#where-can-i-use-it)

## 兼容已有 Decision 调用

```toml
[[providers]]
id = "opencode-go"
protocol = "opencode-go-decision"
default_model = "gemini-decision-1"
api_key = { env = "OPENCODE_GO_API_KEY" }
```

Decision 已从工作台的模型列表移除。原粗剪 API 仍可显式指定 `provider=opencode-go`。这条路径由模型从候选中选择方案。该适配器接受 `gemini-decision-1` 和 `gpt-6-luna-decision`，真实账户验收使用前者。 [OpenCode Go Decision 接口](https://opencode.ai/docs/console/go/#decision-models)

检查方案预览，点击「确认并导出」后，FilmCraft 创建时间线，CutBot 回读片段与音轨并检查 H.264/AAC MP4。确认记录包含来源、基线 revision、技能版本及原文、所选帧范围和原生验收结果。

## 在工作台自主选段

在「AI 粗剪」选择一个支持图片输入的模型。模型先看用户要求、已选技能和带帧号的截图，然后自己选择素材、剪切点与顺序。需要更多画面时，它可请求复看一次，最多四张。剪辑清单由 CutBot 校验，用户确认后才交给 FilmCraft 执行。一次「生成剪辑方案」最多发起两次模型请求。

有些模型会把思考过程算在输出额度里。对配置中声明支持推理的模型，每次请求的输出上限随素材数量增加，从一段的 1,024 token 到四段的 4,096 token，实际费用取决于服务商和用量。如果服务商报告输出被截断，CutBot 会停止，不会修改时间线或自动重试。

勾选「用本机 Whisper 转写对白」时，CutBot 会把带帧号的听写文字放进请求。临时转写音频和原始视频留在本机。该选项默认关闭，需要配置 `CUTBOT_WHISPER_CLI` 和 `CUTBOT_WHISPER_MODEL`。本机转写使用与字幕页相同的处理和并发限制。 [Whisper 设置](SUBTITLES.md)

## 交给外部 Agent

桌面从「协作与记录 → 交给 Codex」准备任务，把说明交给已连接的 [MCP 客户端](MCP.md)。独立 HTTP 服务也支持以下操作。

- 读取 `GET /api/rough-cuts/{id}`，拿到估计镜头范围 `sources[].shots` 和已保存截图的位置 `sample_frames`。旧任务或检测失败的素材可能省略 `shots`。
- 用 `GET /api/rough-cuts/{id}/samples/{source}/{frame}` 打开预选截图。用 `GET /api/rough-cuts/{id}/frames/{source}/{frame}` 复看素材内任意一帧。本机取帧不发起模型调用。
- 用 `POST /api/rough-cuts/{id}/proposal` 提交正文，例如 `{"expected_revision":3,"clips":[{"source":1,"in_frame":15,"out_frame":60}]}`。`expected_revision` 必须使用任务返回的版本号。素材号从 1 开始，帧号按 30 fps 从 0 开始，结束帧为开区间。回到工作台「刷新方案」并确认导出。

## 能力协商

统一能力：

```text
tool_calling / structured_output / vision / audio_input
native_streaming / prompt_caching / reasoning / usage_reporting
```

OpenAI-compatible 网关与模型能力不完全一致，可在对应 Provider 下覆盖：

```toml
[providers.capabilities]
tool_calling = true
structured_output = false
vision = true
native_streaming = false
```

如果请求使用了未声明能力，调用会在本地被拒绝，不会静默降级或伪装成功。没有原生工具调用的模型，后续 Planner 可以显式采用 JSON-only 模式并解析 `ModelResponse::structured_payload()`。

当前边界：

- 本版实现非流式 `generate`，`native_streaming=false`；
- `audio_input` 暂未开放；
- Anthropic 的结构化任务使用工具调用或外层 JSON-only Planner，不假设统一的 `response_schema`；
- Bedrock 初版是文本 Converse，工具、视觉、reasoning 和额外字段尚未开放；
- Vertex 通过 `GOOGLE_OAUTH_ACCESS_TOKEN` 或对应 secret 文件传入短期 token，token 刷新/ADC 委托部署环境；
- Provider 返回的模型能力与账户权限仍可能不同，以实际上游错误为准。

## 路由与预算

指定 Provider：

```text
ProviderRegistry::session(provider, budget)
```

按任务路由：

```text
ProviderRegistry::router().generate("planner", request, budget)
```

`allow_fallback=false` 时绝不切换到其他 Provider。即使开启，也只对网络、限流和服务端错误切换；鉴权、参数、能力和预算错误不会跨服务重试。

`RunBudget`：

```json
{
  "max_provider_calls": 3,
  "max_output_tokens": 16384,
  "max_total_tokens": 100000
}
```

重试计入 `max_provider_calls`。输出限制会收紧到请求和预算中的较小值；总 token 超限后返回预算错误，同时保留已产生的真实上游用量。

## CLI

```bash
# 仅查看本地配置，不调用模型
cargo run -- providers
cargo run -- provider-check openai

# 显式调用一次模型，可能产生费用
cargo run -- model openai YOUR_MODEL_ID '只返回一句：Provider 已接通'

# Bedrock 需要启用 feature
cargo run --features provider-bedrock -- providers
cargo run --features provider-bedrock -- model aws-bedrock YOUR_MODEL_OR_INFERENCE_PROFILE '你好'
```

`provider-check` 的 `configured` 只表示配置和密钥引用存在，不表示网络、账户或模型已验证。`verification=configuration_only` 状态不会发起付费请求。

## HTTP API

### 查询 Provider

```http
GET /api/providers
```

返回 ID、协议、配置状态、能力、默认模型和适配器可用性，不返回密钥。

### 指定 Provider 调用

```http
POST /api/model/generate
Content-Type: application/json

{
  "provider": "openai",
  "model": "YOUR_MODEL_ID",
  "instructions": "你是剪辑规划器",
  "messages": [
    {"role": "user", "content": [{"type": "text", "text": "生成六秒片头计划"}]}
  ],
  "max_output_tokens": 1024,
  "budget": {"max_provider_calls": 1, "max_output_tokens": 1024}
}
```

### 按任务路由

将 `"provider":"openai"` 替换为：

```json
{"task":"planner"}
```

### 图片

```json
{"type":"image_url","url":"https://example.com/frame.png"}
```

或：

```json
{
  "type":"image_base64",
  "media_type":"image/png",
  "data":"BASE64_WITHOUT_DATA_URL_PREFIX"
}
```

### 工具

```json
"tools": [{
  "name":"apply_edit_ops",
  "description":"Apply timeline operations",
  "parameters":{"type":"object","properties":{"ops":{"type":"array"}},"required":["ops"]}
}]
```

响应统一包含 `text`、`tool_calls`、`usage`、`finish_reason` 和 `request_id`。原始上游响应不会默认写入工程或日志。

## 测试

```bash
cargo test
cargo check --features provider-bedrock
cargo test --features provider-bedrock
```

Mock 合约覆盖 OpenAI Responses、OpenAI-compatible、Anthropic、Gemini、Ollama、Azure、Vertex，以及鉴权脱敏、重试、输出预算、显式 fallback 和总 token 限制。真实账户 smoke test 必须由用户显式执行，CI 不保存密钥。
