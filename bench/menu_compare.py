"""将原版 Fluent 菜单和新版菜单按同一比例并排，核对颜色及行距。"""
from compare import rust,tmp
from PIL import Image, ImageDraw, ImageFont
import sys, subprocess
from pathlib import Path

reference=tmp/"cpui-wpf-frames"
if "--refresh" in sys.argv or not (reference/"menu-light.png").is_file():
    subprocess.run([sys.executable,"-B",Path(__file__).with_name("reference.py"),"menu"],check=True)
folder=rust.parent/"menu"
out=Image.new("RGB",(928,508))
pen=ImageDraw.Draw(out)
font=ImageFont.truetype("C:/Windows/Fonts/msyh.ttc",14)
for i,mode in enumerate(["light","dark"]):
    x=i*464
    bg=(233,)*3 if not i else (31,)*3
    fg=(40,)*3 if not i else (230,)*3
    pen.rectangle((x,0,x+464,508),fill=bg)
    pen.text((x+24,20),"WPF 原版",font=font,fill=fg)
    pen.text((x+244,20),"Rust + CPUI",font=font,fill=fg)
    a=Image.open(reference/f"menu-{mode}.png").convert("RGBA")
    b=Image.open(folder/f"{mode}.png").convert("RGB")
    assert a.getpixel((37,6))[:3]==b.getpixel((49,18))
    def rows(im,delta):
        marks=[y for y in range(4,174) if any(abs(im.getpixel((x+delta,y+delta))[0]-im.getpixel((37+delta,6+delta))[0])>55 for x in range(14,130))]
        return [y for y in marks if y-1 not in marks]
    first,second=rows(a,0),rows(b,12)
    print(mode,first,second)
    assert len(first)==len(second)==5 and all(abs(x-y)<=2 for x,y in zip(first,second))
    out.paste(a,(x+24,56),a)
    out.paste(b,(x+232,44))
out.save(folder/"comparison.png")
