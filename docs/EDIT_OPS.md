# EditOp v1

`EditOp` 描述**想改什么**，不是编辑器命令。一份 `EditBatch` 指定工程、基线 revision 和序列，再按顺序列出 1–16 条操作。格式见 [JSON Schema](schemas/edit-batch-v1.schema.json) 和 Rust 类型 `src/edit_ops.rs`。目前只接了 FilmCraft；PR、AE 和剪映的文件交付不等于支持 EditOp。

## 给 FilmCraft 工程做一次修改

```sh
cargo run -- edit-context "$PROJECT_ID"
```

从输出取 `project_id`、`revision`、`sequence_id` 和 `clip_id`。ID 是字符串，用读回的值，不要用片段名或轨道顺序猜。下面的例子在 3 秒处加标记，把 24 fps 时间线上原本从 0 到 6 秒的片段裁短 12 帧，再在 2.5 秒（帧索引 60）切开。示例 ID 需要换成实际值，`idempotency_key` 给每一批新操作生成一个 UUID：

```json
{
  "schema_version": 1,
  "project_id": "82b4e828-44e4-40ec-87e5-da7b373d0e69",
  "expected_revision": 2,
  "idempotency_key": "07188a27-1fd9-4c0e-81fc-53129d5d80d7",
  "sequence_id": "8",
  "ops": [
    {"op": "add_marker", "ticks": 762048000000, "name": "复查这里"},
    {"op": "trim_clip_end", "clip_id": "17", "expected_end_ticks": 1524096000000, "end_ticks": 1397088000000},
    {"op": "split_clip", "clip_id": "17", "expected_start_ticks": 0, "expected_end_ticks": 1397088000000, "at_ticks": 635040000000}
  ]
}
```

保存为 `batch.json`。**先保存并关闭 FilmCraft 原件**，再显式执行：

```sh
cargo run -- apply-edit-ops batch.json --confirm-native-closed
```

本机 HTTP 也可以用：`GET /api/projects/{project_id}/edit-ops` 读上下文，`POST` 同一路径提交 `{"batch": <上述 JSON>, "confirm_native_closed": true}`。路径里的工程 ID 必须和请求一致。CLI 和 HTTP 都记为 `human`，不接受请求写入 `actor`，也不会调用模型。旧的标记入口照常可用；通用批次还没接到模型或 MCP。

- `add_marker`：时间线上的点标记，位置需在修改后的序列内；`comment` 可省略。只加标记不重渲染。
- `trim_clip_end`：`expected_end_ticks` 是该操作执行前的片段结束点，`end_ticks` 是新结束点（不包含该帧）。只允许缩短，保留片段开头。
- `trim_clip_start`：`expected_start_ticks` 是该操作执行前的片段起点，`start_ticks` 是新起点。新起点须在当前片段的两个边界之间。裁掉的时长同时加到素材入点，时间线结束点和素材出点保持原值。回执包含旧起点 `before_start_ticks`、新起点 `start_ticks` 和实际素材入点 `source_in_ticks`。
- `split_clip`：`expected_start_ticks` 和 `expected_end_ticks` 是该操作执行前的片段范围。`at_ticks` 必须在范围内且不在两端。切开后左段保留原 ID，右段获得新 ID；回执给出 `left_clip_id`、`right_clip_id` 以及素材的切点 `source_cut_ticks`。要改新生成的右段，先拿到 ID 再提交下一批。

裁剪和切开都不会移动其他片段，也不会自动改关联音频。要一起改，就把关联片段列成另一条操作。FilmCraft v1 限定非锁定、无转场的轨道及正常正放速度的片段；操作涉及的边界必须精确对齐序列帧，不自动吸附或舍入。

位置均为非负整数 ticks（`254016000000 ticks/s`），不用浮点秒。超过 JavaScript 安全整数范围时客户端需要无损读取和序列化 JSON 整数。适配器只从登记的工程解析文件路径；请求不能传自定义原生命令、脚本或路径。

## 提交和重试

CutBot 在跨进程写锁内检查 revision，用 FilmCraft CLI 在同目录副本上执行，再读回确认标记、片段边界及未选轨道。裁剪和切开都会重渲染预览和 MP4，用 FFprobe 检查成片后再提交。原 `.fcproj` 和被替换的媒体备份到 `history/revision-<新版本>/`。一次成功的批处理只增加一个 revision，回执包含实测结果，写入 `operations.jsonl`。

同一工程、同一个 `idempotency_key`、同一份批次重试会返回旧回执（`replayed: true`），不会重剪；用同一个键换内容会报 `edit_key_conflict`。新的批次如果版本不对，则报 `revision_conflict`。序列或目标片段边界不符时先重读，不要用新键盲目重试。

原件需要保持关闭；文件锁只协调 CutBot 的写入口，不是桌面写入租约。执行或验收出错不会安装暂存结果。提交中途进程被强制结束时，未提交的备份目录有 `.edit-pending`，工程会拒绝继续编辑；目前还没有自动恢复。恢复时先停止 CutBot 和原生编辑器，确认 `project.json` 仍是旧 revision，再从对应历史目录恢复备份文件并移开未提交的历史目录。若 manifest 已是该新 revision，旧备份不是待恢复状态。

下一套剪辑软件接入 `src/edits.rs` 的适配接口，自己提供片段 ID、支持的操作、原生执行和读回验证。不能等价实现的操作应拒绝，不以导出交换文件代替对目标工程的写入。
