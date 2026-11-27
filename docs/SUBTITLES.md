# 本机字幕审阅

字幕页处理**单个音频或视频文件**，可以独立于 CutBot 剪辑工程使用。第一版导出 UTF-8 SRT，不创建 FilmCraft 字幕轨，也不把字幕烧进成片。

## 配置本机 Whisper

1. 安装 FFmpeg（与 CutBot 共用）。从 [whisper.cpp 官方仓库](https://github.com/ggml-org/whisper.cpp) 获取 `whisper-cli`。已验收版本为 `v1.8.3`，可按上游说明安装或用 CMake 构建 `whisper-cli`。
2. 按上游说明下载本机模型文件。中英文建议从 [多语种 `ggml-base-q5_1.bin`](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-base-q5_1.bin) 起步（约 60 MB）；`.en` 模型只适合英文。可自行选择更高精度模型，但 CPU 用时会增加。
3. 在启动 CutBot 的同一环境下设置 `CUTBOT_WHISPER_CLI`（可执行文件路径，或让 `whisper-cli` 在 `PATH` 上）及 `CUTBOT_WHISPER_MODEL`（模型文件的绝对路径）。例如：

```bash
export CUTBOT_WHISPER_CLI=/path/to/whisper.cpp/build/bin/whisper-cli
export CUTBOT_WHISPER_MODEL=/path/to/models/ggml-base-q5_1.bin
npm --prefix desktop start
```

Windows PowerShell 使用 `$env:CUTBOT_WHISPER_CLI`、`$env:CUTBOT_WHISPER_MODEL`；也可在同一环境启动打包版或 `cargo run -- serve`。本轮已验收 Linux x64，未验收 Windows/macOS 安装链路。

CutBot 不下载模型、不向云端或 Provider 上传音频；不配置引擎仍可阅读、编辑和导出已保存的记录。FilmCraft 的 `transcript.generate` 在实测的 Snap 0.20.1 中无 Whisper 编译特性，首版不依赖它。

## 使用

1. 打开标题栏「字幕」，选择一个本地音视频，选原声语言或自动识别，再点「开始本机转写」。只提取第一条音轨，最长 5 分钟、最大 64 MiB；超长直接拒绝，不会静默截断。SRT 零点对应所选文件开头，不是当前工程的播放头。
2. 在左侧选字幕，点「试听此段」。右侧保留那段原始听写，修改正文或起止时间后保存；可标记「已经听审」。可以在播放位置补写、移除某段；编辑及移除不会删除原始听写。
3. 「只看待复核」按模型 token 置信提示、数字、时长和阅读速度/行数筛选。另有「未覆盖的声音」，用音量找出未覆盖的区间，**音乐、环境声也可能命中**，不是可靠的漏句检测。两者都需要人工复听；不会自动调用第二个模型。实际听写可能漏词、错词或输出繁体字，时间也只是模型估计。
4. 点「下载 SRT」导出已保存版本（包括尚未听审的有效段）。时间使用毫秒精度，不允许重叠或越界。SRT 是普通字幕文件，可在支持 SubRip 的工具中导入；尚未做自动写入原生工程。

## 保存和边界

- `data/subtitles/<UUID>/review.json` 保存独立 revision、actor、模型、原始句段和人工修订。`review.wav` 是 16 kHz 单声道听审副本，保留媒体时间位置；临时导入件不随审阅记录保存。
- 同一工作区限制一个转写，FFmpeg 提取最多 45 秒，CPU 转写最多 180 秒，不占用工程写锁。最多保留 32 份记录；可在字幕页删除，不会删所选源文件或下载的 SRT。
- `GET /api/subtitles` 只列出配置状态和记录。`POST /api/subtitles?name=…&language=…` 接收显式的 `application/octet-stream` 文件体，不接收 URL 或主机文件路径。`GET /api/subtitles/{id}` 返回听写和编辑数据，`/audio` 提供 Range 试听。`PUT`、`DELETE` 及下载 `/srt?expected_revision=…` 都检查字幕自己的 revision，不能误覆盖其他窗口保存的内容。
- 短片首版不包含说话人分离、词级时间戳、翻译，也没有持久任务队列或自动重识别。

回归：配置上述路径后，运行 `cargo build --locked` 及 `python3 scripts/verify-subtitles.py`。脚本用带 Flite 滤镜的 FFmpeg 在 `.cache/` 生成自有测试素材，不需要获取外部音频或调用 Provider。
