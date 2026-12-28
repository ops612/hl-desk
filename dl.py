import json, os, subprocess, sys, threading, time, urllib.request, winsound
src = open("e2e.py", encoding="utf-8").read(); exec(src[:src.index("exe = next(")])
exe = next(p for p in glob.glob(os.environ["LOCALAPPDATA"] + "/HL Desk/*.exe") if "uninst" not in p.lower())
# A proxy in the app's way: about 14 MB/s, and it can cut the line.
import socket
ON, SOCKS = [True], []
def pump(x, y, slow):
    try:
        while ON[0]:
            d = x.recv(65536)
            if not d: break
            y.sendall(d)
            if slow: time.sleep(len(d) / 9e6)
    except OSError: pass
    for k in (x, y):
        try: k.close()
        except OSError: pass
def serve(c):
    try:
        h = b""
        while b"\r\n\r\n" not in h: h += c.recv(4096)
        host, port = h.split()[1].decode().split(":")
        if not ON[0]: c.close(); return
        o = socket.create_connection((host, int(port)), 20); c.sendall(b"HTTP/1.1 200 OK\r\n\r\n"); SOCKS.extend((c, o))
        threading.Thread(target=pump, args=(c, o, False), daemon=True).start(); pump(o, c, True)
    except Exception as e: print("proxy", e); c.close()
ls = socket.create_server(("127.0.0.1", 8899))
def loop():
    while True: threading.Thread(target=serve, args=(ls.accept()[0],), daemon=True).start()
threading.Thread(target=loop, daemon=True).start()
def net(on):
    ON[0] = on
    if not on:
        for k in SOCKS:
            try: k.close()
            except OSError: pass
        SOCKS.clear()
import atexit, traceback
atexit.register(lambda: (open("out/app.log", "w", encoding="utf-8").write(log()), ImageGrab.grab().save("out/last.png")))
subprocess.Popen([exe], env={**os.environ, "HTTPS_PROXY": "http://127.0.0.1:8899", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "--remote-debugging-port=9222 --remote-allow-origins=*"})
check("app starts", wait("started", 20)); time.sleep(4)
from pywinauto import Desktop
def main_window():
    found = []
    @C.WINFUNCTYPE(C.c_bool, W.HWND, W.LPARAM)
    def cb(h, _):
        r = W.RECT(); u.GetWindowRect(h, C.byref(r)); t = C.create_unicode_buffer(64); u.GetWindowTextW(h, t, 64)
        if u.IsWindowVisible(h) and t.value == "HL Desk" and r.bottom - r.top > 300: found.append(h)
        return True
    u.EnumWindows(cb, 0); return found[0] if found else None
if not main_window(): keys(0x11, 0x10, 0x20); time.sleep(2)
win = Desktop(backend="uia").window(handle=main_window()).wrapper_object()
def dump(): return [(e.element_info.control_type, e.window_text()[:70]) for e in win.descendants()]
def press(title):
    for _ in range(30):
        found = [e for e in win.descendants() if e.window_text() == title and e.element_info.control_type in ("Button", "CheckBox")]
        if found: break
        time.sleep(0.3)
    else: print(dump()); raise SystemExit("no " + title)
    e = found[0]; print("press", title, e.element_info.control_type)
    def state():
        try: return e.iface_toggle.CurrentToggleState
        except Exception: return None
    before = state()
    try: e.iface_toggle.Toggle() if before is not None else e.iface_invoke.Invoke()
    except Exception as x: print("   ", x)
    time.sleep(0.5); print("    state", before, "->", state())
    if not main_window(): print("    hidden, opened again"); keys(0x11, 0x10, 0x20); time.sleep(1.5)
def st():
    names = [(t, n) for t, n in dump()]
    texts = [n for t, n in names if n]
    hint = next((n for n in texts if n.startswith(("Downloading:", "Almost ready", "Downloaded.", "Your words go"))), "")
    pb = [e for e in win.descendants(control_type="ProgressBar")]
    v = None
    if pb:
        try: v = int(float(pb[0].iface_range_value.CurrentValue))
        except Exception: v = pb[0].legacy_properties().get("Value")
    return {"hint": hint, "bar": v, "err": next((n for n in texts if n.startswith("Download failed")), None), "retry": any(t == "Button" and n == "Retry" for t, n in names)}
press("Keep HL Desk open"); press("Settings"); time.sleep(1); print(st())
press("Speak to type")
def until(pc):
    seen = []
    for _ in range(300):
        s = st(); seen.append(s["bar"])
        if (s["bar"] or 0) >= pc or s["err"]: break
        time.sleep(0.1)
    return s, seen
s, seen = until(12); shot("d1-settings"); print(s, sorted({x for x in seen if x is not None})); check("bar moves in Settings", (s["bar"] or 0) >= 12 and "of 589 MB" in s["hint"])
net(False); time.sleep(4); s = st(); print(s); shot("d2-cut"); check("line cut: error and Retry in Settings", s["retry"] and s["err"]); check("line cut: said on screen", bar() is not None)
net(True); time.sleep(10); at = len(log()); press("Retry"); time.sleep(2.5); s = st(); print(s); check("Retry goes on where it stopped", "resuming" in log()[at:] and (s["bar"] or 0) >= 10)
np = notepad(); front(np); at = len(log()); keys(*SPEAK); time.sleep(1.2); b = shot("d3-early"); p1 = log()[at:]
print(p1[-300:]); check("keys too early: the bar shows", b is not None and "not ready" in p1); check("notepad keeps the keyboard", u.GetForegroundWindow() == np)
check("downloaded", wait("voice: model downloaded", 240)); time.sleep(1.2); b = shot("d4-ready"); check("ready notice on screen", b is not None); check("notice leaves the keyboard alone", u.GetForegroundWindow() == np)
s = st(); print(s); check("Settings says downloaded", s["hint"].startswith("Downloaded") and s["bar"] is None and not s["retry"])
at = len(log()); keys(*SPEAK); check("speaks at once", wait("speak: listening", 20, at)); time.sleep(1); winsound.PlaySound("voice-yue.wav", winsound.SND_FILENAME); time.sleep(0.3); keys(*SPEAK); wait("speak: typed", 60, at); time.sleep(0.4)
check("typed", text(np).startswith("如果你在冬季") and text(np).endswith("地平線以上。"), text(np))
open("out/app.log", "w", encoding="utf-8").write(log())
bad = [k for k, ok in res if not ok]; print("RESULT", len(res) - len(bad), "of", len(res), "passed; failed:", bad); sys.exit(bool(bad))
