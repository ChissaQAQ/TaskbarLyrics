"""将 WPF Storyboard 与 CPUI 的实际离屏像素按相同时间合成到同一底色。"""
from pathlib import Path
import sys,json,subprocess
from PIL import Image,ImageDraw,ImageFont,ImageChops,ImageStat
from compare import rust,tmp

fast="--fast" in sys.argv
exe=tmp/"cp3-fast/TaskbarLyrics.exe" if fast else rust
out=tmp if fast else rust.parent
original=tmp/"cpui-wpf-frames"
before=tmp/"cpui-before-frames"
after=tmp/"cpui-after-frames"
if not (original/"leave-240.bgra").exists() or "--refresh" in sys.argv:
    subprocess.run([sys.executable,"-B",Path(__file__).with_name("reference.py")],check=True)
subprocess.run([exe,"--parity",after],creationflags=subprocess.CREATE_NO_WINDOW,check=True,timeout=30)
def pixels(folder,case,ms):
    data=(folder/f"{case}-{ms}.bgra").read_bytes()
    src=Image.frombytes("RGBa",(320,48),data,"raw","BGRa").convert("RGBA")
    bg=Image.new("RGB",src.size,"#f3f3f3" if case=="light" else "#222222")
    bg.paste(src,(0,0),src)
    return bg,src.getchannel("A")
def error(a,b):
    return sum(ImageStat.Stat(ImageChops.difference(a,b)).mean)/3
cases=("dark","light","right","bare","placeholder","paused","next","translated","floating","shadow","leave","reverse","long")
metrics={}
for case in cases:
    values=[]
    last=360 if case in ("next","translated") else 240
    for ms in [-1,*range(0,last+1,20)]:
        ref,a=pixels(original,case,ms)
        new,b=pixels(after,case,ms)
        item=dict(ms=ms,mae=round(error(ref,new),3))
        if (before/f"{case}-{ms}.bgra").exists():
            item["previous_mae"]=round(error(ref,pixels(before,case,ms)[0]),3)
        if case in ("dark","light","leave","reverse","right"):
            item["mask_alpha"]=[k.getpixel((120,5)) for k in (a,b)]
        values.append(item)
    metrics[case]=values
    print(case,len(values),round(sum(x["mae"] for x in values)/len(values),2),values[-1])
(out/"visual.json").write_text(json.dumps(metrics,indent=2))
font=ImageFont.truetype("C:/Windows/Fonts/msyh.ttc",14)
def panel(columns,rows):
    img=Image.new("RGB",(108+len(columns)*332,54+len(rows)*60),"#151618")
    pen=ImageDraw.Draw(img)
    for j,(folder,label) in enumerate(columns):
        x=108+j*332
        pen.text((x,15),label,font=font,fill="#FAFAFA")
        for i,(caption,case,ms) in enumerate(rows):
            y=43+60*i
            if j==0:pen.text((15,y+14),caption,font=font,fill="#DEDFE3")
            img.paste(pixels(folder,case,ms)[0],(x,y))
    return img
columns=[(original,"WPF 原版"),(after,"CPUI 修复版")]
triple=[columns[0],(before,"CPUI 0.3.1"),columns[1]] if (before/"dark-240.bgra").exists() else columns
panel(triple,[("默认","dark",-1),("深色悬停","dark",240),("浅色悬停","light",240),("靠右停靠","right",240),("暂停后","paused",240)]).save(out/"hover-comparison.png")
for label,rows,stop in [("hover",[("深色悬停","dark"),("浅色悬停","light"),("收起","leave"),("中途移出","reverse")],240),
                        ("lines",[("下一句","next"),("带译文","translated")],360)]:
    seq=[panel(columns,[(c,n,t) for c,n in rows]) for t in [-1,*range(0,stop+1,20)]]
    seq[0].save(out/f"{label}-comparison.gif",save_all=True,append_images=seq[1:],duration=[650]+[20]*(len(seq)-2)+[900],loop=0,disposal=2)
for name,values in metrics.items():
    assert max(v["mae"] for v in values)<(23 if name in ("next","translated") else 12),name
    for v in values:
        if "mask_alpha" in v:
            w,c=v["mask_alpha"]
            assert abs(w-c)<=2,(name,v)
    if name in ("dark","light"):
        assert values[-1]["mask_alpha"]==([23,23] if name=="dark" else [20,20])
