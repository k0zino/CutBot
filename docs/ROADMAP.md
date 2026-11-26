# CutBot 后续路线

## M0 · 已完成：证明控制面与原生工程链路

- [x] Rust 核心、精确 ticks、JSON 工程清单与操作日志；
- [x] FilmCraft `.fcproj` 生成、预览、成片与审阅标记；
- [x] EffectCraft `.ecproj`、关键帧、透明 ProRes；
- [x] CuteCube MCP 搜索、异步渲染、透明轨道；
- [x] 三种风格预设与用户音效/配乐库；
- [x] EffectCraft 修改后的回同步和历史版本；
- [x] CLI、Web 控制台、隔离验收脚本；
- [x] 多 Provider API 层、能力协商、路由、预算、密钥引用与 Mock 合约测试。

## M1 · 把 Demo 变成稳定 harness 内核

优先级最高，先解决状态与执行语义，再接模型。

- [ ] 定义版本化 `EditOp`、批处理、`expected_revision`、幂等键和错误码；
- [ ] 将 JSON 项目索引迁移到 SQLite，保留可导出的 JSON 工程包；
- [ ] 持久任务队列、取消、超时、断点恢复和内容寻址缓存；
- [x] CutBot stdio MCP：工程上下文、FilmCraft/EffectCraft 原生检查、标记、重新渲染、回同步、CuteCube 搜索；
- [ ] FilmCraft / EffectCraft MCP stdio headless 适配器（当前通过稳定的 CLI 边界执行）；
- [ ] 桌面 control-channel bridge，避免 CLI 与 GUI 并发写工程；
- [ ] 原生文件保存事件和外部 revision 检测；
- [ ] 结构化 QA：离线媒体、帧数、Alpha、响度、字幕边界、导出警告；
- [ ] 为 CuteCube、EffectCraft、FilmCraft 设置独立并发与资源预算。

**完成标准**：同一组操作在 headless 和 bridge 路径得到一致原生状态，重复执行不会重复剪辑，崩溃后可恢复。

## M2 · 建立可检索的视频感知层

- [ ] 媒体探测、代理、内容 hash；
- [ ] ASR、词级时间戳、说话人、静音与重复段落；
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
- [ ] 规划上下文预算与工具结果大小上限；
- [ ] 技术 QA 确定性执行，语义 QA 只检查被标记片段；
- [ ] 局部重试、预算控制、操作追踪和 token 统计；
- [ ] 人工审批高风险操作与关键创意节点；
- [ ] 使用同一模型对比“直接 Codex”与“CutBot harness”的总 token、耗时和人工修正轮数。

**完成标准**：长视频、多轮修改与连续剧集任务上，在同等成片约束下展示实测收益，而不是声称固定节省比例。

## M4 · 把风格预设扩展为真正的模板系统

- [ ] 模板输入槽位与素材兼容条件；
- [ ] Hook、平均镜头长度、节奏、字幕、B-roll、动效触发规则；
- [ ] EffectCraft / CuteCube provider bindings；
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

## 明确不做

- 不重写 FilmCraft / EffectCraft 的剪辑与合成引擎；
- 不让模型直接编辑上游私有 Schema；
- 不在没有冲突协议时宣称实时多人协作；
- 不把规则编译器称为大模型 AI 剪辑；
- 不在没有实测基准时宣称固定 token 或速度收益。
