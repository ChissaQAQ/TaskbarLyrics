// 只编入临时副本。保留原版的 XAML、测量、阴影、布局和 Storyboard，离屏精确取帧。
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Media.Animation;
using System.IO;
using System.Reflection;
namespace TaskbarLyrics;
public partial class OverlayWindow
{
    private int SampleWidth;
    private Storyboard? test;
    private void StartTest(Storyboard s){test=s;s.Begin(this,true);}
    private void LayoutSample(){
        Root.Measure(new Size(Width,48));
        Root.Arrange(new Rect(0,0,Width,48));
        Root.UpdateLayout();
    }
    public void Sample(string dir,string scenario){
        SetManualHidden(true);
        SampleWidth=320;
        Cfg.FontFamily="Microsoft YaHei UI";Cfg.FontSize=12;Cfg.FontBold=false;
        Cfg.Width=280;Cfg.FixedWidth=false;Cfg.ShowGuide=false;
        Cfg.Shadow=scenario=="shadow";
        Cfg.TextColorMode="auto";Cfg.TextAlign="left";Cfg.ShowControls=true;
        Cfg.AutoAlign=scenario=="right"?"right":"left";
        Cfg.Mode=scenario=="floating"?"floating":"taskbar";
        Cfg.ShowCover=scenario!="bare";
        typeof(Theme).GetProperty("TaskbarIsLight")!.SetValue(null,scenario=="light");
        ApplyTextRendering();ApplyThemeChrome();
        SetPlaying(true);SetMedia(scenario=="long"?"晚风穿过长街灯火慢慢亮起来，沿着星光走向下一个站台":"晚风穿过长街","北方");
        if(scenario!="placeholder"){
            var data=new byte[36*36*4];
            for(int j=0;j<data.Length;j+=4){data[j]=195;data[j+1]=145;data[j+2]=64;data[j+3]=255;}
            SetCover(BitmapSource.Create(36,36,96,96,PixelFormats.Bgra32,null,data,36*4));
        }
        const string next="沿着星光走向下一个站台";
        SetLine("晚风穿过长街灯火慢慢亮起来",scenario=="translated"?"星光照亮归途":next,null,0,false);
        Dock();
        var bitmap=new RenderTargetBitmap(320,48,96,96,PixelFormats.Pbgra32);
        var pixels=new byte[320*48*4];
        void Capture(int ms){
            if(ms>=0)test!.SeekAlignedToLastTick(this,TimeSpan.FromMilliseconds(ms),TimeSeekOrigin.BeginTime);
            LayoutSample();
            bitmap.Clear();bitmap.Render(Root);bitmap.CopyPixels(pixels,320*4,0);
            File.WriteAllBytes(Path.Combine(dir,$"{scenario}-{ms}.bgra"),pixels);
        }
        if(scenario is "leave" or "reverse"){
            _hover=true;UpdateDisplayMode();
            test!.SeekAlignedToLastTick(this,TimeSpan.FromMilliseconds(scenario=="leave"?240:100),TimeSeekOrigin.BeginTime);
            LayoutSample();
        }
        Capture(-1);
        bool line=scenario is "next" or "translated";
        if(line)SetLine(next,"风吹过海面",null,0,false);
        else if(scenario=="paused"){SetPlaying(false);SetInfoMode(true);}
        else{_hover=scenario!="leave"&&scenario!="reverse";UpdateDisplayMode();}
        for(int ms=0;ms<=(line?360:240);ms+=20)Capture(ms);
        if(IsVisible)throw new Exception("意外显示了窗口");
    }
}
internal class Reference{
    [STAThread]
    static void Main(string[] args){
        var dir=Directory.CreateDirectory(args[0]).FullName;
        var paths=typeof(AppPaths);
        foreach(var name in new[]{"DataDir","RoamingDir","CacheDir"})paths.GetProperty(name)!.SetValue(null,dir);
        var app=new Application{ShutdownMode=ShutdownMode.OnExplicitShutdown};
        if(args.Length>1 && args[1]=="menu"){
            MenuSamples(app,dir);return;
        }
        foreach(string name in new[]{"dark","light","right","placeholder","bare","floating","paused","next","translated","shadow","leave","reverse","long"}){
            var w=new OverlayWindow(new MainController());
            w.Sample(dir,name);
        }
    }
    static void MenuSamples(Application app,string dir){
        var controller=new MainController();
        controller.Cfg.Mode="taskbar";
        controller.Cfg.AutoPosition=true;
        var tray=(TrayIcon)System.Runtime.CompilerServices.RuntimeHelpers.GetUninitializedObject(typeof(TrayIcon));
        var flags=BindingFlags.Instance|BindingFlags.NonPublic;
        typeof(TrayIcon).GetField("_app",flags)!.SetValue(tray,controller);
        foreach(var dark in new[]{false,true}){
#pragma warning disable WPF0001
            app.ThemeMode=dark?ThemeMode.Dark:ThemeMode.Light;
#pragma warning restore WPF0001
            var menu=(System.Windows.Controls.ContextMenu)typeof(TrayIcon).GetMethod("BuildMenu",flags)!.Invoke(tray,null)!;
            menu.Visibility=Visibility.Visible;
            menu.ApplyTemplate();
            menu.Measure(new Size(1000,1000));
            var size=menu.DesiredSize;
            menu.Arrange(new Rect(size));menu.UpdateLayout();
            var bmp=new RenderTargetBitmap((int)Math.Ceiling(size.Width),(int)Math.Ceiling(size.Height),96,96,PixelFormats.Pbgra32);
            bmp.Render(menu);
            var png=new PngBitmapEncoder();png.Frames.Add(BitmapFrame.Create(bmp));
            using var output=File.Create(Path.Combine(dir,dark?"menu-dark.png":"menu-light.png"));
            png.Save(output);
            if(menu.IsOpen)throw new Exception("菜单不应在桌面打开");
        }
    }
}
