# 任务栏歌词 · TaskbarLyrics

[![build](https://github.com/ChissaQAQ/TaskbarLyrics/actions/workflows/build.yml/badge.svg)](https://github.com/ChissaQAQ/TaskbarLyrics/actions/workflows/build.yml)
[![license](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

在 Windows 任务栏的空白处看歌词。鼠标移入就能查看封面、暂停或切歌，移开后继续显示逐字歌词。也可以切换成置顶浮窗。

![逐字歌词、译文、悬停播放控制和右对齐动画](docs/taskbar-v2.gif)

## 下载与升级

**TaskbarLyrics 2.0.1 正式版** 面向 Windows 11 x64，采用 Rust 和 CPUI，运行无需安装 .NET。

[下载 Windows x64 ZIP](https://github.com/ChissaQAQ/TaskbarLyrics/releases/latest/download/TaskbarLyrics-win-x64.zip) · [单文件 EXE](https://github.com/ChissaQAQ/TaskbarLyrics/releases/latest/download/TaskbarLyrics.exe) · [发布页](https://github.com/ChissaQAQ/TaskbarLyrics/releases/latest) · [更新日志](CHANGELOG.md)

- **首次使用**请将 ZIP 解压到可写目录，运行 `TaskbarLyrics.exe`。程序未签名，可用 `Get-FileHash "TaskbarLyrics.exe"` 对照同一发布页的 `SHA256SUMS.txt`。
- **从 2.0.0、2.0 RC1 或 1.0.32 升级**可在设置里检查更新。手动更新时，先退出歌词条并关闭设置、统计窗口，再替换原目录中的同名 EXE。
- **旧数据**会在 2.0 首次启动时导入。用过 RC1 的用户会继续使用已有的 2.0 配置和听歌记录。若要回退，可从[历史版本](https://github.com/ChissaQAQ/TaskbarLyrics/releases)下载旧程序。2.0 新增的数据不会自动写回 1.x。

## 第一次使用

全新安装会打开新手引导，可以直接跳过。以后可在「设置 → 关于 → 重新查看新手引导」中再次打开，查看当前设置或重新调整。点击「取消」或关闭窗口会放弃本次改动。

![首次设置和任务栏预览](docs/welcome-v2.png)

1. 在播放器里开启「系统媒体控件（SMTC）」。播放时打开 Windows 快速设置，确认系统能显示歌名和歌手。
2. 首次全新安装默认关闭联网。右键歌词条 → 打开设置 → 歌词，按需启用「在线搜索歌词和配图」，点击「应用」。浏览器默认被屏蔽，可在同一页更改。
3. 在「通用」中选择显示器和停靠位置。自动避让会寻找任务栏空档，空档太小时可能暂时隐藏。锁定位置后可从托盘图标打开设置。
4. 右键「第二行」可选译文、罗马音或关闭。有副行但没有对应译文或罗马音时会预览下一句。右键「歌词偏移」可调整全局或当前歌曲的时间，单曲调整在切歌时重置。

**QQ 音乐**可在「设置 → 歌词 → 播放器来源」中选择「仅 QQ 音乐」。2.0.1 的专项适配已通过离线测试，尚未使用 QQ 音乐客户端实机验证。如果遇到问题，欢迎附上客户端版本和复现步骤[反馈](https://github.com/ChissaQAQ/TaskbarLyrics/issues)。

<details>
<summary>查看通用设置</summary>

![显示器、自动避让和停靠方向](docs/settings-v2.png)

</details>

## 听歌统计

右键进入听歌统计，按播放器或时间范围查看最近播放、趋势、排行和收听时段。将鼠标放在柱状图或热力图上查看数据。点击右上方「年度报告」查看全年汇总。支持导出、合并备份和保存分享图。最近播放列表不会出现在分享图中。

![听歌统计，使用合成示例数据](docs/statistics-v2.png)

## 迁移与隐私

| 数据 | 2.0 的处理方式 |
| --- | --- |
| 配置、听歌历史 | 首次启动从 `%APPDATA%\TaskbarLyrics` 和本机旧实验版 `%LOCALAPPDATA%\LyricsCPUI-Next` 导入。存在两份配置时取最近修改的一份，听歌片段合并去重。 |
| 数据目录 | 默认写入 `%LOCALAPPDATA%\TaskbarLyrics\v2`。同目录已有 `TaskbarLyrics-data` 文件夹时使用其中的 `v2` 子目录，兼容旧实验版的 `LyricsCPUI-data`。便携模式只读取便携目录。 |
| 旧缓存 | 只读复用歌词和封面。清理 2.0 缓存不会删除旧目录里的副本。 |
| 诊断日志 | 从「设置 → 关于」打开，仅在本机记录近期运行事件，不记录歌名。 |
| 网络 | 沿用已有联网开关，1.x 没有此开关时保留原来的联网行为。在线搜词会向网易云音乐、QQ 音乐、LRCLIB 或酷狗查询歌名、歌手和时长，配图会请求相应图片服务。听歌历史保存在本机，可在「通用」里关闭记录。 |
| 更新 | 自动检查可关闭。检查访问项目的 GitHub Releases，点击「更新并重启」后才下载并核对 SHA-256。稳定版跳过候选版。 |

1.x 和 2.x 共用 `TaskbarLyrics` 自启动项。若程序路径改变，请在新版本的「设置 → 通用」中重新启用开机自启动。

## 性能

同一台 Windows 11 电脑上，分别用 WPF 1.0.32 和 Rust 2.0.0-rc.1 绘制相同的双行逐字歌词。每轮 720 帧，共三轮，取各轮指标的中位数。

| 离屏渲染指标 | WPF 1.0.32 | Rust 2.0.0-rc.1 |
| --- | ---: | ---: |
| 活跃工作集 | 93.08 MiB | 11.76 MiB |
| 活跃私有提交 | 48.34 MiB | 2.23 MiB |
| CPU 时间占单个逻辑核 | 4.94% | 0.52% |
| 单帧耗时中位数 | 433.5 µs | 74 µs |
| 单帧耗时 P95 | 769 µs | 153 µs |

这些值只覆盖绘制测试。另一次副屏隐藏探测中，2.0 在播放器实际播放且歌词缓存命中时，工作集约 32 MiB。任务栏显示、配图、系统缩放和播放器都会影响结果。[测试方法](docs/rc1.md) · [三轮原始数据](docs/benchmark-rc1.json)

## 从源码构建

在 Windows x64 上准备稳定版 Rust、对应的 Windows 链接工具和 Python 3.11+。在仓库根目录运行以下命令。

```powershell
python -m pip install "Pillow>=11,<13"
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=/build"
cargo build --release --locked
python -B "bench/package.py"
python -B "bench/verify.py"
python -B "bench/migration.py"
python -B "bench/motion.py"
```

打包脚本为 EXE 嵌入图标、版本信息和 Windows 清单。可分发的程序、ZIP 和校验文件在 `publish/v2/` 下。GitHub Actions 只生成构建产物，发布由维护者单独操作。

遇到问题请[提交 Issue](https://github.com/ChissaQAQ/TaskbarLyrics/issues)，附上应用版本、Windows 版本、播放器、显示缩放和复现步骤。日志和截图请先隐去个人信息。

项目使用 [MIT 许可证](LICENSE)。UI 基于 [CPUI](https://github.com/DEEIX-AI/cpui)，附[许可文本](licenses/cpui/LICENSE)和[声明](licenses/cpui/NOTICE)。
