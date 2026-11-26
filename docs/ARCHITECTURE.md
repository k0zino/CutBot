# CutBot Harness 架构

## 1. 核心判断

CutBot 应该是**剪辑意图与执行的控制面**，不是第四个画面引擎，也不是把自然语言直接拼成 FFmpeg 命令的脚本生成器。

三个外部项目承担不同职责：

| 项目 | 权威状态 | 在 harness 中的职责 |
|---|---|---|
| FilmCraft | `.fcproj` | 多轨时间线、精确剪辑、混音、标记、最终画面 |
| EffectCraft | `.ecproj` | 可编辑合成、文字、图层、关键帧、效果 |
| CuteCube | 模板参数和渲染任务 | Minecraft 动效目录、参数 Schema、透明素材生产 |
| CutBot | `project.json + operations.jsonl` | Brief、模板、素材、上下文、编排、revision、验收 |

最重要的边界是：**每个状态只能有一个权威写入者。** CutBot 不复制一套轨道和图层再试图双向猜测合并，而是保存原生工程引用，并通过引擎命令操作它们。

## 2. 为什么选 Rust

当前不需要重写编解码器，Zig 的底层开发优势不是主要收益。Rust 更适合现阶段：

- 与 FilmCraft、EffectCraft 的时间模型和工程语义一致；
- Tokio 负责异步渲染任务和进程；
- Serde 负责严格、可版本化的项目与操作 Schema；
- Axum/Reqwest 负责本地控制台和 MCP；
- 后续可在协议稳定后选择复用 Rust crate，而不是现在绑定 alpha 版本内部 API。

第一版刻意采用 **CLI/MCP 进程边界**，不直接链接 ArtCraft crate，也不直接改写 `.fcproj` / `.ecproj` 内部 JSON。这样引擎 Schema 迁移仍由原引擎负责。

## 3. 时间与操作模型

CutBot 与两个引擎使用同一整数时间基：

```text
TICKS_PER_SECOND = 254_016_000_000
```

剪辑位置、时长、帧数和标记在边界内使用整数 ticks；浮点秒只允许出现在 UI 或视觉属性的输入边界。24fps、30fps 和 NTSC 比率由 `RationalRate { num, den }` 表示。

后续模型不应输出脚本，而应输出有版本条件的操作：

```json
{
  "project_id": "uuid",
  "expected_revision": 17,
  "idempotency_key": "intro-title-v3",
  "actor": "ai",
  "ops": [
    {
      "engine": "filmcraft",
      "command": "markers.add",
      "params": {"target": "program", "time": 508032000000, "name": " Hook"}
    }
  ]
}
```

执行器负责：

1. 校验项目 revision 与操作 Schema；
2. 选择 headless CLI 或活动桌面 bridge；
3. 原子执行或明确记录部分结果；
4. 读取 `sequence.inspect` / `get_comp` 验证实际状态；
5. 追加操作日志并生成新的 revision；
6. 只把变更摘要和失败点反馈给模型。

## 4. 原生工程往返

当前链路：

```text
Brief + StylePreset
        │
        ▼
EffectCraft commands → title.ecproj → title-alpha.mov (ProRes 4444)
        │                                      │
        │                                      ▼
        └──────────────────────────────→ timeline.fcproj
                                               │
                                               ├─ preview.png
                                               └─ final.mp4
```

- `.ecproj` 始终是动效的可编辑源；
- `.fcproj` 始终是时间线的可编辑源；
- MOV 是可再生的中间产物，不作为动效事实来源；
- 人修改并保存 `.ecproj` 后，`sync` 重渲 MOV，再从当前 `.fcproj` 重建输出；
- 被替换的媒体进入 `history/revision-*`；
- 操作日志记录同步，而不是重建或覆盖人的原生工程。

当前是**交替编辑**。CLI 与桌面同时写同一文件仍有最后保存者覆盖风险。正式的实时路径：

```text
CutBot → MCP bridge → 唯一活动的 FilmCraft / EffectCraft 桌面会话
```

桌面 bridge 返回同一份 UI 与引擎状态；headless CLI 用于无人值守生成、CI 和批处理。

## 5. 风格模板应该逐步成为剪辑 DSL

当前 `presets/*.json` 已包含：

- 画布、精确帧率、时长；
- 标题、颜色、字号、Glow；
- 节奏标签；
- 音乐与音效增益；
- 字幕风格标签；
- 配乐与音效检索标签。

下一阶段不应继续堆视觉字段，而应扩展为可校验的剪辑决策模板：

```text
metadata / inputs / compatibility
canvas / pacing / assembly
caption / motion / audio
provider_bindings / export / qa
```

例如：

- `assembly.max_average_shot_seconds` 控制平均镜头长度；
- `assembly.hook_duration` 控制开头；
- `caption.max_chars_per_line` 控制字幕；
- `motion.rules[]` 决定何时调用 EffectCraft 或 CuteCube；
- `audio.ducking` 和 `music.mood` 决定音乐处理；
- `qa.required[]` 定义该风格必须通过的检查。

模板只声明约束和默认策略，具体片段仍由素材分析与模型决策产生。模板编译后必须变成普通原生操作，人可以在引擎中继续调整。

## 6. 音效与配乐库

Demo 已实现本机文件、分类、标签、搜索和引用。正式数据结构建议补充：

```text
AudioAsset
├─ identity: content hash / file size / duration
├─ technical: sample rate / channels / loudness / peak / BPM
├─ semantics: mood / genre / energy / instrumentation / embeddings
├─ editorial: tags / favorite / usage count / cue ranges
├─ rights: source / author / license / attribution
└─ storage: managed copy or external reference
```

关键原则：

- 用内容 hash 去重，而不是文件名；
- 标签检索与音频特征分析异步生成并缓存；
- 工程引用 library ID，同时记录快照，防止用户改库后静默改变旧工程；
- 删除前做引用检查；
- 配乐选择返回少量候选和原因，不把整个音频目录塞给模型；
- 音效可按 `whoosh / click / impact` 与时间点匹配，配乐还需支持 remix、ducking 和响度目标。

## 7. CuteCube 适配

现有 CuteCube MCP 提供五个领域工具：

- `list_animations`
- `get_animation`
- `list_animation_assets`
- `render_animation`
- `get_render_status`

CutBot 复用其参数校验、授权、渲染队列和本地导出，不复制动效实现。渲染结果作为带 provider、template ID、job ID、帧数和 ticks 的 Artifact 进入 FilmCraft。

token 仅从环境变量或本机 token 文件读取，不写入项目、操作日志或 API 响应。付费模板仍由 CuteCube 自己判断是否允许导出。

## 8. 面向模型的上下文设计

真正节省 token 的部分应是独立的 `ContextBuilder`，而不是让模型读取完整 `.fcproj`：

```text
get_project_context(task)
├─ Brief 与硬约束
├─ 紧凑项目摘要
├─ 与任务有关的 transcript / shots / markers
├─ 当前 native revision 与未解决 QA
└─ 上次操作的 diff
```

建议工具保持在语义层：

```text
search_moments
get_transcript_range
get_timeline_summary
inspect_segment
apply_edit_ops
render_preview
run_qa
sync_native_project
```

模型只获取当前任务需要的最小证据。完整转写、媒体分析、2000 clips 的 JSON 和渲染日志都留在 Artifact Store，通过句柄和局部查询访问。

## 9. 存储、任务与安全

Demo 使用原子替换 JSON + JSONL，便于检查和调试。正式版本建议：

- SQLite/PostgreSQL：项目、revision、素材索引和任务状态；
- 内容寻址 Artifact Store：分析、代理、预览、渲染缓存；
- 持久任务队列：ASR、CuteCube、EffectCraft、FilmCraft 分离并发限制；
- `expected_revision + idempotency_key` 防止重复和过期操作；
- 文件监视或 bridge 事件，把人的外部保存纳入 revision；
- 所有引擎命令使用参数数组，不经过 shell 拼接；
- 本地 API 只暴露已登记 Artifact，不提供任意路径读取；
- 限制上传体积与格式，密钥不进入日志；
- MCP 只监听 loopback，并给 agent 配置最小读写根目录。

## 10. 模型 Provider 控制面

模型 API 接入已独立为 `cutbot_harness::providers` 公共模块，不依赖剪辑引擎：

```text
ModelRequest / ModelResponse
        │
ProviderRegistry ─ capabilities / concurrency / timeout
        │
ProviderSession ─ retry / redaction / RunBudget
        │
Protocol Adapters / Optional Bedrock SDK
```

支持 OpenAI Responses、OpenAI-compatible、Anthropic、Gemini、Ollama、Azure、Vertex，以及可选 Bedrock Converse。密钥通过 `SecretRef` 引用环境变量或文件；错误脱敏；Provider 配置状态不会触发付费请求。任务路由默认禁止跨 Provider fallback，避免私有上下文被静默转移。

详细协议、配置和当前能力边界见 [PROVIDERS.md](PROVIDERS.md)。Provider 返回结构化内容后，仍需经过前述 EditOp 校验与原生执行，不能把模型文本响应当成剪辑成功。

外部 Agent 模式（Codex/Claude Code）通过 `cutbot-harness mcp` 的 stdio MCP 接入。此路径由外部 Agent 负责规划与模型凭据，CutBot 负责工程上下文、原生 inspect、标记、渲染、EffectCraft 回同步和 revision。工具与安全边界见 [MCP.md](MCP.md)。两种模式共享同一套原生工程和操作日志，区别只在“谁规划”。

## 11. 调研基线

本机源码与文档：

- CuteCube：`~/Code/CuteCube/cutecube`，commit `282d213d5bf4ef8c2d7c211cb966b3a6ecc5b66c`；重点参考 `studio/MCP.md`、`mcp-http.mjs`、`mcp-animation-tools.mjs`。
- FilmCraft：`~/Code/artcraft/filmcraft`，reference commit `2d1d1b6920cf14c166e1b2bc73ba8208def150c9`；重点参考 `docs/agents.md`、`control-protocol.md`、`project-files.md`、`architecture.md`。
- EffectCraft：`~/Code/artcraft/effectcraft`，reference commit `59aed45057561ff2ca0e3c27ab849eebbfaf71dc`；重点参考 `docs/agents.md`、`control-protocol.md`、`mcp.md`、`architecture.md`。

运行验证版本：FilmCraft CLI `0.20.1`，EffectCraft CLI `0.25.1`。参考源码使用稀疏克隆，只作协议调研，不复制或修改上游代码。

上游链接：

- <https://github.com/storytold/filmcraft>
- <https://github.com/storytold/effectcraft>
