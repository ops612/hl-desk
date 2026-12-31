// HL Desk's page in headless Chrome, driven with real mouse and key events (no packages needed).
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CHROME = [process.env.CHROME, 'C:/Program Files/Google/Chrome/Application/chrome.exe', '/usr/bin/google-chrome', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'].find((p) => p && existsSync(p));
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export async function open(out) {
  if (out) mkdirSync(out, { recursive: true });
  const profile = mkdtempSync(join(tmpdir(), 'hl-ui-'));
  const chrome = spawn(CHROME, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run', '--disable-extensions', '--hide-scrollbars', 'about:blank'], { stdio: 'ignore' });
  let target;
  for (let i = 0; i < 80 && !target; i++) {
    try {
      const port = Number(readFileSync(join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0]);
      target = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === 'page');
    } catch {}
    if (!target) await sleep(200);
  }
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((ok) => (ws.onopen = ok));
  let id = 0;
  const waiting = new Map();
  const p = { errors: [], bad: 0, n: 0 };
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    const w = waiting.get(m.id);
    if (w) { waiting.delete(m.id); m.error ? w.no(new Error(m.error.message)) : w.ok(m.result); }
    if (m.method === 'Runtime.exceptionThrown') p.errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
  };
  const send = (method, params = {}) => new Promise((ok, no) => { waiting.set(++id, { ok, no }); ws.send(JSON.stringify({ id, method, params })); });
  p.js = async (expression) => {
    const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(`${expression.slice(0, 90)}: ${r.exceptionDetails.exception?.description}`);
    return r.result.value;
  };
  await send('Page.enable'); await send('Runtime.enable'); await send('Emulation.setFocusEmulationEnabled', { enabled: true });
  await send('Emulation.setDeviceMetricsOverride', { width: 420, height: 540, deviceScaleFactor: 2, mobile: false });
  await send('Page.addScriptToEvaluateOnNewDocument', { source: readFileSync(new URL('./mock.js', import.meta.url), 'utf8') });
  p.go = async (tab) => {
    await send('Page.navigate', { url: 'http://localhost:1532/' });
    for (let i = 0; i < 60 && !(await p.js('document.readyState === "complete" && !!window.__calls?.length').catch(() => false)); i++) await sleep(200);
    await sleep(500);
    await p.js(`document.fonts.ready.then(() => { document.getElementById('updated-line').hidden = true; document.getElementById('tab-${tab}').click(); })`);
    await sleep(300);
  };
  /** Clicks the middle of an element, given by selector or by its text (buttons). */
  p.click = async (what) => {
    const at = await p.js(`(() => { const w = ${JSON.stringify(what)}; const seen = (e) => e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
      const e = /^[.#\\[]/.test(w) ? [...document.querySelectorAll(w)].find(seen) : [...document.querySelectorAll('button')].find((b) => seen(b) && b.textContent.trim() === w);
      if (!e) throw new Error('nothing to click: ' + w); e.scrollIntoView({ block: 'nearest' }); const r = e.getBoundingClientRect(); const x = r.x + r.width / 2, y = r.y + r.height / 2;
      const top = document.elementFromPoint(x, y); if (top !== e && !e.contains(top)) throw new Error(w + ' is covered by ' + top?.outerHTML.slice(0, 80)); return [x, y]; })()`);
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x: at[0], y: at[1], button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1 });
    await sleep(200);
  };
  p.type = async (t) => { for (const c of t) await send('Input.dispatchKeyEvent', { type: 'char', text: c }); await sleep(60); };
  p.key = async (k, vk) => {
    const e = { key: k, code: k, windowsVirtualKeyCode: vk };
    await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...e });
    if (k === 'Enter') await send('Input.dispatchKeyEvent', { type: 'char', text: '\r', ...e });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...e });
    await sleep(120);
  };
  p.shot = async (name) => { if (out) writeFileSync(join(out, `${name}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64')); };
  p.ok = (name, got, want = true) => {
    p.n++;
    const [a, b] = [JSON.stringify(got), JSON.stringify(want)];
    if (a === b) return console.log(`ok   ${name}`);
    p.bad++;
    console.log(`FAIL ${name}\n   got  ${a}\n   want ${b}`);
  };
  /** Text that is cut off, spills out or runs past the edge. */
  p.layout = () => p.js(`(() => { const bad = []; for (const e of document.querySelectorAll('body *')) { if (!e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) continue; const r = e.getBoundingClientRect(); if (!r.width) continue; const own = [...e.childNodes].some((n) => n.nodeType === 3 && n.nodeValue.trim()); const s = getComputedStyle(e);
    if (own && e.scrollWidth - e.clientWidth > 1 && e.clientWidth && s.textOverflow !== 'ellipsis' && s.display !== 'inline' && !e.matches('input,textarea')) bad.push('wide: ' + e.textContent.slice(0, 40)); if (r.right > innerWidth + 1) bad.push('past the edge: ' + (e.className || e.tagName)); } return bad; })()`);
  p.end = async () => {
    p.ok('no script errors', p.errors, []);
    console.log(`${p.n - p.bad} of ${p.n} passed`);
    ws.close();
    chrome.kill();
    await sleep(400);
    try { rmSync(profile, { recursive: true, force: true }); } catch {}
    process.exit(p.bad ? 1 : 0);
  };
  return p;
}
