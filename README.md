# 任务栏歌词（Taskbar Lyrics）

[![release](https://img.shields.io/github/v/release/ChissaQAQ/TaskbarLyrics?label=release)](https://github.com/ChissaQAQ/TaskbarLyrics/releases/latest)
[![downloads](https://img.shields.io/github/downloads/ChissaQAQ/TaskbarLyrics/total?label=downloads)](https://github.com/ChissaQAQ/TaskbarLyrics/releases)
[![build](https://github.com/ChissaQAQ/TaskbarLyrics/actions/workflows/build.yml/badge.svg)](https://github.com/ChissaQAQ/TaskbarLyrics/actions/workflows/build.yml)
[![license](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

在 Windows 任务栏里显示正在播放的歌的歌词。歌词条是任务栏的子窗口，不是浮在上面的悬浮窗。

![演示](docs/demo.gif)

## 下载

在 [Releases](https://github.com/ChissaQAQ/TaskbarLyrics/releases/latest) 下载 `TaskbarLyrics.exe`，双击运行，不用安装。

需要先装 [.NET 10 Desktop Runtime](https://dotnet.microsoft.com/download/dotnet/10.0)，没装的话程序会提示。

更新记录见 [CHANGELOG.md](CHANGELOG.md)。

### 前提：播放器必须打开「系统媒体控件（SMTC）」上报

程序通过 Windows 的系统媒体控件（SMTC）知道你在听什么。播放器没开这个上报的话，歌词条会一直显示「暂无歌词」。

检查方法：播放时按一下音量键，系统弹出的媒体浮层里能看到歌名和封面就没问题。

看不到的话去播放器设置里找，一般在「设置 → 播放」下面，名字类似「在系统媒体控件中显示」。网易云音乐和 QQ 音乐的部分版本默认是关的。Spotify 和浏览器默认会上报，不过浏览器在程序的黑名单里，要用的话在设置里取消屏蔽。

## 功能

- 任务栏模式和浮动窗口模式
- 宽度跟着歌词长短变，也可以自动避开任务栏图标
- 逐字高亮（酷狗 KRC），太长的行会跟着进度横向滚动
- 双行显示：外文歌下行是译文或罗马音，中文歌下行是下一句
- 鼠标移上去显示封面、上一首 / 播放 / 下一首和歌名
- 专辑封面
- 过滤作词、作曲这类制作信息
- 文字颜色跟随系统深浅色，也可以自定义
- 居中或左对齐
- 全屏时自动隐藏
- 单曲循环时歌词会重新开始
- 播放器黑名单
- 自动检查更新，一键更新
- 歌词缓存到本地（30 天，最多 400 首），听过的歌断网也有词
- 锁定位置后鼠标穿透
- 听歌统计：累计听了多久、每天 / 周 / 月的时长、最常听的歌 / 歌手 / 专辑（按次数或时长排）、越听越多的歌手（跟上一段时间比）、一天里和一周里什么时候听，还有几张趣味小卡片；可以只看某个播放器
- 年度听歌报告，统计页和年报都能存成图片或复制去分享（图里没有文件路径）
- 统计页和年报的榜单配专辑封面、歌手头像
- 托盘图标

设置、听歌记录和日志存在 `%AppData%\TaskbarLyrics\`，封面和歌词缓存存在 `%LocalAppData%\TaskbarLyrics\`，exe 旁边不放任何文件。设置的「关于」页里有「数据文件夹」，点「打开」直接过去。删掉 `config.json` 就恢复默认。

想让设置和记录跟着 exe 走（比如放在 U 盘里），在 exe 旁边建一个叫 `TaskbarLyrics-data` 的文件夹，数据就全存进去（原来存在用户目录里的会搬进来）。

1.0.31 及以前的版本把数据放在 exe 旁边，第一次打开新版时会自动搬过去。

听歌统计记在数据文件夹的 `stats` 里，一个月一个文件，只存在本机，不上传。设置里可以关掉记录，也可以一键清空。每段记录有：开始时间和时区、听了多久、歌名、歌手、播放器，以及播放器报了的专辑、专辑歌手、曲目号、流派、随机 / 循环模式、歌曲时长和播放进度、这段为什么结束（暂停、切歌之类），还有歌词库里匹配到的歌曲 id 和专辑。

统计页的封面和头像是播放时顺带存的：一首歌听满 8 秒后，封面优先用播放器给的那张，没有再从歌词的同一来源（网易云 / QQ 音乐）下载，歌手头像也从那里来。图存在缓存文件夹的 `art-cache` 里，打开统计页不联网，以前听的歌不会补图。设置里可以关掉，清空听歌记录时一起清掉。

## 原理

- 歌名、歌手和播放状态从 SMTC 读。网易云不报播放进度，所以进度是本地计时算的
- 歌词依次从网易云、QQ 音乐、LRCLIB 找，逐字时间轴来自酷狗 KRC
- 用 `SetParent` 把窗口挂进任务栏（主屏 `Shell_TrayWnd`，副屏 `Shell_SecondaryTrayWnd`）

## 已知问题

- 网易云音乐等不上报播放进度的客户端，拖进度条感知不到（换首歌就好了），程序启动前就在放的歌会从启动那一刻开始计时；QQ 音乐、Spotify、Apple Music、浏览器等上报 SMTC 时间轴的播放器支持拖进度条和中途启动对齐
- 罗马音只有网易云有

## 开发

```powershell
dotnet build -c Release

# 先关掉正在运行的程序，不然 exe 被占用会报 MSB4018
Stop-Process -Name TaskbarLyrics -Force -ErrorAction SilentlyContinue
dotnet publish -c Release -r win-x64 --self-contained false `
  -p:PublishSingleFile=true -o publish

# 测试歌词抓取（不读缓存）。时长秒可省略，网易云客户端不报时长
publish/TaskbarLyrics.exe --lyrics-test "歌名" "歌手" [translation|romaji|off] [时长秒]

# 测试检查更新
publish/TaskbarLyrics.exe --update-test

# 听歌统计自测：不带参数跑断言；report 对本机真实记录出文字报告；
# shot 把统计窗口、分享图、年度报告渲染成 PNG，浅色深色各一套（默认合成数据，加 real 用真实记录）
publish/TaskbarLyrics.exe --stats-test [report | shot <目录> [real]]
```

代码结构：

| 路径 | 内容 |
| --- | --- |
| `App.xaml(.cs)` | 应用入口与命令行自测/更新分发 |
| `Core/MainController.cs` | 主循环，读 SMTC、找当前行、交给界面 |
| `Core/AppConfig.cs` / `AppPaths.cs` / `Log.cs` / `Updater.cs` | 配置、数据目录与旧版迁移、日志、检查和安装更新 |
| `Media/SmtcListener.cs` | 监听系统媒体控件 |
| `Media/Lyrics.cs` / `LyricsCache.cs` | 抓歌词、选版本、对齐译文和逐字时间、本地缓存 |
| `Media/ArtCollector.cs` / `ArtCache.cs` | 播放时收集封面和头像、本地图片缓存 |
| `Platform/NativeMethods.cs` / `TaskbarFreeSpace.cs` | 挂进任务栏、置顶、鼠标穿透、计算任务栏空位 |
| `Platform/Theme.cs` / `Autostart.cs` | 系统深浅色检测、开机自启 |
| `Stats/ListenStats.cs` / `StatsReport.cs` | 记录听歌片段、读写统计文件、汇总统计 |
| `Stats/ShareImage.cs` / `StatsSelfTest.cs` | 把界面存成分享图、听歌统计控制台自测 |
| `UI/OverlayWindow.xaml(.cs)` / `KaraokeText.cs` | 歌词显示、动画与逐字高亮 |
| `UI/SettingsWindow.xaml(.cs)` / `TrayIcon.cs` | 设置窗口、托盘图标 |
| `UI/StatsWindow.xaml(.cs)` / `YearReportWindow.xaml(.cs)` / `StatsResources.xaml` | 统计窗口、年度报告与共享样式 |

不少看着多余的写法是为了绕开 Windows 的坑，注释里有写原因，改之前可以先看看。

## 反馈

有问题可以提 [Issue](https://github.com/ChissaQAQ/TaskbarLyrics/issues)。提之前先确认 SMTC 是通的，再附上程序、Windows 和播放器的版本。歌词有问题的话请写上歌名和歌手。

## 许可

代码使用 [MIT](LICENSE) 许可。

歌词、专辑封面和歌手头像来自网易云音乐、QQ 音乐、LRCLIB 和酷狗的公开接口，版权归原权利方。本地缓存只是为了少发请求：歌词 30 天后过期，图片超过 1500 张时先删最久没看的。仅供个人使用。
