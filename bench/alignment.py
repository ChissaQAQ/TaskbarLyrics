"""CPUI 任务栏实帧。按文字与停靠方式分列，保留真实像素尺寸。"""
from compare import rust, tmp
from PIL import Image, ImageDraw, ImageFont
import subprocess,sys

fast = "--fast" in sys.argv
exe = tmp/"cp3-fast/TaskbarLyrics.exe" if fast else rust
out = tmp/sys.argv[2] if fast else rust.parent
frames = tmp/"cpui-alignment"
subprocess.run([exe,"--alignment-shots",frames],check=True,creationflags=subprocess.CREATE_NO_WINDOW,timeout=20)
out.mkdir(exist_ok=True, parents=True)
canvas=Image.new("RGB",(946,534),"#121317")
pen=ImageDraw.Draw(canvas)
font=ImageFont.truetype("C:/Windows/Fonts/msyh.ttc",14)
for col,(dock,text,label) in enumerate([("left","left","左停靠 · 文字左对齐"),("right","left","右停靠 · 文字左对齐"),("right","right","右停靠 · 文字右对齐")]):
    x=13+col*311
    pen.text((x,11),label,font=font,fill="#F0F0F0")
    for i in range(8):
        bgra=(frames/f"{i}-{dock}-{text}.bgra").read_bytes()
        im=Image.frombytes("RGBa",(298,48),bgra,"raw","BGRa").convert("RGBA")
        # 实测文字像素，不将半透明底色和阴影当成笔画。
        mask=im.convert("RGBa").getchannel("R").point(lambda v: 255 if v>90 else 0)
        if text=="right" and i!=7:
            cover = 48 if i in (0,1,2,6) else 0
            controls = 96 if i in (1,2,4) else 0
            edge = 298-cover-controls-(0 if cover or controls else 8)
            if cover:
                assert im.getchannel("A").point(lambda v:255 if v>32 else 0).getbbox()[2]==292
            for y0,y1 in ((6,26),(28,43)):
                bounds=mask.crop((0,y0,edge+4,y1)).getbbox()
                assert bounds and 0<=edge-bounds[2]<=5,(i,dock,text,bounds)
        if i in (3,5) and dock=="left":
            assert mask.getbbox()[0]>=7
        y=44+60*i
        canvas.paste("#302121",(x,y,x+298,y+48))
        canvas.paste(im,(x,y),im)
canvas.save(out/"alignment.png")
