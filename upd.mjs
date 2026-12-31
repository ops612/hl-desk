// The real installed app on Windows, driven through WebView2's debugging port with real input events.
import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const exe = process.env.LOCALAPPDATA + '\\HL Desk\\hl-desk.exe', data = process.env.APPDATA + '\\com.hobbyland.hldesk\\';
mkdirSync('out', { recursive: true });
let bad = 0, n = 0;
const ok = (name, got, want = true) => { n++; const a = JSON.stringify(got), b = JSON.stringify(want); if (a !== b) { bad++; console.log(`FAIL ${name}\n   got  ${a}\n   want ${b}`); } else console.log(`ok   ${name}`); };
const ps = (c) => execFileSync('powershell', ['-NoProfile', '-Command', '[Console]::OutputEncoding=[Text.Encoding]::UTF8;' + c], { encoding: 'utf8' }).trimEnd();
const clip = () => ps('Get-Clipboard -Raw').replace(/\r\n/g, '\n');
const rows = (file, sql) => { const d = new DatabaseSync(data + file, { readOnly: true }); try { return d.prepare(sql).all().map((r) => ({ ...r })); } finally { d.close(); } };
const prompts = () => rows('prompts.db', 'SELECT name, body, tags_json, pinned FROM prompts ORDER BY id');
let ws, id = 0; const waiting = new Map();
const send = (method, params = {}) => new Promise((o, b) => { waiting.set(++id, { o, b }); ws.send(JSON.stringify({ id, method, params })); });
const js = async (e) => { const r = await send('Runtime.evaluate', { expression: e, awaitPromise: true, returnByValue: true }); if (r.exceptionDetails) throw new Error(e + ': ' + JSON.stringify(r.exceptionDetails.exception)); return r.result.value; };
async function start() {
  // Test machine only: the port to drive the page. A browser process left from the last run would keep its old settings.
  ps("Stop-Process -Name msedgewebview2 -Force -ErrorAction SilentlyContinue; foreach ($r in 'HKLM','HKCU') { $k = $r + ':\\Software\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments'; New-Item -Force $k | Out-Null; Set-ItemProperty $k -Name 'hl-desk.exe' -Value '--remote-debugging-port=9333' }; Start-Sleep 1");
  spawn(exe, [], { env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9333' }, detached: true, stdio: 'ignore' }).unref();
  let t; for (let i = 0; i < 60 && !t; i++) { await sleep(500); try { t = (await (await fetch('http://127.0.0.1:9333/json/list')).json()).find((p) => /localhost\/?(index\.html)?$/.test(p.url)); } catch {} }
  if (!t) console.log(ps("Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Where-Object { $_.CommandLine -notmatch '--type=' } | ForEach-Object CommandLine"));
  if (!t) throw new Error('no page: ' + await (await fetch('http://127.0.0.1:9333/json/list')).text());
  ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((o) => (ws.onopen = o));
  ws.onmessage = (e) => { const m = JSON.parse(e.data); const w = waiting.get(m.id); if (w) { waiting.delete(m.id); m.error ? w.b(new Error(m.error.message)) : w.o(m.result); } };
  await send('Runtime.enable'); await sleep(1500);
}
const click = async (sel) => { const [x, y] = await js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); e.scrollIntoView({block:'nearest'}); const r = e.getBoundingClientRect(); return [r.x+r.width/2, r.y+r.height/2]; })()`); for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x, y, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1 }); await sleep(300); };
const key = async (k, vk, ctrl) => { const p = { key: k, code: k.length === 1 ? 'Key' + k.toUpperCase() : k, windowsVirtualKeyCode: vk, modifiers: ctrl ? 2 : 0 }; await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', ...p }); if (k === 'Enter') await send('Input.dispatchKeyEvent', { type: 'char', text: '\r', ...p }); await send('Input.dispatchKeyEvent', { type: 'keyUp', ...p }); await sleep(200); };
const type = (t) => send('Input.insertText', { text: t });
const shot = async (name) => writeFileSync(`out/${name}.png`, Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
const visible = () => js(`window.__TAURI_INTERNALS__.invoke('plugin:window|is_visible', { label: 'main' })`);
const show = () => js(`window.__TAURI_INTERNALS__.invoke('shell_show_main')`);

const ver = () => ps("(Get-Item $env:LOCALAPPDATA'\\HL Desk\\hl-desk.exe').VersionInfo.ProductVersion");
try {
  ok('starts at', ver(), '0.1.22'); await start();
  let bar = ''; for (let i = 0; i < 90 && !/Restart/.test(bar); i++) { await sleep(1000); bar = await js(`[...document.querySelectorAll('[data-update-bar]')].filter((b) => !b.hidden).map((b) => b.innerText).join('|')`); }
  console.log('bar:', bar.replace(/\n/g, ' / ')); await shot('u1-bar');
  await js(`document.getElementById('welcome').hidden || document.getElementById('welcome-done').click(); 1`); await sleep(500); await shot('u1-bar');
  await js(`[...document.querySelectorAll('[data-update-bar] button')].find((b) => /Restart/.test(b.textContent)).click(); 1`).catch(() => {});
  for (let i = 0; i < 60 && ver() !== '0.1.23'; i++) await sleep(1500);
  await sleep(8000); ok('updated to', ver(), '0.1.23'); ok('runs again by itself', ps("(Get-Process hl-desk -ErrorAction SilentlyContinue | Measure-Object).Count"), '1');
  const t = (await (await fetch('http://127.0.0.1:9333/json/list')).json()).find((p) => /localhost\/?(index\.html)?$/.test(p.url)); ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((o) => (ws.onopen = o));
  ws.onmessage = (e) => { const m = JSON.parse(e.data); const w = waiting.get(m.id); if (w) { waiting.delete(m.id); m.error ? w.b(new Error(m.error.message)) : w.o(m.result); } };
  ok('says it was updated', await js(`document.getElementById('updated-line').innerText.includes('0.1.23')`)); await js(`[...document.querySelectorAll('#updated-line button')].find((b) => /new/i.test(b.textContent)).click(); 1`); await sleep(600);
  ok("What's new shows Sync", await js(`document.getElementById('welcome-list').innerText.includes('Sync between your computers')`)); await shot('u2-new');
} catch (e) { bad++; console.log('FAILED', e.stack); }
console.log(`RESULT ${n - bad} of ${n}`); process.exit(bad ? 1 : 0);
