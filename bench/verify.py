"""离线检查发行包、离屏渲染、统计卡和任务栏歌词样例，不展示窗口。"""
import subprocess, sys, hashlib, time
from pathlib import Path
from PIL import Image
from compare import root, rust, tmp
from zipfile import ZipFile, ZIP_DEFLATED

def invoke(*args):
    subprocess.run([rust,*args],creationflags=subprocess.CREATE_NO_WINDOW,check=True,timeout=60)

def verify():
    # 发布包不能把编译机器的账户路径带到用户电脑上。
    data=rust.read_bytes().lower()
    profile=str(Path.home()).lower()
    for path in (profile,profile.replace(chr(92),"/")):
        for encoding in ("utf-8","utf-16le"):
            assert path.encode(encoding) not in data, "请使用 --remap-path-prefix 重新构建"
    invoke("--test")
    with Image.open(Path(__file__).resolve().parents[1]/"assets/app.ico") as icon:
        assert icon.ico.sizes()=={(n,n) for n in (16,20,24,32,40,48,64,96,128,256)}
    if sys.getwindowsversion().build>=22000:
        invoke("--frame-probe",tmp/f"cpui-frame-{time.time_ns()}.json")
    invoke("--history-test",tmp/f"cpui-history-{time.time_ns()}")
    invoke("--shots",rust.parent/"screens")
    directory=rust.parent/"menu"
    invoke("--menu-shots",directory)
    invoke("--menu-probe",tmp/f"cpui-menu-{time.time_ns()}")
    for name,width,height in [("light",232,421),("dark",232,421),("offset",566,421),
                              ("disabled",502,421),("scaled",849,631),("reverse",707,526),("second",388,421),("second-left",388,421)]:
        with Image.open(directory/f"{name}.png") as img:
            assert img.size==(width,height),(name,img.size)
            if name in ("light","dark"):
                fill=249 if name=="light" else 44
                assert img.getpixel((20,20))==(fill,)*3
                assert img.getpixel((20,241))!=(fill,)*3
    normal=[(820,660)]*4+[(920,760),(920,760)]
    sizes={"panel":normal,"dark":normal,"compact":[(900,675)]*4+[(950,650),(950,650)],
           "share":[None]*4+[(1380,4029),(1380,2434)]}
    for group,targets in sizes.items():
        for i,expected in enumerate(targets):
            if expected is None: continue
            with Image.open(rust.parent/"screens"/f"{group}{i}.png") as p:
                assert p.size==expected,(group,i,p.size)
                if group=="panel" and i==4:
                    # 样例唱片的天空与山脊，核对封面缩放绘制。
                    assert p.getpixel((78,575))[0]>160 and p.getpixel((78,603))[0]<90
                if group=="panel" and i==5:
                    assert p.getpixel((405,138))[2]>100 and p.getpixel((405,138))[0]<100
                    assert p.getpixel((673,127))[0]>150
                if group=="panel" and i==0:
                    assert p.getpixel((27,28))[2]>200 and p.getpixel((27,28))[0]<100
                colors=p.convert("RGB").getcolors(65536)
                assert colors is None or len(colors)>32
    subprocess.run([sys.executable,"-B",Path(__file__).with_name("preview.py")],check=True)
    print("OK",hashlib.sha256(rust.read_bytes()).hexdigest(),rust.stat().st_size)

def pack():
    out=rust.with_name("TaskbarLyrics-win-x64.zip")
    with ZipFile(out,"w",ZIP_DEFLATED,compresslevel=9) as z:
        z.write(rust,rust.name)
        for name in ("LICENSE","licenses/cpui/LICENSE","licenses/cpui/NOTICE"):
            z.write(root/name,name)
    with ZipFile(out) as z:assert z.testzip() is None and z.read(rust.name)==rust.read_bytes()
    (rust.parent/"SHA256SUMS.txt").write_text("".join(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in (rust,out)),encoding="ascii")
    print("zip",out.stat().st_size)

if __name__=="__main__":
    verify()
    pack()
