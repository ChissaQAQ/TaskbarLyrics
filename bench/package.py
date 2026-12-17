"""封装 Windows 程序，为分层子窗口嵌入 Windows 兼容性清单。"""
import ctypes as c
from ctypes import wintypes as w
from pathlib import Path
import os, shutil
import sys
import struct
import tomllib

def version_resource(version):
    def wide(s):
        return (s+"\0").encode("utf-16le")
    def padded(b):
        return b+b"\0"*(-len(b)%4)
    def block(name,value=b"",children=(),text=False):
        body=padded(struct.pack("<HHH",0,len(value)//(2 if text else 1),int(text))+wide(name))
        body+=value
        for child in children:
            body=padded(body)+child
        return struct.pack("<H",len(body))+body[2:]
    major,minor,patch=map(int,version.split("-")[0].split("."))
    hi,lo=(major<<16)|minor,patch<<16
    fixed=struct.pack("<13I",0xFEEF04BD,0x10000,hi,lo,hi,lo,0x3f,2 if "-" in version else 0,0x40004,1,0,0,0)
    info={"ProductName":"TaskbarLyrics","FileDescription":"任务栏歌词","OriginalFilename":"TaskbarLyrics.exe",
          "FileVersion":version,"ProductVersion":version,"CompanyName":"ChissaQAQ"}
    strings=block("040904B0",children=[block(k,wide(v),text=True) for k,v in info.items()],text=True)
    lang=block("Translation",struct.pack("<HH",0x409,1200))
    return block("VS_VERSION_INFO",fixed,[block("StringFileInfo",children=[strings],text=True),
                                           block("VarFileInfo",children=[lang],text=True)])


project=Path(__file__).resolve().parents[1]
root=project
target=Path(os.environ.get("CARGO_TARGET_DIR",root/"target"))
out=root/("Temp/cp3-fast/TaskbarLyrics.exe" if "--fast" in sys.argv else "publish/v2/TaskbarLyrics.exe")
out.parent.mkdir(exist_ok=True,parents=True)
profile="fast" if "--fast" in sys.argv else "release"
shutil.copyfile(target/profile/"taskbar-lyrics.exe",out)
k=c.WinDLL("kernel32",use_last_error=True)
k.BeginUpdateResourceW.argtypes=[w.LPCWSTR,w.BOOL]
k.BeginUpdateResourceW.restype=w.HANDLE
k.UpdateResourceW.argtypes=[w.HANDLE,c.c_void_p,c.c_void_p,w.WORD,c.c_void_p,w.DWORD]
k.EndUpdateResourceW.argtypes=[w.HANDLE,w.BOOL]
manifest=(project/"app.manifest").read_bytes()
handle=k.BeginUpdateResourceW(str(out),False)
if not handle: raise c.WinError(c.get_last_error())
if not k.UpdateResourceW(handle,24,1,0,manifest,len(manifest)):
    error=c.get_last_error()
    k.EndUpdateResourceW(handle,True)
    raise c.WinError(error)
ico=(project/"assets/app.ico").read_bytes()
group=bytearray(ico[:6])
for i in range(struct.unpack_from("<H",ico,4)[0]):
    pos=6+16*i
    length,offset=struct.unpack_from("<II",ico,pos+8)
    group.extend(ico[pos:pos+12]+struct.pack("<H",i+1))
    if not k.UpdateResourceW(handle,3,i+1,0,ico[offset:offset+length],length):
        raise c.WinError(c.get_last_error())
if not k.UpdateResourceW(handle,14,101,0,bytes(group),len(group)):
    raise c.WinError(c.get_last_error())
version=tomllib.loads((project/"Cargo.toml").read_text("utf-8"))["package"]["version"]
data=version_resource(version)
if not k.UpdateResourceW(handle,16,1,0,data,len(data)):
    error=c.get_last_error()
    k.EndUpdateResourceW(handle,True)
    raise c.WinError(error)
if not k.EndUpdateResourceW(handle,False): raise c.WinError(c.get_last_error())
print(out,out.stat().st_size)
