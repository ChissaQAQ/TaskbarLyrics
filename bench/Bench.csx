// 装载正式精简版的控件。全程离屏，不启动主程序、监听、托盘或数据迁移。
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Diagnostics;
using System.Windows;
using System.Windows.Media.Imaging;
using System.Windows.Media;
using System.Runtime.InteropServices;
using TaskbarLyrics;

class Bench
{
    [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint period);
    [DllImport("winmm.dll")] static extern uint timeEndPeriod(uint period);
    const BindingFlags F = BindingFlags.Instance | BindingFlags.NonPublic;
    [STAThread]
    static void Main(string[] args)
    {
        var watch = Stopwatch.StartNew();
        var path = Path.GetFullPath(args[0]);
        var dir = Directory.CreateDirectory(path).FullName;
        var paths = typeof(AppConfig).Assembly.GetType("TaskbarLyrics.AppPaths");
        foreach (var name in new[]{"DataDir","RoamingDir","CacheDir"})
            paths.GetProperty(name).SetValue(null,dir);
        var app = new Application { ShutdownMode=ShutdownMode.OnExplicitShutdown };
        var controller = new MainController();
        var cfg = controller.Cfg;
        cfg.FontFamily="Microsoft YaHei UI";
        cfg.FontSize=12; cfg.ShowCover=false; cfg.Shadow=false; cfg.Width=280; cfg.FixedWidth=true;
        cfg.TextColorMode="custom"; cfg.TextColor="#FFFFFF"; cfg.TransColor="#C8C8C8";
        var win = new OverlayWindow(controller);
        win.SetManualHidden(true);
        const string s="晚风穿过长街灯火慢慢亮起来";
        var words=s.Select((c,i)=>new KaraokeWord(i*250,250,c.ToString())).ToArray();
        win.SetLine(s,"沿着星光走向下一个站台",words,0,false);
        var type=win.GetType();
        type.GetMethod("ApplyGeometry",F).Invoke(win,new object[]{48,null});
        var root=(FrameworkElement)win.FindName("Root");
        root.Measure(new Size(280,48)); root.Arrange(new Rect(0,0,280,48)); root.UpdateLayout();
        var sb=type.GetField("_karaokeStoryboard",F).GetValue(win);
        type.GetMethod("ReleaseKaraoke",F).Invoke(win,new[]{sb});
        var line=(DependencyObject)type.GetField("_karaoke",F).GetValue(win);
        var position=(DependencyProperty)line.GetType().GetField("PositionMsProperty").GetValue(null);
        var bitmap=new RenderTargetBitmap(280,48,96,96,PixelFormats.Pbgra32);
        var pixels=new byte[280*48*4];
        void Draw(int i)
        {
            line.SetValue(position,(i*1000/60)%(s.Length*250)*1.0);
            bitmap.Clear();
            bitmap.Render(root);
            bitmap.CopyPixels(pixels,280*4,0);
        }
        Draw(0);
        var first=watch.Elapsed.TotalMilliseconds;
        File.WriteAllBytes(Path.Combine(dir,"first.bgra"),pixels);
        for (int i=1;i<=90;i++) Draw(i);
        File.WriteAllBytes(Path.Combine(dir,"mid.bgra"),pixels);
        if(win.IsVisible) throw new Exception("unexpected visible window");
        File.WriteAllText(Path.Combine(dir,"ready"),first.ToString("F4",System.Globalization.CultureInfo.InvariantCulture));
        while(!File.Exists(Path.Combine(dir,"go"))) {
            if(watch.Elapsed.TotalSeconds>60) return;
            System.Threading.Thread.Sleep(50);
        }
        var samples=new long[720];
        timeBeginPeriod(1);
        watch.Restart();
        for(int i=0;i<samples.Length;i++)
        {
            int wait=(int)Math.Round(i*1000.0/60-watch.Elapsed.TotalMilliseconds);
            if(wait>0) System.Threading.Thread.Sleep(wait);
            long start=Stopwatch.GetTimestamp();
            Draw(i);
            samples[i]=(long)(Stopwatch.GetElapsedTime(start).TotalMilliseconds*1000);
        }
        timeEndPeriod(1);
        File.WriteAllLines(Path.Combine(dir,"times"),samples.Select(n=>n.ToString()));
        System.Threading.Thread.Sleep(400);
    }
}
