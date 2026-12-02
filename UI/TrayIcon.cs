// 系统托盘图标 + 共享右键菜单（WPF ContextMenu，自动套用 Fluent/Win11 主题）。
// 托盘菜单与歌词窗口右键菜单用同一份定义：任务栏/浮动（check）、锁定（check）、
// 听歌统计…、打开设置…、退出。NotifyIcon 在 UI 线程创建，事件直接在 UI 线程触发，无需跨线程投递。
using System.Windows;
using System.Windows.Controls;
using System.Windows.Forms;
using ContextMenu = System.Windows.Controls.ContextMenu; // WinForms 也有 ContextMenu，消歧
using MenuItem = System.Windows.Controls.MenuItem;       // WinForms 也有 MenuItem，消歧
using PlacementMode = System.Windows.Controls.Primitives.PlacementMode;

namespace TaskbarLyrics;

public sealed class TrayIcon : IDisposable
{
    private readonly MainController _app;
    private readonly NotifyIcon _icon;
    private string _lastTip = "任务栏歌词";
    private bool _disposed;

    public TrayIcon(MainController app)
    {
        _app = app;

        System.Drawing.Icon icon;
        try
        {
            // 直接用 exe 内嵌的应用图标（ApplicationIcon）
            icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!)
                   ?? System.Drawing.SystemIcons.Application;
        }
        catch
        {
            icon = System.Drawing.SystemIcons.Application;
        }

        _icon = new NotifyIcon
        {
            Text = "任务栏歌词",
            Icon = icon,
            Visible = true,
        };
        // 不设 ContextMenuStrip（WinForms 样式老旧），右键改弹 WPF Fluent 菜单；左键双击打开设置
        _icon.MouseUp += (_, e) =>
        {
            if (e.Button == MouseButtons.Right) ShowMenuAtCursor();
        };
        _icon.MouseDoubleClick += (_, e) =>
        {
            if (e.Button == MouseButtons.Left) _app.OpenSettings();
        };
    }

    /// <summary>更新托盘悬停提示（显示当前歌名与锁定状态，截断到 63 字符兼容所有 Windows 版本）。</summary>
    public void UpdateTooltip(PlaybackState? state, bool locked)
    {
        if (_disposed) return;
        string tip;
        if (state == null || state.Title.Length == 0)
            tip = locked ? "任务栏歌词（已锁定）" : "任务栏歌词";
        else
        {
            var song = state.Artist.Length > 0 ? $"{state.Title} - {state.Artist}" : state.Title;
            var prefix = locked ? "[锁] " : "";
            tip = prefix + song;
        }
        if (tip.Length > 63) tip = tip[..62] + "…";
        if (tip == _lastTip) return;
        _lastTip = tip;
        try { _icon.Text = tip; } catch { }
    }

    /// <summary>菜单规范（menu.py build_spec）：高频操作，详细设置进设置窗口。</summary>
    private ContextMenu BuildMenu()
    {
        var cfg = _app.Cfg;
        var menu = new ContextMenu();

        MenuItem Item(string header, bool isChecked, Action onClick)
        {
            var mi = new MenuItem { Header = header, IsChecked = isChecked };
            mi.Click += (_, _) => onClick();
            return mi;
        }

        // 有新版本时菜单顶部显示更新入口；下载中置灰，免得用户以为没点上又点一遍
        if (_app.PendingUpdate is { } rel)
        {
            menu.Items.Add(_app.IsUpdating
                ? new MenuItem { Header = $"正在下载新版本 {rel.Tag}…", IsEnabled = false }
                : Item($"发现新版本 {rel.Tag}（点击更新）", false, () => DownloadUpdate(rel.Tag)));
            menu.Items.Add(new Separator());
        }

        menu.Items.Add(Item("任务栏模式", cfg.Mode == "taskbar", () => _app.SetMode("taskbar")));
        menu.Items.Add(Item("浮动模式", cfg.Mode == "floating", () => _app.SetMode("floating")));
        menu.Items.Add(Item("锁定位置（鼠标穿透）", cfg.Locked, () => _app.SetLocked(!cfg.Locked)));
        menu.Items.Add(Item("自动避让任务栏元素", cfg.AutoPosition, _app.ToggleAutoPosition));
        menu.Items.Add(Item("临时隐藏歌词", _app.IsManualHidden, _app.ToggleManualHidden));
        menu.Items.Add(new Separator());
        var refetch = Item("重新获取当前歌曲歌词", false, () => _app.ForceRefetchCurrentLyrics());
        refetch.IsEnabled = _app.HasSong;
        menu.Items.Add(refetch);
        // 歌词偏移放进菜单：对不上的时候要能一边听一边点着调，
        // 走设置页得「打开→改数字→应用→关掉」，试一次的成本太高。
        // 用子菜单收起来，主菜单不至于被三行占掉。
        // 分两组：「仅这首歌」应付个别歌词源时间轴不准，切歌自动回正；「所有歌曲」是存盘的全局偏移。
        // 临时那组放上面——单首对不上远比整体都对不上常见
        var offset = new MenuItem { Header = $"歌词偏移（{_app.OffsetLabel()}）" };
        MenuItem Caption(string text) => new() { Header = text, IsEnabled = false }; // 置灰当小标题
        MenuItem SongItem(string header, Action onClick)
        {
            var mi = Item(header, false, onClick);
            mi.IsEnabled = _app.HasSong; // 没在放歌时「这首」无从说起
            return mi;
        }
        offset.Items.Add(Caption("仅这首歌（切歌后自动回正）"));
        offset.Items.Add(SongItem("提前 0.5 秒", () => _app.NudgeSongOffset(500)));
        offset.Items.Add(SongItem("延后 0.5 秒", () => _app.NudgeSongOffset(-500)));
        offset.Items.Add(SongItem("回正", _app.ResetSongOffset));
        offset.Items.Add(new Separator());
        offset.Items.Add(Caption("所有歌曲"));
        offset.Items.Add(Item("提前 0.5 秒（歌词比人声慢时选）", false, () => _app.NudgeOffset(500)));
        offset.Items.Add(Item("延后 0.5 秒（歌词比人声快时选）", false, () => _app.NudgeOffset(-500)));
        offset.Items.Add(Item("归零", false, () => _app.SetOffset(0)));
        menu.Items.Add(offset);
        menu.Items.Add(new Separator());
        menu.Items.Add(Item("听歌统计…", false, _app.OpenStats));
        menu.Items.Add(Item("打开设置…", false, _app.OpenSettings));
        menu.Items.Add(new Separator());
        menu.Items.Add(Item("退出", false, _app.Quit));
        return menu;
    }

    /// <summary>菜单里点「更新」。原先直接丢弃 DownloadAndApplyAsync 的返回值：下载要几秒到几十秒，
    /// 这期间毫无动静，失败了（断网、被拦截）也一声不吭，用户只看到点了没反应。
    /// 现在开始时和失败时各弹一条托盘气泡；成功时进程已退出、新版自动启动，不必再说什么。</summary>
    private async void DownloadUpdate(string tag)
    {
        ShowTip($"正在下载新版本 {tag}，完成后会自动重启", ToolTipIcon.Info);
        var msg = await _app.DownloadAndApplyAsync(); // 内部已兜住所有异常，失败只回文案
        if (msg.Length > 0) ShowTip(msg, ToolTipIcon.Warning);
    }

    /// <summary>下载那几秒里用户可能已经点了退出，图标没了就别再弹。</summary>
    public void ShowTip(string text, ToolTipIcon icon = ToolTipIcon.Info)
    {
        if (_disposed) return;
        _icon.ShowBalloonTip(5000, "任务栏歌词", text, icon);
    }

    /// <summary>托盘右键 / 歌词窗口右键：在光标处弹出同一份菜单。</summary>
    public void ShowMenuAtCursor()
    {
        var menu = BuildMenu();
        // 独立弹出的 WPF ContextMenu 需要一个能获得焦点的属主窗口：
        // 本程序所有窗口都是不激活的，直接 IsOpen 会立即失焦关闭。
        // 用一个 1x1 隐形可激活窗口做属主（0x0 窗口激活不可靠，菜单会自关），
        // 菜单关闭时属主一并销毁。
        var owner = new Window
        {
            Width = 1,
            Height = 1,
            WindowStyle = WindowStyle.None,
            ShowInTaskbar = false,
            ShowActivated = true,
            Topmost = true,
            AllowsTransparency = true,
            Background = System.Windows.Media.Brushes.Transparent,
            Left = -32000, // 1x1 透明点不可见，停哪都行，放屏幕外保险
            Top = -32000,
        };
        // 记下打开菜单前的前台窗口（非本进程）：WPF 菜单非模态，
        // 关闭后焦点不会自动归还，不还会让用户感觉「莫名其妙失焦」
        var ourPid = (uint)Environment.ProcessId;
        var prevFg = NativeMethods.GetForegroundWindow();
        NativeMethods.GetWindowThreadProcessId(prevFg, out var prevPid);
        if (prevFg == IntPtr.Zero || prevPid == ourPid) prevFg = IntPtr.Zero;
        owner.ContextMenu = menu;
        owner.Show();
        owner.Activate(); // 属主必须真正激活，否则菜单在鼠标移上去前就自关
        menu.Placement = PlacementMode.MousePoint; // 跟随光标，WPF 自行处理多屏 DPI
        menu.PlacementTarget = owner;
        menu.IsOpen = true;
        menu.Closed += (_, _) =>
        {
            owner.Close();
            // 用户自己摸到了菜单，新手引导就不必再挂在任务栏上了。放在菜单关掉时而不是打开时：
            // 打开时就撤，右键的那块占位会在菜单底下当场消失，像是点坏了
            _app.EndGuide();
            if (prevFg == IntPtr.Zero) return;
            // 把焦点还给打开菜单前的窗口；若焦点在我们自己的窗口上
            // （如刚从菜单打开的设置对话框）就不抢
            NativeMethods.GetWindowThreadProcessId(NativeMethods.GetForegroundWindow(), out var fgPid);
            if (fgPid != ourPid)
                NativeMethods.SetForegroundWindow(prevFg);
        };
    }

    public void Dispose()
    {
        _disposed = true;
        _icon.Visible = false;
        _icon.Dispose();
    }
}
