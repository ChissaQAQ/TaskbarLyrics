"""在独立临时目录编译原版控件。只替换时钟和桌面挂载，不修改原项目。"""
from pathlib import Path
import shutil,subprocess,time,sys
from compare import tmp
import os
root=Path(os.environ.get("WPF_SOURCE",tmp/"wpf-v1"))

def build():
    stage=tmp/("wpf-reference-"+str(time.time_ns()))
    stage.mkdir()
    for folder in ("Core","Media","Platform","Stats","UI","Assets"):
        shutil.copytree(root/folder,stage/folder)
    for name in ("App.xaml","App.xaml.cs","TaskbarLyrics.csproj","app.manifest"):
        shutil.copyfile(root/name,stage/name)
    shutil.copyfile(Path(__file__).with_name("Reference.csx"),stage/"Reference.cs")
    file=stage/"UI/OverlayWindow.xaml.cs"
    src=file.read_text("utf-8-sig")
    def inject(search,replacement):
        nonlocal src
        assert src.count(search)==1,search
        src=src.replace(search,replacement)
    inject("lineSb?.Begin(this);","if(lineSb!=null) StartTest(lineSb);")
    inject("sb.Begin(this);","StartTest(sb);")
    inject("public void Dock(bool assertZOrder = true)\n    {",'''public void Dock(bool assertZOrder = true)
    {
        if (SampleWidth > 0) { ApplyGeometry(48, SampleWidth); LayoutSample(); return; }''')
    file.write_text(src,"utf-8")
    subprocess.run(["dotnet","build","TaskbarLyrics.csproj","-c","Release","-p:StartupObject=TaskbarLyrics.Reference","-p:NuGetAudit=false","--nologo","-v:q"],cwd=stage,check=True)
    return next((stage/"bin").rglob("TaskbarLyrics.exe"))
if __name__=="__main__":
    exe=build()
    print(exe,flush=True)
    out=tmp/"cpui-wpf-frames"
    subprocess.run([exe,out,*sys.argv[1:]],check=True,creationflags=subprocess.CREATE_NO_WINDOW,timeout=40)
