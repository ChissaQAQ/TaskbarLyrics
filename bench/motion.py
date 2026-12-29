"""对 CPUI 离屏实际帧做像素回归，导出 GIF 和关键帧。"""
from compare import rust,tmp
from PIL import Image,ImageChops,ImageDraw
import subprocess, time, sys

def glide(folder, output):
    # 使用程序输出的原始图层、裁切区和透明度。任务栏占位图标仅用于示意。
    pixels=Image.frombytes("RGBa",(328,48),(folder/"glide.bgra").read_bytes(),"raw","BGRa").convert("RGBA")
    frames,delays=[],[]
    for i,line in enumerate((folder/"glide.txt").read_text().splitlines()):
        count,x,source,width,alpha=map(int,line.split())
        assert 0<width<=328-source and source>=0
        assert x+width<=350 or x>=362+40*count
        frame=Image.new("RGB",(960,48),"#202329")
        draw=ImageDraw.Draw(frame)
        for j in range(count):
            left=366+40*j
            color=("#4189ed","#36a99e","#e19c43","#9a7bd6","#5477c8","#d37586")[j%6]
            draw.rounded_rectangle((left,14,left+19,33),5,fill=color)
            if j%3==0:
                draw.ellipse((left+5,19,left+14,28),outline="white",width=2)
            elif j%3==1:
                draw.polygon([(left+7,19),(left+14,24),(left+7,29)],fill="white")
            else:
                draw.line([(left+5,22),(left+14,22)],fill="white",width=2)
                draw.line([(left+5,26),(left+11,26)],fill="white",width=2)
            draw.rounded_rectangle((left+6,41,left+13,43),1,fill="#92979c")
        strip=pixels.crop((source,0,source+width,48))
        frame.paste(strip,(x,0),strip.getchannel("A").point(lambda v:v*alpha//255))
        frames.append(frame)
        delays.append(850 if i%15==14 else 20)
    assert len(frames)==75
    for start in range(15,len(frames),15):
        assert len({frame.tobytes() for frame in frames[start:start+15]})>=9
    assert frames[0].tobytes()==frames[-1].tobytes()
    frames[0].save(output/"glide.gif",save_all=True,append_images=frames[1:],duration=delays,loop=0,disposal=2)

def transitions(folder, output):
    frames=[]
    for n in range(66):
        raw=(folder/f"transitions-{n:02}.bgra").read_bytes()
        src=Image.frombytes("RGBa",(352,192),raw,"raw","BGRa").convert("RGBA")
        dst=Image.new("RGB",src.size,"#202329")
        dst.paste(src,(0,0),src)
        frames.append(dst)
    # 分别验证换图、暂停亮度、右对齐切句和播放按钮，排除同帧其他变化的干扰。
    for box,stop in [((18,18,54,54),16),((60,12,340,60),14),
                     ((12,72,292,120),23),((88,144,110,168),14)]:
        sample=[im.crop(box).tobytes() for im in frames]
        assert len(set(sample[5:stop+1]))>=8,box
        assert sample[4]==sample[5] and sample[35]==sample[36],box
        assert sample[stop]==sample[35] and sample[0]==sample[-1],box
    assert len({im.crop((298,78,334,114)).tobytes() for im in frames})==1
    frames[0].save(output/"transitions.gif",save_all=True,append_images=frames[1:],
                   duration=[500]+[20]*64+[500],loop=0,disposal=2)
    for n in (0,11,31):
        frames[n].save(folder/f"transitions-{n}.png")

def render(exe, output):
    folder=tmp/f"motion-{time.time_ns()}"
    subprocess.run([exe,"--motion-test",folder],creationflags=subprocess.CREATE_NO_WINDOW,check=True,timeout=40)
    glide(folder,output)
    transitions(folder,output)
    for name in ("buttons.png", "buttons-100.png"):
        (output/name).write_bytes((folder/name).read_bytes())
    cases=("next","translated","hover","right","reverse","pause","dense","narrow","marquee","follow","timed","cover")
    def read(name,n):
        raw=(folder/f"{name}-{n:02}.bgra").read_bytes()
        src=Image.frombytes("RGBa",(420,72),raw,"raw","BGRa").convert("RGBA")
        dst=Image.new("RGB",src.size,"#242426")
        dst.paste(src,(0,0),src)
        return dst
    frames={name:[read(name,n) for n in range(55)] for name in cases}
    for name,seq in frames.items():
        motion=seq[5:24] if name not in ("marquee","follow") else seq
        changes=len({im.tobytes() for im in motion})
        print(name,changes,flush=True)
        assert changes>=10,(name,changes)
        if name not in ("marquee","follow","dense","narrow"):
            assert ImageChops.difference(seq[4],seq[5]).getbbox() is None,name
            assert ImageChops.difference(seq[52],seq[54]).getbbox() is None,name
        if name in ("hover","right","reverse","pause","cover"):
            assert seq[0].tobytes()==seq[-1].tobytes(),name
        if name=="narrow":
            assert seq[52].tobytes()!=seq[54].tobytes()
        if name=="reverse":
            for k in (10,14,22):
                assert seq[k-1].tobytes()==seq[k].tobytes(),k
    # 切换期间持续产生不同帧，且在原设定时长结束，防止只延迟一帧再跳到终点。
    for name,stop in (("next",23),("translated",23),("hover",17),("right",17),("pause",17)):
        seq=frames[name]
        assert seq[stop].tobytes()==seq[stop+1].tobytes(),name
        assert seq[stop-2].tobytes()!=seq[stop].tobytes(),name
    def stack(ims):
        out=Image.new("RGB",(444,12+84*len(ims)),"#121214")
        for i,im in enumerate(ims):out.paste(im,(12,12+i*84))
        return out
    for label,rows in [("motion",cases[:4]),("interruptions",cases[4:8]),("scroll",cases[8:10]),("cover",cases[10:])]:
        seq=[stack([frames[n][i] for n in rows]) for i in range(55)]
        seq[0].save(output/(label+".gif"),save_all=True,append_images=seq[1:],duration=[380]+[200 if label=='scroll' else 20]*53+[650],loop=0,disposal=2)
    for name in cases[:5]:
        stack([frames[name][i] for i in (4,7,9,11,14,16,20,23,38,47)]).save(folder/(name+".png"))
    print(folder,flush=True)
if __name__=="__main__":
    if "--fast" in sys.argv:render(tmp/"cp3-fast/TaskbarLyrics.exe",tmp)
    else:render(rust,rust.parent)
