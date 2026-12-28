"""An open model (Ollama) decides each step; Cua Driver carries it out; the result is checked on disk or in the app."""
import json, os, re, shutil, subprocess, sys, time, urllib.request
MODEL, TASK = sys.argv[1], sys.argv[2]
E = os.path.abspath("cua/cua-driver.exe"); OUT = os.path.abspath("out"); W = r"C:\work"
NOTE = "Meeting 3pm 開會 会议"
GOALS = {
    "calc": "Use Calculator to work out 128 x 37. Finish when the calculator shows the answer.",
    "note": f"In Notepad, write this line exactly: {NOTE}\nThen save it as the file {W}\\meeting.txt",
    "edit": f"The file {W}\\order.txt is open in Notepad. Change the quantity from 12 to 15, change nothing else, and save the file.",
    "total": f"Work out 128 x 37 with Calculator, then write only the answer in Notepad and save it as {W}\\total.txt",
}
ORDER = "Customer: Wong\nItem: Banner\nQuantity: 12\nPrice: 120\n"
SCHEMA = {"type": "object", "properties": {
    "reason": {"type": "string"},
    "action": {"type": "string", "enum": ["open_app", "click", "set_text", "press_keys", "switch_window", "finished"]},
    "number": {"type": "integer"}, "text": {"type": "string"}}, "required": ["reason", "action", "number", "text"]}
SYS = """You control a Windows computer, one action at a time. You get the goal, what you did so far, the open windows and the controls of the current window, each with a #number. The #number only names a control: calculator button \"7\" may be #3, and you click it with number 3.
Actions:
- open_app: text = Calculator or Notepad
- click: number = the control to press
- set_text: number = an edit box, text = its complete new content (replaces everything in it; keep line breaks)
- press_keys: text = one key or shortcut such as ctrl+s or enter; never leave text empty. ctrl+s opens the Save window in Notepad
- switch_window: number = the window's number
- finished: only when the goal is fully done and you can see it is done
Answer with JSON: reason (one short sentence), action, number (0 if unused), text (empty if unused)."""
def call(tool, **a):
    if tool not in ("list_windows", "launch_app"): a["session"] = "t1"
    p = subprocess.run([E, "call", tool, json.dumps(a)], capture_output=True, timeout=60)
    t = p.stdout.decode("utf-8", "replace")
    try: return json.loads(t)
    except ValueError: return {"raw": t[:300] + p.stderr.decode("utf-8", "replace")[:300]}
import anthropic, base64, io
from PIL import ImageGrab
SETUP = sys.argv[3]
client = anthropic.Anthropic(base_url=os.environ["HL_GATEWAY_URL"], api_key=os.environ["HL_GATEWAY_TOKEN"], timeout=120)
# Claude Haiku 5.5, USD per million tokens (prompts up to 100K). A job stops itself at USD 0.25.
PRICE = {"input_tokens": 0.10, "cache_creation_input_tokens": 0.125, "cache_read_input_tokens": 0.01, "output_tokens": 0.50}
spent = 0.0
def ask(prompt):
    global spent
    if spent > 0.25: raise SystemExit(f"stopped at USD {spent:.3f}")
    content = [{"type": "text", "text": prompt}]
    if SETUP == "picture":
        f = io.BytesIO(); ImageGrab.grab().save(f, "PNG")
        content.insert(0, {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": base64.b64encode(f.getvalue()).decode()}})
        content.insert(1, {"type": "text", "text": "Above: the whole screen now. Below: the same current window as a list of controls."})
    r = client.messages.create(model=MODEL, max_tokens=8000, system=SYS, messages=[{"role": "user", "content": content}],
        output_config={"effort": "medium", "format": {"type": "json_schema", "schema": {**SCHEMA, "additionalProperties": False}}})
    spent += sum((getattr(r.usage, k, 0) or 0) * p for k, p in PRICE.items()) / 1e6
    if r.stop_reason != "end_turn": raise RuntimeError(f"stop_reason {r.stop_reason}")
    return json.loads(next(x.text for x in r.content if x.type == "text"))
def read(p):
    try: return open(p, "rb").read().decode("utf-8-sig", "replace").replace("\r\n", "\n").strip()
    except OSError: return None
def kill():
    for n in ("win32calc.exe", "CalculatorApp.exe", "notepad.exe"): subprocess.run(["taskkill", "/f", "/im", n], capture_output=True)
def attempt(k):
    kill(); shutil.rmtree(W, ignore_errors=True); os.makedirs(W); open(W + r"\order.txt", "w", newline="\r\n").write(ORDER)
    pids, cur, log, t0, claimed, calc_ok, last = [], None, [], time.time(), False, False, None
    if TASK == "edit":
        p = subprocess.Popen(["notepad.exe", W + r"\order.txt"]); time.sleep(3); pids.append(p.pid)
    for step in range(1, 26):
        if time.time() - t0 > 1000: log.append("(time up)"); break
        wins = [w for p in pids for w in call("list_windows", pid=p).get("windows", []) if w.get("title")]
        for w in wins: w["pid"] = w.get("pid") or next(p for p in pids)
        ids = [w["window_id"] for w in wins]
        dlg = [w for w in wins if re.search(r"save as|confirm|notepad$", w["title"], re.I) and w["title"] in ("Save As", "Confirm Save As", "Notepad")]
        now = dlg[0] if dlg else next((w for w in wins if w["window_id"] == cur), wins[0] if wins else None)
        tree, snap, view = "", "", "(no window open)"
        if now:
            cur = now["window_id"]; s = call("get_window_state", pid=now["pid"], window_id=cur, include_screenshot=False)
            snap, tree = s.get("snapshot_id", ""), s.get("tree_markdown", str(s))
            if re.search(r"4,?736", tree) and "calc" in now["title"].lower(): calc_ok = True
            view = re.sub(r"\[(\d+)\] ", r"#\1 ", re.sub(r" ?actions=\[[^\]]*\]| ?id=[\w.]+", "", tree))[:7000]
        # what the last action changed, so the model does not repeat something that did nothing
        seen = (tuple(w["title"] for w in wins), re.sub(r"s\d+", "", tree))
        if log and last is not None and "FAILED" not in log[-1]: log[-1] += " (the screen changed)" if seen != last else " (NOTHING CHANGED: try something else)"
        last = seen
        prompt = f"GOAL: {GOALS[TASK]}\n\nDONE SO FAR:\n" + ("\n".join(log[-10:]) or "nothing") + "\n\nOPEN WINDOWS:\n" + \
            ("\n".join(f"{i+1}. {w['title']}" for i, w in enumerate(wins)) or "none") + f"\n\nCURRENT WINDOW: {now['title'] if now else 'none'}\n{view}\n\nNext action?"
        t = time.time()
        try: a = ask(prompt)
        except (anthropic.AuthenticationError, anthropic.PermissionDeniedError, anthropic.BadRequestError) as e: raise SystemExit(f"refused: {e}")
        except Exception as e: log.append(f"{step}. model error {e}"); print(log[-1], flush=True); continue
        think, act, n, text = time.time() - t, a["action"], a["number"], a["text"]
        r = {}
        if act == "finished": claimed = True
        elif act == "open_app":
            r = call("launch_app", name=text)
            if r.get("pid"):
                if r["pid"] not in pids: pids.append(r["pid"])
                time.sleep(2); cur = ((r.get("windows") or [{}])[0]).get("window_id")
        elif act == "switch_window" and 0 < n <= len(wins): cur = ids[n - 1]
        elif now and act == "click":
            menu = re.search(rf'\[{n}\] MenuItem', tree)
            r = call("click", pid=now["pid"], window_id=cur, element_token=f"{snap}:{n}", **({"action": "expand"} if menu and "expand" in tree[menu.start():].split("\n")[0] else {}))
        elif now and act == "set_text": r = call("set_value", pid=now["pid"], window_id=cur, element_token=f"{snap}:{n}", value=text)
        elif now and act == "press_keys":
            ks = [x.strip().lower() for x in text.split("+")]; r = call("press_key", pid=now["pid"], window_id=cur, key=ks[-1], modifiers=ks[:-1])
        else: r = {"refusal": {"message": "not possible now"}}
        bad = (r.get("refusal") or {}).get("message") or r.get("raw") or (r.get("code") and str(r))
        log.append(f"{step}. {act} {n or ''} {text!r}: {'FAILED ' + bad[:160] if bad else 'ok'}")
        print(f"   [{think:.0f}s] {log[-1]}  | {a['reason'][:140]}", flush=True); time.sleep(1.2)
        if claimed: break
    if TASK == "calc":
        for p in pids:
            for w in call("list_windows", pid=p).get("windows", []):
                if re.search(r"4,?736", call("get_window_state", pid=p, window_id=w["window_id"], include_screenshot=False).get("tree_markdown", "")): calc_ok = True
    ok = {"calc": lambda: calc_ok, "note": lambda: read(W + r"\meeting.txt") == NOTE,
          "edit": lambda: read(W + r"\order.txt") == ORDER.strip().replace("12\n", "15\n", 1),
          "total": lambda: (read(W + r"\total.txt") or "").replace(",", "") == "4736"}[TASK]()
    files = {f: read(os.path.join(W, f)) for f in os.listdir(W)}
    res = dict(model=MODEL + " " + SETUP, usd=round(spent, 4), task=TASK, attempt=k, passed=ok, claimed_done=claimed, steps=len(log), minutes=round((time.time() - t0) / 60, 1), files=files, log=log)
    print("RESULT", json.dumps({x: res[x] for x in ("model", "task", "attempt", "passed", "claimed_done", "steps", "minutes", "usd")}), json.dumps(files, ensure_ascii=False), flush=True)
    open(f"{OUT}/run{k}.json", "w", encoding="utf-8").write(json.dumps(res, ensure_ascii=False, indent=1))
r = client.messages.create(model=MODEL, max_tokens=2000, messages=[{"role": "user", "content": "Translate to English, only the translation: 今天下午三點開會"}])
print("ACCESS OK:", next(x.text for x in r.content if x.type == "text"), flush=True)
srv = subprocess.Popen([E, "serve"], stdout=subprocess.DEVNULL); time.sleep(4)
try:
    for k in (1, 2, 3, 4): attempt(k)
finally: kill(); subprocess.run([E, "stop"], timeout=20); srv.kill()
