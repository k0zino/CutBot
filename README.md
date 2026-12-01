# CutBot Harness

一个以 **Rust** 为核心的 AI + 人工剪辑 harness Demo。CutBot 不重新实现剪辑器，而是编排：

- **FilmCraft**：多轨时间线、音频、标记、预览和成片，原生工程 `.fcproj`；
- **EffectCraft**：文字、关键帧、效果和透明动效，原生工程 `.ecproj`；
- **PhotoCraft**：从成片取帧、排版和输出封面，原生文档 `.pcraft`；
- **CuteCube**：通过本机 MCP 搜索模板并渲染透明动画素材；
- **CutBot**：Brief、风格预设、用户音效/配乐库、精确时间、操作日志、同步和验收。

![CutBot 桌面工作台：成片、原生时间线与协作记录](docs/images/console-full.png)

## 已实现

- 三种数据化风格预设：Minecraft 快节奏、清爽知识解说、电影感纪录；
- 真实生成 EffectCraft 动效工程和 ProRes 4444 Alpha 视频；
- 真实生成 FilmCraft 多轨工程、预览 PNG 和带音频 MP4；
- 亮点动效支持先查免费 CuteCube 模板，核对用途、时长和默认素材后明确选择；不匹配时可用 EffectCraft 可编辑提示填同一槽位；
- 用户音频上传、音乐/音效分类、标签、搜索、试听和删除；
- `project.json + operations.jsonl` 项目清单与 revision 操作日志；标记、渲染和回同步绑定工程 ID 与预期 revision；
- SQLite 登记工程和默认选择，首次打开时导入旧工作区。可从工作台导出 JSON 工程清单包；
- EffectCraft 人工修改后的重渲回同步，旧媒体进入 `history/revision-*`；
- FilmCraft 审阅标记写入；
- Electron 桌面端与浏览器共用无框架工作台，监视器、时间线和协作记录同屏；桌面端可镜像 FilmCraft 活动会话的原生 Program 面板；
- 本机字幕审阅：本地 Whisper 转写、点听并修正文稿和时间、保留原始听写、导出 SRT；不写剪辑工程；
- 已登记工程可从导出 MP4 取帧，在 PhotoCraft 修改独立图层，再回 CutBot 导出并检查 PNG；
- 本机提示词库支持分类、搜索、保存、修改、删除和填入模型测试表单；操作本身不调用模型；
- 工作台内可定位 FilmCraft 片段、写入审阅标记，以及修改受支持的 EffectCraft 片头文字并重渲；
- HTTP 和 stdio MCP 支持版本化 FilmCraft 审阅标记批处理。整个批次经过原生回读后提交一个 revision，重试可取回持久化回执；
- 技术验收有持久任务队列和可展开的检查报告。媒体探测、低清代理和片段／标记／字幕检索可按工程 revision 调用；
- 工作台支持向 Premiere Pro 交付 FCP 7 XML，向 After Effects 交付 AEP 或透明 MOV，向剪映专业版 / CapCut 交付 MP4；
- 协作面板跟踪当前工程已提交的 revision，区分人工、系统和外部 Agent（MCP），显示标记位置和片头文字前后对比；
- CLI、自动验收脚本与整数时间测试；
- 多 Provider 模型接入：OpenAI、Anthropic、Gemini、Azure、Vertex、OpenAI-compatible、Ollama，以及可选 Bedrock；
- Provider 能力协商、任务路由、并发/重试/预算、密钥引用、HTTP/CLI/Web 调用与 Mock 合约测试。

**当前工程生成器仍是规则编译器。** Provider 层已能显式调用模型，但尚未把模型输出接入自动剪辑决策，因此不伪装成已经完成 AI 自动成片。详见 [Provider 文档](docs/PROVIDERS.md)。

## 快速开始

### 依赖

- Rust 2024 工具链（至少 Rust 1.89，推荐当前 stable）；
- FFmpeg / FFprobe（导出验收必需）；
- FilmCraft CLI（本机验证 `0.20.1`）、EffectCraft CLI（`0.25.1`）；桌面版用于手工编辑；
- 可选：PhotoCraft CLI（`0.23.1`）及桌面版用于封面；CuteCube 用于动效模板。

**通常不用填写引擎路径。** 启动时自动找 PATH、系统安装位置、Linux Snap 和工作区备用目录，并用 `--version` 检查三套 ArtCraft CLI。缺依赖时仍可在偏好设置查看状态。建议独立安装，用官方 ArtCraft Launcher 或原包管理器更新；macOS 的 CLI ZIP 需要另装。[安装位置、覆盖项与更新策略](docs/ENGINES.md)。

安装固定版本的 EffectCraft 到本项目的忽略目录：

```bash
cd /path/to/CutBot
./scripts/install-effectcraft.sh
```

### 启动桌面版

需要 Node.js 22.12+（当前验证平台为 Linux x64）：

```bash
npm --prefix desktop ci
npm --prefix desktop start
```

Electron 打开独立窗口，自动启动 Rust 核心；不用另开浏览器或运行 `serve`。开发版沿用仓库的 `data/` 和引擎配置。关窗后停止本地服务，已经接受的原生写入会先完成。

桌面和浏览器共用无框架的 HTML/CSS/JS。标题栏和偏好设置参考 Adwaita 的布局，不依赖 GTK。Linux 将原生窗口按钮放进同一标题行，macOS 和 Windows 保留平台原生窗口框。Windows x64 已验收解包版和原生样片出片，官方 MSI 安装流程及 macOS 打包仍待验证。

```bash
npm --prefix desktop run pack
```

打包产物在 `target/desktop/`，Windows x64 对应 `CutBot-win32-x64/`。打包使用的 Electron 缓存和临时目录也在 `target/` 下。已有可信的官方 Electron ZIP 时，可设置 `ELECTRON_ZIP_DIR` 指向其所在目录，避免打包时重复下载。包内包含 Electron 和 Rust 核心，仍需单独安装 FFmpeg、FFprobe 和剪辑引擎。Linux 新装默认使用 `~/CutBot/workspace`，已存在的旧工作区不移动；其他平台按 Electron 用户数据目录。设置 `CUTBOT_ROOT` 可沿用指定工作区，`CUTBOT_DATA_DIR` 可单独指定数据目录。Linux 需要系统支持 Chromium 沙箱：若发行版限制用户命名空间，需从可信安装目录正确安装 Electron 的沙箱 helper，不要关闭沙箱。

### 启动浏览器版（可选）

```bash
cargo run -- doctor
cargo run -- serve --port 8787
```

打开 <http://127.0.0.1:8787>。数据默认写入 `data/`。`target/`、`data/`、`.cache/` 和 `.runtime/` 均不进入版本控制。

### 可选：制作视频封面

在工作台的导出 MP4 停到想用的一帧，点监视器下的「封面」。填写标题后生成带独立底图、渐变和文字的 `.pcraft`。可在 PhotoCraft 加工或嵌入自己的素材，保存关闭后回 CutBot 点「更新 PNG」。不用模型，不改动原视频或时间线。[封面用法与 AI / 参考风格的后续设计](docs/COVERS.md)。

### 可选：交接到其他剪辑软件

打开工程后，在时间线工具栏点「编辑器交接」，选择目标和格式并准备下载。Premiere Pro 使用 FCP 7 XML 导入时间线，素材链接仍指向原位置。After Effects 可打开通过回读的 AEP，或导入渲染后的透明 MOV。剪映专业版 / CapCut 导入 MP4 作为单个成片素材。界面会显示引擎返回的转换限制，过期 revision 的交接请求会被拒绝。

### 技术验收与媒体代理

打开工程后，在「原生工程」点「技术验收」。可选择一份字幕审阅记录，再开始检查离线素材、成片规格、Alpha、响度、字幕边界和导出警告。队列保留任务状态、报告和取消请求。重启服务时，未完成的任务沿用原超时期限，已测过的相同成片可复用响度结果。

在 FilmCraft 工程卡片中点「重渲成片」，从已保存的 `.fcproj` 重新生成预览和 MP4。保存 EffectCraft 修改后，在 EffectCraft 工程卡片点「同步动效」，同时更新片头、已登记的亮点和成片。任务先验收媒体，再核对工程版本和输入指纹。发布前可取消，服务重启后可复用已验收的媒体。旧产物归档到 `history/revision-*`。

HTTP 用 `POST /api/projects/{project_id}/render-jobs` 提交重渲，用 `POST /api/projects/{project_id}/effect-sync-jobs` 提交动效同步。请求包含 `expected_revision`，可选 `timeout_seconds`，默认 900 秒。对同一路径执行 GET 可查看最近任务，追加任务 ID 可查看指定任务，向任务的 `/cancel` 提交 POST 可取消。成功回执包含工程版本和操作 ID。

工作台的本地样片生成用 `POST /api/project/demo-jobs` 接受同样的样片字段。关闭对话框后任务继续运行，重新打开可查看进度。EffectCraft 动效与完整成片各自保留验收记录，重启后从已有产物接着执行。CuteCube 样片由 `POST /api/project/demo` 提交。

同一个工作区内，FilmCraft、EffectCraft 和 CuteCube 各自允许一个 CutBot 渲染请求占用资源。分别用 `CUTBOT_FILMCRAFT_RENDER_SECONDS`、`CUTBOT_EFFECTCRAFT_RENDER_SECONDS` 和 `CUTBOT_CUTECUBE_RENDER_SECONDS` 设置渲染时限。默认分别为 900、900 和 600 秒，可设置 1–7200 秒。

「导出清单」下载当前工程、素材引用和操作日志的 JSON 包。原生工程和媒体可从相应的下载入口分开保存。CLI 可执行同样的操作：

```bash
cargo run -- project-export PROJECT_ID
cargo run -- qa PROJECT_ID REVISION
cargo run -- media-probe PROJECT_ID REVISION source_video
cargo run -- media-proxy PROJECT_ID REVISION preview_video
```

媒体角色支持 `source_video` 和 `preview_video`。代理以源文件 SHA-256、FFmpeg 版本和编码配置为缓存键，生成后用 FFprobe 核对视频帧数、帧率、起点、时长和音轨存在性。HTTP 用 `GET /api/projects/{id}/media/{role}?expected_revision=REVISION` 探测，向同一路径的 `/proxy` 提交 `expected_revision` 生成代理。读取代理时在查询参数中传入 `expected_revision` 和回执的 `key`。

### 可选：配置本机字幕转写

安装 `whisper-cli`，准备本地模型，设置 `CUTBOT_WHISPER_CLI` / `CUTBOT_WHISPER_MODEL` 后启动。打开「字幕」选择音视频，再明确开始转写。没有本机引擎仍可审阅已有记录；不会自动下载模型或发送音频到云端。详见 [字幕安装与使用](docs/SUBTITLES.md)。

### 可选：启动隔离 CuteCube MCP

另开一个终端：

```bash
# 默认读取 ../CuteCube/cutecube，也可用 CUTECUBE_ROOT 覆盖
./scripts/dev-cutecube.sh
```

该脚本使用 `.runtime/cutecube-data`，不会修改 CuteCube 用户工程或正式数据；CutBot 自动读取其中的本机 token，不打印密钥。在「偏好设置 → 引擎与工具」可显式检查 CuteCube MCP 连通性，不渲染动效或调用模型。「新建样片 → 亮点动效」需先选用途，再确认已核对的模板或 EffectCraft 方案。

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

在「偏好设置 → 测试模型连接」也可选择 Provider、填写模型 ID 并显式测试。详见 [Provider 接入、能力边界与 API](docs/PROVIDERS.md)。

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

# 在 EffectCraft 保存并关闭两个桌面工程后，重渲并同步回 FilmCraft
# 变量取自 demo 输出或 GET /api/bootstrap 中目标工程的 id、revision
cargo run -- sync --project-id "$PROJECT_ID" --expected-revision "$REVISION"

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
covers/<id>/                 可选 .pcraft、取帧记录及各版 PNG
```

`.ecproj` 是可编辑动效源，`.fcproj` 是可编辑时间线源，透明 MOV 是两者之间的渲染边界。人在 EffectCraft 保存后点击“同步动效”，即可从保存的 `.ecproj` 重建 MOV 和**所选工程**的成片。新的 Demo 通过原生检查及 FFprobe 验收后才会默认打开。配乐与音效不会拉长预设；删除音频前会检查所有已登记工程的素材引用。

桌面工作台左侧切工程，上方看监视器和协作记录，下方是通栏时间线／合成。拖动中间分隔条调整上下高度，双击恢复；键盘聚焦分隔条后也可用上下键调整、回车恢复。窄窗口改用工程选择框，不需要横向滚动整页。

工作台可在同一监视器切换 **导出 MP4** 和 **FilmCraft 会话**。MP4 模式标明导出 revision；FilmCraft 模式打开当前工程的预览副本，定时取原生 Program 面板的画面，读取活动序列、播放头、选区和未保存状态。可在 CutBot 播放、暂停、定位；在 FilmCraft 编辑，镜像读取变化。它不是流畅视频流，不传音；最小化、隐藏 Program 或关闭/切换原生工程时可退回 MP4。FilmCraft 的保存只写 `cutbot-preview-*.fcproj`，关闭 CutBot 不会关闭原生窗口或覆盖原件。副本隔离时间线文件，不复制媒体素材。

切到 EffectCraft 合成可查看图层和最近一次渲染的片头预览，并编辑 `CutBot Title` 合成中唯一、未动画化且不受表达式驱动的 `Title` 文字层。写入后读回 `.ecproj`，通过成片验收才提交；旧工程与媒体进 `history/`。

**新建样片 → 亮点动效**：预留 `3–6 秒 / V3`，先选用途再点「查看方案」。如「依次展示三件资源」可选免费模板 `#34`，确认金锭、钻石和铁锭后再生成。九宫格配方默认素材或时长不合适时，可选择 EffectCraft 并输入画面上的提示。它会创建同一 `.ecproj` 内的 `CutBot Highlight` 合成；在 EffectCraft 可改文字和关键帧，保存关闭后用「同步动效」重渲。查找不产生渲染和模型调用，确认方案变化时不悄悄换模板。

**提示词**：条目和修改 revision 存在本机 `prompt-library.json`。选择「填入模型测试」只复制正文到待编辑表单；必须再显式点击调用按钮才会请求已配置的 Provider。不要在提示词内保存密钥。

`POST /api/projects/{project_id}/marker`、`/sync/effectcraft` 和 `/effectcraft/title` 写入都要求 `expected_revision`；改片头还要求 `expected_title`。冲突返回 `409`，不会静默重试或写到另一个工程。媒体与原生视图也按 `project_id` 区分。

**已登记原件仍是交替编辑，不是实时共编。** CutBot 用文件锁协调 Web / CLI / stdio MCP，FilmCraft 和 EffectCraft 的桌面进程不受这把锁保护。执行写入或回同步前，请保存并关闭对应原件；独立的 FilmCraft 预览副本不参与这些写入。协作面板展示已验证的提交，不把副本草稿或模型生成过程算成已修改工程，也不会自行调用模型。[完整编辑器接入与实时变更预览计划](docs/ROADMAP.md#协作工作台--下一步)。

## 验证

```bash
cargo test
cargo test --features provider-bedrock
npm --prefix desktop test
python3 scripts/verify-providers.py
python3 scripts/verify-mcp.py
python3 scripts/verify-projects.py
python3 scripts/verify-demo.py --cutecube
# 先 cargo build --locked，再验收 XML、AEP、透明 MOV 与 MP4
python3 scripts/verify-handoffs.py
# 先 cargo build；FilmCraft bridge 验收需要原生桌面环境
python3 scripts/verify-filmcraft-live.py
python3 scripts/verify-motion.py --cutecube
# 配置本机 Whisper 后，验证真实转写、听审音轨与 SRT
python3 scripts/verify-subtitles.py
```

`--cutecube` 需要先在另一个终端启动 `./scripts/dev-cutecube.sh`（隔离数据目录，不会修改 CuteCube 用户工程）。

验收脚本在 `.cache/acceptance/` 创建隔离项目，真实检查：

- 30fps 项目 180 帧，24fps 项目 144 帧；
- 时间线 clips 数、帧率、原生 JSON、最终视频编码/尺寸/帧数和 AAC 音轨；
- CuteCube 透明片段的精确帧数；
- 人工修改 `.ecproj` 后的回同步、媒体变化和 revision 历史；
- 旧页面写入正确工程、过期 revision 的拒绝、历史工程音频保护、9 秒音频的裁切和验收失败时保留旧产物；
- stdio MCP 的协议协商、工具 Schema、真实原生 inspect 与只读/写入边界。

详见 [验证记录](docs/VERIFICATION.md)。

## 文档

- [项目架构与原理总览](docs/OVERVIEW.md)
- [架构与项目边界](docs/ARCHITECTURE.md)
- [本机字幕审阅、Whisper 配置与导出](docs/SUBTITLES.md)
- [模型 Provider 接入](docs/PROVIDERS.md)
- [外部 Agent / Codex MCP 接入](docs/MCP.md)
- [下一阶段路线](docs/ROADMAP.md)
- [验证记录](docs/VERIFICATION.md)

## 当前边界

- 直接 Provider 支持显式模型调用。外部 Agent 可以通过 stdio MCP 执行首版审阅标记 `EditOp`，模型规划接入见[后续路线](docs/ROADMAP.md)。
- 首版 ASR 只做独立字幕审阅和 SRT，不做词级对齐、说话人分离或自动写入工程；语义检索、自动粗剪和模型 QA 尚未实现。
- 当前 Provider 使用非流式生成；Bedrock 初版仅开放文本 Converse，Vertex 的短期 OAuth token 由部署环境提供；
- 风格预设目前驱动画布、时长、标题、动效与音频增益，还不是完整剪辑决策语言；
- 音频库尚未实现响度、BPM、波形、版权信息和向量检索；
- SQLite 管理工程索引、技术验收、成片重渲、动效同步和本地样片生成任务。工程清单和审计日志使用 JSON/JSONL。
- FilmCraft、EffectCraft 都处于快速发展阶段，应通过 CLI/MCP 隔离版本变化，不要直接手改其工程 JSON。
