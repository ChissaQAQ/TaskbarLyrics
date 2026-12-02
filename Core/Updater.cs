// 检查更新与自动更新：
// 查 GitHub 最新 release 的 tag 与当前版本比较；更新用「新 exe 接力替换」——
// 下载新 exe 后以 --apply-update 启动它，本进程退出，新进程等旧进程退出后
// 覆盖目标路径并重启（正在运行的 exe 不能直接覆盖自己）。
using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Reflection;
using System.Text.Json;

namespace TaskbarLyrics;

public sealed record ReleaseInfo(string Tag, Version Version, string AssetUrl, string Notes);

/// <summary>检查更新失败、且失败原因能直接讲给用户听的情形（限流、404、5xx）。
/// 与意料之外的异常分开：这类不必记日志，把 Message 显示出来就是最有用的信息。</summary>
public sealed class UpdateCheckException(string message) : Exception(message);

public static class Updater
{
    // 用 /releases/latest 而不是「列表取第一条」：这个端点由 GitHub 保证跳过草稿与预发布，
    // 正好是「稳定版才推给用户」的语义。代价是它返回单个对象、不是数组
    private const string ReleasesApi =
        "https://api.github.com/repos/ChissaQAQ/TaskbarLyrics/releases/latest";

    /// <summary>发布页（给用户看的，接力替换失败时让人手动下载）。</summary>
    private const string ReleasesPage = "https://github.com/ChissaQAQ/TaskbarLyrics/releases/latest";

    private static readonly HttpClient Http = CreateApiClient();

    /// <summary>GitHub API 强制要求带 User-Agent，缺了会直接 403。</summary>
    private static HttpClient CreateApiClient()
    {
        var c = new HttpClient(new SocketsHttpHandler
        {
            AutomaticDecompression = System.Net.DecompressionMethods.All,
            PooledConnectionLifetime = TimeSpan.FromMinutes(5),
        }) { Timeout = TimeSpan.FromSeconds(10) };
        c.DefaultRequestHeaders.UserAgent.ParseAdd("TaskbarLyrics-Updater");
        c.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return c;
    }

    /// <summary>下载专用客户端：Timeout 管的是整个请求（含收完响应体），流式落盘避免 LOH 峰值。</summary>
    private static readonly HttpClient Download = new(new SocketsHttpHandler
    {
        PooledConnectionLifetime = TimeSpan.FromMinutes(5),
    }) { Timeout = TimeSpan.FromMinutes(5) };

    /// <summary>当前版本（来自程序集版本号，csproj 的 Version，发布时与 tag 同步）。</summary>
    public static readonly Version CurrentVersion = ReadCurrentVersion();

    private static Version ReadCurrentVersion()
    {
        try
        {
            var attr = Assembly.GetEntryAssembly()?
                .GetCustomAttribute<AssemblyInformationalVersionAttribute>();
            if (attr != null && Version.TryParse(attr.InformationalVersion.Split('+')[0], out var v))
                return v;
        }
        catch { /* 读取失败用兜底版本 */ }
        return new Version(1, 0, 0);
    }

    /// <summary>查最新 release；没有匹配资产返回 null（调用方区分提示）。
    /// 失败原因讲得清的抛 UpdateCheckException，其余异常照原样往上传。</summary>
    /// <returns>(最新 release, 是否有更新)</returns>
    public static async Task<(ReleaseInfo? Latest, bool HasUpdate)> CheckLatestAsync()
    {
        using var resp = await Http.GetAsync(ReleasesApi);
        if (!resp.IsSuccessStatusCode) throw new UpdateCheckException(Describe(resp));
        using var doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync());
        var rel = doc.RootElement;
        if (rel.ValueKind != JsonValueKind.Object) return (null, false);
        var tag = rel.TryGetProperty("tag_name", out var t) ? t.GetString() ?? "" : "";
        if (!Version.TryParse(tag.TrimStart('v', 'V'), out var ver))
            return (null, false);
        string? url = null;
        if (rel.TryGetProperty("assets", out var assets))
        {
            foreach (var a in assets.EnumerateArray())
            {
                if (a.TryGetProperty("name", out var n) && n.GetString() == "TaskbarLyrics.exe"
                    && a.TryGetProperty("browser_download_url", out var u))
                    url = u.GetString();
            }
        }
        var notes = rel.TryGetProperty("body", out var b) ? b.GetString() ?? "" : "";
        var info = url != null ? new ReleaseInfo(tag, ver, url, notes) : null;
        return (info, info != null && ver > CurrentVersion);
    }

    /// <summary>把失败的响应翻成一句用户看得懂的话。
    ///
    /// 重点是限流：GitHub 匿名接口每小时只给 60 次、且**按出口 IP 计**，
    /// 公司 / 学校 / 宿舍共用出口时是几个人分摊同一份配额，撞上完全属于正常现象。
    /// 一律报「检查失败」会让人以为程序坏了，所以这里把配额和恢复时间直接讲清楚。</summary>
    private static string Describe(HttpResponseMessage resp)
    {
        var code = (int)resp.StatusCode;
        // 限流看的是 Remaining 归零，而不是单看 403：凭证问题也会返回 403
        if ((code == 403 || code == 429) && Header(resp, "X-RateLimit-Remaining") == "0")
        {
            var wait = ResetMinutes(resp);
            return "GitHub 接口访问次数已达上限（每小时 60 次，与同一网络下的其他人共享）"
                + (wait > 0 ? $"，约 {wait} 分钟后恢复" : "，请稍后再试");
        }
        return code switch
        {
            404 => "没找到发布版本（仓库地址可能有变）",
            401 or 403 => $"GitHub 拒绝了请求（HTTP {code}）",
            >= 500 => $"GitHub 服务暂时不可用（HTTP {code}）",
            _ => $"检查失败（HTTP {code}）",
        };
    }

    /// <summary>距配额重置还有几分钟（向上取整，至少显示 1 分钟）。</summary>
    private static int ResetMinutes(HttpResponseMessage resp)
    {
        if (!long.TryParse(Header(resp, "X-RateLimit-Reset"), out var reset)) return 0;
        var secs = reset - DateTimeOffset.UtcNow.ToUnixTimeSeconds();
        return secs <= 0 ? 0 : (int)Math.Ceiling(secs / 60.0);
    }

    private static string? Header(HttpResponseMessage resp, string name)
        => resp.Headers.TryGetValues(name, out var v) ? v.FirstOrDefault() : null;

    /// <summary>控制台诊断（--update-test）：跑一遍真实的检查流程并打印结果与剩余配额。
    /// 用户报「检查更新失败」时最难办的是分不清限流、断网和真故障，跑这个就一目了然。</summary>
    public static async Task RunConsoleTestAsync()
    {
        Console.WriteLine($"当前版本：v{CurrentVersion}");
        Console.WriteLine($"接口：{ReleasesApi}");
        try
        {
            var (latest, hasUpdate) = await CheckLatestAsync();
            if (latest == null)
                Console.WriteLine("结果：发布版本里没有名为 TaskbarLyrics.exe 的资产");
            else
                Console.WriteLine($"结果：{(hasUpdate ? $"发现新版本 {latest.Tag}" : "已是最新版本")}"
                    + $"（远端 {latest.Tag}）\n资产：{latest.AssetUrl}");
        }
        catch (UpdateCheckException ex)
        {
            Console.WriteLine($"失败（原因明确，会原样显示给用户）：{ex.Message}");
        }
        catch (Exception ex)
        {
            Console.WriteLine($"失败（意外异常，正常运行时会记入 error.log）："
                + $"{ex.GetType().Name}: {ex.Message}");
        }

        // 配额单独查一次：rate_limit 端点本身不计入配额，所以这行永远问得到
        try
        {
            using var r = await Http.GetAsync("https://api.github.com/rate_limit");
            Console.WriteLine($"匿名配额：剩余 {Header(r, "X-RateLimit-Remaining")}"
                + $"/{Header(r, "X-RateLimit-Limit")}，"
                + $"重置还需 {ResetMinutes(r)} 分钟（配额按出口 IP 共享）");
        }
        catch (Exception ex)
        {
            Console.WriteLine($"配额查询失败：{ex.GetType().Name}");
        }
    }

    public static string NewExeDir => Path.Combine(AppPaths.CacheDir, "updates");
    public static string NewExePath => Path.Combine(NewExeDir, "TaskbarLyrics-new.exe");

    /// <summary>下载新版 exe 到缓存目录的 updates 子目录（见 AppPaths）。
    ///
    /// 落盘前先验一遍是不是 PE 文件：更新源不可达时，代理/网关常返回 200 加一页 HTML
    /// 错误页；照抄成 exe 写下去，再拿它去接力替换，替换出来的就是个跑不起来的坏文件。</summary>
    public static async Task<string> DownloadAsync(string url)
    {
        Directory.CreateDirectory(NewExeDir);
        var tmp = $"{NewExePath}.{Environment.ProcessId}.tmp";
        try
        {
            using var resp = await Download.GetAsync(url, HttpCompletionOption.ResponseHeadersRead);
            resp.EnsureSuccessStatusCode();
            await using var src = await resp.Content.ReadAsStreamAsync();
            long total = 0;
            byte b0 = 0, b1 = 0;
            await using (var dst = File.Create(tmp))
            {
                var buf = new byte[81920];
                int n;
                while ((n = await src.ReadAsync(buf)) > 0)
                {
                    if (total == 0 && n >= 1) b0 = buf[0];
                    if (total == 0 && n >= 2) b1 = buf[1];
                    else if (total == 1 && n >= 1) b1 = buf[0];
                    await dst.WriteAsync(buf.AsMemory(0, n));
                    total += n;
                }
            }
            if (total < 1024 * 1024 || b0 != (byte)'M' || b1 != (byte)'Z')
                throw new InvalidDataException(
                    $"下载到的不是可执行文件（{total} 字节），更新源可能返回了错误页");
            File.Move(tmp, NewExePath, overwrite: true);
            return NewExePath;
        }
        catch
        {
            try { File.Delete(tmp); } catch { }
            throw;
        }
    }

    /// <summary>启动新 exe 进入接力替换模式（随后调用方应退出本进程）。
    /// 先启动、成功了才 quit：Process.Start 抛出（新 exe 被杀软隔离之类）时异常原样交给调用方反馈，
    /// 此时本进程什么都还没动，照常运行。</summary>
    public static void StartApplyAndExit(string newExePath, Action quit)
    {
        var target = Environment.ProcessPath!;
        Process.Start(new ProcessStartInfo(newExePath,
            $"--apply-update \"{target}\" {Environment.ProcessId}")
        {
            WorkingDirectory = Path.GetDirectoryName(newExePath)!,
        });
        quit();
    }

    /// <summary>接力替换入口（新 exe 以 --apply-update &lt;目标路径&gt; &lt;旧pid&gt; 启动）：
    /// 等旧进程退出后替换目标并重启。
    ///
    /// 本进程是 updates\TaskbarLyrics-new.exe，AppContext.BaseDirectory 指向 updates\ 而不是安装目录，
    /// 所以先按目标 exe 所在目录重新定下数据位置：不然认不出便携模式，日志、另存的新版都会放错地方。</summary>
    public static void ApplyUpdateMain(string targetExe, int oldPid)
    {
        var targetDir = Path.GetDirectoryName(targetExe) ?? AppContext.BaseDirectory;
        AppPaths.UseExeDir(targetDir);
        for (var i = 0; i < 60; i++) // 最多等 30s
        {
            try
            {
                using var proc = Process.GetProcessById(oldPid);
                if (proc.HasExited) break;
            }
            catch { break; } // 进程不存在 = 已退出
            Thread.Sleep(500);
        }
        Thread.Sleep(500); // 等文件句柄释放
        // 新版先完整写到目标旁边的临时文件，再一次改名换上去：同卷改名是原子的，目标要么还是旧版、
        // 要么已是新版。原先 File.Copy 直接原地覆盖，写到一半失败（磁盘满、被占用）目标 exe 就坏了，
        // 旧版也没留下。没用 File.Replace：它会把旧文件的备用数据流并到新文件上，旧 exe 从浏览器
        // 下载时带的「来自网络」标记（Zone.Identifier）会跟过来，更新后双击启动可能又弹一次 SmartScreen。
        // 所以备份改成先复制一份 .old——新版能跑起来就说明替换成功，由 Cleanup() 删掉
        var tmp = targetExe + ".tmp";
        var backup = targetExe + ".old";
        // 备份只是给「新版起不来」时手动恢复用的，复制失败不拦替换（原先压根没有备份）。
        // 复制会把只读属性一起带过去（见 ClearReadOnly），备份前后都得摘：上回留下的只读 .old 覆盖不了，
        // 这回复制出来的只读 .old 下次启动 Cleanup 删不掉
        try
        {
            if (File.Exists(targetExe))
            {
                ClearReadOnly(backup);
                File.Copy(targetExe, backup, true);
                ClearReadOnly(backup);
            }
        }
        catch (Exception ex) { Log.Error("applyupdate-backup", ex); }
        ClearReadOnly(targetExe);
        var replaced = false;
        Exception? lastError = null;
        for (var i = 0; i < 10; i++)
        {
            try
            {
                File.Copy(Environment.ProcessPath!, tmp, true);
                File.Move(tmp, targetExe, overwrite: true);
                replaced = true;
                break;
            }
            catch (Exception ex) { lastError = ex; Thread.Sleep(500); }
        }
        try { File.Delete(tmp); } catch { /* 删不掉留给 Cleanup() */ }
        // 替换不了（目标仍被占用、装在只读目录）时绝不能装作成功：原先 10 次全失败也照样
        // 重启旧 exe，用户看到程序回来了、以为已经是新版，实际什么都没变，连一行日志都没有。
        // 这里记日志 + 明确告知，并把新 exe 另存一份——Cleanup() 在 updates 里只删 TaskbarLyrics-new.exe，
        // 换个带版本号的名字才不会在下次启动时被清掉，用户才真能手工替换。
        if (!replaced)
        {
            Log.Error("applyupdate", lastError);
            string? keep = Path.Combine(NewExeDir, $"TaskbarLyrics-{CurrentVersion}.exe");
            try
            {
                Directory.CreateDirectory(NewExeDir);
                File.Copy(Environment.ProcessPath!, keep, true);
            }
            catch (Exception ex)
            {
                // 另存也失败时不能退回去指本进程自己（updates\TaskbarLyrics-new.exe）：
                // 它正是下次启动时 Cleanup() 要删的文件，照着提示去找只会扑空
                Log.Error("applyupdate-keep", ex);
                keep = null;
            }
            System.Windows.MessageBox.Show(
                $"更新失败：无法覆盖\n{targetExe}\n\n将继续以旧版本启动。\n"
                + (keep != null
                    ? $"新版本已保存在：\n{keep}\n退出程序后手动替换即可（详情见 error.log）。"
                    : $"新版本也没能另存下来，请到发布页手动下载：\n{ReleasesPage}\n（详情见 error.log）"),
                "任务栏歌词", System.Windows.MessageBoxButton.OK,
                System.Windows.MessageBoxImage.Warning);
        }
        // 放进 try：原先这里一抛就进 DispatcherUnhandledException 被吞掉（Handled=true），
        // 用户看到的只是「更新完程序没回来」，既不知道发生了什么，也不知道该去打开哪个文件
        try
        {
            Process.Start(new ProcessStartInfo(targetExe) { WorkingDirectory = targetDir });
        }
        catch (Exception ex)
        {
            Log.Error("applyupdate-restart", ex);
            System.Windows.MessageBox.Show(
                $"{(replaced ? "更新已完成，但没能自动启动新版本" : "没能重新启动程序")}：\n{targetExe}\n\n"
                + "请手动打开它（详情见 error.log）。",
                "任务栏歌词", System.Windows.MessageBoxButton.OK,
                System.Windows.MessageBoxImage.Warning);
        }
    }

    /// <summary>启动时清掉上次更新留下的临时文件：updates 里的新 exe，以及接力替换在 exe 旁边
    /// 留下的 .old 备份和没换上去的 .tmp。能跑到这里就说明替换成功（或替换失败、旧版照常起来了），
    /// 备份已经没用。updates 里带版本号的另存副本不动——那是替换失败时留给用户手工替换的。
    /// 老版本把 updates 建在 exe 旁边，从老版本更新上来时中继就跑在那里，一起清；清空了的 updates 也删掉。</summary>
    public static void Cleanup()
    {
        foreach (var dir in new[] { NewExeDir, Path.Combine(AppPaths.ExeDir, "updates") })
        {
            try
            {
                var exe = Path.Combine(dir, "TaskbarLyrics-new.exe");
                if (File.Exists(exe)) File.Delete(exe);
            }
            catch { /* 占用就留着 */ }
            AppPaths.DeleteIfEmpty(dir);
        }
        var self = Environment.ProcessPath;
        if (string.IsNullOrEmpty(self)) return;
        foreach (var leftover in new[] { self + ".old", self + ".tmp" })
        {
            ClearReadOnly(leftover); // 旧版中继复制出来的 .old 可能带着只读，不摘删不掉
            try { File.Delete(leftover); } catch { /* 占用就留着 */ }
        }
    }

    /// <summary>摘掉只读属性。微信 4.x 把收到的文件一律标成只读，直接在聊天文件夹里运行的话
    /// 目标 exe 就是只读的，而改名覆盖（MoveFileEx）碰上只读目标一律拒绝访问，重试多少次都没用。
    /// 只读是微信护着原件用的，换成新版之后不再加回去：加回去下次更新还是换不上。
    /// 文件不存在、改不了属性都不管，接下来的复制、改名照常报错</summary>
    private static void ClearReadOnly(string path)
    {
        try
        {
            var attrs = File.GetAttributes(path);
            if ((attrs & FileAttributes.ReadOnly) != 0)
                File.SetAttributes(path, attrs & ~FileAttributes.ReadOnly);
        }
        catch { /* 见上 */ }
    }
}
