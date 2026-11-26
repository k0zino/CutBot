# CutBot Harness

一个以 **Rust** 为核心的 AI + 人工剪辑 harness Demo。CutBot 不重新实现剪辑器，而是编排：

- **FilmCraft**：多轨时间线、音频、标记、预览和成片，原生工程 `.fcproj`；
- **EffectCraft**：文字、关键帧、效果和透明动效，原生工程 `.ecproj`；
- **CuteCube**：通过本机 MCP 搜索模板并渲染透明动画素材；
- **CutBot**：Brief、风格预设、用户音效/配乐库、精确时间、操作日志、同步和验收。

![CutBot 控制台](docs/images/console-full.png)

## 已实现

- 三种数据化风格预设：Minecraft 快节奏、清爽知识解说、电影感纪录；
- 真实生成 EffectCraft 动效工程和 ProRes 4444 Alpha 视频；
- 真实生成 FilmCraft 多轨工程、预览 PNG 和带音频 MP4；
- 可选调用 CuteCube MCP，把透明动效放入独立视频轨道，并按实际帧数裁切；
- 用户音频上传、音乐/音效分类、标签、搜索、试听和删除；
- `project.json + operations.jsonl` 项目清单与 revision 操作日志；
- EffectCraft 人工修改后的重渲回同步，旧媒体进入 `history/revision-*`；
- FilmCraft 审阅标记写入；
- 轻量 Web 控制台和支持 Range 的本地媒体预览；
- CLI、自动验收脚本与整数时间测试；
- 多 Provider 模型接入：OpenAI、Anthropic、Gemini、Azure、Vertex、OpenAI-compatible、Ollama，以及可选 Bedrock；
- Provider 能力协商、任务路由、并发/重试/预算、密钥引用、HTTP/CLI/Web 调用与 Mock 合约测试。

**当前工程生成器仍是规则编译器。** Provider 层已能显式调用模型，但尚未把模型输出接入自动剪辑决策，因此不伪装成已经完成 AI 自动成片。详见 [Provider 文档](docs/PROVIDERS.md)。

## 快速开始

### 依赖

- Rust 2024 工具链；
- FFmpeg / FFprobe；
- FilmCraft 桌面或 CLI（本机验证版本 `0.20.1`）；
- EffectCraft CLI（本机验证版本 `0.25.1`）；
- 可选：CuteCube 源码或桌面版。

安装固定版本的 EffectCraft 到本项目的忽略目录：

```bash
cd /path/to/CutBot
./scripts/install-effectcraft.sh
```

FilmCraft 可用官方发行版；Snap 的 CLI 命令为 `filmcraft.cli`。若可执行文件不在标准位置：

```bash
export FILMCRAFT_CLI=/path/to/filmcraft-cli
export FILMCRAFT_DESKTOP=/path/to/filmcraft
export EFFECTCRAFT_CLI=/path/to/effectcraft-cli
export EFFECTCRAFT_DESKTOP=/path/to/effectcraft
```

### 启动

```bash
cargo run -- doctor
cargo run -- serve --port 8787
```

打开 <http://127.0.0.1:8787>。

数据默认写入 `data/`，可用 `CUTBOT_DATA_DIR` 隔离。`target/`、`data/`、`.cache/` 和 `.runtime/` 均不进入版本控制。

### 可选：启动隔离 CuteCube MCP

另开一个终端：

```bash
# 默认读取 ../CuteCube/cutecube，也可用 CUTECUBE_ROOT 覆盖
./scripts/dev-cutecube.sh
```

该脚本使用 `.runtime/cutecube-data`，不会修改 CuteCube 用户工程或正式数据；CutBot 自动读取其中的本机 token，不打印密钥。然后在控制台勾选“调用 CuteCube 透明动效”，默认模板为免费的 `#34`。

连接已经运行的 CuteCube 桌面 MCP 时，改为：

```bash
export CUTECUBE_MCP_URL=http://127.0.0.1:8791/mcp
export CUTECUBE_MCP_TOKEN='从 CuteCube 设置中复制的 token'
# 或使用 CUTECUBE_MCP_TOKEN_FILE，避免把 token 放进 shell 历史
```

付费模板仍受 CuteCube 自身授权约束。

## 模型 Provider

```bash
# 查看内置 Provider 和本机配置状态，不调用模型
cargo run -- providers
cargo run -- provider-check openai

# 可选：复制并编辑 Provider 配置，密钥仅引用环境变量或本机文件
cp providers.example.toml providers.toml

# 显式调用一次模型（可能产生费用）
cargo run -- model openai YOUR_MODEL_ID '只返回一句：Provider 已接通'
```

Web 控制台底部也可选择 Provider、填写模型 ID 并显式测试。详见 [Provider 接入、能力边界与 API](docs/PROVIDERS.md)。

### 配合 Codex / Claude Code

CutBot 也可作为 **stdio MCP Server**，让外部 Agent 负责规划，CutBot 负责工程状态、原生执行、revision 和验证：

```bash
cargo run -- mcp
```

Codex 配置示例：

```toml
[mcp_servers.cutbot]
command = "/absolute/path/to/CutBot/target/release/cutbot-harness"
args = ["mcp"]
```

工具包括工程上下文、FilmCraft/EffectCraft 原生检查、审阅标记、重新渲染、EffectCraft 回同步、音频库检索、CuteCube 模板搜索和 Provider 状态。详见 [外部 Agent 接入](docs/MCP.md) 与 `mcp.example.json`。

## CLI

```bash
# 基础三引擎前两项：EffectCraft + FilmCraft
cargo run -- demo --preset minecraft-fast --title CUTBOT

# 加入 CuteCube 透明动效
cargo run -- demo --preset minecraft-fast --title CUTBOT --cutecube

# 人在 EffectCraft 保存修改后，重渲并同步回 FilmCraft
cargo run -- sync

# 搜索 CuteCube 模板
cargo run -- animations '物品'

# 引擎检查
cargo run -- doctor
```

可用预设：`minecraft-fast`、`clean-explainer`、`cinematic`。

## 单个 Demo 工程的结构

```text
project.json                 CutBot 事实清单与当前 revision
operations.jsonl             人工 / AI / 系统操作记录
timeline.fcproj              FilmCraft 原生时间线
title.ecproj                 EffectCraft 原生合成
title-alpha.mov              FilmCraft 引用的透明中间片
title-preview.png
preview.png
final.mp4
effectcraft-commands.json    可复现的生成命令
filmcraft-commands.jsonl
filmcraft-gain.jsonl
history/revision-*/          回同步前的媒体版本
```

`.ecproj` 是可编辑动效源，`.fcproj` 是可编辑时间线源，透明 MOV 是两者之间的渲染边界。人在 EffectCraft 保存后点击“同步动效”，即可从最新 `.ecproj` 重建 MOV 和当前时间线的成片。

**当前是交替编辑，不是实时多人协作。** 执行 CLI 写入或回同步前，应保存并关闭桌面里的同一工程。FilmCraft CLI 的文件锁只协调 CLI 进程，不能阻止桌面会话覆盖文件。实时编辑应改用桌面 control channel / MCP bridge，让唯一活动会话接收操作。

## 验证

```bash
cargo test
cargo test --features provider-bedrock
python3 scripts/verify-providers.py
python3 scripts/verify-mcp.py
python3 scripts/verify-demo.py --cutecube
```

`--cutecube` 需要先在另一个终端启动 `./scripts/dev-cutecube.sh`（隔离数据目录，不会修改 CuteCube 用户工程）。

验收脚本在 `.cache/acceptance/` 创建隔离项目，真实检查：

- 30fps 项目 180 帧，24fps 项目 144 帧；
- 时间线 clips 数、帧率、原生 JSON 和最终视频；
- CuteCube 透明片段的精确帧数；
- 人工修改 `.ecproj` 后的回同步、媒体变化和 revision 历史；
- stdio MCP 的协议协商、工具 Schema、真实原生 inspect 与只读/写入边界。

详见 [验证记录](docs/VERIFICATION.md)。

## 文档

- [项目架构与原理总览](docs/OVERVIEW.md)
- [架构与项目边界](docs/ARCHITECTURE.md)
- [模型 Provider 接入](docs/PROVIDERS.md)
- [外部 Agent / Codex MCP 接入](docs/MCP.md)
- [下一阶段路线](docs/ROADMAP.md)
- [验证记录](docs/VERIFICATION.md)

## 当前边界

- 直接 Provider 已支持显式模型调用，外部 Agent 已支持 stdio MCP 检查与有限写入；两者尚未接入统一的自动 `EditOps` 规划执行。
- ASR、语义检索、自动粗剪、模型 QA 尚未实现。
- 当前 Provider 使用非流式生成；Bedrock 初版仅开放文本 Converse，Vertex 的短期 OAuth token 由部署环境提供；
- 风格预设目前驱动画布、时长、标题、动效与音频增益，还不是完整剪辑决策语言；
- 音频库尚未实现响度、BPM、波形、版权信息和向量检索；
- JSON 存储适合 Demo，正式多任务版应换 SQLite/PostgreSQL 与任务队列；
- FilmCraft、EffectCraft 都处于快速发展阶段，应通过 CLI/MCP 隔离版本变化，不要直接手改其工程 JSON。
