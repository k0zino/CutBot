# 引擎安装与更新

**CutBot 只打包工作台和 Rust 核心，不附带三套 ArtCraft 编辑器。** 剪辑需要 FilmCraft 和 EffectCraft CLI；封面可选 PhotoCraft CLI，继续手工编辑再装其桌面版。FFmpeg / FFprobe 单独安装。CuteCube 与 Whisper 仍按需使用，不属于 ArtCraft Launcher 管理的依赖。缺引擎时仍可打开偏好设置；本机样片素材只在创建样片时生成。

## 自动发现

在「偏好设置 → 引擎与工具」可打开 [FilmCraft 官网](https://www.getartcraft.com/apps/filmcraft)（Premiere Pro 的开源替代工具）和 [EffectCraft 官网](https://www.getartcraft.com/apps/effectcraft)（After Effects 的开源替代工具）。桌面版用系统浏览器打开官网，不在 CutBot 窗口内加载。这里也可查看 CLI 版本和安装来源，或运行 `cutbot-harness doctor`（开发版 `cargo run -- doctor`）。启动时分别找 CLI 和桌面程序，CLI 必须在短时限内正常返回本应用的 `--version`。这不代表所有命令、GPU 或工作区文件权限都已通过验收。桌面版只检查可执行文件，启动一次 PhotoCraft 不等于它已经打开了文档。

| 平台 | 建议安装方式与查找位置 |
| --- | --- |
| Linux | 推荐官方 deb/rpm 或 tarball 的 `install.sh`；不依赖启动菜单继承 `PATH` 就能找到 `/usr/bin`、`/usr/local/bin`、`~/.local/bin`。也识别 `/snap/bin` 和 `/var/lib/snapd/snap/bin` 的 `filmcraft.cli` / `effectcraft.cli` / `photocraft.cli`。默认新打包版工作区为 `~/CutBot/workspace`，不会移动旧工作区；Snap 必须能访问素材、工程和输出。 |
| Windows | 支持官方 MSI 的 `%LOCALAPPDATA%\Programs\ArtCraft\<应用>`、`Program Files\ArtCraft\<应用>`（含 x86 目录）和安装器注册的 `App Paths` 同目录 CLI。自定义移动版可放到 `PATH` 上。尚未对真实 Windows MSI 做端到端验收。 |
| macOS | 应用通常在 `/Applications` 或 `~/Applications`。官方桌面 DMG 不含 CLI；从各应用官方发行页面另装对应系统和 CPU 的 CLI ZIP，放在 `~/.local/bin`、`/usr/local/bin`、`/opt/homebrew/bin` 或 `PATH` 中。尚未对真实 macOS 安装做端到端验收。 |

优先级为**显式覆盖 → `PATH` → 常见安装位置 → 工作区 `.runtime/<应用小写>/bin`**。CLI 与 GUI 在同一目录时优先配对。特殊安装可以用 `FILMCRAFT_CLI` / `EFFECTCRAFT_CLI` / `PHOTOCRAFT_CLI`，桌面程序对应 `*_DESKTOP`，填写完整执行路径。错误的显式覆盖不会悄悄改用别的 CLI。启动时找到了 Flatpak 却没有宿主 CLI 会单独提示；不会擅自放开沙箱或借用 Flatpak 内部文件。只有 AppImage 时也不把 GUI 当成 CLI，推荐另装原生 CLI。CutBot 自己的严格 Snap/Flatpak 发布尚未验收。

样片验收脚本从 `doctor` 获取引擎和 FFmpeg 工具的探测结果。在 Windows PowerShell 中运行 `python scripts/verify-demo.py`，即可沿用工作台的引擎路径。

## 更新由谁负责

- **推荐：轻装 + 官方安装引导。** 可用 [ArtCraft Launcher](https://github.com/storytold/craft-launcher#where-apps-are-installed) 安装/更新官方发行版，或沿用已有的系统包管理器（例如 `snap refresh`）。Launcher 管理的是它识别的应用发行包，不要假设它会替你升级 macOS 单独放置的 CLI ZIP、开发工作区 `.runtime` 或任意手解压副本。
- **先关闭正在使用的引擎和 CutBot，再原渠道更新，之后重开 CutBot。** 不归 CutBot 的文件不用 CutBot 覆盖。安装后再用 `doctor` 核对路径与版本。新版本如果换了 CLI 命令或工程格式，即使版本检查通过也可能执行失败；不能用一次 `--version` 代替原生回读和出片测试。当前没有后台检查更新、自动升级或自动降级。
- **以后如果需要“一键装齐”**，优先做首次启动的依赖清单，用户选择需要的功能，再交给官方安装器/包管理器；不重复安装已有版本。离线或机房才考虑可选的独立引擎包：列明固定版本、许可、签名/校验、发布渠道和可回滚方式。同一份引擎只由一个工具更新，不把 CutBot 每次发布和三套引擎升级锁在一起。

官方发行版：[FilmCraft](https://github.com/storytold/filmcraft/releases) · [EffectCraft](https://github.com/storytold/effectcraft/releases) · [PhotoCraft](https://github.com/storytold/photocraft/releases)。
