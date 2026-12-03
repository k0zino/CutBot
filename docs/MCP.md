# 外部 Agent（Codex / Claude Code）接入

CutBot 支持两条驾驶路径，共用同一套工程状态和原生引擎：

| 模式 | 谁规划 | 模型密钥 | 入口 |
|---|---|---|---|
| 直接 API | CutBot Planner / 调用方 | CutBot 的 Provider SecretRef | `/api/model/generate`、`cutbot-harness model` |
| 外部 Agent | Codex、Claude Code 等 | 由外部 Agent 自己管理 | `cutbot-harness mcp`（stdio MCP） |

外部 Agent 模式不需要把模型密钥交给 CutBot。CutBot 只负责状态、原生工程、执行、验证和 revision。

## 启动

```bash
cd /path/to/CutBot
cargo build
./target/debug/cutbot-harness mcp
```

MCP 使用 **stdio JSON-RPC**，只能由启动它的客户端通过 stdin/stdout 通信。启动时不要向 stdout 打印普通日志；CutBot 已保证外部引擎子进程的 stdin 为 null，避免它们吞掉 MCP 请求字节。

## Codex 配置

桌面版的「偏好设置 → 外部协作 → 连接 Codex」能复制本机的配置，包括程序位置、工程目录与数据目录。连接后，进入工程的「协作与记录 → 交给 Codex」。选视频、写要求，点「准备剪辑任务」，把说明发给 Codex。它提交后回工作台刷新方案并确认导出。

在 Codex 的 MCP 配置中增加：

```toml
[mcp_servers.cutbot]
command = "/absolute/path/to/CutBot/target/release/cutbot-harness"
args = ["mcp"]
```

如果 Codex 使用 JSON 配置：

```json
{
  "mcpServers": {
    "cutbot": {
      "command": "/absolute/path/to/CutBot/target/release/cutbot-harness",
      "args": ["mcp"]
    }
  }
}
```

Claude Code 也可用同样的 `command` / `args`：

```bash
claude mcp add cutbot -- /absolute/path/to/CutBot/target/release/cutbot-harness mcp
```

示例文件见仓库根目录 `mcp.example.json`。

## 工具

| 工具 | 读/写 | 作用 |
|---|---|---|
| `get_rough_cut` | 只读 | 用任务 ID 获取要求、已选技能、素材与样帧位置 |
| `rough_cut_frame` | 只读 | 返回用户提供的视频中的一张 JPEG |
| `propose_rough_cut` | 写方案 | 提交选段，用户确认后才生成工程 |
| `get_project_context` | 只读 | 指定或当前工程、revision、最近操作、引擎状态、Provider 数量摘要 |
| `list_audio_library` | 只读 | 按音乐/音效、关键词、limit 检索本机音频库 |
| `inspect_filmcraft_timeline` | 只读 | 调用 FilmCraft CLI 读取真实 sequence：轨道、clips、标记、帧率 |
| `inspect_effectcraft_project` | 只读 | 调用 EffectCraft CLI 读取合成和图层，返回 `editable_title`（不支持时为 `null`） |
| `add_timeline_marker` | 写 | 向 `.fcproj` 写审阅标记；ticks 为单位，revision 增加 |
| `refresh_timeline_outputs` | 写 | 从指定 `.fcproj` 重建并验收 `preview.png` 与 `final.mp4` |
| `sync_effectcraft` | 写 | 从保存的 `.ecproj` 重渲透明动效并更新 FilmCraft 成片 |
| `set_effectcraft_title` | 写 | 比对 `expected_title` 后修改受支持的片头文字，回读原生属性并重新验收成片 |
| `search_cutecube_animations` | 只读 | 通过本机 CuteCube MCP 搜索模板 |
| `list_model_providers` | 只读 | Provider 配置/能力状态，不返回密钥 |
| `get_operation_log` | 只读 | 最近操作与 revision |

工程写入必须传 `project_id` 和 `expected_revision`。粗剪提案使用任务的 `run_id` 和 `expected_revision`。只有实际剪辑通过检查，才会以 `Actor::Ai` 记入 `operations.jsonl`。收到 MCP 提案不表示 CutBot 调用过模型。

## 推荐调用顺序

```text
get_project_context
  → inspect_filmcraft_timeline / inspect_effectcraft_project
  → 由 Agent 决定操作
  → add_timeline_marker / set_effectcraft_title / refresh_timeline_outputs / sync_effectcraft
  → get_operation_log 确认 revision
```

从 `get_project_context` 的 `project.id` 和 `project.revision` 填入写入参数。例如，对已读取的工程在第 2 秒加一个审阅点：

```json
{
  "project_id": "c26c09ac-fd5b-4c89-b9f2-340a0edfba5c",
  "expected_revision": 2,
  "name": "审阅点",
  "ticks": 508032000000
}
```

`add_timeline_marker` 只接受 ticks，不接受浮点秒。外部 Agent 必须完成精确换算：

```text
ticks = seconds * 254016000000
```

改片头时先从 `inspect_effectcraft_project` 读取 `editable_title`，并把它原样传给 `set_effectcraft_title` 的 `expected_title`，将新文字传给 `title`。如果读回 `null`，用原生编辑器完成修改后再回同步。工作台会显示已提交的文字前后对比，标记亦可定位到实际播放位置。

## 并发与安全

- 改片头、回同步和重新渲染会替换媒体，旧产物留在 `history/`。调用前保存并关闭两个桌面工程；写审阅标记前也应关闭 FilmCraft 桌面工程。
- 当前 MCP 不提供任意 shell、任意文件读写或直接修改 `.fcproj` / `.ecproj` JSON 的能力。
- 不把 Provider 密钥、CuteCube token 或签名 job ID写入工具结果。
- `list_model_providers` 只返回配置状态与能力，不发起付费模型请求。
- 写入操作需要目标工程已处于 `ready`。`revision_conflict` 会通过 `isError: true` 和 `structuredContent.current_revision` 返回；重读并确认变更后再提交，不要自动覆盖。
- 同一数据目录的 Web、CLI 和 stdio MCP 写入受同一文件锁保护；存在进行中的写入时，返回 `data_busy`。锁不会阻止桌面保存。

## 当前边界

这是**语义级外部 Agent 桥**，已覆盖上下文、原生检查、标记、渲染、EffectCraft 回同步和 CuteCube 搜索。[EditOp v1](EDIT_OPS.md) 可由操作者通过 CLI 或本机 HTTP 提交，目前未开放为 MCP 工具，也没有完整撤销/重做或自动模型规划。

## 验证

```bash
cargo build
python3 scripts/verify-mcp.py
```

脚本会：

- 启动真实 `cutbot-harness mcp` 子进程；
- 协商 `2025-06-18` 与 `2025-11-25`；
- 验证 14 个工具、严格 Schema 和 annotations。先运行 `verify-demo.py` 可额外检查隔离样片的原生状态。
- 在隔离数据目录读取空工程与内置音频；
- 在真实 `data/` 工程上调用 FilmCraft / EffectCraft inspect；
- 验证未知参数、未知方法和工具错误的返回形状；
- 验证响应中不出现密钥字段。
