# CutBot 开发约定

- 核心使用 Rust；Web 控制台是 `web/` 下的 React + TypeScript + Vite 工程（见 `docs/FRONTEND.md`）。
- 前端产物 `web/dist` 由 Rust 用 `include_str!` 内嵌：任何 `cargo build` / `cargo test` 之前必须先 `npm --prefix web ci && npm --prefix web run build`。
- 控制台不得引入 CDN、外链字体、运行时注入 `<style>` 的 CSS-in-JS、动态 import 或 `blob:` 媒体；CSP 是 `default-src 'self'`。
- 保留 `scripts/verify-*-ui.cjs` 依赖的 id 与文本契约；改名要同步改脚本并在提交中说明。
- CutBot 是控制面。不要重写 FilmCraft / EffectCraft / CuteCube 的剪辑或渲染引擎。
- 不直接手改上游工程 JSON；通过 CLI、control channel 或 MCP 命令执行，JSON 只用于检查和审计。
- 剪辑时间使用 `254016000000 ticks/s` 与有理数帧率，编辑计算不使用浮点秒。
- 每个原生文件有明确权威写入者。禁止在没有 bridge/冲突协议时让 CLI 与桌面同时写同一工程。
- 不把规则编译器、模板调用或 MCP 调用冒充大模型 AI。模型操作必须带 actor、revision 和可验证结果。
- 不把 CuteCube token 或任何模型 Provider 密钥写入代码、日志、工程、截图或 API 响应。Provider 密钥只用 SecretRef 引用；上游错误必须脱敏。
- 不用“支持某 Provider”冒充其所有模型、视觉、工具调用或结构化输出能力；必须检查 capabilities。OpenAI-compatible 能力不符时由用户显式覆盖。
- 模型请求必须由用户或工作流显式发起。配置状态查询不得自动产生付费调用；跨 Provider fallback 默认关闭。
- 模型生成与剪辑执行分离；Provider 返回文本/工具调用不等于剪辑已生效。
- 新增引擎操作必须验证原生状态，不能只看进程退出码；导出还要检查媒体。
- `data/`、`.cache/`、`.runtime/`、渲染视频和用户音频不提交。上游参考源码不复制进 CutBot。
- 修改后至少运行 `cargo check && cargo test`；涉及原生链路时运行 `python3 scripts/verify-demo.py`，涉及 CuteCube 时加 `--cutecube`。
- 当前环境没有 `cargo fmt` 组件；不要为了格式化擅自改系统工具链。若环境已有 rustfmt，再运行 `cargo fmt --check`。
