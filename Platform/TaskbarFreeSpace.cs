// 任务栏空档计算（自动避让功能）：
// 用原生 COM UIA (CUIAutomation8 / IUIAutomation2) 枚举任务栏上的元素矩形
// （开始/搜索/任务视图/应用图标/时钟等），合并成占用区间后求水平空档，
// 在设置的那半边里挑一个摆窗口（见 PickGap）。
//
// 相比旧版托管 System.Windows.Automation (UIA2)：
// 1. 支持 ConnectionTimeout / TransactionTimeout（2.5s 超时），explorer 抽风不会永久卡死线程；
// 2. 用 IUIAutomationCacheRequest 一次 RPC 打包取回 BoundingRectangle / NativeWindowHandle /
//    ClassName / IsOffscreen，大幅减少跨进程通信次数并显式释放 COM 引用；
// 3. 过滤掉 IsOffscreen 与纵向不与任务栏相交的浮层/预览/弹窗，防止点击任务栏时浮层被
//    投影成假占用导致歌词条左右横跳；并加跨侧防抖，单帧异常不会把窗口甩去对面。
using System.Runtime.InteropServices;
using System.Threading;

namespace TaskbarLyrics;

public static class TaskbarFreeSpace
{
    /// <summary>后台线程算好的一次快照（不可变，整体替换发布给 UI 线程）。</summary>
    private sealed class Snapshot
    {
        public long Seq;
        public IntPtr Tray;
        public int TrayWidth;
        public List<(int L, int R)> Occupied = new();
    }

    private const int FastRefreshMs = 1000;     // 刚发生变化后的节奏
    private const int MaxRefreshMs = 60_000;    // 长期静止时的兜底心跳
    private const uint UiaTimeoutMs = 2500;     // COM UIA 连接与单次事务超时
    private const int StuckAfterMs = MaxRefreshMs + 30_000;
    private const int MaxRevives = 3;
    private const int StuckConfirms = 3;
    // 从偏好侧被迫跨到对面侧前，需要连续看到这么多份「不同快照」确认偏好侧确实被占满，
    // 防止点击任务栏/弹出预览/布局动画瞬间的单帧抖动把窗口甩去对面再甩回来
    private const int CrossSideConfirms = 2;

    private static volatile Snapshot? _snap;
    private static long _snapSeq;
    private static ((IntPtr Tray, IntPtr Exclude, int Width) Key, List<(int L, int R)>? Occupied) _lastMeasured;
    private static volatile bool _stop;
    private static volatile int _idleMs = FastRefreshMs;
    private static int _started;
    private static volatile int _gen;
    private static int _revives;
    private static volatile bool _exhaustLogged;
    // 用 Clock.Now（基于 QueryUnbiasedInterruptTimePrecise，系统休眠时不推进），
    // 避免唤醒后被 TickCount64 误判成「卡死 90s」
    private static long _beatMs;
    private static long _lastOkMs;
    private static bool _staleLogged;
    // UI 线程专用状态（Watchdog & 跨侧防抖），无并发
    private static long _stuckBeat;
    private static int _stuckConfirms;
    private static long _crossPendingSeq;
    private static int _crossPendingCount;

    private static readonly ManualResetEventSlim Wake = new(false);
    private static volatile IntPtr _wantTray;
    private static volatile IntPtr _wantExclude;

    private static long NowMs() => (long)(Clock.Now * 1000.0);

    /// <summary>启动后台枚举线程（幂等）。</summary>
    public static void Start()
    {
        if (Interlocked.Exchange(ref _started, 1) != 0) return;
        StartWorker(_gen);
    }

    private static void StartWorker(int gen)
    {
        var worker = new Thread(WorkerLoop) { IsBackground = true, Name = $"TaskbarFreeSpace#{gen}" };
        worker.SetApartmentState(ApartmentState.MTA);
        worker.Start(gen);
    }

    public static void Stop()
    {
        _stop = true;
        Wake.Set();
    }

    /// <summary>告知后台线程当前要测量的任务栏与需排除的自身窗口（每次 Dock 调用，极轻）。</summary>
    public static void SetTargets(IntPtr trayHwnd, IntPtr excludeHwnd)
    {
        var changed = trayHwnd != _wantTray || excludeHwnd != _wantExclude;
        _wantTray = trayHwnd;
        _wantExclude = excludeHwnd;
        if (!changed) return;
        Volatile.Write(ref _lastOkMs, NowMs());
        Nudge();
    }

    /// <summary>外部信号「任务栏可能变了」：恢复快节奏并立刻重测。</summary>
    public static void Nudge()
    {
        _idleMs = FastRefreshMs;
        Wake.Set();
    }

    private static void WorkerLoop(object? state)
    {
        var myGen = (int)state!;
        var fails = 0;
        UiaSession? uia = null;
        try
        {
            while (!_stop)
            {
                if (myGen != _gen) return;
                Volatile.Write(ref _beatMs, NowMs());
                Wake.Reset();
                var tray = _wantTray;
                if (tray == IntPtr.Zero)
                {
                    if (myGen == _gen) _lastMeasured = default;
                    // 停测期间（隐藏/非自动避让）完全休眠，直到 SetTargets/Stop 唤醒，不再每秒空转
                    Wake.Wait(Timeout.Infinite);
                    continue;
                }

                var ok = false;
                try
                {
                    uia ??= UiaSession.TryCreate(UiaTimeoutMs);
                    if (uia != null)
                        ok = Measure(uia, tray, _wantExclude, myGen);
                }
                catch
                {
                    // COM 对象失效（例如 RPC 通道断开）时丢弃重建，保留上一份快照不跳位
                    uia?.Dispose();
                    uia = null;
                }

                if (ok) fails = 0;
                else if (myGen == _gen)
                {
                    fails++;
                    _idleMs = (int)Math.Min(MaxRefreshMs, (long)FastRefreshMs << Math.Min(fails - 1, 16));
                }
                Wake.Wait(_idleMs);
            }
        }
        finally
        {
            uia?.Dispose();
        }
    }

    /// <summary>枚举一遍任务栏，算出占用区间并发布快照。返回这一轮是否真的拿到了结果。</summary>
    private static bool Measure(UiaSession uia, IntPtr tray, IntPtr exclude, int myGen)
    {
        if (!NativeMethods.GetClientRect(tray, out var rc) || rc.Right <= 0) return false;
        if (!NativeMethods.GetWindowRect(tray, out var wrc)) return false;
        var raw = new List<(int L, int R)>();
        var excludeId = unchecked((int)exclude.ToInt64());
        var xaml = IsXamlTaskbar(tray);
        var root = uia.ElementFromHandle(tray);
        if (root == null) return false;
        try
        {
            Collect(uia, root, rc.Right, wrc, excludeId, xaml, raw);
        }
        finally
        {
            UiaSession.Release(root);
        }
        if (raw.Count == 0) return false;
        var merged = Merge(raw);

        // 发布的是这一轮和上一轮的并集：腾出来的地方要连着两轮都测到空才算空，占上的地方立刻算占，
        // 滤掉 UIA 瞬断漏报；而浮层/弹窗等假占用已在 Collect 的纵向边界与 IsOffscreen 过滤中剔除
        var last = _lastMeasured;
        var key = (tray, exclude, rc.Right);
        var settled = last.Occupied != null && last.Key == key && Same(last.Occupied, merged);
        var shown = last.Occupied != null && last.Key == key ? Merge(last.Occupied.Concat(merged)) : merged;
        if (myGen == _gen) _lastMeasured = (key, merged);

        var prev = _snap;
        if (prev != null && prev.Tray == tray && prev.TrayWidth == rc.Right
            && Same(prev.Occupied, shown))
        {
            // 即使占用不变也递增 Seq（供跨侧防抖确认连续两轮一致），仅在结果未稳定时保持快节奏
            _idleMs = settled ? Math.Min(MaxRefreshMs, _idleMs * 2) : FastRefreshMs;
            if (myGen == _gen && settled)
                _snap = new Snapshot { Seq = Interlocked.Increment(ref _snapSeq), Tray = tray, TrayWidth = rc.Right, Occupied = prev.Occupied };
            MarkOk(myGen);
            return true;
        }
        if (myGen != _gen) return false;
        _idleMs = FastRefreshMs;
        _snap = new Snapshot { Seq = Interlocked.Increment(ref _snapSeq), Tray = tray, TrayWidth = rc.Right, Occupied = shown };
        MarkOk(myGen);
        return true;
    }

    /// <summary>按左端排序后把相接、相叠（间隔 2px 以内）的区间合并成占用区。</summary>
    private static List<(int L, int R)> Merge(IEnumerable<(int L, int R)> raw)
    {
        var merged = new List<(int L, int R)>();
        foreach (var (l, r) in raw.OrderBy(x => x.L))
        {
            if (merged.Count > 0 && l <= merged[^1].R + 2)
                merged[^1] = (merged[^1].L, Math.Max(merged[^1].R, r));
            else
                merged.Add((l, r));
        }
        return merged;
    }

    private static void MarkOk(int myGen)
    {
        if (myGen != _gen) return;
        Volatile.Write(ref _lastOkMs, NowMs());
        _staleLogged = false;
        if (Volatile.Read(ref _revives) != 0) Interlocked.Exchange(ref _revives, 0);
        _exhaustLogged = false;
    }

    private static bool Same(List<(int L, int R)> a, List<(int L, int R)> b)
    {
        if (a.Count != b.Count) return false;
        for (var i = 0; i < a.Count; i++)
            if (a[i].L != b[i].L || a[i].R != b[i].R) return false;
        return true;
    }

    private static readonly HashSet<string> LegacyShellClasses =
        new() { "ReBarWindow32", "WorkerW", "MSTaskSwWClass", "MSTaskListWClass" };
    private static readonly bool IsWin11 = Environment.OSVersion.Version.Build >= 22000;
    private const string XamlBridgeClass = "Windows.UI.Composition.DesktopWindowContentBridge";

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr hWnd);

    private static bool IsXamlTaskbar(IntPtr tray)
    {
        var primary = NativeMethods.FindWindowExW(IntPtr.Zero, IntPtr.Zero, "Shell_TrayWnd", null);
        if (HasVisibleChild(tray, XamlBridgeClass)
            || (primary != IntPtr.Zero && primary != tray && HasVisibleChild(primary, XamlBridgeClass)))
            return true;
        if (HasVisibleChild(tray, "ReBarWindow32") || HasVisibleChild(tray, "WorkerW")
            || (primary != IntPtr.Zero && primary != tray && HasVisibleChild(primary, "ReBarWindow32")))
            return false;
        return IsWin11;
    }

    private static bool HasVisibleChild(IntPtr parent, string cls)
    {
        var h = IntPtr.Zero;
        while ((h = NativeMethods.FindWindowExW(parent, h, cls, null)) != IntPtr.Zero)
            if (IsWindowVisible(h)) return true;
        return false;
    }

    /// <summary>递归收集占用矩形：使用 Cached 属性一次取回，先排除自身/离屏/纵向不在任务栏上的元素，
    /// 接近全宽的容器继续拆，其余元素计入占用。返回 false 表示连 el 的子元素都没取到。</summary>
    private static bool Collect(UiaSession uia, IUIAutomationElement el, int trayWidth,
        NativeMethods.RECT trayRect, int excludeId, bool xaml, List<(int L, int R)> acc)
    {
        var kids = uia.FindChildrenCached(el);
        if (kids == null) return false;
        try
        {
            var len = kids.Length;
            for (var i = 0; i < len; i++)
            {
                if (_stop) return true;
                IUIAutomationElement? k = null;
                try
                {
                    k = kids.GetElement(i);
                    if (k == null) continue;

                    // 先排掉自身窗口（在读其它属性前），避免自重入或把自己算进占用区
                    var hwnd = unchecked((int)k.CachedNativeWindowHandle.ToInt64());
                    if (excludeId != 0 && hwnd != 0 && hwnd == excludeId) continue;

                    // 离屏元素不占可视空间
                    if (k.CachedIsOffscreen != 0) continue;

                    var r = k.CachedBoundingRectangle;
                    var w = r.Right - r.Left;
                    var h = r.Bottom - r.Top;
                    if (w <= 0 || h <= 0) continue;

                    // 关键修复：过滤纵向不与任务栏相交的元素！
                    // 点击任务栏时产生的缩略图预览、跳转列表、通知/快捷设置浮层、Tooltip 等
                    // 在 UIA 树里挂在任务栏下面，但位于任务栏上方（r.Bottom <= trayRect.Top），
                    // 不过滤会被直接投影到任务栏 X 轴当成一大块占用，把歌词条挤去对面造成左右横跳
                    if (r.Bottom <= trayRect.Top + 2 || r.Top >= trayRect.Bottom - 2) continue;
                    // 横向完全在任务栏之外的元素也不算
                    if (r.Right <= trayRect.Left || r.Left >= trayRect.Right) continue;

                    var cls = k.CachedClassName ?? "";
                    if (LegacyShellClasses.Contains(cls))
                    {
                        if (xaml) continue;
                        if (!Collect(uia, k, trayWidth, trayRect, excludeId, xaml, acc))
                            AddClamped(acc, r.Left - trayRect.Left, r.Right - trayRect.Left, trayWidth);
                        continue;
                    }
                    if (w >= trayWidth * 0.9)
                    {
                        Collect(uia, k, trayWidth, trayRect, excludeId, xaml, acc);
                        continue;
                    }
                    AddClamped(acc, r.Left - trayRect.Left, r.Right - trayRect.Left, trayWidth);
                }
                catch
                {
                    // 该元素刚好被销毁/不可用，跳过即可
                }
                finally
                {
                    UiaSession.Release(k);
                }
            }
            return true;
        }
        finally
        {
            UiaSession.Release(kids);
        }
    }

    private static void AddClamped(List<(int L, int R)> acc, int l, int r, int trayWidth)
    {
        l = Math.Clamp(l, 0, trayWidth);
        r = Math.Clamp(r, 0, trayWidth);
        if (r > l) acc.Add((l, r));
    }

    private static void Watchdog()
    {
        var beat = Volatile.Read(ref _beatMs);
        if (beat == 0) return;
        var now = NowMs();
        var revives = Volatile.Read(ref _revives);
        var stuckAfter = (long)StuckAfterMs << Math.Min(revives, MaxRevives);
        if (now - beat > stuckAfter)
        {
            if (_stuckBeat != beat) { _stuckBeat = beat; _stuckConfirms = 0; Nudge(); return; }
            if (++_stuckConfirms < StuckConfirms) return;
            if (revives >= MaxRevives)
            {
                if (_exhaustLogged) return;
                _exhaustLogged = true;
                Log.Note("freespace", $"任务栏枚举已卡死 {(now - beat) / 1000}s，已连续换线程接手"
                    + $" {MaxRevives} 次仍未恢复，不再接手，窗口只能沿用旧空档（卡住的线程哪天返回了会自行恢复）");
                return;
            }
            revives = Interlocked.Increment(ref _revives);
            Volatile.Write(ref _beatMs, now);
            _stuckBeat = 0;
            _stuckConfirms = 0;
            var gen = Interlocked.Increment(ref _gen);
            Log.Note("freespace", $"任务栏枚举卡死 {(now - beat) / 1000}s，"
                + $"第 {revives} 次换线程接手（旧线程挂在 UIA 调用里，无法取消，只能弃置）");
            StartWorker(gen);
            return;
        }
        _stuckBeat = 0;
        _stuckConfirms = 0;
        var ok = Volatile.Read(ref _lastOkMs);
        if (ok != 0 && now - ok > StuckAfterMs)
            MarkStale($"任务栏枚举已 {(now - ok) / 1000}s 没有产出结果，窗口正沿用旧空档");
    }

    private static void MarkStale(string msg)
    {
        if (_staleLogged) return;
        _staleLogged = true;
        Log.Note("freespace", msg);
    }

    private const int MinGapWidth = 60;

    /// <summary>在任务栏上找最合适的空档（client 像素坐标）。只读后台快照，选档本身见 <see cref="PickGap"/>。</summary>
    public static (int L, int R)? FindBestGap(IntPtr trayHwnd, IntPtr excludeHwnd,
        int wantWidth, int minWidth, int stickWidth, (int L, int R)? current, string preferSide)
    {
        SetTargets(trayHwnd, excludeHwnd);
        Watchdog();
        var snap = _snap;
        if (snap == null || snap.Tray != trayHwnd || snap.TrayWidth <= 0) return null;
        if (snap.Occupied.Count == 0) return null;
        var picked = PickGap(snap.Occupied, snap.TrayWidth, wantWidth, minWidth, stickWidth, current, preferSide);
        if (!picked.HasValue) return null;

        // 跨侧防抖：当前已在偏好侧时，不因单帧异常立刻逃往对面侧；
        // 必须连续 CrossSideConfirms 份不同快照都确认偏好侧无可用空档才真的跨侧
        var half = snap.TrayWidth / 2.0;
        bool InSide((int L, int R) g) => preferSide == "left" ? g.L < half : g.R > half;
        if (current is { } cur && InSide(cur) && !InSide(picked.Value))
        {
            if (_crossPendingSeq != snap.Seq)
            {
                _crossPendingSeq = snap.Seq;
                _crossPendingCount++;
            }
            if (_crossPendingCount < CrossSideConfirms)
            {
                Nudge();
                return cur;
            }
        }
        else
        {
            _crossPendingSeq = 0;
            _crossPendingCount = 0;
        }
        return picked;
    }

    /// <summary>纯计算：按占用区间选空档。</summary>
    internal static (int L, int R)? PickGap(List<(int L, int R)> occ, int trayRight,
        int wantWidth, int minWidth, int stickWidth, (int L, int R)? current, string preferSide)
    {
        var gaps = new List<(int L, int R)>();
        var edge = 0;
        foreach (var (l, r) in occ)
        {
            if (l > edge) gaps.Add((edge, l));
            edge = Math.Max(edge, r);
        }
        if (trayRight > edge) gaps.Add((edge, trayRight));

        (int L, int R)? cur = null;
        if (current is { } p)
        {
            var bestOverlap = 0;
            foreach (var g in gaps)
            {
                var overlap = Math.Min(g.R, p.R) - Math.Max(g.L, p.L);
                if (overlap > bestOverlap) { bestOverlap = overlap; cur = g; }
            }
        }
        int Width((int L, int R) g) => g.R - g.L + (g == cur ? stickWidth : 0);

        var half = trayRight / 2.0;
        var halfCenter = preferSide == "left" ? trayRight / 4.0 : trayRight * 3.0 / 4.0;
        bool InSide((int L, int R) g) => preferSide == "left" ? g.L < half : g.R > half;

        var homeMin = cur is { } away && !InSide(away) ? Math.Max(minWidth, MinGapWidth) : MinGapWidth;
        var side = gaps.Where(g => InSide(g) && g.R - g.L > homeMin).ToList();
        if (side.Count == 0) return Widest(gaps);

        var fitting = side.Where(g => Width(g) >= wantWidth).ToList();
        if (cur is { } c && fitting.Contains(c)) return c;
        if (fitting.Count > 0)
            return fitting.OrderBy(g => Math.Abs((g.L + g.R) / 2.0 - halfCenter)).First();
        return Widest(side);

        (int L, int R)? Widest(IEnumerable<(int L, int R)> pool)
        {
            (int L, int R)? best = null;
            var bestW = 0;
            foreach (var g in pool)
                if (g.R - g.L > MinGapWidth && Width(g) > bestW) { bestW = Width(g); best = g; }
            return best;
        }
    }

    // ---- 原生 COM UIA2 封装（vtable 经 UIAutomationCore.dll TypeLib 核对，零第三方依赖）----

    private sealed class UiaSession : IDisposable
    {
        private const int TreeScopeChildren = 2;
        private const int PropBoundingRectangle = 30001;
        private const int PropClassName = 30012;
        private const int PropNativeWindowHandle = 30020;
        private const int PropIsOffscreen = 30022;

        private readonly IUIAutomation2 _uia;
        private readonly IUIAutomationCondition _trueCond;
        private readonly IUIAutomationCacheRequest _cacheReq;

        private UiaSession(IUIAutomation2 uia, IUIAutomationCondition trueCond, IUIAutomationCacheRequest cacheReq)
        {
            _uia = uia;
            _trueCond = trueCond;
            _cacheReq = cacheReq;
        }

        public static UiaSession? TryCreate(uint timeoutMs)
        {
            try
            {
                var uia = (IUIAutomation2)new CUIAutomation8();
                uia.ConnectionTimeout = timeoutMs;
                uia.TransactionTimeout = timeoutMs;
                var trueCond = uia.CreateTrueCondition();
                var req = uia.CreateCacheRequest();
                req.AddProperty(PropBoundingRectangle);
                req.AddProperty(PropClassName);
                req.AddProperty(PropNativeWindowHandle);
                req.AddProperty(PropIsOffscreen);
                return new UiaSession(uia, trueCond, req);
            }
            catch
            {
                return null;
            }
        }

        public IUIAutomationElement? ElementFromHandle(IntPtr hwnd)
        {
            try { return _uia.ElementFromHandle(hwnd); }
            catch { return null; }
        }

        public IUIAutomationElementArray? FindChildrenCached(IUIAutomationElement el)
        {
            try { return el.FindAllBuildCache(TreeScopeChildren, _trueCond, _cacheReq); }
            catch { return null; }
        }

        public static void Release(object? comObj)
        {
            if (comObj != null && Marshal.IsComObject(comObj))
            {
                try { Marshal.ReleaseComObject(comObj); } catch { }
            }
        }

        public void Dispose()
        {
            Release(_cacheReq);
            Release(_trueCond);
            Release(_uia);
        }
    }

    [ComImport, Guid("e22ad333-b25f-460c-83d0-0581107395c9")]
    private class CUIAutomation8 { }

    [ComImport, Guid("352ffba8-0973-437c-a61f-f64cafd81df9"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationCondition { }

    [ComImport, Guid("b32a92b5-bc25-4078-9c08-d7ee95c48e03"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationCacheRequest
    {
        void AddProperty(int propertyId);
        void _slot4();
        void _slot5();
        int TreeScope { get; set; }
    }

    [ComImport, Guid("14314595-b4bc-4055-95f2-58f2e42c9855"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationElementArray
    {
        int Length { get; }
        IUIAutomationElement GetElement(int index);
    }

    [ComImport, Guid("d22108aa-8ac5-49a5-837b-37bbb3d7591e"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomationElement
    {
        void _slot3();  // SetFocus
        void _slot4();  // GetRuntimeId
        void _slot5();  // FindFirst
        void _slot6();  // FindAll
        void _slot7();  // FindFirstBuildCache
        IUIAutomationElementArray FindAllBuildCache(int scope, IUIAutomationCondition condition, IUIAutomationCacheRequest cacheRequest); // vtbl 8
        void _slot9();  void _slot10(); void _slot11(); void _slot12(); void _slot13(); void _slot14();
        void _slot15(); void _slot16(); void _slot17(); void _slot18(); void _slot19(); void _slot20();
        void _slot21(); void _slot22(); void _slot23(); void _slot24(); void _slot25(); void _slot26();
        void _slot27(); void _slot28(); void _slot29(); void _slot30(); void _slot31(); void _slot32();
        void _slot33(); void _slot34(); void _slot35(); void _slot36(); void _slot37(); void _slot38();
        void _slot39(); void _slot40(); void _slot41(); void _slot42(); void _slot43(); void _slot44();
        void _slot45(); void _slot46(); void _slot47(); void _slot48(); void _slot49(); void _slot50();
        void _slot51(); void _slot52(); void _slot53(); void _slot54(); void _slot55(); void _slot56();
        void _slot57(); void _slot58(); void _slot59(); void _slot60(); void _slot61();
        string CachedClassName { [return: MarshalAs(UnmanagedType.BStr)] get; } // vtbl 62
        void _slot63(); void _slot64(); void _slot65(); void _slot66(); void _slot67();
        IntPtr CachedNativeWindowHandle { get; } // vtbl 68
        void _slot69();
        int CachedIsOffscreen { get; } // vtbl 70
        void _slot71(); void _slot72(); void _slot73(); void _slot74();
        NativeMethods.RECT CachedBoundingRectangle { get; } // vtbl 75
    }

    [ComImport, Guid("34723aff-0c9d-49d0-9896-7ab52df8cd8a"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IUIAutomation2
    {
        // IUIAutomation vtbl 3..57
        void _slot3();  void _slot4();  void _slot5();
        IUIAutomationElement ElementFromHandle(IntPtr hwnd); // vtbl 6
        void _slot7();  void _slot8();  void _slot9();  void _slot10(); void _slot11(); void _slot12();
        void _slot13(); void _slot14(); void _slot15(); void _slot16(); void _slot17(); void _slot18();
        void _slot19();
        IUIAutomationCacheRequest CreateCacheRequest(); // vtbl 20
        IUIAutomationCondition CreateTrueCondition();   // vtbl 21
        void _slot22(); void _slot23(); void _slot24(); void _slot25(); void _slot26(); void _slot27();
        void _slot28(); void _slot29(); void _slot30(); void _slot31(); void _slot32(); void _slot33();
        void _slot34(); void _slot35(); void _slot36(); void _slot37(); void _slot38(); void _slot39();
        void _slot40(); void _slot41(); void _slot42(); void _slot43(); void _slot44(); void _slot45();
        void _slot46(); void _slot47(); void _slot48(); void _slot49(); void _slot50(); void _slot51();
        void _slot52(); void _slot53(); void _slot54(); void _slot55(); void _slot56(); void _slot57();
        // IUIAutomation2 vtbl 58..63
        int AutoSetFocus { get; set; }        // vtbl 58, 59
        uint ConnectionTimeout { get; set; }  // vtbl 60, 61
        uint TransactionTimeout { get; set; } // vtbl 62, 63
    }
}
