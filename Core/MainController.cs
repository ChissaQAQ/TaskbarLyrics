// 主装配（移植自 main.py 的 App 类）：
// SMTC 后台监听 + 歌词抓取（切歌触发、首选源失败 5s 自愈重试）+
// 50ms 歌词节拍（本地插值 → 逐字 Seek）+ 1.5s 贴合/全屏检查 + 菜单动作。
using System.IO;
using System.Net.Http;
using System.Threading;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;

namespace TaskbarLyrics;

public sealed class MainController : IDisposable
{
    public AppConfig Cfg { get; }

    private OverlayWindow? _overlay;
    private TrayIcon? _tray;
    private readonly CancellationTokenSource _cts = new();
    private DispatcherTimer? _lyricsTimer;  // 50ms：按本地计时刷新当前歌词行/逐字
    private DispatcherTimer? _dockTimer;    // 1.5s：周期贴合任务栏 + 全屏检测

    // ---- 播放状态与歌词（_state/_lines/_karaoke 跨线程读写，用 volatile 引用）----
    private volatile PlaybackState? _state;
    private volatile List<LyricLine>? _lines;
    private volatile Dictionary<int, List<KaraokeWord>> _karaoke = new();
    private volatile string _songKey = "";
    // 曲库登记的歌曲时长（毫秒，未知为 0）。网易云客户端的 SMTC 完全不上报 timeline
    // （实测 Position/EndTime 恒为 0、LastUpdatedTime 停在 1601 年），单曲循环检测
    // 只能靠这个补位。volatile int 而非 double：C# 不允许 volatile double
    private volatile int _fetchedDurMs;
    // 同一份抓取结果给听歌统计的那份（时长、曲库 id、专辑），与 _fetchedDurMs 同生同灭；
    // 整个对象一次换掉，统计那边读不到时长是新的、id 还是旧的这种半截状态
    private volatile LyricsMatch? _fetchedMatch;
    private double? _retryAt;
    private int _retryCount;
    // 这首歌当前上屏结果的排名（见 RankOf），-1 表示这首歌还没有抓取落地过。
    // 切歌（含改设置触发的重抓）时复位：首次抓取无条件接受，之后的自愈重试只接受严格更好的
    private int _shownRank = -1;
    // 切歌复位（OnState，SMTC 线程）与抓取结果落地（FetchLyrics 回调，线程池）互斥。
    // 不锁的话回调刚过完版本检查、切歌恰好在这时复位，上一首的歌词和排名就会写到新歌头上——
    // 排名一旦被写成「网易云完整结果」，新歌自己的抓取反倒会被当成「不够好」拒掉
    private readonly object _fetchLock = new();
    private CancellationTokenSource? _fetchCts;
    private double? _lastReplayAt; // 上次单曲循环归零的时刻（节流，理由见 UpdateLine）
    private readonly object _coverLock = new();
    private string _coverSong = ""; // 已处理封面的歌曲
    private byte[]? _shownCoverBytes; // 已上屏的封面字节（引用比较，切歌即清、新字节即换）
    private bool _fastTick;
    private bool _disposed;
    private double? _pausedSince;  // 暂停起始时刻（超时后改显歌曲信息）
    private double? _nullSince;    // SMTC 会话消失起始时刻（防抖：瞬断不隐藏窗口）
    private int _fetchVersion;   // 防止过期歌词回写
    // 「仅这首歌」的临时偏移：叠加在全局偏移上，不存盘，换了歌就回正（见 SongOffsetFor）。
    // 认歌用播放状态的 Key（歌名｜歌手）而不是 _songKey：改设置、清缓存重抓歌词时
    // _songKey 会被清空，借用它的话没切歌也会把临时偏移清掉。
    // 还要连同来源一起记：自动选源时，用户的播放器一暂停，显示就可能被另一个停在别的歌上的
    // 播放器（常见的是开着没关的网易云）顶走，只比 Key 会把它当成切歌，继续播放时偏移已经没了。只在 UI 线程读写
    private int _songOffsetMs;
    private string _songOffsetKey = "";
    private string _songOffsetSource = "";

    // 当前正在显示的行（用于变化检测与设置即时生效重建）
    private string _shownOriginal = "\u0001"; // 初值保证首帧必刷新
    private string _shownTranslation = "";
    private bool _shownHasWords;

    // 无逐字数据时「合成匀速进度」的结果缓存（键：行文本 + 行时长）。
    // UpdateLine 每 50ms 就跑一轮，而合成结果只取决于这两样，不缓存的话同一句歌词
    // 显示几秒就要白切几十遍字，且绝大多数结果紧接着就在下面的变化检测里被丢掉。
    // 不必在切歌时失效：两首歌里凑巧同文本同时长的行，合成出来本来就该一样。
    private string _synthText = "";
    private int _synthDurMs;
    private IReadOnlyList<KaraokeWord>? _synthWords;
    private bool _lastPlaying;
    private bool _forceLine;
    private bool _forceMedia;    // 设置变更后强制重建歌曲信息层

    private volatile bool _quit;

    public MainController()
    {
        Cfg = AppConfig.Load();
    }

    private OverlayWindow Overlay => _overlay!;

    /// <summary>还活着的覆盖层（重建间隙返回 null，调用方跳过本轮刷新）。</summary>
    private OverlayWindow? Live => _overlay is { IsAlive: true } w ? w : null;

    /// <summary>窗口意外消失时立刻排一次重建（不等 1.5s 周期兜底）。</summary>
    private void HookOverlay(OverlayWindow w)
    {
        w.Closed += (_, _) =>
        {
            if (_quit) return; // 菜单退出走的也是 Close，别把自己救回来
            // Closed 处理中窗口还在拆，重建推到下一个消息循环轮次
            Application.Current?.Dispatcher.BeginInvoke(RebuildOverlay);
        };
    }

    /// <summary>重建覆盖层窗口并挂回任务栏。
    ///
    /// 覆盖层是 Shell_TrayWnd 的子窗口，explorer 重启（崩溃自恢复、系统更新、
    /// 手动重启资源管理器——都是常规事件）会销毁任务栏，我们的子窗口被连带销毁。
    /// 托盘图标是 WinForms NotifyIcon，它自己处理 TaskbarCreated 广播能自愈；
    /// WPF 窗口不能——而 TaskbarCreated 只发给顶层窗口，我们既收不到、
    /// 收到时窗口也已经不存在了。所以自愈路径是「窗口没了 → 等任务栏就绪 → 重建」。
    /// 配合 App.xaml 的 ShutdownMode=OnExplicitShutdown（否则窗口一关进程就退）。</summary>
    private void RebuildOverlay()
    {
        if (_quit || Live != null) return; // 已经被上一条路径救回来了
        // 任务栏还没起好（explorer 正在启动）：这轮不建，留给 1.5s 周期再试。
        // 没有宿主可挂的窗口会以普通顶层窗形式闪在屏幕中间
        if (Cfg.Mode == "taskbar" && NativeMethods.ResolveTaskbar(Cfg.Monitor).Tray == IntPtr.Zero)
            return;

        _overlay = new OverlayWindow(this);
        HookOverlay(_overlay);
        _overlay.Show();
        _overlay.Dock();
        _overlay.UpdateFullscreen();
        _overlay.SetPlaying(_lastPlaying);
        // 状态重新灌进新窗口：封面按字节引用去重，清掉记录让监听侧下一轮重新推送；
        // _forceLine/_forceMedia 让下面这次节拍用当前歌词重建两层视觉
        lock (_coverLock)
        {
            _coverSong = "";
            _shownCoverBytes = null;
        }
        _shownOriginal = "";
        _forceLine = true;
        _forceMedia = true;
        OnLyricsTick();
    }

    public void Run()
    {
        TaskbarFreeSpace.Start(); // 任务栏空档的 UIA 枚举跑在后台线程，UI 线程只读快照
        _overlay = new OverlayWindow(this);
        HookOverlay(_overlay);
        _overlay.Show();
        _tray = new TrayIcon(this);
        // 首次运行再用托盘通知交代一句：正在放歌的话歌词条直接出歌词，看不到下面那段占位引导；
        // 托盘图标在 Win11 上默认收在 ^ 里，不说的话新用户找不到菜单和设置。
        // 通知会进通知中心，错过了也找得回来
        if (Cfg.ShowGuide) _tray.ShowTip(GuideBalloon);
        // 自启路径自愈：exe 挪位置后注册表里的旧路径会静默失效，启动时幂等刷新
        try { if (Autostart.IsEnabled()) Autostart.SetEnabled(true); }
        catch (SystemException) { /* 注册表写失败不致命 */ }

        Updater.Cleanup(); // 清掉上次更新留下的临时新 exe
        // 启动时自动检查更新（发现新版本 → 右键菜单出现更新入口）。
        // 距上次成功检查不足 6 小时就跳过：新版一天也发不了几个，而 GitHub 匿名接口
        // 每小时只有 60 次配额、还是按出口 IP 共享的，一天开关十几次机器就能耗掉一截；
        // 真撞上限流反而查不到更新。用户手动点「检查更新」不受这里限制
        if (Cfg.UpdateCheck
            && DateTimeOffset.UtcNow.ToUnixTimeSeconds() - Cfg.LastUpdateCheck > 6 * 3600)
            _ = Task.Run(async () =>
            {
                try { await CheckForUpdateAsync(); }
                catch { /* 启动检查失败静默（失败原因已在 CheckForUpdateAsync 里落日志） */ }
            });

        _lyricsTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(50) };
        _lyricsTimer.Tick += (_, _) => OnLyricsTick();
        _lyricsTimer.Start();

        _dockTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(1500) };
        _dockTimer.Tick += (_, _) =>
        {
            // 覆盖层没了（explorer 重启把宿主任务栏连带我们的子窗口一起销毁）：
            // 先把它造回来，本轮不做贴合
            if (_overlay == null || !_overlay.IsAlive)
            {
                RebuildOverlay();
                return;
            }
            Overlay.Dock();
            Overlay.UpdateFullscreen();
            Overlay.EnsureVisibility();
            // 顺带盯一眼系统主题：Windows 换深浅色（含日落自动切换）时不给普通窗口
            // 发任何我们收得到的通知，只能轮询。读一个注册表值的开销远小于这轮已经做的
            // 任务栏贴合，1.5 秒的延迟用户也察觉不到
            if (Theme.Refresh()) ApplyTheme();
        };
        _dockTimer.Start();

        // 听歌记录挂在 SMTC 回调上，得在开始轮询之前就位
        _stats = new ListenRecorder(() => StatsStore.DefaultDir);
        _art = new ArtCollector(() => Cfg.StatsEnabled && Cfg.StatsImages);
        var token = _cts.Token;
        Task.Run(() => SmtcListener.PollAsync(OnState, token,
            () => Cfg.PlayerSource, () => Cfg.PlayerBlocklist), token);
    }

    // ---- SMTC 回调（后台线程，只更新数据）----

    private void OnState(PlaybackState? state)
    {
        if (_quit) return;
        if (state == null || state.Title.Length == 0)
        {
            _state = null;
            _stats?.Observe(null, null);
            _art?.Observe(null, null);
            return;
        }
        _state = state;

        // 专辑封面：切歌立即清掉旧封面，监听到新字节后立即上屏
        bool clearCover = false;
        byte[]? newCoverBytes = null;
        lock (_coverLock)
        {
            if (state.Key != _coverSong)
            {
                _coverSong = state.Key;
                _shownCoverBytes = null;
                clearCover = true;
            }
            if (state.CoverBytes != null && !ReferenceEquals(state.CoverBytes, _shownCoverBytes))
            {
                _shownCoverBytes = state.CoverBytes;
                newCoverBytes = state.CoverBytes;
            }
        }
        if (clearCover && !_quit)
            Application.Current?.Dispatcher.BeginInvoke(() => Live?.SetCover(null));
        if (newCoverBytes != null && !_quit)
            Application.Current?.Dispatcher.BeginInvoke(() => DecodeAndSetCover(newCoverBytes));
        if (state.Playing && !_fastTick && !_quit)
            Application.Current?.Dispatcher.BeginInvoke(OnLyricsTick);

        // 首选源（网易云）偶发失败时会落到无译文的备选源，且结果缓存整首歌——
        // 标记 5 秒后重试（每首歌最多 2 次），让译文自愈（全部在 _fetchLock 内判断，消除跨线程竞态）
        lock (_fetchLock)
        {
            var needRetry = _retryAt.HasValue && Clock.Now >= _retryAt && state.Key == _songKey;
            if (state.Key != _songKey || needRetry)
            {
                if (state.Key != _songKey)
                {
                    _retryCount = 0;
                    _shownRank = -1; // 新歌的首次抓取无论好坏都要接受
                    _lastReplayAt = null; // 切歌后重置单曲循环检测
                    _lines = null;
                    _karaoke = new Dictionary<int, List<KaraokeWord>>();
                    _fetchedDurMs = 0;
                    _fetchedMatch = null;
                }
                _songKey = state.Key;
                _retryAt = null;
                FetchLyricsLocked(state);
            }
        }

        // 放在切歌复位之后：先清掉上一首的时长，才不会拿它去算新歌的播放次数。
        // 记录关掉时喂 null，正在累计的那段就地落盘，之后不再记
        _stats?.Observe(Cfg.StatsEnabled ? state : null, _fetchedMatch);
        _art?.Observe(state, _fetchedMatch);
    }

    // 抓取结果的好坏排名：无歌词 0 < 歌手对不上的备胎（可能是同名翻唱）1 < 备选源（QQ/LRCLIB，没有译文）2
    // < 网易云但打了折扣（首选候选请求失败落到次选、或逐字请求失败）3 < 网易云完整结果 4。
    // 备胎排在备选源之下：宁可没有译文，也要原唱的时间轴——重试拿到 QQ 的原唱就该顶掉网易云的翻唱
    private const int RankBest = 4;

    private static int RankOf(Lyrics.FetchResult r) =>
        r.Lines is not { Count: > 0 } ? 0
        : r.ArtistMismatch ? 1
        : r.Source != "_fetch_netease" ? 2
        : r.Degraded ? 3
        : RankBest;

    private void FetchLyricsLocked(PlaybackState state)
    {
        var version = Interlocked.Increment(ref _fetchVersion);
        // 切歌或重抓时立刻取消上一首未完成的 HTTP 请求链，防止连切打爆接口触发 405 限流
        try { _fetchCts?.Cancel(); _fetchCts?.Dispose(); } catch { }
        var fetchCts = CancellationTokenSource.CreateLinkedTokenSource(_cts.Token);
        _fetchCts = fetchCts;
        var ct = fetchCts.Token;
        var (title, artist, durationS) = (state.Title, state.Artist, state.DurationS);
        var key = state.Key;
        var withKaraoke = Cfg.Karaoke;
        var secondLine = Cfg.SecondLine;
        Task.Run(async () =>
        {
            Lyrics.FetchResult r;
            try
            {
                r = await Lyrics.FetchAsync(title, artist, durationS, withKaraoke, secondLine, ct: ct);
            }
            catch (OperationCanceledException) when (ct.IsCancellationRequested)
            {
                return;
            }
            catch
            {
                r = new Lyrics.FetchResult(null, new Dictionary<int, List<KaraokeWord>>(), "", 0);
            }
            lock (_fetchLock)
            {
                if (version != _fetchVersion || _quit) return;
                var rank = RankOf(r);
                if (_shownRank < 0 || rank > _shownRank)
                {
                    _shownRank = rank;
                    _lines = r.Lines;
                    _karaoke = r.Karaoke;
                    _fetchedDurMs = (int)(r.SongDurationS * 1000);
                    _fetchedMatch = new LyricsMatch(key, r.SongDurationS, r.MatchId, r.MatchAlbum,
                        r.MatchCover, r.MatchArtists);
                }
                var primaryHopeless = r.PrimaryNotFound && _shownRank > 0;
                if (_shownRank < RankBest && !primaryHopeless && _retryCount < 2)
                {
                    _retryCount++;
                    _retryAt = Clock.Now + 5;
                }
            }
        });
    }

    private void DecodeAndSetCover(byte[] bytes)
    {
        BitmapSource? cover = null;
        try
        {
            var img = new BitmapImage();
            img.BeginInit();
            img.CacheOption = BitmapCacheOption.OnLoad;
            img.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
            // 任务栏封面最多显示 ~48 DIP（高 DPI 约 96px），按 128px 解码避免 3000x3000 封面吃掉 36MB 内存
            img.DecodePixelWidth = 128;
            img.StreamSource = new MemoryStream(bytes);
            img.EndInit();
            img.Freeze();
            if (!IsPlaceholderCover(img)) cover = img;
        }
        catch
        {
            cover = null;
        }
        Live?.SetCover(cover);
    }

    /// <summary>网易云无封面时给的白占位图（判据见 DecodeAndSetCover）。听歌统计存封面时也用它把关。</summary>
    internal static bool IsPlaceholderCover(BitmapSource img)
    {
        var (stddev, mean, chroma) = CoverStats(img);
        return stddev < 8 && mean > 180 && chroma < 12;
    }

    /// <summary>缩放到 8x8 算灰度的 (标准差, 均值)（对应 PIL 的 ImageStat），
    /// 外加色度：逐像素 RGB 最大分量减最小分量的平均，纯灰图为 0。</summary>
    private static (double Stddev, double Mean, double Chroma) CoverStats(BitmapSource img)
    {
        var scaled = new TransformedBitmap(img,
            new ScaleTransform(8.0 / img.PixelWidth, 8.0 / img.PixelHeight));
        var gray = new FormatConvertedBitmap(scaled, PixelFormats.Gray8, null, 0);
        var pixels = new byte[64];
        gray.CopyPixels(pixels, 8, 0);
        var mean = 0.0;
        foreach (var b in pixels) mean += b;
        mean /= pixels.Length;
        var varSum = 0.0;
        foreach (var b in pixels) varSum += (b - mean) * (b - mean);
        var bgra = new FormatConvertedBitmap(scaled, PixelFormats.Bgra32, null, 0);
        var color = new byte[64 * 4];
        bgra.CopyPixels(color, 8 * 4, 0);
        var chroma = 0.0;
        for (var p = 0; p < color.Length; p += 4)
        {
            var (b, g, r) = (color[p], color[p + 1], color[p + 2]);
            chroma += Math.Max(r, Math.Max(g, b)) - Math.Min(r, Math.Min(g, b));
        }
        return (Math.Sqrt(varSum / pixels.Length), mean, chroma / 64);
    }

    // ---- 歌词节拍（UI 线程 50ms）----

    // 新手引导的文案（见 AppConfig.ShowGuide）。占位引导第二行用的是译文字号，
    // 空档窄时会被截成省略号：要紧的话放前面，「右键」那半句托盘通知里还会再说一遍
    private const string GuideTitle = "任务栏歌词已就绪";
    private const string GuideHint = "播放音乐后歌词显示在这里，右键打开菜单";
    private const string GuideBalloon =
        "已在后台运行。播放音乐后歌词会显示在任务栏上；右键歌词或托盘图标"
        + "（可能收在任务栏右下角的 ^ 里）可以切换模式、打开设置。";

    /// <summary>新手引导到此为止：放出了第一首歌，或者用户已经自己用过右键菜单。</summary>
    public void EndGuide()
    {
        if (!Cfg.ShowGuide) return;
        Cfg.ShowGuide = false;
        SaveCfg();
    }

    private void SyncTickCadence(bool fast)
    {
        if (fast == _fastTick) return;
        _fastTick = fast;
        if (_lyricsTimer != null)
            _lyricsTimer.Interval = TimeSpan.FromMilliseconds(fast ? 50 : 500);
        App.SetHighResTimer(fast);
    }

    private void OnLyricsTick()
    {
        var state = _state;
        if (state != null && _songOffsetKey.Length > 0
            && state.SourceId == _songOffsetSource && state.Key != _songOffsetKey)
        {
            _songOffsetKey = "";
            _songOffsetSource = "";
            _songOffsetMs = 0;
        }
        if (Live == null) return;
        if (state == null)
        {
            _nullSince ??= Clock.Now;
            if (Clock.Now - _nullSince.Value > 2.0)
            {
                _pausedSince = null;
                if (Cfg.ShowGuide)
                {
                    Overlay.SetMedia(GuideTitle, GuideHint);
                    Overlay.SetInfoMode(true);
                }
                else
                {
                    Overlay.SetInfoMode(false);
                    Overlay.SetMedia("", "");
                }
                if (_shownOriginal != "")
                {
                    _shownOriginal = "";
                    _shownTranslation = "";
                    Overlay.SetLine("", "", null, 0, false);
                }
                _tray?.UpdateTooltip(null, Cfg.Locked);
                SyncTickCadence(false);
            }
            return;
        }
        _nullSince = null;
        EndGuide();

        if (state.Playing) _pausedSince = null;
        else _pausedSince ??= Clock.Now;
        var pausedLong = _pausedSince.HasValue && Clock.Now - _pausedSince.Value > 5;
        Overlay.SetMedia(state.Title, state.Artist, _forceMedia);
        _forceMedia = false;
        Overlay.SetInfoMode(pausedLong);
        _tray?.UpdateTooltip(state, Cfg.Locked);

        // 仅在全屏隐藏或手动隐藏时跳过歌词行重建与逐字动画同步，避免玩游戏时后台空烧 CPU
        if (Overlay.IsSuppressed)
        {
            SyncTickCadence(false);
            return;
        }
        SyncTickCadence(state.Playing && !pausedLong);

        string original;
        string translation;
        IReadOnlyList<KaraokeWord>? words = null;
        double lineElapsed = 0;
        var lines = _lines;
        if (lines is { Count: > 0 })
        {
            var offsetMs = Cfg.OffsetMs + SongOffsetFor(state);
            var posMs = Math.Max(0, (int)(state.CurrentPositionS() * 1000) + offsetMs);
            // 单曲循环检测：插值进度超过歌曲时长 → 判定为重播，计时归位。
            // 必须用未截断进度：截断进度永不超过 DurationS，
            // 长尾奏（>20s）歌曲会在第一次播放的尾奏里被误判成重播
            var unclampedMs = (int)(state.CurrentPositionUnclampedS() * 1000);
            // 歌曲时长：SMTC 优先，网易云那种压根不上报 timeline 的用曲库登记的时长补。
            // 时长来自曲库时容差放宽些——匹配到的可能是同一首歌的另一版本，差几秒很常见
            var songDurS = state.DurationS > 0 ? state.DurationS : _fetchedDurMs / 1000.0;
            var tolMs = state.DurationS > 0 ? 2000 : 5000;
            // 一无所知时才退回启发式。余量原先是 20s，尾奏长过它的歌（长器乐尾奏、
            // Live 版）一进尾奏就被判成重播、进度归零、显示回开头那句——主人反馈的
            // 「快结束时又显示开头歌词」就是这条。放宽到 45s：宁可漏判一次重播
            // （歌词多停在末句几秒，之后靠下面的余数归位自动追上），也不能错判
            var assumedEndMs = songDurS > 0 ? (int)(songDurS * 1000) : lines[^1].Ms + 45000;
            // 归零必须节流，但不能只允许一次：
            // 播放器把 DurationS 报小（或尾奏长于上报时长）时，归位后下一轮读到的真实
            // 进度依旧超时，不节流就会每 0.5s 归位一次、歌词永远卡在第一行；可只归位一次
            // 又会让单曲循环从第三遍起彻底失效——标记一旦置位就只有切歌才复位。
            // 闸门取半首歌长：真正的重播得走完整首才会再次触发，绝不会被这道闸挡住。
            var replayGuardS = songDurS > 0 ? Math.Max(20.0, songDurS * 0.5) : 20.0;
            if ((_lastReplayAt == null || Clock.Now - _lastReplayAt.Value > replayGuardS)
                && unclampedMs > assumedEndMs + tolMs)
            {
                _lastReplayAt = Clock.Now;
                // 归位到「已经进入这一遍多少」，而不是一律归零：判定天生滞后
                // （得等插值越过歌曲末尾才知道），归零会把这段滞后量当成永久错位
                // 摊到整首歌上——第二遍从头到尾都比人声慢一截。
                // 必须对歌长取模而不是只减一遍：超出不止一遍时（比如歌词晚到，插值早已
                // 循环过好几遍），只减一遍的进度仍在末尾之后，歌词会一直卡在最后一句，
                // 要等闸门放行（半首歌之后）才再往回减一遍
                var overMs = assumedEndMs > 0 ? unclampedMs % assumedEndMs : 0;
                state.SetBase(overMs / 1000.0, Clock.Now);
                posMs = Math.Max(0, overMs + offsetMs);
            }
            var (index, orig, trans) = Lyrics.CurrentLine(lines, posMs);
            if (index < 0)
            {
                // 还没到第一句（前奏）：上行歌名、下行歌手两行显示，与闲置信息一致
                original = state.Title;
                translation = state.Artist;
            }
            else
            {
                original = orig;
                translation = trans;
                // 无译文/罗马音时（如中文歌），第二行显示下一句歌词
                if (translation.Length == 0 && Cfg.SecondLine != "off"
                    && index + 1 < lines.Count)
                    translation = lines[index + 1].Text;
                var lineStart = lines[index].Ms;
                lineElapsed = Math.Max(0, posMs - lineStart);
                if (orig.Length > 0 && Cfg.Karaoke)
                {
                    if (_karaoke.TryGetValue(lines[index].Ms, out var w))
                    {
                        words = w;
                    }
                    else
                    {
                        // 本行（或整首歌）没匹配到逐字：按行时长合成匀速进度，
                        // 长歌词跟随它从头滚到尾（不做来回走马灯），扫过效果整首歌一致
                        var lineDur = index + 1 < lines.Count
                            ? Math.Clamp(lines[index + 1].Ms - lines[index].Ms, 800, 10000)
                            : 5000;
                        if (_synthWords == null || _synthDurMs != lineDur || _synthText != orig)
                        {
                            _synthWords = Lyrics.SynthesizeWords(orig, lineDur);
                            _synthText = orig;
                            _synthDurMs = lineDur;
                        }
                        words = _synthWords;
                    }
                }
            }
        }
        else
        {
            // 无歌词可用：同样上行歌名、下行歌手两行显示
            original = state.Title;
            translation = state.Artist;
        }

        var hasWords = words != null;
        if (_forceLine || original != _shownOriginal || translation != _shownTranslation
            || hasWords != _shownHasWords)
        {
            _forceLine = false;
            _shownOriginal = original;
            _shownTranslation = translation;
            _shownHasWords = hasWords;
            Overlay.SetLine(original, translation, words, lineElapsed, state.Playing);
        }
        else
        {
            Overlay.SyncProgress(lineElapsed, state.Playing);
        }
        if (state.Playing != _lastPlaying)
        {
            _lastPlaying = state.Playing;
            Overlay.SetPlaying(state.Playing);
        }
    }

    // ---- 菜单动作 ----

    private bool _cfgSaveWarned;

    /// <summary>存配置。连退路（%AppData%）都写不进去时提示一次：
    /// 不提示的话用户只会发现「设置每次重启都变回去」，完全无从下手。
    /// 只提示一次——拖动窗口每次松手都会走到这里。</summary>
    public void SaveCfg()
    {
        if (Cfg.Save() || _cfgSaveWarned) return;
        _cfgSaveWarned = true;
        MessageBox.Show(
            $"设置无法保存到：\n{AppConfig.ConfigPath}\n\n"
            + "当前修改在本次运行内有效，但重启后会丢失。\n"
            + "请把程序放到有写入权限的目录（如桌面或用户目录）再试（详情见 error.log）。",
            "任务栏歌词", MessageBoxButton.OK, MessageBoxImage.Warning);
    }

    public void SetMode(string mode)
    {
        Cfg.Mode = mode;
        SaveCfg();
        ApplySettings(refetchLyrics: false);
    }

    public void SetLocked(bool locked)
    {
        Cfg.Locked = locked;
        SaveCfg();
        _overlay?.SetLocked(locked); // --settings 模式下无覆盖层
    }

    /// <summary>右键菜单切换自动避让任务栏元素。</summary>
    public void ToggleAutoPosition()
    {
        Cfg.AutoPosition = !Cfg.AutoPosition;
        SaveCfg();
        ApplySettings(refetchLyrics: false);
    }

    // 歌词偏移的快捷调整范围与设置页保持一致（±3s）：
    // 菜单能调到设置页校验不接受的值，会变成「一打开设置就报错、不改都存不了」
    private const int MaxOffsetMs = 3000;

    /// <summary>当前偏移的菜单文案。正值＝歌词提前（posMs 加得多，查到更靠后的行）。
    /// 全局和本首分开写：只给一个合计数，用户分不清回正之后会剩多少</summary>
    public string OffsetLabel()
    {
        static string Fmt(int ms) => $"{ms / 1000.0:+0.0;-0.0}s";
        var song = SongOffsetFor(_state);
        if (Cfg.OffsetMs == 0 && song == 0) return "当前无偏移";
        if (song == 0) return $"全局 {Fmt(Cfg.OffsetMs)}";
        if (Cfg.OffsetMs == 0) return $"本首 {Fmt(song)}";
        return $"全局 {Fmt(Cfg.OffsetMs)} · 本首 {Fmt(song)}";
    }

    /// <summary>菜单快调歌词偏移（deltaMs 正数＝更提前）。到边界就停在边界。</summary>
    public void NudgeOffset(int deltaMs) => SetOffset(Cfg.OffsetMs + deltaMs);

    /// <summary>眼下有没有一首歌可以挂临时偏移（菜单据此把「仅这首歌」几项置灰）。</summary>
    public bool HasSong => _state != null;

    /// <summary>s 这首歌身上的临时偏移。挂的不是它（刚切歌还没轮到下一拍清掉、显示被别的播放器
    /// 临时顶走），或压根没有播放会话，都按 0 算——菜单文案不会对着一首没在放的歌报「本首 -1.0s」。
    /// 调用方传自己手里那份 _state 快照，别在这里另读：SMTC 线程随时会换掉它，
    /// 同一拍里前后读到两首歌，就会拿这首的进度配上那首的偏移</summary>
    private int SongOffsetFor(PlaybackState? s) =>
        s != null && s.SourceId == _songOffsetSource && s.Key == _songOffsetKey ? _songOffsetMs : 0;

    /// <summary>菜单快调「仅这首歌」的偏移，方向同 <see cref="NudgeOffset"/>。</summary>
    public void NudgeSongOffset(int deltaMs)
    {
        // 没在放歌，「这首」无从说起（菜单里这几项也是灰的）
        if (_state is { } s) SetSongOffset(s, SongOffsetFor(s) + deltaMs);
    }

    public void ResetSongOffset()
    {
        if (_state is { } s) SetSongOffset(s, 0);
    }

    /// <summary>设当前这首歌的临时偏移。不存盘：它本来就只活到切歌，
    /// 重启程序后也该从全局偏移重新开始。范围单独夹在 ±3s，跟全局叠起来最多 ±6s</summary>
    private void SetSongOffset(PlaybackState state, int ms)
    {
        var clamped = Math.Clamp(ms, -MaxOffsetMs, MaxOffsetMs);
        if (clamped == SongOffsetFor(state)) return;
        _songOffsetMs = clamped;
        _songOffsetKey = clamped == 0 ? "" : state.Key;
        _songOffsetSource = clamped == 0 ? "" : state.SourceId;
        _forceLine = true;
        OnLyricsTick();
    }

    public void SetOffset(int ms)
    {
        var clamped = Math.Clamp(ms, -MaxOffsetMs, MaxOffsetMs);
        if (clamped == Cfg.OffsetMs) return;
        Cfg.OffsetMs = clamped;
        SaveCfg();
        // 偏移一变，当前该显示的可能已经是另一句了，立刻重算而不是等下一拍
        _forceLine = true;
        OnLyricsTick();
    }

    // ---- 检查更新 ----

    /// <summary>发现的新版本（右键菜单/设置页据此显示更新入口）。</summary>
    private volatile ReleaseInfo? _pendingUpdate;
    public ReleaseInfo? PendingUpdate
    {
        get => _pendingUpdate;
        private set => _pendingUpdate = value;
    }
    private bool _updating;

    /// <summary>正在下载更新（托盘菜单据此把更新入口置灰）。</summary>
    public bool IsUpdating => _updating;

    /// <summary>检查更新，返回状态文案；有更新时写入 PendingUpdate。</summary>
    public async Task<string> CheckForUpdateAsync()
    {
        try
        {
            var (latest, hasUpdate) = await Updater.CheckLatestAsync();
            // 记下成功时刻：启动检查据此节流（见构造里的启动检查处）
            Cfg.LastUpdateCheck = DateTimeOffset.UtcNow.ToUnixTimeSeconds();
            Cfg.Save(); // 存不进去只会让下次启动照旧检查一遍，无需理会失败
            if (latest == null) return "发布版本里没有可用的安装包";
            PendingUpdate = hasUpdate ? latest : null;
            return hasUpdate ? $"发现新版本 {latest.Tag}" : $"已是最新版本（v{Updater.CurrentVersion}）";
        }
        catch (UpdateCheckException ex)
        {
            // 原因明确（限流 / 404 / 5xx），直接把话讲给用户，不必记日志
            return ex.Message;
        }
        catch (Exception ex)
        {
            // 原先这里空吞：用户看到「检查失败」，error.log 里一个字都没有，无从下手
            Log.Error("update-check", ex);
            return ex is HttpRequestException or TaskCanceledException
                ? "连不上 GitHub（网络不通或被拦截），请稍后重试"
                : "检查失败，请稍后重试";
        }
    }

    /// <summary>下载并接力替换更新：成功后本进程退出、新版自动启动。</summary>
    public async Task<string> DownloadAndApplyAsync()
    {
        if (PendingUpdate == null || _updating) return "";
        _updating = true;
        try
        {
            var path = await Updater.DownloadAsync(PendingUpdate.AssetUrl);
            Updater.StartApplyAndExit(path, Quit); // 里面会退出本进程
            return "";
        }
        catch (Exception ex)
        {
            _updating = false;
            // 用户主动点的更新失败了，是罕见且需要追查的事，记一条现场
            // （检查更新那边同样会记，但原因讲得清的失败——限流、404——只回文案不记）
            Log.Error("update-download", ex);
            return ex is InvalidDataException
                ? "下载内容异常（更新源可能返回了错误页）"
                : "下载失败，请稍后重试";
        }
    }

    public void SetAutostart(bool enabled)
    {
        try { Autostart.SetEnabled(enabled); }
        catch (SystemException) { /* 注册表写失败不致命 */ }
    }

    /// <summary>设置窗口应用后：外观/布局即时生效；必要时重抓歌词。</summary>
    public void ApplySettings(bool refetchLyrics)
    {
        if (Live == null) return; // 仅设置模式（--settings）或窗口重建中：配置已保存，无界面可刷新
        if (refetchLyrics)
        {
            lock (_fetchLock) _songKey = ""; // 强制重新抓歌词（第二行/逐字内容变化）
        }
        Overlay.Dock();
        Overlay.UpdateFullscreen();
        Overlay.ApplyThemeChrome();
        _forceLine = true; // 用新外观重建当前行
        _forceMedia = true; // 同步重建歌曲信息层（字体/颜色/对齐可能变了）
        OnLyricsTick();
    }

    public bool RefetchLyrics()
    {
        if (_overlay == null) return false;
        lock (_fetchLock) _songKey = "";
        return _state != null;
    }

    /// <summary>只删当前这一首歌的歌词缓存并立刻重新联网抓取（托盘右键菜单用）。</summary>
    public bool ForceRefetchCurrentLyrics()
    {
        var s = _state;
        if (_overlay == null || s == null) return false;
        LyricsCache.Delete(LyricsCache.KeyFor(s.Title, s.Artist, s.DurationS, Cfg.Karaoke, Cfg.SecondLine));
        lock (_fetchLock)
        {
            _songKey = "";
            _retryAt = null;
        }
        return true;
    }

    public bool IsManualHidden => _overlay?.IsManualHidden ?? false;

    public void ToggleManualHidden()
    {
        if (Live == null) return;
        Overlay.SetManualHidden(!Overlay.IsManualHidden);
        if (!Overlay.IsSuppressed)
        {
            _forceLine = true;
            OnLyricsTick();
        }
    }

    /// <summary>手动添加一个播放器屏蔽关键词（设置页用）。</summary>
    public bool AddBlockKeyword(string keyword)
    {
        var k = keyword.Trim().ToLowerInvariant();
        if (k.Length == 0) return false;
        if (Cfg.PlayerBlocklist.Any(b => b.Equals(k, StringComparison.OrdinalIgnoreCase))) return false;
        SetBlocklist(Cfg.PlayerBlocklist.Append(k).ToList());
        return true;
    }

    /// <summary>恢复默认外观/行为设置（保留听歌统计开关与黑名单不误伤，或全量重置）。</summary>
    public void ResetDefaults()
    {
        var def = new AppConfig();
        Cfg.FontFamily = def.FontFamily;
        Cfg.FontSize = def.FontSize;
        Cfg.FontBold = def.FontBold;
        Cfg.TextColorMode = def.TextColorMode;
        Cfg.TextColor = def.TextColor;
        Cfg.TransColor = def.TransColor;
        Cfg.Shadow = def.Shadow;
        Cfg.Width = def.Width;
        Cfg.TextAlign = def.TextAlign;
        Cfg.ShowControls = def.ShowControls;
        Cfg.Mode = def.Mode;
        Cfg.Position = def.Position;
        Cfg.AutoPosition = def.AutoPosition;
        Cfg.AutoSide = def.AutoSide;
        Cfg.AutoAlign = def.AutoAlign;
        Cfg.XOffset = null;
        Cfg.XCenter = null;
        Cfg.FloatX = null;
        Cfg.FloatCx = null;
        Cfg.FloatY = null;
        Cfg.Monitor = def.Monitor;
        Cfg.Locked = def.Locked;
        Cfg.ShowCover = def.ShowCover;
        Cfg.SecondLine = def.SecondLine;
        Cfg.Karaoke = def.Karaoke;
        Cfg.OffsetMs = def.OffsetMs;
        Cfg.HideOnFullscreen = def.HideOnFullscreen;
        Cfg.PlayerSource = def.PlayerSource;
        Cfg.PlayerBlocklist = new List<string>(def.PlayerBlocklist);
        SaveCfg();
        _overlay?.SetLocked(Cfg.Locked);
        ApplySettings(refetchLyrics: true);
    }

    /// <summary>系统深浅色变了：重刷装饰件配色并重建行视觉。
    ///
    /// 必须重建行：颜色是建行时冻结进 Brush 的（冻结是为了让渲染层共享资源），
    /// 不重建的话画面上一个字都不会变。手动指定了颜色的用户只需要刷装饰件——
    /// 文字用他自己挑的颜色，不该被系统主题改掉。</summary>
    private void ApplyTheme()
    {
        if (Live == null) return;
        Overlay.ApplyThemeChrome();
        if (Cfg.TextColorMode == "custom") return;
        _forceLine = true;
        _forceMedia = true;
        OnLyricsTick();
    }

    public void Control(string action) => SmtcListener.Control(action);

    public string CurrentSourceId() => _state?.SourceId ?? "";

    /// <summary>设置页「屏蔽当前播放器」按钮：返回 (播放器 id, 按钮文字)，无会话时 id 为空。
    /// 调用方要把 id 跟文字一起记下、点击时原样交给 <see cref="ToggleBlock"/>：
    /// 点击时再取「当前播放器」的话，文字一过期（窗口开着时换了播放器，或刚屏蔽的那个
    /// 已被换下去）就会屏蔽掉另一个播放器，跟按钮上写的对不上。</summary>
    public (string SourceId, string Label) CurrentBlockToggle()
    {
        var sid = CurrentSourceId();
        if (sid.Length == 0) return ("", "屏蔽当前播放器（无会话）");
        return (sid, IsBlocked(sid) ? $"取消屏蔽『{sid}』" : $"屏蔽『{sid}』");
    }

    /// <summary>与 SmtcListener.PickSession 同一套规则：名单里的关键词是来源 id 的子串（均按小写比）即算屏蔽。</summary>
    private bool IsBlocked(string sid)
    {
        var s = sid.ToLowerInvariant();
        return Cfg.PlayerBlocklist.Any(b => s.Contains(b.ToLowerInvariant()));
    }

    /// <summary>切换某个播放器的屏蔽状态。解除时去掉所有命中它的关键词——
    /// 只去第一条的话，名单里恰好还有另一条也命中它时，点了等于没解除。</summary>
    public void ToggleBlock(string sourceId)
    {
        if (sourceId.Length == 0) return;
        var s = sourceId.ToLowerInvariant();
        SetBlocklist(IsBlocked(sourceId)
            ? Cfg.PlayerBlocklist.Where(b => !s.Contains(b.ToLowerInvariant())).ToList()
            : Cfg.PlayerBlocklist.Append(s).ToList());
    }

    /// <summary>设置页「已屏蔽的播放器」逐条解除。被屏蔽的播放器永远当不上「当前播放器」，
    /// 上面那个按钮对它无能为力（浏览器默认就在名单里），只能从这里放出来。</summary>
    public void Unblock(string keyword) =>
        SetBlocklist(Cfg.PlayerBlocklist.Where(b => b != keyword).ToList());

    /// <summary>整份换新而不是原地增删：SMTC 监听线程每轮都要枚举这份名单，
    /// 启动时检查更新写时间戳也会在后台线程序列化它，原地改会撞上「集合已修改」。
    /// 监听侧每轮现取名单，下一轮轮询（≤0.5s）即生效，不必等「应用」。</summary>
    private void SetBlocklist(List<string> list)
    {
        Cfg.PlayerBlocklist = list;
        SaveCfg();
    }

    private SettingsWindow? _settingsWin;

    /// <summary>打开设置窗口（单例）。ShowDialog 的模态只挡 WPF 窗口，
    /// 托盘图标的宿主是 WinForms 的隐藏窗口、照样响应右键，于是「打开设置…」
    /// 能在已有窗口之上再开一个：两个窗口各改各的配置、各自保存，后关的那个覆盖先关的。
    /// 已经开着就把它激活到前台，而不是再造一个。</summary>
    public void OpenSettings()
    {
        if (_settingsWin is { IsLoaded: true } open)
        {
            if (open.WindowState == WindowState.Minimized) open.WindowState = WindowState.Normal;
            open.Activate();
            return;
        }
        var win = new SettingsWindow(this);
        _settingsWin = win;
        win.Closed += (_, _) => { if (ReferenceEquals(_settingsWin, win)) _settingsWin = null; };
        win.ShowDialog();
    }

    // ---- 听歌统计 ----

    private ListenRecorder? _stats; // --settings 模式下没有记录器，统计直接读盘
    private ArtCollector? _art;     // 同上，--settings 模式下不存图
    private StatsWindow? _statsWin;

    /// <summary>关机、注销时把手里的片段落盘（App.OnSessionEnding 调用）。</summary>
    public void FlushStats() => _stats?.Flush();

    /// <summary>统计窗口要的全量片段，在后台线程调用。</summary>
    internal List<ListenSegment> LoadStatsSegments()
        => _stats?.Snapshot(StatsStore.AllDirs) ?? StatsStore.ReadAll(StatsStore.AllDirs);

    /// <summary>--settings 单开、主程序同时在跑：记录器在主程序手里，这边删了文件，
    /// 它之后落盘手里的片段时会把文件重新建出来，清不干净。</summary>
    internal bool StatsHeldElsewhere
    {
        get
        {
            if (_stats != null) return false;
            try
            {
                if (!Mutex.TryOpenExisting(App.InstanceMutexName, out var m)) return false;
                m.Dispose();
                return true;
            }
            catch (UnauthorizedAccessException) { return true; } // 以管理员身份跑着的那一份建的锁，打不开但确实在
            catch (Exception ex) { Log.Error("single-instance", ex); return false; }
        }
    }

    /// <summary>--settings 单开时没有记录器，主程序手里正在累计的那段还没落盘，「刷新」算不进来。</summary>
    internal bool RecordsLive => _stats != null;

    /// <summary>清空全部听歌记录，返回是否删干净了。开着的统计窗口跟着刷新成空状态。</summary>
    public bool ClearStats()
    {
        var ok = _stats?.ClearAll(StatsStore.AllDirs) ?? StatsStore.Clear(StatsStore.AllDirs);
        // 封面头像是给记录配的图，记录没了它们也该走；收集器的「本次已试过」一并清掉，
        // 不然接着听同一首歌也不会再存
        _art?.Reset();
        ArtCache.Clear();
        _statsWin?.Refresh();
        return ok;
    }

    /// <summary>设置里改了统计页的显示项（配图开关）：开着的统计窗口重画一遍。</summary>
    public void RefreshStatsWindow() => _statsWin?.Refresh();

    /// <summary>统计窗口里的「开启记录」。统计窗可能是从设置窗里打开的，设置窗上的开关得跟着变。</summary>
    public void EnableStats()
    {
        Cfg.StatsEnabled = true;
        SaveCfg();
        _settingsWin?.SyncStatsEnabled(true);
    }

    /// <summary>打开统计窗口（单例）。平时非模态，开着它照样能用托盘菜单；
    /// --settings 单开时没有常驻的消息循环，设置窗一关进程就退，只能模态地盖在设置窗上。</summary>
    public void OpenStats()
    {
        if (_statsWin is { IsLoaded: true } open)
        {
            // 它比设置窗先开、又是从设置窗里点开的：被设置窗的模态禁用着，拉到前台也点不动，
            // 只能关掉重开——模态开始之后才建的窗口不在它禁用的名单里
            var hwnd = new WindowInteropHelper(open).Handle;
            if (NativeMethods.IsWindowEnabled(hwnd))
            {
                if (open.WindowState == WindowState.Minimized) open.WindowState = WindowState.Normal;
                open.Activate();
                return;
            }
            // 被它自己的「另存为」对话框禁用着：把对话框拉到前台，不能关，关了对话框会跟着没。
            // 被设置窗模态禁用时本线程的窗口全被禁用，找不到可用的弹窗
            if (NativeMethods.EnabledPopup(hwnd) is var popup && popup != IntPtr.Zero)
            {
                NativeMethods.SetForegroundWindow(popup);
                return;
            }
            open.Close();
        }
        var win = new StatsWindow(this);
        _statsWin = win;
        win.Closed += (_, _) => { if (ReferenceEquals(_statsWin, win)) _statsWin = null; };
        if (_overlay == null && _settingsWin != null)
        {
            win.Owner = _settingsWin;
            win.ShowDialog();
        }
        else
        {
            win.Show();
        }
    }

    public void ShowContextMenu() => _tray?.ShowMenuAtCursor();

    public void Quit()
    {
        _quit = true; // 必须先置：Closed 处理里靠它区分「主动退出」与「被 explorer 干掉」
        _lyricsTimer?.Stop();
        _dockTimer?.Stop();
        App.SetHighResTimer(false);
        _cts.Cancel();
        TaskbarFreeSpace.Stop();
        _tray?.Dispose();
        _overlay?.Close();
        Application.Current.Shutdown();
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _quit = true;
        _lyricsTimer?.Stop();
        _dockTimer?.Stop();
        App.SetHighResTimer(false);
        try { _fetchCts?.Cancel(); _fetchCts?.Dispose(); } catch { }
        _cts.Cancel();
        TaskbarFreeSpace.Stop(); // 只置标志不 join：不能卡在一次可能挂住的 UIA 调用上
        _stats?.Close(); // 正在累计的那段落盘；轮询线程之后再送来的状态一律忽略
        _art?.Dispose();
        _tray?.Dispose();
        _cts.Dispose();
    }
}
