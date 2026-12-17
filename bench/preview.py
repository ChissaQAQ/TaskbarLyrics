"""用实验程序输出的预乘像素验证左右对齐与悬停，并保存预览。"""
import subprocess
from PIL import Image
from compare import rust,tmp

folder=tmp/"cp-samples"
subprocess.run([rust,"--samples",folder],creationflags=subprocess.CREATE_NO_WINDOW,check=True)
output=Image.new("RGB",(444,264),"#10141c")
for i,mode in enumerate(("left","right","controls")):
    raw=(folder/(mode+".bgra")).read_bytes()
    im=Image.frombytes("RGBa",(420,72),raw,"raw","BGRa").convert("RGBA")
    output.paste(im,(12,12+i*84),im)
    assert im.getpixel((0,0))[3]<10
    if i<2:
        bbox=im.getchannel("R").point(lambda x:255 if x>90 else 0).getbbox()
        print(mode,bbox)
        assert bbox and (bbox[0]<22 if i==0 else bbox[2]>398)
output.save(rust.parent/"preview.png")
