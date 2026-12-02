# CutBot 项目架构与原理

> 一句话：**CutBot 是 AI 与人工剪辑的控制面，不是第四个剪辑器。**
>
> 它管理 Brief、风格、素材、工程版本和模型接入，把真正的剪辑与动效交给 FilmCraft、EffectCraft 和 CuteCube。

---

## 1. 为什么需要 Harness

直接让 Codex 或 GPT 剪视频，常见流程是：

```text
读素材 → 写脚本 → 调 FFmpeg → 看日志 → 改脚本 → 重新渲染
```

问题不在于模型不会写脚本，而在于：

- 视频分析结果、时间线状态和渲染日志每轮都要重新进入上下文；
- 模型同时负责创意、时间码、命令参数、错误处理和质检；
- 一次小修改可能触发整段重新分析或重新渲染；
- 模型输出的是“代码”，不是可校验、可撤销、可继续编辑的剪辑操作；
- 人改过的原生工程和模型改过的工程容易互相覆盖。

CutBot 把这些职责拆开：

```text
模型：理解需求、选段、决定创意
Harness：上下文、状态、校验、执行、预览、QA、版本
原生引擎：时间线、合成、动效、编码
```

因此模型不需要生成 FFmpeg 脚本，也不需要读取完整工程 JSON。它只产生结构化意图，Harness 负责把意图变成真实、可验证的原生编辑。

---

## 2. 设计原则

### 2.1 控制面，而不是重写引擎

CutBot 不复制 FilmCraft 的轨道模型，也不复制 EffectCraft 的图层系统。它保存原生工程引用，通过 CLI、MCP 或 control channel 操作引擎。

```text
CutBot 负责“做什么、何时做、是否成功”
原生引擎负责“画面如何合成、时间线如何求值”
```

### 2.2 原生工程是权威状态

| 状态 | 权威来源 |
|---|---|
| 时间线、轨道、clips、标记 | FilmCraft `.fcproj` |
| 合成、图层、关键帧、效果 | EffectCraft `.ecproj` |
| 动效模板与参数 | CuteCube 模板目录 |
| Brief、风格、素材库、revision | CutBot `project.json` |
| 人工 / AI / 系统操作 | CutBot `operations.jsonl` |

CutBot 不直接手改 `.fcproj` / `.ecproj` 内部 JSON。JSON 只用于检查和审计，写入走引擎命令。

### 2.3 精确时间

所有剪辑时间使用与 FilmCraft、EffectCraft 一致的整数时间基：

```text
254_016_000_000 ticks / second
```

帧率使用有理数：

```json
{"num": 30000, "den": 1001}
```

编辑计算不使用浮点秒。浮点只允许出现在 UI 输入或视觉属性边界。这样可以避免 23.976、29.97 等帧率下的累计漂移。

### 2.4 单一权威写入者

同一个原生工程不能同时被 CLI 和桌面会话写入。当前 Demo 明确采用**交替编辑**：

```text
CutBot / CLI 写入 → 关闭桌面编辑器 → 人工打开编辑 → 保存关闭 → CutBot 同步
```

实时共编需要桌面 control channel / MCP bridge，让唯一活动会话接收操作。这是下一阶段，不是当前已实现能力。

### 2.5 模型生成与剪辑执行分离

模型返回文本或工具调用，**不等于剪辑已经生效**。

真正的闭环必须是：

```text
模型计划
  → Schema / revision 校验
  → 原生引擎执行
  → 读取原生状态验证
  → 预览 / QA
  → 记录 operation 和新 revision
```

### 2.6 能力必须显式声明

不同 Provider、不同模型的能力并不相同。CutBot 不假设“支持某家 API”就等于“支持它的所有模型、视觉、工具调用和结构化输出”。

Provider 层维护：

```text
tool_calling
structured_output
vision
audio_input
native_streaming
prompt_caching
reasoning
usage_reporting
```

请求使用未声明能力时，本地直接拒绝，不会静默降级或伪装成功。

### 2.7 密钥只做引用

模型密钥、CuteCube token 不写入代码、工程、日志、截图或 API 响应。

```toml
api_key = { env = "OPENAI_API_KEY" }
# 或
api_key = { file = "/absolute/path/to/credential" }
```

错误信息会脱敏；Provider 状态接口只报告“是否配置”，不返回密钥内容。

---

## 3. 总体架构

```text
┌─────────────────────────────────────────────────────────────┐
│  入口层                                                     │
│  Web 控制台   HTTP API   CLI   stdio MCP（Codex/Claude）    │
└──────────────────────────┬──────────────────────────────────┘
                           │
┌──────────────────────────▼──────────────────────────────────┐
│  Rust Harness 核心                                          │
│                                                             │
│  AppState                                                   │
│  ├─ Project Store：project.json / operations.jsonl          │
│  ├─ Style Presets：风格模板                                 │
│  ├─ Audio Library：配乐 / 音效                              │
│  ├─ 数据目录写锁（Web / CLI / MCP）                          │
│  └─ Provider Registry / Router                              │
└───────────────┬──────────────────────────────┬──────────────┘
                │                              │
┌───────────────▼──────────────┐  ┌────────────▼──────────────┐
│  剪辑与动效适配器            │  │  模型 Provider 层          │
│                              │  │                           │
│  FilmCraft  → .fcproj        │  │  OpenAI / Anthropic       │
│  EffectCraft → .ecproj       │  │  Gemini / Azure / Vertex  │
│  CuteCube   → MCP 动效       │  │  OpenAI-compatible        │
│  FFmpeg     → Demo 媒体      │  │  Ollama / Bedrock         │
└───────────────┬──────────────┘  └───────────────────────────┘
                │
┌───────────────▼─────────────────────────────────────────────┐
│  原生产物                                                   │
│  timeline.fcproj  title.ecproj  title-alpha.mov             │
│  preview.png      final.mp4     history/revision-*          │
└─────────────────────────────────────────────────────────────┘
```

关键点：**模型层和引擎层是两条独立通道，在 Harness 核心汇合。**

- 模型负责产生计划或回答；
- 引擎负责真实媒体处理；
- Harness 负责把两者连接起来并验证结果。

---

## 4. 运行时组件

### 4.1 浏览器与 Electron 工作台

`web/` 是无框架、无构建步骤的原生 HTML / CSS / JavaScript。浏览器和 Electron 共用同一界面；Electron 自行启动仅绑定回环地址的 Rust 核心，关窗后回收服务。

它负责：

- 选择风格模板；
- 输入 Brief 和标题；
- 选择配乐 / 音效；
- 触发规则编译 Demo；
- 切换已完成工程，预览或下载所选工程的成片；
- 查看 FilmCraft 真实轨道并定位成片、查看 EffectCraft 合成与真实图层；
- 写入审阅标记，修改受支持的原生片头文字并重渲；
- 在原生编辑器中打开工程，或在保存关闭后触发 EffectCraft 回同步；
- 跟踪当前工程已提交的人工、Agent 与系统操作；
- 查看 Provider 状态并显式调用模型。

控制台不直接访问文件系统，也不接收模型密钥。所有操作走本地 HTTP API。

### 4.2 HTTP API

`src/api.rs` 使用 Axum 暴露本地接口：

```text
GET  /api/health
GET  /api/bootstrap[?project_id=UUID]
GET  /api/providers
POST /api/model/generate
POST /api/project/demo
GET  /api/projects/{project_id}/revision
GET  /api/projects/{project_id}/inspect/{engine}
POST /api/projects/{project_id}/effectcraft/title
POST /api/projects/{project_id}/sync/effectcraft
POST /api/projects/{project_id}/marker
POST /api/projects/{project_id}/open/{engine}
GET  /api/projects/{project_id}/artifact/{role}
POST /api/library/upload
GET  /api/library/{id}/media
DELETE /api/library/{id}
GET  /api/cutecube/health
GET  /api/cutecube/animations
```

标记、片头和回同步请求体都必须传 `expected_revision`，片头修改还需要匹配 `expected_title`。媒体接口支持 HTTP Range，可拖动视频进度条。API 只暴露已登记 Artifact，不提供任意路径读取。`/api/health` 只报告 CuteCube 是否配置，`/api/cutecube/health` 显式发起短时认证 ping，不调用模型或渲染。

### 4.3 AppState

`src/app.rs` 是运行时核心，持有：

```text
Config
Store
StylePreset[]
DemoMedia
ProviderRegistry
```

主要职责：

- 生成 Demo 工程；
- 维护当前项目与 revision；
- 写入审阅标记；
- EffectCraft 回同步；
- 音频库管理；
- 调用 CuteCube；
- 对外提供 Provider 状态和模型调用。

### 4.4 Project Store

`src/store.rs` 使用原子写入保存：

```text
data/
├── projects/<uuid>/
│   ├── project.json
│   ├── operations.jsonl
│   ├── timeline.fcproj
│   ├── title.ecproj
│   ├── title-alpha.mov
│   ├── preview.png
│   ├── final.mp4
│   └── history/revision-*/
├── current-project         # 默认打开的已验收工程
├── .cutbot-write.lock      # 运行时文件锁
├── library.json
├── media/
└── uploads/
```

`project.json` 记录项目事实；`operations.jsonl` 是追加写操作日志。每次成功写入都会增加 revision，并记录 actor：

```text
human / ai / system
```

这使“谁改了什么、基于哪个版本、结果是什么”可以审计。

### 4.5 风格模板

`presets/*.json` 定义：

- 画布、帧率、时长；
- 标题、副标题、颜色、字号、Glow；
- 节奏标签；
- 音乐 / 音效增益；
- 字幕风格标签；
- 配乐 / 音效检索标签。

当前模板主要驱动 Demo 的视觉和音频参数，还不是完整的剪辑决策 DSL。

### 4.6 音频库

`src/adapters/media.rs` 与 `AppState` 管理用户音频：

- 上传、分类为 music / sfx；
- 标签、搜索、试听；
- 删除前检查所有已登记工程的清单引用；
- 编译 Demo 时配乐和音效按素材长度与预设边界裁切；
- 内置 Demo 音频不可删除。

正式版本还需要响度、BPM、波形、版权、内容 hash 和向量检索。

### 4.7 引擎适配器

`src/adapters/`：

| 文件 | 作用 |
|---|---|
| `filmcraft.rs` | 新建工程、导入素材、放置 clips、混音、标记、预览、导出、inspect |
| `effectcraft.rs` | 新建合成、文字、关键帧、效果、透明 ProRes、inspect |
| `cutecube.rs` | 认证探测、搜索模板、提交渲染、轮询、获取透明成片 |
| `media.rs` | 生成 Demo 素材、用 FFprobe 验收成片 |
| `process.rs` | 外部进程调用、JSON / JSONL 解析、错误截断 |

所有外部子进程显式关闭 stdin，避免吞掉 stdio MCP 请求。

### 4.8 MCP Server

`src/mcp.rs` 是给 Codex / Claude Code 等外部 Agent 的 stdio MCP Server。

当前 11 个工具：

```text
get_project_context
list_audio_library
inspect_filmcraft_timeline
inspect_effectcraft_project
add_timeline_marker
refresh_timeline_outputs
sync_effectcraft
set_effectcraft_title
search_cutecube_animations
list_model_providers
get_operation_log
```

特点：

- 严格参数 Schema，未知参数返回工具错误；
- 只读工具和写入工具通过 annotations 区分；
- 写入操作要求 `project_id + expected_revision`，并记录为 `Actor::Ai`；
- 不暴露任意 shell、任意文件读写或直接改工程 JSON；
- 工具结果不包含密钥。

---

## 5. 数据模型

### 5.1 ProjectManifest

```text
ProjectManifest
├─ format / schema_version
├─ id / revision / status
├─ name / brief / preset_id
├─ ticks_per_second / duration_ticks
├─ native
│  ├─ filmcraft: Artifact
│  └─ effectcraft: Artifact
├─ artifacts[]
│  ├─ source_video
│  ├─ title_alpha
│  ├─ title_preview
│  ├─ music / sfx
│  ├─ cutecube_animation
│  ├─ preview_image
│  └─ preview_video
├─ created_at / updated_at
└─ error?
```

`Artifact` 记录 role、provider、路径和元数据。CutBot 通过 role 找到预览、成片和原生工程，而不是靠文件名猜测。

### 5.2 Operation

```text
Operation
├─ id
├─ project_id
├─ revision
├─ actor: human | ai | system
├─ kind
├─ summary
├─ payload
└─ created_at
```

操作日志是追加写的，不覆盖历史。

### 5.3 时间表示

```rust
struct RationalRate { num: u32, den: u32 }
```

帧数转 ticks：

```text
ticks = frames × TICKS_PER_SECOND × den / num
```

`254_016_000_000` 可以整除常见广播帧率和音频采样率，保证帧与采样精确对齐。

---

## 6. 核心工作流

### 6.1 规则编译 Demo

这是当前可运行的主流程，**不调用大模型**。

```text
Brief + StylePreset + AudioLibrary
              │
              ▼
     EffectCraft 生成标题
     title.ecproj + 关键帧 + Glow
              │
              ▼
     ProRes 4444 透明 MOV
              │
              ▼
     FilmCraft 时间线
     V1 底片 / V2 标题 / V3 CuteCube
     A1 原声 / A2 配乐 / A3 音效
              │
              ▼
     preview.png + final.mp4
```

CuteCube 可选：

```text
CuteCube MCP
  list_animations
  render_animation
  get_render_status
        │
        ▼
  透明 ProRes 动效
        │
        ▼
  FilmCraft V3，按实际帧数裁切
```

这一步证明的是：**Harness 能稳定生成原生工程、执行真实渲染并验证媒体**。

### 6.2 EffectCraft 人工回同步

```text
人打开 title.ecproj
  → 修改文字 / 关键帧 / 效果
  → 保存并关闭
  → CutBot “同步动效”
  → 重渲 title-alpha.mov
  → 从当前 .fcproj 重建 preview / final
  → 旧媒体进入 history/revision-*
  → revision + 1
```

这让“人也能编辑、AI 也能编辑”落在同一份原生工程上，而不是各自维护一份不可合并的副本。

### 6.3 直接调用模型 API

```text
Web / CLI
  → /api/model/generate 或 cutbot-harness model
  → ProviderRegistry
  → 能力检查 / 并发 / 预算
  → Provider 协议适配器
  → 统一 ModelResponse
```

支持：

- 指定 Provider；
- 按任务路由，例如 `planner`、`vision_qa`、`local_planner`；
- 工具调用；
- JSON Schema；
- 图片输入；
- token 用量；
- 显式 fallback。

模型可以为新工程提出粗剪方案，用户确认后由 FilmCraft 生成工程和 MP4。已验证的素材是合成短视频。把模型提议转成针对已有工程的 `EditOps` 批次仍是后续工作。 [CutBot 怎么让 AI 剪视频](AI_EDITING.md)

### 6.4 外部 Agent 调用

```text
Codex / Claude Code
  → stdio MCP
  → CutBot 语义工具
  → 原生引擎 / 项目状态 / revision
```

外部 Agent 自己管理模型和密钥；CutBot 只负责工程与执行。

---

## 7. 两种模型接入模式

| | 直接 API | 外部 Agent |
|---|---|---|
| 规划者 | CutBot 或调用方 | Codex / Claude Code |
| 模型凭据 | CutBot SecretRef | 外部 Agent 自己管理 |
| 入口 | HTTP / CLI | stdio MCP |
| 适合 | Web 一键任务、批处理、成本控制 | 交互式复杂任务、已有 Agent 工作流 |
| 共享 | 项目状态、原生引擎、revision、验证 | 同左 |

两种模式不是两套产品，而是同一 Harness 的两种驾驶方式。

---

## 8. Provider 子系统

`src/providers/` 是独立公共模块，可被 Harness 或其他 Rust 程序复用。

```text
ModelRequest
├─ model / instructions / messages
├─ tools
├─ response_schema
├─ max_output_tokens / temperature
├─ reasoning
├─ cache_key
└─ extra

ModelResponse
├─ text
├─ tool_calls
├─ usage
├─ finish_reason
└─ request_id
```

### 8.1 协议覆盖

原生协议：

```text
OpenAI Responses
OpenAI Chat Completions（含 OpenAI-compatible）
Anthropic Messages
Gemini generateContent
Azure OpenAI
Vertex Gemini
Ollama chat
AWS Bedrock Converse（可选 feature）
```

内置 37 个 Provider 配置，覆盖常见云服务、国内模型、聚合平台和本地推理。任意 OpenAI-compatible 企业网关都可以通过 `providers.toml` 添加。

### 8.2 路由与预算

```toml
[routing.planner]
providers = ["openai", "anthropic"]
allow_fallback = false
```

```json
{
  "max_provider_calls": 3,
  "max_output_tokens": 16384,
  "max_total_tokens": 100000
}
```

- 重试计入调用预算；
- 输出限制取请求与预算的较小值；
- 总 token 超限返回预算错误；
- 跨 Provider fallback 默认关闭，避免私有素材被无意发送给另一家服务。

### 8.3 安全

- 密钥只从环境变量或文件读取；
- 禁止 URL 内嵌凭据；
- 错误信息脱敏；
- 状态查询不发起付费请求；
- 上游原始响应默认不写入工程或日志。

---

## 9. 并发、版本与一致性

### 9.1 锁

`Store` 使用同一数据目录的 `.cutbot-write.lock` 协调 Web、CLI、stdio MCP 进程。工程与音频库写入共用这把锁，避免生成时素材被另一进程删除。写锁被占用则返回 `data_busy`，不排队。

### 9.2 revision

每次成功写入：

```text
manifest.revision += 1
manifest.updated_at = now
append(operation)
```

现有标记、回同步和重渲染必须绑定 `project_id + expected_revision`，锁内校验；冲突时不调用原生编辑命令。新工程通过验收才更新默认指针，重渲 QA 失败会保留原产物。[EditOp v1](EDIT_OPS.md) 也绑定序列 ID，并为 FilmCraft 提供批次和 `idempotency_key`；未提交的中断批次会阻止后续写入，自动恢复尚未实现。

### 9.3 交替编辑

当前不是实时多人协作。正确用法：

```text
CutBot 写入
  → 关闭桌面工程
  → 人工编辑
  → 保存关闭
  → CutBot 同步
```

实时共编应通过唯一活动桌面会话的 control channel / MCP bridge 实现。

---

## 10. 安全与数据边界

- `data/`、`.cache/`、`.runtime/`、`target/` 不提交；
- 用户音频不提交；
- 渲染视频不提交；
- Provider 密钥、CuteCube token 不进入代码、日志、工程、截图或 API；
- 外部进程使用参数数组，不经过 shell 拼接；
- MCP 不暴露任意命令和任意路径；
- HTTP 媒体接口只服务已登记 Artifact；
- 上传限制格式和大小；
- 上游错误在返回前截断并脱敏。

---

## 11. 验证策略

CutBot 不只检查“进程退出码为 0”。

### 11.1 原生状态验证

- FilmCraft `inspect sequence`：轨道、clips、帧率、时长、标记；
- EffectCraft `info`：合成、图层、帧率；
- 媒体 `ffprobe`：编码、尺寸、帧数、音频流；
- CuteCube 片段：实际帧数与时间线裁切一致。

### 11.2 自动验收

```bash
cargo test
cargo test --features provider-bedrock
python3 scripts/verify-providers.py
python3 scripts/verify-mcp.py
python3 scripts/verify-projects.py
python3 scripts/verify-demo.py --cutecube
```

覆盖：

- 三种风格模板；
- 30fps / 24fps 帧数；
- `.fcproj` / `.ecproj` 有效性；
- CuteCube 74 帧精确放置；
- EffectCraft 修改后的回同步与 history；
- Provider Mock HTTP 合约；
- MCP 协议协商、工具 Schema、真实原生 inspect；
- 控制台 Chromium 回归。

### 11.3 当前测试结果

- 默认构建：34 项测试通过；
- `provider-bedrock` 构建：35 项测试通过；
- GitHub Actions 执行默认和 Bedrock 单测；本机 Whisper 与原生引擎另做真实验收；
- Provider 测试使用本地 Mock，不产生真实付费调用。

---

## 12. 当前边界

### 已实现

- Rust 控制面、精确 ticks、项目 revision 与操作日志；
- FilmCraft 时间线、预览、成片、标记；
- EffectCraft 动效工程、透明 ProRes、回同步；
- CuteCube MCP 动效搜索与渲染；
- 三种风格预设；
- 用户音频库；
- 本机 Whisper 字幕转写、复听、人工修订和 SRT 导出，不修改原生工程；
- 37 个 Provider 配置、8 类协议；
- 直接模型 API 调用；
- Codex / Claude Code stdio MCP；
- 本地 Mock 合约测试与 CI。

### 尚未实现

- 模型输出自动转为 `EditOps` 并执行；
- 字幕词级时间戳、说话人分离、镜头分段、语义检索；
- 真实素材的自动粗剪验收、局部修复、模型 QA；
- 真实 Provider 账户的全量 smoke test；
- 流式生成；
- Bedrock 工具调用 / 视觉；
- 实时多人协作；
- SQLite / 任务队列 / 内容寻址缓存。

---

## 13. 代码地图

```text
CutBot/
├── src/
│   ├── main.rs            CLI 入口：serve / mcp / demo / sync / providers / model / doctor
│   ├── app.rs             AppState、生成、同步、标记、音频、Provider 调用
│   ├── api.rs             Axum HTTP API
│   ├── mcp.rs             stdio MCP Server
│   ├── domain.rs          项目、模板、Artifact、Operation、时间模型
│   ├── store.rs           数据目录锁、JSON 清单、追加 JSONL 日志
│   ├── config.rs          引擎路径、CuteCube 配置、健康检查
│   ├── presets.rs         内置风格模板加载
│   ├── subtitles.rs       本机字幕审阅、原始听写、revision 与 SRT 导出
│   ├── adapters/
│   │   ├── filmcraft.rs
│   │   ├── effectcraft.rs
│   │   ├── cutecube.rs
│   │   ├── media.rs
│   │   └── process.rs
│   └── providers/
│       ├── types.rs       统一请求 / 响应 / 用量
│       ├── config.rs      Provider 配置、能力、路由
│       ├── registry.rs    Registry、Session、Router、预算
│       ├── openai.rs
│       ├── anthropic.rs
│       ├── gemini.rs
│       ├── ollama.rs
│       ├── http.rs
│       ├── bedrock.rs     可选 AWS SDK
│       └── secrets.rs     SecretRef 与脱敏
├── web/                   无框架控制台
├── presets/               风格模板
├── scripts/               安装、启动、验收脚本
├── docs/                  架构、Provider、MCP、路线、验证
└── providers.example.toml Provider 配置模板
```

---

## 14. 运行

```bash
cd /path/to/CutBot
cargo run -- doctor
cargo run -- serve --port 8787
```

打开 <http://127.0.0.1:8787>。

可选 CuteCube：

```bash
./scripts/dev-cutecube.sh
```

外部 Agent：

```bash
cargo run -- mcp
```

直接模型调用：

```bash
cp providers.example.toml providers.toml
cargo run -- providers
cargo run -- model openai YOUR_MODEL_ID '你好'
```

---

## 15. 下一步

[EditOp v1](EDIT_OPS.md) 已能让操作者在 FilmCraft 执行批次、验证并记录 revision。下一步扩展受支持的编辑操作，再把模型与外部 Agent 的提议接进来：

```text
模型 / 外部 Agent
      │
      ▼
EditBatch {schema_version, project_id, expected_revision, sequence_id, idempotency_key, ops[]}
      │
      ▼
明确确认，入口确定 actor → CutBot 校验 → 原生执行 → 状态验证 → 预览/QA → revision
```

模型提议和实际执行要分开。直接 API 和 Codex 两种模式应共享同一套执行与验收规则，不能把模型输出当成剪辑已完成。
