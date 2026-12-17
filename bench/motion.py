"""对 CPUI 离屏实际帧做像素回归，导出 GIF 和关键帧。"""
from compare import rust,tmp
from PIL import Image,ImageChops
import subprocess, time, sys

def render(exe, output):
    folder=tmp/f"motion-{time.time_ns()}"
    subprocess.run([exe,"--motion-test",folder],creationflags=subprocess.CREATE_NO_WINDOW,check=True,timeout=40)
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
