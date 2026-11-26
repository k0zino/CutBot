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
| `get_project_context` | 只读 | 当前工程、revision、最近操作、引擎状态、Provider 数量摘要 |
| `list_audio_library` | 只读 | 按音乐/音效、关键词、limit 检索本机音频库 |
| `inspect_filmcraft_timeline` | 只读 | 调用 FilmCraft CLI 读取真实 sequence：轨道、clips、标记、帧率 |
| `inspect_effectcraft_project` | 只读 | 调用 EffectCraft CLI 读取合成、图层和引擎信息 |
| `add_timeline_marker` | 写 | 向 `.fcproj` 写审阅标记；ticks 为单位，revision 增加 |
| `refresh_timeline_outputs` | 写 | 从当前 `.fcproj` 重建 `preview.png` 与 `final.mp4` |
| `sync_effectcraft` | 写 | 从保存的 `.ecproj` 重渲透明动效并更新 FilmCraft 成片 |
| `search_cutecube_animations` | 只读 | 通过本机 CuteCube MCP 搜索模板 |
| `list_model_providers` | 只读 | Provider 配置/能力状态，不返回密钥 |
| `get_operation_log` | 只读 | 最近操作与 revision |

工具参数使用严格 Schema：未知参数会作为 `isError` 内容返回，而不是静默忽略。所有写入工具都通过 `Actor::Ai` 记录到 `operations.jsonl`。

## 推荐调用顺序

```text
get_project_context
  → inspect_filmcraft_timeline / inspect_effectcraft_project
  → 由 Agent 决定操作
  → add_timeline_marker / refresh_timeline_outputs / sync_effectcraft
  → get_operation_log 确认 revision
```

`add_timeline_marker` 只接受 ticks，不接受浮点秒。外部 Agent 必须先读取当前项目，并自行完成秒到 ticks 的精确换算：

```text
ticks = seconds * 254016000000
```

## 并发与安全

- `sync_effectcraft` 会重渲并替换媒体。调用前必须保存并关闭 FilmCraft / EffectCraft 桌面工程，避免 CLI 与 GUI 同时写同一文件。
- 当前 MCP 不提供任意 shell、任意文件读写或直接修改 `.fcproj` / `.ecproj` JSON 的能力。
- 不把 Provider 密钥、CuteCube token 或签名 job ID写入工具结果。
- `list_model_providers` 只返回配置状态与能力，不发起付费模型请求。
- 写入操作需要当前工程已处于 `ready`；没有工程时返回工具错误，不会创建隐式项目。

## 当前边界

这是**语义级外部 Agent 桥**，已覆盖上下文、原生检查、标记、渲染、EffectCraft 回同步和 CuteCube 搜索。通用 `apply_edit_ops`、完整撤销/重做、按任务路由的模型规划尚未暴露为 MCP 工具；这些属于下一阶段的 EditOps 协议。

## 验证

```bash
cargo build
python3 scripts/verify-mcp.py
```

脚本会：

- 启动真实 `cutbot-harness mcp` 子进程；
- 协商 `2025-06-18` 与 `2025-11-25`；
- 验证 10 个工具、严格 Schema 和 annotations；
- 在隔离数据目录读取空工程与内置音频；
- 在真实 `data/` 工程上调用 FilmCraft / EffectCraft inspect；
- 验证未知参数、未知方法和工具错误的返回形状；
- 验证响应中不出现密钥字段。
