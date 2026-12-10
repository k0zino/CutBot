# CutBot 前端（Web 控制台）

Web 控制台现在是 **React 19 + TypeScript + Vite 8 + Tailwind CSS 4** 工程，位于 `web/`。
产物只有三个文件，由 Rust harness 用 `include_str!` 编进二进制：

```
web/dist/index.html
web/dist/assets/app.js
web/dist/assets/app.css
```

## 构建与运行

```bash
# 首次
npm --prefix web ci

# 类型检查 + 生产构建（必须先于任何 cargo build）
npm --prefix web run build

# 开发：另开一个终端跑 harness，再跑 Vite（/api 代理到 127.0.0.1:8787）
cutbot-harness serve --port 8787
npm --prefix web run dev      # http://127.0.0.1:5173
```

`cargo build` / `cargo test` / `npm --prefix desktop test` / `scripts/verify-*.py` 都依赖
`web/dist` 已存在；缺失时 `build.rs` 会给出明确报错。CI 必须先构建前端。

Vite 配置刻意固定了产物名（无 hash、无代码分割、无动态 import），因为 Rust 侧按固定路径内嵌。

## 目录

```
web/src
  main.tsx / App.tsx          入口与外壳（左侧导航栏、路由、弹窗挂载）
  styles/index.css            设计令牌、基础控件和剪辑工作区
  styles/shell.css            桌面标题栏、导航与命令搜索
  styles/projects.css         工程库、导入与首次使用
  lib/                        api.ts（请求与错误码目录）、types.ts（后端契约）、
                              format.ts（ticks/时间码）、router.ts（hash 路由）、cn.ts
  store/                      zustand：app / ui / assistant / roughcut / dialogue / covers
  components/                 AppShell（左侧导航栏）、TitleBar、PageHeader、EngineNotice
  components/ui/              设计系统原语（Button、Modal、surfaces、feedback、Tooltip）
  features/<area>/            按页面/弹窗划分的功能组件
```

## 设计系统

深色主题使用石墨灰，浅色主题使用暖纸白。面板之间共用一条分隔线。监视器保持中性黑，视频、音频和动效轨道分别使用灰蓝、松绿和灰紫。切换强调色时，播放位置和轨道的颜色保持稳定。

| 语义 | 令牌 |
| --- | --- |
| 主操作 | `primary` 与 `primary-fg`，跟随用户选择的强调色 |
| 选中 / 焦点 | `accent`（默认赤陶） |
| 播放头 / 时间码 | `playhead`（橙红） |
| Agent / 模型 | `ai`（灰青） |
| 状态 | `ok` / `warn` / `danger`（低饱和） |

工程页与工具页共享 `PageHeader` 和 `.page-shell`。左栏按工作区、工具和最近修改分组，可缩成图标栏。进入工作台后自动使用窄栏，离开时恢复原来的选择。

令牌定义在 `src/styles/index.css` 的 `@theme` 中，Tailwind 直接生成工具类：
`bg-app bg-panel bg-elevated bg-raised bg-inset`、`border-line border-line-strong`、
`text-fg text-fg-2 text-fg-3`、`text-accent bg-accent-soft`、`text-playhead text-ai text-ok text-warn text-danger`、
`shadow-pop shadow-dialog`。

原语（`@/components/ui`）：

| 组件 | 说明 |
| --- | --- |
| `Button` | 变体 `primary｜default｜quiet｜danger`，尺寸 `sm｜md｜lg`。primary 只用于当前页面/对话框的主操作，default 用中性色，danger 只有红色文字 |
| `IconButton` / `ToolbarDivider` | 工具栏按钮：无描边、无填充，只有悬停与按下态；`label` 必填，`hint` 追加提示，`tone="ai"` / `"danger"` 只给图标着色；工具栏分组用 `ToolbarDivider` |
| `Modal` | 自研 portal 对话框（焦点陷阱、Esc/遮罩关闭、CSSOM 滚动锁）：`id` 必填（校验脚本与 `aria` 依赖），`locked` 时禁止关闭，页眉自带 `data-close={id}` 按钮。**不要换回 Radix Dialog**：它注入的 `<style>` 会被 CSP 拦截 |
| `Panel` / `PanelHeader` / `EmptyState` | 停靠面板骨架 |
| `Segmented` | 过滤/布局用的按压按钮组，可通过 `attributes` 注入 `data-filter` / `data-layout` |
| `Badge` / `Kbd` / `StatusDot` / `Switch` / `Field` / `CheckLabel` | 小部件 |
| `Notice` | 状态行，**始终渲染**（空时 `hidden`），保证 id 稳定 |
| `ToastHost` / `ConfirmHost` | 由 `store/ui` 驱动；`toast()`、`confirmAction()` 是命令式 API |
| `Tooltip` / `TooltipProvider` | 图标按钮的悬停说明 |

图标统一走 **`components/icons.tsx`**（Phosphor，MIT）：常驻用 `regular`，工具开启时用实心（`active`）。
业务代码只从 `@/components/icons` 导入，**不要**直接引用图标库——换图标集应当只改这一个文件。
不要再用手写 SVG sprite。

应用标志的源文件是 `desktop/icons/cutbot.svg`。标题栏和欢迎页的 `BrandMark` 引用其中的 `#mark`，让字母 C 跟随文字颜色。浏览器图标使用带底色的完整 SVG。修改矢量稿后，运行 `npm --prefix desktop run icons` 更新 Linux、Windows 和 macOS 使用的 PNG、ICO 和 ICNS。仅再生成图标时需要启用 librsvg 的 FFmpeg。

### 主题与控件尺度

- **深色 / 浅色**：`store/theme.ts` 把选择写到 `document.documentElement` 的
  `data-theme` / `data-accent`，`main.tsx` 在首帧前调用 `applyStoredTheme()`；
  `index.css` 里 `:root[data-theme="light"]` 覆盖同一批 `--color-*` 令牌，
  `[data-accent=…]` 同时定义界面和设置色样的深浅配色（赤陶 / 蓝 / 紫 / 绿 / 琥珀 / 玫红）。
  **不要在组件里写死十六进制**——按钮、弹窗、菜单、时间线、缩略图都已经改成令牌。
- **一套控件尺度**：`--control-sm/md/lg` = 28 / 32 / 36。按钮、图标按钮、输入框、下拉、
  分段控件都从这三个高度取，不要再写 `h-7`、`h-8`、`size-8`、`!h-8`。
- 控件、菜单和弹窗使用 `--radius-sm/md/lg/xl`，依次为 4、5、7、10px。停靠面板共边。
- `lib/viewPreferences.ts` 在浏览器使用 localStorage。桌面端启动时使用隔离会话，另由
  `desktop/ui-preferences.cjs` 在用户配置目录保存主题、强调色、语言、工程布局、侧栏折叠和引导状态。
  仅接受预定义选项，工程名、文稿、模型配置和自动执行选项不进入外观文件。

## 从工程开始

- 首页优先显示真实工程缩略图，按最近修改排序。没有工程时可直接拖入素材，确认名称后才创建并上传。
- 新建空白工程可以跳过导入。多素材粗剪先选片段再填写要求。口播去停顿先选一条原片，再由用户确认建立时间线。按稿找画面把草稿临时留在当前窗口，点击生成建议才请求模型。
- `features/projects/ProjectDialogs.tsx` 在应用根部挂载，标题栏与工程页共用同一套新建、示例和重命名对话框。
- 工程草稿没有素材时只展示导入区。导入后展示素材库、预览和可用剪法。成片就绪后显示时间线、标记、交接和保存 MP4。
- 编辑区的 `ColumnDivider` 支持拖动和左右方向键调宽。时间线分隔条用上下方向键调高。双击或回车恢复默认尺寸。窗口宽度不超过 960px 时，右栏临时覆盖在预览上。

## 状态与数据

- `useApp`（`store/app.ts`）：`data`（`/api/bootstrap`）、`providers`、`imageProviders`、`cube`、
  `busy` / `busyDialog`、`pending`（原生读取计数）、`connection`、`notices`、`page`、
  `nativeToken`、`binSelection`、`preview`。
  - `work(task, dialogId?)`：全局写锁；`useLocked()` 供按钮禁用。
  - `notice(slot, text?, error?)`：写状态行；`loadWorkspace(projectId?, {reloadNative})`、
    `loadProviders()`、`refreshProviderCatalog()`、`refreshSettings(startup?)`。桌面版刷新时会先 `POST /api/services/refresh`
    重新读取本机 Magpie 目录；该请求只列模型，不调用模型。
- 桌面 preload 只暴露 `window.cutbotDesktop.magpie`（状态、下载、启动、停止、升级、Qoder CN 登录、打开管理页和状态订阅），
  不暴露 `ipcRenderer` 或 Node。`MagpiePanel` 在浏览器版不渲染，安装器默认不携带 Magpie 二进制。
  - 模块级 `reloadAfterWrite(projectId, slot, message)`、`showWriteError(slot, error, project?)`。
- `useUi`：`toast(text)`、`confirmAction(title, message, label, danger?)`（返回 Promise）。
- `useAssistant` / `useRoughCut` / `useDialogue` / `useCovers`：各自领域的生命周期与打开/关闭。

状态行 slot（`Notice` 的 `slot` 即元素 id）：
`projectsStatus studioStatus nativeStatus monitorNotice binStatus markerStatus handoffStatus
projectActionStatus activityHint settingsStatus serviceStatus libraryStatus importStatus
promptStatus subtitleStatus assistantStatus footageStatus skillStatus roughCutStatus
composeStatus newProjectStatus coverStatus dialogueStatus`。

## 工作台的交互模型（不只是样式）

这些是**结构性**约定，改动前先读 `features/studio/`：

- **传输控制是剪辑传输**：时间码用 SMPTE `HH:MM:SS:FF`（`smpte()`，按序列有理帧率计帧），
  逐帧步进按钮 + 键盘 `空格` / `←` / `→` / `Home` / `End`；监视器下方是整行 scrub 条，下面才是传输按钮。
- **素材库 ↔ 时间线联动**：点时间线片段 → `useApp.highlightRole` → 素材库对应素材高亮并滚动到位；
  点素材（`preview`）→ 时间线上它的片段加 `linked` 描边。映射靠 `binItems.ts` 的
  `timelineRoles` / `timelineThumbnails`（同时登记磁盘路径名与原始文件名）。
- **工作区可编排**：`useApp.panels` 控制素材库 / 监视器 / 时间线的显示（`.workspace` 的 `data-bin`、`data-viewer`、`data-desk`），
  至少保留一个；监视器隐藏时素材库横跨整行。
- **协作记录按版本聚合**：一个 revision 一个可展开条目，内部才是操作、警告与差异。
- **工程切换器**：工作台顶栏的 `#activeTitle` 是 `<select>`，直接切工程，不回列表页。
- **粗剪任务在右侧对话栏里，不是一个盖住主界面的弹窗**：见下一节。

## 侧栏对话与专注剪辑任务（VS Code 式）

右栏（`#assistantPanel`）有两种明确状态：默认是**对话栏**（对话记录 + 输入框）；打开粗剪、审片或局部修改后，
切换为任务面板，只保留当前任务。收起右栏或改看协作记录会保留当前表单，明确关闭任务后回到对话。

- `#cutPlanStage` 和 `#cutBuildStage` 标明当前阶段。规划时选素材、填要求、设置可选规格。
  视觉模型选择器仅显示具备看图能力的模型，提交前显示分享范围。听写、模板和执行方式在「更多设置」。
  下一阶段显示方案、检查结果与确认项，主操作固定在底部。
- **看片不在侧栏**：审片时监视器把导出预览换成审片用的片子（`features/roughcut/ReviewStage.tsx`，
  `#reviewMovie` + `#reviewBefore` / `#reviewCurrent` 版本切换），逐帧细节 `#detailViewer` 也在监视器里；
  只有方案还没剪（没有审片对象）时，`#detailViewer` 挂在播放控制下面。
  侧栏的检查项通过 `features/roughcut/reviewStage.ts`（`seekReview` / `useReviewStage`）让监视器跳转或取帧。
- **打开方式**：标题栏「AI 粗剪 / 审片」会 `openDialog()`，它同时把右栏切到专注任务栏；卡片右上角的
  `[data-close=roughCutDialog]` 关掉任务、回到对话。写入期间卡片不可关闭。
- **不要把粗剪搬回 `Modal`**：它会盖住素材库、监视器和时间线，正好是这套布局要避免的。

## 标题栏与快速打开

`components/TitleBar.tsx` 与 Linux 原生窗口按钮共用 44px 标题栏。菜单可用方向键和 Esc 操作。
`Ctrl/⌘ K` 打开 `QuickOpen`，支持按名称查工程、查页面或常用命令，上下键选择，回车打开。
命令复用菜单中的可用性条件，跳过危险操作。`Ctrl/⌘ N` 新建工程，`Ctrl/⌘ ,` 打开偏好设置。

工程对话框走 `projectDialogs`，标记、封面、配音、交接和重新读取命令走 `studioBus`。
剪辑页上方保留工程切换器和当前版本，`#assistantVisibility` 与 `#inspectorVisibility` 分别控制助手与记录。

## 折叠分区

`Collapse`（`components/ui/surfaces.tsx`）是受控的 `<details>`：32px 摘要行 + 右侧 meta 摘要，
展开状态用 `storageKey` 记在 localStorage。已用于：素材库按类型分组、协作记录 / 原生工程 / 版本与工程、
粗剪对话框的「帧率与编码」「锁定交付条件」。
**不要把类名改回 `collapse`**——Tailwind 自带 `collapse` 工具类（`visibility: collapse`），会撞名。

## 中英文（i18n）

- `lib/i18n.ts`：`useLocale`（`zh` | `en`，存 `cutbot.locale`）+ `t(source)`。
  **中文原文就是 key**，英文来自 `lib/messages.en.*.ts`；缺条目时回退中文，不会出现裸 key。
- 切换入口：左侧导航栏底部的地球图标、偏好设置 → 外观 → 界面语言。
  `App` 用 `key={locale}` 重新挂载整棵树，所有 `t()` 重新求值。
- 业务代码只写 `t('中文')`，不要直接改词典键名；新增文案要同时补英文条目。
- 校验：`node scripts/check-i18n.mjs` 会报告未翻译（missing）、人话回退（plain-fallback）和多余条目；
  词典按领域拆分：core / studio / pages / flows / tables / extra / extra2 / plain / guide。
- 模块级常量（导航表、状态表等）**不要**在声明处包 `t()`（会在模块加载时冻结语言），
  要在渲染处包：`t(TABLE[key])`。
- **所有会显示给人看的中文都必须经过 `t()`**——包括作为 prop 传下去再渲染的字符串
  （`FindingList` 的 `heading` / `text` 就是这么包的）。漏掉 `t()` 的文案既不会变成大白话，
  切到英文时也还是中文；`python3 scripts/audit-raw-cjk.py` 会把这些字面量列出来。

### 大白话词表（`lib/copy.ts`）

内部术语（revision、原生工程、交付条件、技能、审片……）和"人话"之间隔着一张表：

- `lib/copy.ts` 的 `PLAIN`：`内部术语 → 人话`。`t()` 先查这张表，再查英文词典。
- 业务代码继续写 `t('内部术语')`（key 稳定，API 错误码也对得上），
  **改文案只改这张表**，不用动三十个文件；新代码能直接写人话就直接写。
- 英文按**人话**查词典：`EN[plain] ?? EN[source] ?? plain`。
  `messages.en.plain.ts` 放人话专属的英文；人话没有独立英文时回退到术语的英文
  （`check-i18n.mjs` 报成 `plain-fallback`，不算错误）。
- 改中文原文（= 改 key）要同时改所有引用处和词典；批量改写用 `scripts/plain-apply.py`
  的 `apply_pairs([(key, 人话, English)])`，key 在源码里找不到会直接报错、什么都不改。
- `scripts/audit-strings.py` 检查被自动包裹脚本弄坏的字符串字面量（`t(`、括号不配对）。

## 首次使用引导

`features/guide/GuideDialog.tsx` + `store/guide.ts`：

- 读取本机状态后首次显示引导，关闭时记录 `cutbot.guide.seen=1`。以后可从左栏问号或应用菜单再打开。
- 引导列出准备素材、选择剪法、检查成片三步。下方由实际配置决定是否显示引擎、模型就绪标识。检查配置不发起模型请求。
- 使用全新配置的校验脚本先关闭 `[data-close=guideDialog]` 再开始操作。

## 设置页

`features/settings/SettingsPage.tsx` 是**左导航 + 右内容**的两栏结构（外观 / 工作流 / 模型服务 / 外部协作 / 引擎与工具），
每个分区是一张卡片，行内左边写"是什么"、右边放控件（`Row`）。当前分区记在 `cutbot.settings.section`。
`useSettings` 的 token（`openCodexSetup` / `focusEngines` / `openModelConsole` / `openServiceDialog`）会切到对应分区。
**不要再用 `Collapse` 把分区堆成一长列。**

## 约定与红线

1. **CSP 是 `default-src 'self'`**：禁止内联 `<script>` / `<style>`、禁止 `style="…"` 属性写进 HTML
   （React 的 `style={{…}}` 走 CSSOM，允许）、禁止任何 CDN / 外链字体 / `blob:` 媒体。
   不要用运行时注入 `<style>` 的 CSS-in-JS，也不要用会注入 `<style>` 的库（Radix Dialog、react-remove-scroll）。
2. **不要引入动态 import / `React.lazy`**：产物必须保持单 chunk。
3. **不要改后端契约**：所有请求走 `@/lib/api`；错误文案集中在那里的目录中，
   新增错误码要同时补中文文案。
4. **写操作一律带 `expected_revision`**，冲突后用 `showWriteError` 重新读取工程。
5. **移动端暂不做**：按桌面视口设计；`scripts/verify-*-ui.cjs` 中的窄视口断言已同步调整。
6. 组件文件用 `export function`，不要 `default export`（`App.tsx` 除外）。
7. 组件复用颜色、圆角和阴影令牌。强调色填充留给当前任务的主按钮，其余操作使用中性色。
8. 工作区面板共用分隔线，菜单和浮层使用圆角及阴影，轨道和监视器里的画面保持原色。

## 校验脚本依赖的 DOM 契约

`scripts/verify-editorial-ui.cjs` 与 `scripts/verify-dialogue-ui.cjs` 通过 Electron + Playwright
驱动真实界面，**以下 id / 属性 / 文本必须保留**：

- 工程列表：`.project-item`（`title` 为工程名）、`[data-filter=all|ready|draft]`、`button[data-layout=list|grid]`。
- 草稿的 `#showRoughCut` 和 `#showDialogue` 随素材条件显示在预览下方。成片工程在标题栏显示对应按钮与 `#saveExport`，粗剪工程另外显示 `#showCutReview`。监视器保留 `#downloadVideo`。每个 id 只出现一次。
- 粗剪（现在停靠在右侧对话栏，`#roughCutDialog` 是那张卡片而不是弹窗；`#reviewMovie` 与 `#detailViewer` 在监视器里）：
  `#showRoughCut #showCutReview #roughCutDialog #roughCutStatus #roughCutTarget #cutSpecs #cutEncoding
  #sizeCap #cutLocks #exactDuration #roughCutAssets #applyRoughCut #cutOutput #cutTracks #roughCutClips
  #reviewFindings #deliveryPanel #confirmDelivery #detailViewer #detailRect #detailFetch #detailImage
  #detailSlider #detailInfo #reviewMovie #newRoughCut #reviewInputs #cutInputs #reviewMode #roughCutDialogue`
  以及 `[data-close=roughCutDialog]`（关掉任务卡片）；文本需匹配 `1080 × 1920`、`-26 dB`、`68%`、`RMS`、`原版成片的硬性要求`、`试听`、`第 1 帧`。
- 口播改片：`#dialogue{Review,Controls,Prepare,Pause,Seek,Start,End,Frames,Result,Apply,Player,Checked,Srt,Undo,Wave}`，
  且 `#dialogueWave` 内必须有 `path.envelope`。
- 通用确认框：`#confirmAccept`。
- 首次使用引导：`#guideDialog` 与 `[data-close=guideDialog]`（脚本会先关掉它）。
- 两个脚本都断言 **无未捕获的 pageerror**，以及页面与弹窗无横向溢出。

新增交互时优先复用既有 id；确实需要改名时，同步修改对应脚本并在 PR 中说明。

## 工作区回归

在仓库根目录按上述顺序构建前端和 Rust 调试程序。运行 `npm --prefix desktop ci` 安装 Electron 和 Playwright Core。确认 FFmpeg、FilmCraft 可用后运行 `node scripts/verify-workspace-ui.cjs`。
脚本使用临时工程与独立配置，检查标志加载、两种主题下六套强调色的对比度、四种新建路径、搜索与重命名、键盘操作、面板调宽、草稿隔离和重启后的外观设置。加 `--screenshots` 可把截图保存在 `.cache/ui-refresh/`。
