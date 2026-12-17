"""Windows 离屏对照。只启动实验程序和独立 WPF 宿主，不启动发行版。"""
import ctypes as c
import json, statistics as st, subprocess, sys, time
from pathlib import Path
from ctypes import wintypes as w

root=Path(__file__).resolve().parents[1]
tmp=root/"Temp"
tmp.mkdir(exist_ok=True)
rust=root/"publish/v2/TaskbarLyrics.exe"
wpf=tmp/"cp-bench/bin/Bench/release/Bench.exe"
clock=time.perf_counter
k=c.WinDLL("kernel32",use_last_error=True)
ps=c.WinDLL("psapi",use_last_error=True)
k.OpenProcess.restype=w.HANDLE
class Memory(c.Structure):
    _fields_=[("cb",w.DWORD),("fault",w.DWORD)]+[(n,c.c_size_t) for n in
        ("peak","rss","q1","q2","q3","q4","page","pagepeak","private")]
class Counter:
    def __init__(self,pid):
        self.h=w.HANDLE(k.OpenProcess(0x1000|0x10,False,pid))
        if not self.h: raise c.WinError(c.get_last_error())
    def read(self):
        m=Memory()
        t=(c.c_ulonglong*4)()
        if not ps.GetProcessMemoryInfo(self.h,c.byref(m),c.sizeof(m)): raise c.WinError(c.get_last_error())
        if not k.GetProcessTimes(self.h,*[c.byref(t,8*i) for i in range(4)]): raise c.WinError(c.get_last_error())
        return clock(),(t[2]+t[3])/1e7,m.rss/2**20,m.private/2**20
    def close(self): k.CloseHandle(self.h)

def stats(points):
    dt=points[-1][0]-points[0][0]
    cpu=points[-1][1]-points[0][1]
    return dict(seconds=round(dt,3),cpu_ms=round(cpu*1000,3),core_pct=round(100*cpu/dt,3),
                ws_mib=round(st.median(x[2] for x in points),2),private_mib=round(st.median(x[3] for x in points),2))

def wait(proc,folder,file,timeout,counts):
    start=clock()
    points=[]
    while not (folder/file).exists():
        if proc.poll()!=None or clock()-start>timeout: raise RuntimeError((file,proc.poll()))
        if counts: points.append(counts.read())
        time.sleep(.05 if counts else .005)
    if counts: points.append(counts.read())
    return points

def run(name,folder):
    folder.mkdir(parents=True)
    cmd=[rust,"--bench"] if name=="rust" else [wpf]
    start=clock()
    proc=subprocess.Popen([*cmd,folder],creationflags=subprocess.CREATE_NO_WINDOW)
    cnt=Counter(proc.pid)
    wait(proc,folder,"first.bgra",30,None)
    first_file=round((clock()-start)*1000,2)
    wait(proc,folder,"ready",30,None)
    startup=round((clock()-start)*1000,2)
    a,b=[(folder/file).read_bytes() for file in ("first.bgra","mid.bgra")]
    assert len(a)==len(b)==280*48*4 and a!=b
    assert all(sum(bool(i) for i in a[3+y*280*4:280*4*(y+24):4])>100 for y in (0,24))
    assert sum(abs(x-y)>5 for x,y in zip(a,b))>100
    idle=[cnt.read()]
    for _ in range(40):
        time.sleep(.1)
        idle.append(cnt.read())
    (folder/"go").touch()
    active=wait(proc,folder,"times",35,cnt)
    assert proc.wait(timeout=10)==0
    cnt.close()
    draws=list(map(int,(folder/"times").read_text().split()))
    assert len(draws)==720
    result=dict(engine=name,first_ms=float((folder/"ready").read_text()),launch_to_file_ms=first_file,warmup_ms=startup,
                idle=stats(idle),active=stats(active),median_us=st.median(draws),
                p95_us=sorted(draws)[683],slow_frames=sum(x>16667 for x in draws))
    print(result,flush=True)
    return result

if __name__=="__main__":
    out=tmp/sys.argv[1]
    out.mkdir(exist_ok=False)
    results=[]
    for i in range(int(sys.argv[2])):
        for name in (("rust","wpf") if i%2==0 else ("wpf","rust")):
            results.append(run(name,out/(name+str(i))))
            (out/"metrics.json").write_text(json.dumps(results,indent=2))
