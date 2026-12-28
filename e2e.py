import ctypes as C, glob, json, os, re, subprocess, sys, time, winsound
from ctypes import wintypes as W
from PIL import ImageGrab
u = C.windll.user32; u.SetProcessDPIAware(); os.makedirs("out", exist_ok=True)
u.FindWindowExW.restype = u.GetForegroundWindow.restype = u.GetClipboardData.restype = W.HWND
u.FindWindowExW.argtypes = [W.HWND, W.HWND, W.LPCWSTR, W.LPCWSTR]; u.SendMessageW.argtypes = [W.HWND, W.UINT, W.WPARAM, C.c_void_p]
DATA = os.path.join(os.environ["APPDATA"], "com.hobbyland.hldesk")
res = []
def log():
    try: return open(DATA + "/hl-desk.log", encoding="utf-8", errors="replace").read()
    except OSError: return ""
def wait(text, secs=40, after=0):
    end = time.time() + secs
    while time.time() < end:
        if text in log()[after:]: return True
        time.sleep(0.2)
    return False
def keys(*vks):
    for v in vks: u.keybd_event(v, 0, 0, 0); time.sleep(0.03)
    for v in reversed(vks): u.keybd_event(v, 0, 2, 0); time.sleep(0.03)
SPEAK = (0x11, 0x10, 0x44)
def edit(h): return u.FindWindowExW(h, None, "Edit", None) or u.FindWindowExW(h, None, "RichEditD2DPT", None)
def text(h):
    e = edit(h); n = u.SendMessageW(e, 0x0E, 0, None); b = C.create_unicode_buffer(n + 1); u.SendMessageW(e, 0x0D, n + 1, b); return b.value
def clear(h): u.SendMessageW(edit(h), 0x0C, 0, C.c_wchar_p(""))
def front(h):
    # No Alt tap when it is in front already: that opens its menu, which swallows the next letter.
    if u.GetForegroundWindow() != h: u.keybd_event(0x12, 0, 0, 0); u.SetForegroundWindow(h); u.keybd_event(0x12, 0, 2, 0); keys(0x1B); time.sleep(0.6)
    return u.GetForegroundWindow() == h
def notepad():
    subprocess.Popen(["notepad.exe"]); time.sleep(3); return u.FindWindowExW(None, None, "Notepad", None)
def bar():
    found = []
    @C.WINFUNCTYPE(C.c_bool, W.HWND, W.LPARAM)
    def cb(h, _):
        r = W.RECT(); u.GetWindowRect(h, C.byref(r)); t = C.create_unicode_buffer(64); u.GetWindowTextW(h, t, 64)
        if u.IsWindowVisible(h) and t.value == "HL Desk" and 20 < r.bottom - r.top < 80: found.append((h, r.left, r.top, r.right, r.bottom))
        return True
    u.EnumWindows(cb, 0); return found[0] if found else None
def shot(n):
    b = bar(); ImageGrab.grab().save(f"out/{n}.png")
    if b: ImageGrab.grab(bbox=(b[1]-6, b[2]-6, b[3]+6, b[4]+6)).save(f"out/{n}-bar.png")
    return b
def clip(): return subprocess.run(["powershell", "-NoProfile", "-c", "Get-Clipboard -Raw"], capture_output=True).stdout.decode("utf-8", "replace").strip()
def check(name, ok, note=""): res.append((name, bool(ok))); print("PASS" if ok else "FAIL", name, note, flush=True)
exe = next(p for p in glob.glob(os.environ["LOCALAPPDATA"] + "/HL Desk/*.exe") if "uninst" not in p.lower()); print(exe, os.listdir(os.path.dirname(exe)))
subprocess.run(["powershell", "-NoProfile", "-c", "Set-Clipboard 'keep me'"])
subprocess.Popen([exe, "--hidden"]); check("app starts", wait("started", 20)); time.sleep(3)
np = notepad(); check("notepad in front", front(np))
YUE = "如果你在冬季造訪北極或南極地區，你會經歷永夜，亦即太陽不會升到地平線以上。"
def listen(at): keys(*SPEAK); return wait("speak: listening", 25, at)
# 1 Cantonese, by the keys
at = len(log()); check("listening after the keys", listen(at)); time.sleep(1.5)
check("bar shows, notepad keeps the keyboard", shot("1-listening") and u.GetForegroundWindow() == np)
winsound.PlaySound("voice-yue.wav", winsound.SND_FILENAME); time.sleep(0.4); keys(*SPEAK); time.sleep(0.7); shot("2-writing")
check("typed", wait("speak: typed", 60, at)); time.sleep(0.5); got = text(np); shot("3-typed")
check("Cantonese right in Notepad", got == YUE, got); check("clipboard untouched", clip() == "keep me", clip()); time.sleep(0.5); check("bar gone", bar() is None)
# 1b the same three times more: nothing may get lost
for k in range(3):
    clear(np); at = len(log()); listen(at); time.sleep(0.8); winsound.PlaySound("voice-yue.wav", winsound.SND_FILENAME); time.sleep(0.3); keys(*SPEAK); wait("speak: typed", 60, at); time.sleep(0.4); check(f"Cantonese again {k+1}", text(np) == YUE, text(np))
# 2 English, by clicking Done
clear(np); front(np); at = len(log()); listen(at); time.sleep(1.2); winsound.PlaySound("voice-en.wav", winsound.SND_FILENAME); time.sleep(0.4)
b = bar(); u.SetCursorPos(b[3] - 62, (b[2] + b[4]) // 2); u.mouse_event(2, 0, 0, 0, 0); u.mouse_event(4, 0, 0, 0, 0); time.sleep(0.3); check("Done leaves notepad in front", u.GetForegroundWindow() == np)
check("typed after Done", wait("speak: typed", 60, at)); time.sleep(0.5); got = text(np); check("English right in Notepad", "supplier about the delivery on Friday" in got, got)
# 2b Simplified, language chosen by hand
sf = DATA + "/settings.json"; st = json.load(open(sf, encoding="utf-8")); st.update(voiceScript="simplified", voiceLanguage="yue"); json.dump(st, open(sf, "w", encoding="utf-8"))
clear(np); front(np); at = len(log()); listen(at); time.sleep(1); b = shot("2b-cantonese"); winsound.PlaySound("voice-yue.wav", winsound.SND_FILENAME); time.sleep(0.3); keys(*SPEAK); wait("speak: typed", 60, at); time.sleep(0.4)
check("Simplified when chosen", text(np) == "如果你在冬季造访北极或南极地区，你会经历永夜，亦即太阳不会升到地平线以上。", text(np)); st.update(voiceScript="traditional", voiceLanguage="auto"); json.dump(st, open(sf, "w", encoding="utf-8"))
# 3 Esc throws it away, and Esc works again afterwards
clear(np); front(np); at = len(log()); listen(at); time.sleep(1); winsound.PlaySound("voice-en.wav", winsound.SND_FILENAME); keys(0x1B); check("Esc cancels", wait("speak: cancelled", 5, at)); time.sleep(1.5); check("nothing typed, bar gone", text(np) == "" and bar() is None, text(np))
u.RegisterHotKey.argtypes = [W.HWND, C.c_int, W.UINT, W.UINT]; ok = u.RegisterHotKey(None, 77, 0, 0x1B); u.UnregisterHotKey(None, 77); check("Esc is free again", ok)
# 4 silence
at = len(log()); listen(at); time.sleep(4.5); shot("4-silent"); keys(*SPEAK); check("silence noticed", any(wait(t, 6, at) for t in ("no speech", "No sound"))); time.sleep(1); shot("5-nowords"); check("nothing typed for silence", text(np) == "", text(np)); time.sleep(8)
# 5 another window comes to the front while it writes: copied, not typed there
front(np); at = len(log()); listen(at); time.sleep(1); winsound.PlaySound("voice-yue.wav", winsound.SND_FILENAME); keys(*SPEAK); time.sleep(0.3)
other = subprocess.Popen(["win32calc.exe"]); time.sleep(0.5); c = None
for _ in range(20):
    c = u.FindWindowExW(None, None, "CalcFrame", None)
    if c: break
    time.sleep(0.2)
moved = c and front(c); check("copied when the window changed", wait("speak: copied instead", 60, at), f"moved={moved}"); time.sleep(0.8); shot("6-copied"); check("text is on the clipboard", clip() == YUE, clip()); check("nothing in notepad", text(np) == "", text(np)); time.sleep(8)
# 6 quick double press while the microphone opens, then a normal one
front(np); keys(*SPEAK); keys(*SPEAK); time.sleep(3); keys(0x1B); time.sleep(1); check("quick double press leaves no bar", bar() is None)
at = len(log()); check("still works afterwards", listen(at)); keys(0x1B); time.sleep(1)
open("out/app.log", "w", encoding="utf-8").write(log()); shot("7-end")
bad = [n for n, ok in res if not ok]; print("RESULT", len(res) - len(bad), "of", len(res), "passed; failed:", bad); sys.exit(bool(bad))
