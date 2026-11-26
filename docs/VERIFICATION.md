# 验证记录

## 自动验收

执行：

```bash
cd /path/to/CutBot
cargo check
cargo test
cargo test --features provider-bedrock
python3 scripts/verify-providers.py
python3 scripts/verify-mcp.py
python3 scripts/verify-demo.py --cutecube
```

本轮结果：

- 默认构建 `25 passed`：18 项 Provider/公共模块测试 + 7 项剪辑/MCP 测试；`provider-bedrock` 构建 `26 passed`；
- `minecraft-fast`：180 帧、30fps、5 个 clips；加入 CuteCube 后 6 个 clips；
- `clean-explainer`：180 帧、30fps、5 个 clips；
- `cinematic`：144 帧、24fps、5 个 clips；
- 每个项目都有有效 `.fcproj`、`.ecproj`、预览 PNG 和带音频 MP4；
- `cinematic` 的 `ROUNDTRIP` 测试真实修改 `.ecproj`，同步后透明 MOV 改变，revision 从 2 到 3，旧 MOV 保存在 `history/revision-3/`；
- 全量脚本输出 `pass: true`。

脚本可重复运行，项目和媒体均写入 `.cache/acceptance/`，不会覆盖正式 Demo 或用户工程。

## 三引擎实测

CuteCube 免费模板 `#34 物品依次浮现` 经 MCP 生成：

```text
960×540 · 30fps · 74 帧 · ProRes 4444 · yuva444p12le
文件大小 15,099,056 bytes（本次渲染）
```

FilmCraft 中该片段：

```text
V3 · startFrame = 90 · durationFrames = 74
sourceOut = 626572800000 ticks
```

这验证了 CuteCube 的实际长度被保留，没有在 74 帧之后冻结补足到 90 帧。

## 控制台与 API

使用真实 Chromium / Playwright 检查：

- 三个风格模板；
- FilmCraft、EffectCraft、CuteCube 三个已配置引擎状态；
- 两份原生工程卡片；
- 两个内置音频；
- 项目 revision 与操作记录；
- 空状态不会与预览同时显示；
- 无 JavaScript console error。

媒体请求：

```http
Range: bytes=0-1023

HTTP/1.1 206 Partial Content
content-type: video/mp4
accept-ranges: bytes
content-range: bytes 0-1023/9319707
content-length: 1024
```

通过 API 写入 `API 审阅点` 后，再次运行 `filmcraft.cli inspect sequence`，标记确实存在于原生 `.fcproj`，不只是 CutBot 的日志。

## 修复过的真实问题

1. 操作日志最初使用覆盖写，改为追加写，并用两次操作的重开测试保护；
2. 电影感模板最初被源素材的 `matchSequence` 改回 30fps，现保留模板 24fps；
3. CuteCube 最初按时间线余量放置 90 帧，现按实际 74 帧裁切；
4. Web 的自定义 `display` 覆盖了 `hidden` 默认行为，现显式强制 `[hidden]`；
5. 视频接口改为支持 Range，满足拖动预览；
6. OpenAI-compatible 本地端点最初强制要求 API Key，现允许匿名本地端点；其他云 Provider 仍强制鉴权；
7. 外部引擎子进程继承 stdin，导致 stdio MCP 首个请求丢字节；现在统一关闭子进程 stdin。

## Provider 接入验证

- 内置 37 个 Provider 配置，覆盖 OpenAI、Anthropic、Gemini、Azure、Vertex、Bedrock、国内常见服务、OpenAI-compatible 聚合服务与本地推理；
- 本地 Mock HTTP 验证 OpenAI Responses、Chat Completions、Anthropic、Gemini、Ollama、Azure 与 Vertex 的 URL、鉴权头、请求字段和响应解析；
- 覆盖工具调用、JSON Schema、图片输入、缓存/推理 token、重试、输出预算、总 token 预算和显式 fallback；
- `cargo check --features provider-bedrock` 及对应测试通过；Bedrock 使用原生 AWS SDK，未发送真实云请求；
- `providers.example.toml` 实际反序列化并校验，防止配置字段名漂移；
- 401 响应中的模拟密钥会被替换为 `[redacted]`；API 状态不包含密钥引用；
- 独立启动本地 Mock OpenAI-compatible 服务与 CutBot 实例，按 `planner` 路由真实调用 `/api/model/generate`，验证匿名本地端点、默认模型、输出预算及 token 用量解析；
- 控制台可显示 37 个 Provider，并能通过显式按钮调用 `/api/model/generate`，配置查询本身不调用模型；
- 未使用真实 API Key 或真实付费账户做验收，不能据此宣称每个模型与全部原生能力已经上线验证。

## 外部 Agent MCP 验证

`python3 scripts/verify-mcp.py` 启动真实 `cutbot-harness mcp` 子进程，验证：

- `initialize` 协商 `2025-06-18` 与 `2025-11-25`，告知 serverInfo 和 tools capability；
- `tools/list` 返回 10 个工具，名称唯一，全部为严格 object Schema；
- 隔离数据目录下 `get_project_context` 返回空工程、引擎状态和 Provider 摘要；
- `list_audio_library` 能按类型和关键词检索内置音效；
- 无工程时写入工具返回 `isError`，未知参数被拒绝；
- 未知方法返回 JSON-RPC `-32601`；
- 在真实 `data/` 工程上调用 FilmCraft / EffectCraft inspect，返回真实 sequence 与 activeComposition；
- 工具结果不包含密钥字段。

另外修复了一个实际 MCP 问题：启动时 FFmpeg 生成 Demo 媒体继承 stdin，吞掉第一行 MCP 请求的首字节。所有外部引擎子进程现在显式 `stdin(Stdio::null())`，并有新建数据目录的 stdin 回归。

## 尚未覆盖

- 未自动打开真实桌面窗口做人工交互验收；“打开原生工程”按钮只负责请求本机应用启动；
- 未做 CLI 与 GUI 同时写同一项目的并发测试，因为当前明确不支持这种用法；
- 未测试所有 CuteCube 付费模板、所有 EffectCraft 效果和真实摄影素材；
- 未接入大模型，因而没有 token 或 AI 成片质量基准；
- 未进行响度听感、跨平台安装包和长期渲染压力测试。
