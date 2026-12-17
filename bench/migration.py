"""只用合成的 1.x 和预览版数据测试首次启动，子进程不打开窗口。"""
from pathlib import Path
import hashlib, json, os, shutil, subprocess, time
from compare import rust, tmp

base = tmp / f"migration-{time.time_ns()}"
roaming = base / "roaming"
local = base / "local"
env = dict(os.environ, APPDATA=str(roaming), LOCALAPPDATA=str(local))
old = roaming / "TaskbarLyrics"
pilot = local / "LyricsCPUI-Next"
target = local / "TaskbarLyrics" / "v2"
exe = base / "有空格的 路径" / "TaskbarLyrics.exe"

def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data), encoding="utf-8-sig")

def digest(folder):
    return {p: hashlib.sha256(p.read_bytes()).digest() for p in folder.rglob("*") if p.is_file()}

def adopt():
    return subprocess.Popen([exe, "--adopt"], env=env, creationflags=subprocess.CREATE_NO_WINDOW)

def read_config(folder):
    return json.loads((folder / "config.json").read_bytes())

exe.parent.mkdir(parents=True)
shutil.copyfile(rust, exe)
entry = dict(t=1735812800, o=480, ti="Test", s=10.2, d=200)
write(old/"config.json", dict(offset_ms=400, mode="taskbar", update_check=False))
write(old/"stats/2025-01.jsonl", entry)
write(pilot/"config.json", dict(offset_ms=-150, online=False, mode="floating", second_line="romaji"))
os.utime(old/"config.json", (1700000000,1700000000))
write(pilot/"stats/2025-01.jsonl", entry)
write(pilot/"stats/2025-02.jsonl", dict(entry, t=1739000000))
before = digest(old), digest(pilot)
jobs = [adopt(),adopt()]
assert all(job.wait(timeout=25)==0 for job in jobs)
cfg = read_config(target)
assert (cfg["offset_ms"],cfg["second_line"],cfg["online"])==(-150,"romaji",False)
rows=[json.loads(s) for p in (target/"stats").glob("*.jsonl") for s in p.read_bytes().splitlines() if s]
assert len(rows)==2
first=digest(target)
assert adopt().wait(timeout=20)==0 and digest(target)==first
portable=exe.parent/"TaskbarLyrics-data"
write(portable/"config.json",dict(mode="taskbar",monitor=2,offset_ms=200,auto_align="right"))
assert adopt().wait(timeout=20)==0
cfg=read_config(portable/"v2")
assert (cfg["monitor"],cfg["offset_ms"],cfg["auto_align"])==(2,200,"right")
assert not (portable/"v2/stats").exists()
assert before==(digest(old),digest(pilot))
assert digest(target)==first
print("OK: concurrent migration, de-duplication, repeat startup, portable isolation")
