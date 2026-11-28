# CutBot 后续路线

## M0 · 已完成：证明控制面与原生工程链路

- [x] Rust 核心、精确 ticks、JSON 工程清单与操作日志；
- [x] FilmCraft `.fcproj` 生成、预览、成片与审阅标记；
- [x] EffectCraft `.ecproj`、关键帧、透明 ProRes；
- [x] CuteCube MCP 搜索、异步渲染、透明轨道；
- [x] 三种风格预设与用户音效/配乐库；
- [x] EffectCraft 修改后的回同步和历史版本；
- [x] CLI、Web / Electron 共用工作台、隔离验收脚本；
- [x] 多 Provider API 层、能力协商、路由、预算、密钥引用与 Mock 合约测试。

## M1 · 把 Demo 变成稳定 harness 内核

优先级最高，先解决状态与执行语义，再接模型。

- [x] 现有工程写入口绑定 `project_id + expected_revision`，数据目录跨进程写锁和冲突错误码；
- [x] 预设导出裁切配乐和音效，校验原生时间线与成片帧数、帧率、编码和音轨；
- [ ] 定义版本化 `EditOp`、批处理和幂等键；
- [ ] 将 JSON 项目索引迁移到 SQLite，保留可导出的 JSON 工程包；
- [ ] 持久任务队列、取消、超时、断点恢复和内容寻址缓存；
- [x] CutBot stdio MCP：工程上下文、FilmCraft/EffectCraft 原生检查、标记、重新渲染、回同步、CuteCube 搜索；
- [ ] FilmCraft / EffectCraft MCP stdio headless 适配器（当前通过稳定的 CLI 边界执行）；
- [x] FilmCraft 预览副本的 control channel：Program 取帧、选区与传输控制，原件不进入双写；
- [ ] 为原件建立 native 写入租约及版本冲突协议，再开放会话内的持久剪辑命令；
- [ ] 原生文件保存事件和外部 revision 检测；
- [ ] 结构化 QA：离线媒体、帧数、Alpha、响度、字幕边界、导出警告；
- [ ] 为 CuteCube、EffectCraft、FilmCraft 设置独立并发与资源预算。

**完成标准**：同一组操作在 headless 和 bridge 路径得到一致原生状态，重复执行不会重复剪辑，崩溃后可恢复。

## 协作工作台 · 下一步

桌面工作台同窗查看已保存的原生时间线、EffectCraft 合成和导出媒体，也能镜像独立 FilmCraft 预览副本的活动 Program 面板。已验证工程身份、选区、播放位置、未保存画面和只写副本的保存。外部 Agent 的已验证提交进入协作记录；镜像草稿不是提交。

1. **先打通唯一写入会话**：原件接入前要求单写入者租约。CutBot 操作应让原生会话原子核对 `project + sequence + native_revision` 再应用，并暴露保存结果。FilmCraft 的 `--control` / CLI `--bridge` 与 EffectCraft 的 `--bridge` 目前是控制接口，不能直接嵌入；已验证的监视器请求是 PNG 采样，不传音，也不能当作原子命令。切换或断连时撤掉原件写入权限；不允许 headless 同时保存。
2. **流畅画面和编辑仍由上游提供**：优先评估独立的 Program 输出（需要帧时序和音频同步），或用户授权的独立监视器窗口采集。FilmCraft / EffectCraft 的官方 [FilmCraft WASM](https://github.com/storytold/filmcraft/blob/main/docs/web.md) / [EffectCraft WASM](https://github.com/storytold/effectcraft/blob/main/docs/web.md) 可另外验证本地素材、媒体重连、原生保存、播放和单写入者；达标再集成，不硬贴窗口，也不重写剪辑器。
3. **把 AI 建议和实际执行分开画**：仅在用户明确发起工作流后，展示结构化事件「提议 → 待确认 → 应用中 → 已验证 / 失败」。事件带 `run_id`、`actor`、`project_id`、基线 revision、目标轨道/图层与整数 ticks；提议用虚线区域，不改变真实时间线。成功后再标亮受影响范围和新 revision，提供同一播放位置的修改前后画面对照；失败仍保留旧版本。不展示模型内部推理、凭据或原始请求。

**验收**：演示人在 FilmCraft 保持活动工程时，Agent 提议一个指定片段的改动，人在 CutBot 确认，唯一写入会话执行，CutBot 回读并显示差异；另一工程和旧 revision 不受影响。先在隔离工程通过并发保存、断连和验收失败测试，再开放写入。

## M2 · 建立可检索的视频感知层

- [ ] 媒体探测、代理、内容 hash；
- [x] 短素材本机 ASR 与字幕首版：实测 FilmCraft Snap `transcript.generate` 无 Whisper 编译特性，改用独立 whisper.cpp；保留原始听写并支持分段复听、修正和 SRT 导出，不写原生工程；
- [ ] 词级时间戳、说话人、静音与重复段落；更长媒体、可取消任务及只重跑变更区间；如接入第二套 ASR，仅显式复核所选可疑段，预算独立，默认不升档；
- [ ] 镜头分段、关键帧、OCR，可选对象与动作标签；
- [ ] Artifact 版本、分析配置和缓存失效；
- [ ] `search_moments` 与按时间范围检索；
- [ ] 全局摘要 + 局部证据的 `ContextBuilder`。

**完成标准**：模型无需读取完整视频、完整转写或完整工程 JSON，即可完成选段和局部修改。

## M3 · 接入模型规划器与反馈闭环

```text
Brief → Planner → EditOps → Schema/Revision 校验
     → Native Execution → Preview/QA → Focused Repair
```

- [ ] 将已接入的 Provider 规划输出接入执行内核：模型只生成 `EditOps`，不生成执行脚本；
- [x] 本机提示词库支持分类、搜索、revision 条件更新和显式填入测试表单；保存与加载不执行；
- [ ] 工作流绑定提示词具体 revision、变量与稳定回溯；
- [ ] 规划上下文预算与工具结果大小上限；
- [ ] 技术 QA 确定性执行，语义 QA 只检查被标记片段；
- [ ] 局部重试、预算控制、操作追踪和 token 统计；
- [ ] 人工审批高风险操作与关键创意节点；
- [ ] 使用同一模型对比“直接 Codex”与“CutBot harness”的总 token、耗时和人工修正轮数。

**完成标准**：长视频、多轮修改与连续剧集任务上，在同等成片约束下展示实测收益，而不是声称固定节省比例。

## M4 · 把风格预设扩展为真正的模板系统

- [x] 首个可验证亮点槽位 `V3 / 3–6 秒`：先查明确用途和时长的免费 CuteCube 模板，人工确认默认素材；不适合时生成 EffectCraft 可编辑提示；
- [ ] 扩展多槽位、素材兼容条件、自定义素材/配方和版本化模板绑定；
- [ ] Hook、平均镜头长度、节奏、字幕、B-roll、动效触发规则；
- [x] 已验收 MP4 取帧、PhotoCraft 图层封面及 PNG 快照回同步；
- [ ] 封面提案：从本机素材库找图，缺项才可选生成；审批后落到可编辑图层，UI 区分源图与生成图；
- [ ] 从获授权的参考抽取构图与排版规则，不把参考图或视频本身打进风格包；
- [ ] 横屏、竖屏与平台导出变体；
- [ ] 模板版本、迁移、预览和用户复制修改；
- [ ] 模板编译结果全部保持原生可编辑。

首批建议只做三类可验证场景：口播知识、游戏切片、播客高光，避免直接追求“任何视频”。

## M5 · 完整音频工作台

- [ ] 响度、峰值、BPM、能量和波形分析；
- [ ] 音乐 mood / genre / instrumentation 标签；
- [ ] 内容 hash 去重、收藏、使用记录和引用检查；
- [ ] 版权、作者、来源和署名信息；
- [ ] 音乐 remix、自动 ducking 与平台响度目标；
- [ ] 候选音频局部试听与按原因排序。

## 安装与分发

- [x] 启动时自动发现 FilmCraft / EffectCraft / PhotoCraft，显示版本、来源和无法运行的状态；不需要时不装可选组件；
- [ ] 验收 Linux / Windows / macOS 的实际官方安装路径、文件可见性、原生打开与导出；
- [ ] 首次启动引导用户按需安装，继续由上游或系统更新。离线包另评估；不默认内置全部编辑器。见[引擎安装与更新](ENGINES.md)。

## 明确不做

- 不重写 FilmCraft / EffectCraft / PhotoCraft 的剪辑、合成与图层编辑引擎；
- 不让模型直接编辑上游私有 Schema；
- 不在没有冲突协议时宣称实时多人协作；
- 不把规则编译器称为大模型 AI 剪辑；
- 不在没有实测基准时宣称固定 token 或速度收益。
