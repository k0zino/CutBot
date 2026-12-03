# 验证记录

## 自动验收

执行：

```bash
cd /path/to/CutBot
cargo check
cargo test
cargo test --features provider-bedrock
npm --prefix desktop test
python3 scripts/verify-providers.py
python3 scripts/verify-mcp.py
python3 scripts/verify-projects.py
python3 scripts/verify-demo.py --cutecube
cargo build --locked
python3 scripts/verify-edit-ops.py
python3 scripts/verify-covers.py
python3 scripts/verify-motion.py --cutecube
python3 scripts/verify-filmcraft-live.py
# 配置本机 Whisper 后（FFmpeg 测试素材需要 Flite）
python3 scripts/verify-subtitles.py
```

本轮结果：

- 默认构建 `40 passed`：18 项 Provider/公共模块测试 + 22 项剪辑、MCP、HTTP、引擎发现、封面、动效策略、提示词库和字幕测试；启用 `provider-bedrock` 时 `41 passed`（Linux）；
- `minecraft-fast`：180 帧、30fps、5 个 clips；加入 CuteCube 后 6 个 clips；
- `clean-explainer`：180 帧、30fps、5 个 clips；
- `cinematic`：144 帧、24fps、5 个 clips；
- 每个项目都有有效 `.fcproj`、`.ecproj`、预览 PNG 和带 AAC 音轨的 H.264 MP4；`ffprobe` 核对画幅、帧率、帧数和透明中间片格式；
- `cinematic` 的 `ROUNDTRIP` 测试真实修改 `.ecproj`，同步后透明 MOV 与成片预览改变，revision 从 2 到 3，旧 MOV 保存在 `history/revision-3/`；
- 全量脚本输出 `pass: true`。

脚本可重复运行，生成与写入测试均用 `.cache/` 下的隔离目录，不覆盖正式 Demo 或用户工程。原生 MCP 检查可只读使用现有工程。

## EditOp v1 · FilmCraft

- Linux x64 用官方 FilmCraft CLI 0.20.1 跑通 `verify-edit-ops.py`：在 24 fps 样片上加标记、裁短视频片段 12 帧，再将它在 2.5 秒处切开。另在同一批次切开未关联的配乐。原来与视频关联的音频保持完整；读回两段 ID、时间线位置及连续的素材范围。切开前后工程名称和总时长不变，重渲染的 MP4 通过编码、音轨和帧数检查。
- 同一批次跨 CLI / HTTP 重试只返回原回执。过期 revision、错误序列或片段边界、片段端点或非整帧切点、重复键换内容均被拒绝。素材缺失导致渲染失败时，原件、媒体、工程清单和日志保持不变。
- 同一 24 fps 样片通过本机 HTTP 从关联视频片段的开头裁掉 6 帧。回读确认时间线起点和素材入点各推进 6 帧，片段结束点、相邻片段、关联音频和序列总时长保持原值。新导出的 MP4 通过帧数、编码和音轨检查。CLI 使用同一批次重试返回原回执。
- `cargo check`、58 项 Rust 测试、三档样片的 `verify-demo.py` 和 `verify-projects.py` 均通过。EditOp 未做 Windows / macOS 实机验收。

## AI 粗剪联调

### 30 秒实拍短片《夜航》（2026-12-04）

- Codex 从国际空间站拍摄的 [Walking On Air](https://commons.wikimedia.org/wiki/File:Walking_On_Air.webm) 和 [NEOWISE](https://commons.wikimedia.org/wiki/File:NEOWISE_from_the_International_space_station.webm) 中预先整理了四段视频，指定从雷暴和城市灯火过渡到极光与晨光，全片正好 30 秒。
- 通过 CutBot 的本机接口调用 OpenCode Go 的 `deepseek-v4.1-flash`。第一份方案未通过校验，时间线没变，旧报错无法确定原因。提高输出上限后，用同一要求重新发起请求。第二次生成了有效方案，用了 1,334 个输出 token，超过旧上限 1,024。
- 模型看截图后选了四段，按 30 fps 计，分别是素材 4 的第 0–179 帧、素材 3 的第 60–239 帧、素材 1 的第 40–309 帧、素材 2 的第 90–359 帧。确认后从 FilmCraft 回读，切点吻合。
- Codex 另做中文片名、说明文字和立体声配乐，通过 FilmCraft CLI 加到独立轨道，再让 CutBot 刷新导出。工作台的「AI 粗剪」没有自动完成这些步骤。
- 分享版 MP4 为 1280 × 720，画面和声音均为 30.000 秒。解码后把全部 900 帧缩小，与工程导出逐帧比对。第 6、12、21 秒切换前后的画面与选段相符，音频与原配乐对齐。此例没有口播。

### 桌面工作流复测（2026-12-04）

- 在空白的 Linux 桌面配置中添加 OpenCode Go，测试了管理模型、切换模型和删除服务。文字模型只在聊天中可选。测试时将凭据目录放在临时内存盘，服务删除后清理测试环境。
- 在工程 A 里用真实的 `deepseek-v4.1-flash` 给两句话的口播稿配画面。本机手动导入两段由壁纸生成的静音视频，助手接收一张雷暴缩略图。用户提出「强烈画面 1 秒、安静画面 3 秒」，再让助手总结技能，改名后保存。
- 工程 B 起初无对话、未选技能。勾选该技能后，助手整理出简短要求。模型从两段素材中先取雷暴 30 帧，再取星空 90 帧。确认后 FilmCraft 回读通过。成片 960 × 540、30 fps、120 帧。将成片与原选段逐帧缩至 48 × 27 比对，RGB 平均绝对误差每帧小于 2.4（0–255）。勾选导出后总结，收到技能草稿，关闭后技能库没有多出条目。
- 另用桌面「交给 Codex」准备任务。Codex 在本机通过 stdio MCP 读取两张真实样帧，提交星空 2 秒、雷暴 1 秒。用户确认步骤由界面测试执行，导出 90 帧，逐帧比对通过。没有替用户修改 Codex 的配置或登录账号。
- 自动化回归用本机模拟服务验证对话隔离、版本冲突、未选技能不发送、待确认方案及技能原文留存。桌面测试验证设置持久化、密钥文件权限、删除和服务列表脱敏。测试素材不含真实口播，不能据此判断口播对齐或真实拍摄素材的剪辑质量。

### 早期接口和抽帧测试

- Linux x64 使用 FilmCraft CLI 0.20.1 和真实 OpenCode Go 的 `gemini-decision-1`，上传三段带音频的红、绿、蓝 MP4。模型根据九张样帧选中素材 3 → 1。确认后回读 FilmCraft，两个选段及其关联音轨吻合。导出的 960 × 540 H.264/AAC MP4 为 30 fps、92 帧，并从实际成片抽帧确认先蓝后红。
- `python3 scripts/verify-rough-cut.py` 使用本机合约端点核对 Decision 请求、样帧、确认门槛、revision 冲突、源文件变化与幂等重试，也检查外部 Agent 提交入口。真实账户复测使用 `python3 scripts/verify-rough-cut.py --opencode-go`，需要预先配置 `OPENCODE_GO_API_KEY`，会显式发起一次模型调用。
- Chromium 使用同一个本机合约端点通过上传、审核选段缩略图、确认导出和协作记录界面。全静音素材也生成了通过媒体验收的 MP4。
- 同一组三段合成素材，用 OpenCode CLI 调用 `deepseek-v4.1-flash`，把九张 JPEG 样帧作为附件。模型返回素材 3 → 1，两段各取第 30 至 59 帧。方案走 CutBot 的外部 Agent 入口提交，原生工程回读、两条伴音片段和 60 帧 MP4 均通过检查。
- 抽帧回归用一条三秒、30 fps 的蓝色视频，在第 30 至 34 帧加入红色。旧算法取第 15、45、75 帧，三张样图全蓝。现在会检测到两个切点，补取红色第 32 帧，并把第 30 至 35 帧前的估计范围放进请求。离线测试解码了实际发送的截图。
- 按帧复查看到第 34 帧是红色、第 35 帧是蓝色。不存在的素材或越界帧会被拒绝，替换过的源文件也不能用来生成新的复查截图。该回归使用本机合约端点，无付费模型调用。
- 对 24 fps、30000/1001 fps 和 60 fps 的合成素材，在变色范围的前后各取一帧核对了画面。镜头检测和复查使用同一套 30 fps 帧编号。旧版粗剪任务还能读出原有截图列表。
- 工作台的自主选段用本机模拟视觉模型验收。第一轮请求复看素材 1 的第 29、30 帧，第二轮实际收到蓝、红两张图片，返回第 30 至 34 帧的剪辑清单。确认后从 FilmCraft 回读切点和项目版本，导出的 MP4 共五帧，抽帧确认是红色。越界复看只产生一次模型请求。
- 配置本机 Whisper 后，`python3 scripts/verify-rough-cut.py --dialogue` 用合成对白验证真实转写。模拟模型接口收到识别出的对白和帧号，任务目录没有留下临时音频，剪辑方案里不保存对白全文。
- Chromium 实测在工作台选中自主选段模型、上传视频、看到「模型补看了 2 帧」、确认剪辑并取得 MP4 下载入口。

## Windows x64 与编辑器交接

- Windows 11 x64 使用 Rust 1.100.1 GNU 与 Node.js 22.23.1，`cargo check --locked`、47 项 Rust 测试和 3 项桌面核心测试通过。Electron 45.5.0 解包版能打开工作台、进入交接窗口并准备 MP4 下载。打包产物、缓存及临时目录在 `target/`。
- 官方 FilmCraft 0.20.1、EffectCraft 0.25.1、PhotoCraft 0.23.1 便携版放入隔离的 MSI 默认目录布局。无需给引擎配置 `PATH` 或手工覆盖，`doctor` 都报告 `native_install`。使用 FFmpeg / FFprobe 9.1 验收三样片的 180 / 180 / 144 帧、AAC、透明片头和片头回同步；PhotoCraft 也通过第 150 帧取帧和 PNG R2 验收。
- `python scripts/verify-handoffs.py` 验证四种文件的下载、过期 revision 拒绝，以及交接前后原生工程、日志与媒体的字节一致性。XML 和 AEP 由对应引擎回读，MOV 和 MP4 来自已验收的渲染。
- Premiere Pro 26.3.2 导入 XML 后打开了 6 秒的多轨序列。PR 导出回传 XML，FilmCraft 回读到 24 fps、144 帧、4 个已链接素材及相同的 5 个片段边界，转换报告列出 3 个被跳过的效果条目。
- After Effects 26.3 打开 AEP，读到 960×540、24 fps、4 秒的 `CutBot Title` 合成及两个独立文字图层。AE 另存后的回传文件通过 EffectCraft 预检，报告 6 个发光选项和 2 处文字样式存在转换损失。
- 剪映专业版 11.5.0 的交付文件通过 MP4 下载和媒体验收。剪映应用内的草稿导入仍待验证。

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
- CuteCube 配置本身不亮绿灯；认证探测成功后显示已连通，服务停止后再次检查显示未连通；
- 两份原生工程已按文件列出，可打开或下载；
- 首次生成样片后有两个内置音频；缺少 FFmpeg 时可正常打开偏好设置；
- 历史工程切换，预览首图、下载、标记操作跟随所选工程；旧 revision 提示冲突；
- 筛选音频库及切换审阅工程不重置已选配乐；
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

`python3 scripts/verify-projects.py` 用真实原生引擎复现并验证：

- A 使用两条 9 秒音频，配乐和从 0.5 秒开始的音效都被裁到 6 秒结束；`final.mp4` 为 180 帧；
- 生成 B 后，A 的媒体仍可按 ID 读取，A 页的标记只出现在原生 A 时间线；相同旧 revision 的标记、回同步都被拒绝；
- B 为默认工程时仍不能删除 A 的配乐和音效；未用音频可删；
- FFprobe 故障时新工程不会被激活，回同步不会推进 revision，旧四份媒体保持不变；
- stdio MCP 能重渲染非默认历史工程并保留旧产物，再用旧 revision 回同步会被拒绝；
- 原生时间线读出与 CLI 一致；Web 和 MCP 改片头可读回同一原生文字，只有目标工程的成片和 revision 改变；
- 不符的原文字被拒绝；FFprobe 故障时暂存的 `.ecproj` 不发布，原工程、媒体和 revision 不变。

## Electron 桌面包回归

- `npm --prefix desktop test`：Rust 绑定动态回环端口，带会话头才能读页面和 bootstrap；关闭启动管道后端口释放。Rust 单测还检查 HTTP 请求断开不会取消已接受的写入。
- 打包版复现「素材库 → 导入音频」弹窗遮罩在系统关闭按钮前断开的亮块。修复后截取含原生按钮的实际 Linux 窗口：深色与浅色主题下，网页标题栏和原生按钮区底色相同，只有内容区变暗；弹窗打开时页面标题栏控件不能被点击。普通 Firefox 无窗口按钮覆盖，仍用整页弹窗遮罩；同时验证了窄窗底部导航和偏好设置。
- Linux x64 打包版在启用沙箱的情况下用 Playwright 验证过：播放、拖动、全屏与 MP4 / `.ecproj` 下载；音频导入、筛选、试听和引用保护；切换工程、原生时间线定位、写标记、回同步和改片头。
- 测试通过一个隔离的 stdio MCP 客户端提交片头修改和审阅标记，工作台自动跟上真实 revision；文字差异、标记和 1.5 秒处播放头一致。没有发起模型请求，也没有改动原有工程。
- 在 1440、1280、940、780、390、320px 宽度验收工作台，无整页横向溢出。桌面时间线铺满编辑区，可鼠标拖动或键盘调整／复位上下分隔；小窗滚动轨道时刻度保持可见。拖动不写工程，标记弹窗取消不写入，确认后读回原生标记。
- 动效方案确认、提示词创建/重载/搜索/修改/删除及填入模型测试也已验证（无 `/api/model/generate` 请求）；关闭工作台后私有端口释放。

## 动效策略与 FilmCraft 会话

- `verify-motion.py --cutecube` 在隔离的 CuteCube 服务上读到 #34 三件默认资源；拒绝被篡改的确认方案，真实渲染后验证原生 `V3 / 3 秒 / 74 帧` 和 180 帧成片；素材存入自己的工程。九宫格匹配超出槽位，改用 `CutBot Highlight`；脚本用 EffectCraft 修改文字后读回、同步并保留旧 MOV。无 `--cutecube` 时可验证目录不可用仍有可编辑提示。
- `verify-filmcraft-live.py` 在 Linux 桌面上启动 FilmCraft `0.20.1`：核对真实 Program 像素、双向播放位置、帧对齐、原生选区、未保存变更、只保存副本、旧 revision 拒绝和 Save As 断开。关闭 CutBot core 后原生编辑器仍响应。测试中的连续 HTTP 取帧 4 张约 1.15 秒；工作台特意节流，这不是视频流。本机 Snap 的音频输出未通过校验（原生进程报告无可用输出设备），镜像本身不传音。
- 打包版工作台实测在会话镜像中用进度条和协作标记定位，随后在 FilmCraft 停用片头，画面和轨道都变更且显示「未保存」；切到其他工程使用其 MP4，另存为后回退 MP4，不推进注册工程 revision。

## 引擎发现与 PhotoCraft 封面

- 不设置 `*_CLI` / `*_DESKTOP`，使用 `PATH=/usr/bin:/bin`：`doctor` 实跑 FilmCraft Snap `0.20.1`、EffectCraft 工作区 `0.25.1`、PhotoCraft Snap `0.23.1`；Linux 桌面偏好设置显示对应版本与来源。用隔离 HOME 验证新打包版创建 `~/CutBot/workspace`，并找到不在 `PATH` 上的 `~/.local/bin/effectcraft-cli`。测试了错误显式覆盖不会被忽略、无 FFmpeg 的新工作区仍可查询状态。macOS / Windows 的安装路径有查找实现，尚未跑真实安装验收。
- `verify-covers.py` 在隔离工程对比第 150 帧解码像素与 `.pcraft` 底图，读回独立的标题、渐变和帧图层；PhotoCraft 改字后发布 PNG R2，旧 PNG、MP4、`.fcproj`、`.ecproj` 和原剪辑 revision 不变。跨工程读取、过期 revision、越界时间和损坏的封面均失败，不发布新 PNG。
- Linux x64 沙箱解包版通过显示封面、原生打开 `.pcraft`（真实 PhotoCraft 窗口内可见中文和三个图层）、两种文件下载、更新 PNG、重新打开页面及 320–1280 px 布局检查。未调用模型或远程素材服务。

## 本机字幕验收

- FilmCraft Snap `0.20.1` 能列出 `transcript.generate`；在隔离媒体上执行返回 `built without the whisper feature`，因此没有使用它冒充成功的转写。
- `verify-subtitles.py` 用真实 whisper.cpp `v1.8.3` 和多语种 `ggml-base-q5_1` 识别带背景音、数字和专名的合成语音 MP4。模型把 “twelve” 听成了 “well”；保存人工修订后，原始听写仍相同，FFprobe 独立解析导出的 SRT，各段开始时间与时长对应已保存的 revision。
- 验证延迟开始的 MP4 音轨没有丢失前置时间、WAV Range、错误媒体和超长拒绝、旧 revision 冲突、关闭重开及未装模型时继续编辑；源文件未变，未发布额外剪辑工程。
- Linux 沙箱桌面包装版使用公开中文语音实测：选第二句点听，播放器到指定结束位置停下；改字、保留原始繁体听写，通过原生下载保存 SRT，重载后仍可审阅。未发起外部请求或 Provider 调用；320–1380px 无整页横向溢出。另修复了 whisper.cpp JSON-full 的中文 token 偶发非完整 UTF-8 导致整次转写报错，并留单测。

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
- `tools/list` 返回 11 个工具，名称唯一，全部为严格 object Schema；
- 隔离数据目录下 `get_project_context` 返回空工程、引擎状态和 Provider 摘要；
- `list_audio_library` 可查询空工作区，也能按类型和关键词检索已登记的测试音效；
- 写入工具 Schema 必填 `project_id + expected_revision`；缺参数或指定不存在的工程会被拒绝；
- 未知方法返回 JSON-RPC `-32601`；
- 在真实 `data/` 工程上调用 FilmCraft / EffectCraft inspect，返回真实 sequence 与 activeComposition；
- 工具结果不包含密钥字段。

另外修复了一个实际 MCP 问题：启动时 FFmpeg 生成 Demo 媒体继承 stdin，吞掉第一行 MCP 请求的首字节。所有外部引擎子进程现在显式 `stdin(Stdio::null())`，并有新建数据目录的 stdin 回归。

## 尚未覆盖

- 已在 Linux 自动化环境操作真实桌面窗口；未验收其他平台的窗口管理、系统音频与原生安装套件；
- 未做 CLI 与 GUI 同时写同一项目的并发测试，因为当前明确不支持这种用法；
- 未测试所有 CuteCube 付费模板、所有 EffectCraft 效果和真实摄影素材；
- 粗剪质量待用真实素材验收，包括短暂高光、对白切点、镜头选择和节奏。长素材和 token 效益也待验证；
- 未进行响度听感、跨平台安装包和长期渲染压力测试。
