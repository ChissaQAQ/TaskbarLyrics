// 数据放在哪。默认按 Windows 的惯例放进用户目录，exe 旁边什么都不留：
// 设置、听歌记录、日志在 %AppData%\TaskbarLyrics，封面、歌词缓存和下载的新版在 %LocalAppData%\TaskbarLyrics
// （缓存删了只是重新下载，不该跟着漫游配置同步）。
// 原先全放在 exe 旁边：一个 exe 放在桌面、下载文件夹或者微信的聊天文件夹里，跑一阵旁边就多出
// config.json、error.log 和几个装着上千个文件的缓存文件夹，单文件发布也就没了意义。
// exe 旁边有 TaskbarLyrics-data 文件夹时是便携模式：全放进去，拷走整个文件夹，设置和记录跟着走。
// 老版本留在 exe 旁边的数据、切成便携模式前存在用户目录里的数据，启动时由 MoveLegacy 搬过来。
using System.IO;
using System.Text;

namespace TaskbarLyrics;

internal static class AppPaths
{
    // 不叫 data：exe 常被随手扔在桌面、下载文件夹里，那里有个不相干的 data 文件夹也不稀奇，
    // 认成便携模式的话设置和记录就写进别人的文件夹里去了
    internal const string PortableDirName = "TaskbarLyrics-data";

    /// <summary>exe 所在目录。</summary>
    public static string ExeDir { get; private set; } = "";

    /// <summary>exe 旁边有 TaskbarLyrics-data 文件夹：数据全放那里。</summary>
    public static bool Portable { get; private set; }

    /// <summary>设置、听歌记录、日志。</summary>
    public static string DataDir { get; private set; } = "";

    /// <summary>封面、歌词缓存、下载的新版。</summary>
    public static string CacheDir { get; private set; } = "";

    /// <summary>%AppData%\TaskbarLyrics。不是便携模式时就是 DataDir；
    /// 便携模式下那个文件夹写不进去时，配置和日志退到这里。</summary>
    public static string RoamingDir { get; private set; } = "";

    // %LocalAppData%\TaskbarLyrics，不是便携模式时就是 CacheDir
    private static string _localDir = "";

    static AppPaths() => UseExeDir(AppContext.BaseDirectory);

    /// <summary>按 exe 所在目录定下各个位置。更新中继进程跑在 updates 里，得改按被替换的那个 exe 来定，
    /// 不然认不出便携模式，日志也写错地方。</summary>
    internal static void UseExeDir(string exeDir)
    {
        ExeDir = exeDir;
        var portable = Path.Combine(exeDir, PortableDirName);
        Portable = Directory.Exists(portable);
        // 取不到用户目录（极少见，服务账户之类）就退回 exe 旁边，跟老版本一样
        RoamingDir = UserDir(Environment.SpecialFolder.ApplicationData) ?? exeDir;
        _localDir = UserDir(Environment.SpecialFolder.LocalApplicationData) ?? RoamingDir;
        DataDir = Portable ? portable : RoamingDir;
        CacheDir = Portable ? portable : _localDir;
    }

    private static string? UserDir(Environment.SpecialFolder folder)
    {
        var root = Environment.GetFolderPath(folder);
        return string.IsNullOrEmpty(root) ? null : Path.Combine(root, "TaskbarLyrics");
    }

    internal static bool Same(string a, string b) => string.Equals(
        Path.TrimEndingDirectorySeparator(Path.GetFullPath(a)),
        Path.TrimEndingDirectorySeparator(Path.GetFullPath(b)), StringComparison.OrdinalIgnoreCase);

    /// <summary>把放在别处的数据搬到现在的位置。启动时、读配置之前调。
    /// 老版本放在 exe 旁边；配置转存过 %AppData% 的，缓存也跟着在那里，一起搬去 Local。
    /// 便携模式下用户目录里的也搬进来：不搬的话 AppConfig.Load 会读那边较新的配置、之后一直往那边存，
    /// 便携模式等于没开。</summary>
    public static void MoveLegacy()
    {
        // 这一步出什么意外都不能抛出去：OnStartup 半路中断的话没人建歌词条，进程就无声地挂在后台
        try
        {
            string[] dataSources = Portable ? [ExeDir, RoamingDir] : [ExeDir];
            string[] cacheSources = Portable ? [ExeDir, RoamingDir, _localDir] : [ExeDir, RoamingDir];
            if (MoveLegacy(dataSources, DataDir, cacheSources, CacheDir))
                Log.Note("data-move", $"数据已搬到 {DataDir}，缓存搬到 {CacheDir}");
        }
        catch (Exception ex) { Log.Error("data-move", ex); }
    }

    /// <summary>搬家本体，返回搬没搬东西。设置、听歌记录、日志从 dataSources 搬进 dataDir，
    /// 封面和歌词缓存从 cacheSources 搬进 cacheDir。
    ///
    /// 每样都是先放到新位置、再删旧的，删不掉的留着下次启动再试，所以中途断掉、重复跑都不丢也不重：
    /// 听歌记录同一个月两边都有时按行合并、一模一样的行只留一份；缓存新位置有同名文件就只删旧的；
    /// 设置两边都有时留较新的那份，一样新时留搬过来的（老版本 AppConfig.Load 一样新时挑的是 exe 旁边那份）。</summary>
    internal static bool MoveLegacy(IEnumerable<string> dataSources, string dataDir,
        IEnumerable<string> cacheSources, string cacheDir)
    {
        var moved = false;
        foreach (var src in Others(dataSources, dataDir))
        {
            moved |= Step("config", () => MoveConfig(Path.Combine(src, "config.json"), Path.Combine(dataDir, "config.json")));
            moved |= Step("config", () => MoveFile(Path.Combine(src, "config.json.bad"), Path.Combine(dataDir, "config.json.bad")));
            moved |= Step("stats", () => MergeStats(Path.Combine(src, "stats"), Path.Combine(dataDir, "stats")));
            moved |= Step("log", () => MergeLog(Path.Combine(src, "error.log"), Path.Combine(dataDir, "error.log")));
        }
        foreach (var src in Others(cacheSources, cacheDir))
            foreach (var name in new[] { "art-cache", "lyrics-cache" })
                moved |= Step(name, () => MoveFiles(Path.Combine(src, name), Path.Combine(cacheDir, name), "*"));
        return moved;
    }

    private static IEnumerable<string> Others(IEnumerable<string> sources, string dst) =>
        sources.Where(s => !Same(s, dst)).DistinctBy(s => Path.TrimEndingDirectorySeparator(Path.GetFullPath(s)),
            StringComparer.OrdinalIgnoreCase);

    /// <summary>一样搬失败不拦别的：搬不动的原样留在旧位置，下次启动再试。</summary>
    private static bool Step(string what, Func<bool> move)
    {
        try { return move(); }
        catch (Exception ex)
        {
            Log.Error($"data-move-{what}", ex);
            return false;
        }
    }

    private static bool MoveConfig(string src, string dst)
    {
        if (!File.Exists(src)) return false;
        if (!File.Exists(dst) || File.GetLastWriteTimeUtc(src) >= File.GetLastWriteTimeUtc(dst))
            CopyAtomic(src, dst);
        File.Delete(src);
        return true;
    }

    /// <summary>搬 srcDir 里符合 pattern 的文件；新位置有同名的就只删旧的。搬空了把旧目录也删掉。</summary>
    private static bool MoveFiles(string srcDir, string dstDir, string pattern)
    {
        if (!Directory.Exists(srcDir)) return false;
        var files = Directory.GetFiles(srcDir, pattern);
        if (files.Length == 0) return false;
        Directory.CreateDirectory(dstDir);
        foreach (var f in files)
        {
            try { MoveFile(f, Path.Combine(dstDir, Path.GetFileName(f))); }
            catch { /* 占用中的留着下次再搬 */ }
        }
        DeleteIfEmpty(srcDir);
        return true;
    }

    private static bool MoveFile(string src, string dst)
    {
        if (!File.Exists(src)) return false;
        if (File.Exists(dst)) File.Delete(src);
        else
        {
            var dir = Path.GetDirectoryName(dst);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            File.Move(src, dst); // 不同盘时 File.Move 自己会复制再删
        }
        return true;
    }

    private static bool MergeStats(string srcDir, string dstDir)
    {
        if (!Directory.Exists(srcDir)) return false;
        var files = Directory.GetFiles(srcDir);
        if (files.Length == 0)
        {
            DeleteIfEmpty(srcDir);
            return false;
        }
        Directory.CreateDirectory(dstDir);
        foreach (var src in files)
        {
            var dst = Path.Combine(dstDir, Path.GetFileName(src));
            try
            {
                if (!File.Exists(dst)) CopyAtomic(src, dst);
                else if (src.EndsWith(".jsonl", StringComparison.OrdinalIgnoreCase))
                {
                    // 同一个月两边都有：老版本配置转存过 %AppData%，之后的片段记到了那边；
                    // 或者上回合并完没来得及删旧文件。旧的里面新位置还没有的行接到后面
                    static IEnumerable<string> Lines(string path) =>
                        File.ReadAllLines(path, Encoding.UTF8).Select(l => l.Trim('\0', '\r')).Where(l => l.Length > 0);
                    var have = Lines(dst).ToList();
                    var seen = new HashSet<string>(have);
                    var add = Lines(src).Where(seen.Add).ToList();
                    if (add.Count > 0) WriteAtomic(dst, string.Join("\n", have.Concat(add)) + "\n");
                }
                File.Delete(src);
            }
            catch (Exception ex) { Log.Error("data-move-stats", ex); }
        }
        DeleteIfEmpty(srcDir);
        return true;
    }

    private static bool MergeLog(string src, string dst)
    {
        if (!File.Exists(src)) return false;
        if (File.Exists(dst)) WriteAtomic(dst, File.ReadAllText(src, Encoding.UTF8) + File.ReadAllText(dst, Encoding.UTF8));
        else CopyAtomic(src, dst);
        File.Delete(src);
        return true;
    }

    // 先写到新位置旁边的临时文件再改名：搬到一半断电，新位置要么没有、要么是完整的一份，旧的还在
    private static void CopyAtomic(string src, string dst)
    {
        var tmp = TmpFor(dst);
        try
        {
            File.Copy(src, tmp, true);
            File.Move(tmp, dst, true);
        }
        catch
        {
            try { File.Delete(tmp); } catch { }
            throw;
        }
    }

    private static void WriteAtomic(string dst, string text)
    {
        var tmp = TmpFor(dst);
        try
        {
            File.WriteAllText(tmp, text, new UTF8Encoding(false));
            File.Move(tmp, dst, true);
        }
        catch
        {
            try { File.Delete(tmp); } catch { }
            throw;
        }
    }

    // 带进程号：--settings 单开的设置进程跟主程序可能同时在搬
    private static string TmpFor(string dst)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(dst)!);
        return $"{dst}.{Environment.ProcessId}.tmp";
    }

    internal static void DeleteIfEmpty(string dir)
    {
        try
        {
            if (Directory.Exists(dir) && !Directory.EnumerateFileSystemEntries(dir).Any()) Directory.Delete(dir);
        }
        catch { /* 删不掉就留着 */ }
    }
}
