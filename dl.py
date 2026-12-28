import json, os, subprocess, sys, threading, time, urllib.request, winsound
src = open("e2e.py", encoding="utf-8").read(); exec(src[:src.index("exe = next(")])
import websocket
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
            if slow: time.sleep(len(d) / 14e6)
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
            try: k.shutdown(2); k.close()
            except OSError: pass
        SOCKS.clear()
subprocess.Popen([exe], env={**os.environ, "HTTPS_PROXY": "http://127.0.0.1:8899", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": "--remote-debugging-port=9222 --remote-allow-origins=*"})
check("app starts", wait("started", 20)); time.sleep(4)
def page(part):
    for _ in range(30):
        for t in json.load(urllib.request.urlopen("http://127.0.0.1:9222/json")):
            if t["type"] == "page" and part(t["url"]): return websocket.create_connection(t["webSocketDebuggerUrl"])
        time.sleep(0.5)
main = page(lambda x: "speak" not in x and "toast" not in x and "translat" not in x); n = 0
def js(code):
    global n; n += 1; main.send(json.dumps({"id": n, "method": "Runtime.evaluate", "params": {"expression": code, "awaitPromise": True, "returnByValue": True}}))
    while True:
        r = json.loads(main.recv())
        if r.get("id") == n: return r["result"]["result"].get("value")
S = "(()=>{const e=document.getElementById('settings-voice');return JSON.stringify({hint:e.querySelector('.voice-hint').textContent,bar:e.querySelector('.voice-progress').hidden?null:+e.querySelector('.voice-progress').getAttribute('aria-valuenow'),err:e.querySelector('.voice-error').hidden?null:e.querySelector('.voice-error').textContent,retry:!e.querySelector('.voice-retry').hidden})})()"
st = lambda: json.loads(js(S))
js("document.querySelector('[aria-label=\"Settings\"]').click()"); time.sleep(1); print(st())
js("document.querySelector('.voice-switch').click(); document.getElementById('settings-voice').scrollIntoView()")
def until(pc):
    seen = []
    for _ in range(300):
        s = st(); seen.append(s["bar"])
        if (s["bar"] or 0) >= pc or s["err"]: break
        time.sleep(0.1)
    return s, seen
s, seen = until(12); shot("d1-settings"); print(s, sorted({x for x in seen if x is not None})); check("bar moves in Settings", (s["bar"] or 0) >= 12 and "of 589 MB" in s["hint"])
net(False); time.sleep(4); s = st(); print(s); shot("d2-cut"); check("line cut: error and Retry in Settings", s["retry"] and s["err"]); check("line cut: said on screen", bar() is not None)
net(True); time.sleep(10); at = len(log()); js("document.querySelector('.voice-retry').click()"); time.sleep(2.5); s = st(); print(s); check("Retry goes on where it stopped", "resuming" in log()[at:] and (s["bar"] or 0) >= 10)
np = notepad(); front(np); at = len(log()); keys(*SPEAK); time.sleep(1.2); b = shot("d3-early"); p1 = log()[at:]
print(p1[-300:]); check("keys too early: the bar shows", b is not None and "not ready" in p1); check("notepad keeps the keyboard", u.GetForegroundWindow() == np)
check("downloaded", wait("voice: model downloaded", 240)); time.sleep(1.2); b = shot("d4-ready"); check("ready notice on screen", b is not None); check("notice leaves the keyboard alone", u.GetForegroundWindow() == np)
s = st(); print(s); check("Settings says downloaded", s["hint"].startswith("Downloaded") and s["bar"] is None and not s["retry"])
at = len(log()); keys(*SPEAK); check("speaks at once", wait("speak: listening", 20, at)); time.sleep(1); winsound.PlaySound("voice-yue.wav", winsound.SND_FILENAME); time.sleep(0.3); keys(*SPEAK); wait("speak: typed", 60, at); time.sleep(0.4)
check("typed", text(np).startswith("如果你在冬季") and text(np).endswith("地平線以上。"), text(np))
open("out/app.log", "w", encoding="utf-8").write(log())
bad = [k for k, ok in res if not ok]; print("RESULT", len(res) - len(bad), "of", len(res), "passed; failed:", bad); sys.exit(bool(bad))
