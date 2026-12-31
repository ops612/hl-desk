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
try {
  ps("Set-Clipboard 'copied before'"); await start();
  await js(`document.getElementById('welcome').hidden || document.getElementById('welcome-done').click(); 1`); await sleep(400);
  await click('#tab-prompts'); await shot('1-empty'); ok('empty at first', prompts(), []);
  await click('.pr-new'); await click('.pr-name'); await type('Reply 回覆'); await click('.pr-body'); await type('Write a kind reply.\n請用繁體中文 "引號" & <b>'); await click('.pr-tag-input'); await type('email'); await key('Enter', 13); await type('客人'); await key('Enter', 13); await click('.pr-pin'); await shot('2-editor'); await click('.pr-done'); await sleep(400);
  const want = { name: 'Reply 回覆', body: 'Write a kind reply.\n請用繁體中文 "引號" & <b>', tags_json: '["email","客人"]', pinned: 1 };
  ok('stored in prompts.db, once', prompts(), [want]);
  await key('n', 78, true); await type('Second prompt'); await key('Escape', 27); await sleep(500); ok('the second one is stored', prompts().length, 2); await shot('3-list');
  const hist = () => rows('clipboard.db', "SELECT text FROM items").map((r) => r.text);
  const before = hist(); await click('.pr-row .pr-title'); await sleep(1500);
  ok('the click copied the whole text', clip(), want.body); ok('HL Desk is hidden', await visible(), false); ok('not added to the clipboard history', hist(), before);
  const seq = ps('Set-Clipboard "after"; 1'); await sleep(1500); ok('a normal copy still goes in the history', hist().some((t) => t.trim() === 'after'), seq === '1');
  await show(); await sleep(800); ok('shown again: a fresh list', await js(`document.querySelectorAll('.pr-row').length`), 2);
  // Pinned open, the same prompt clicked twice: two copies, but not the copy-twice translation card.
  const log = () => readFileSync(data + 'hl-desk.log', 'utf8'); const at = log().length;
  await click('#pin'); await js(`(() => { const r = document.querySelector('.pr-row .pr-title'); r.click(); setTimeout(() => r.click(), 250); })()`); await sleep(2500);
  ok('clicked twice: copied, no translation card', [clip(), /prompts: copied/.test(log().slice(at)), /translate: double copy/.test(log().slice(at)), /translate: skipped our own copy/.test(log().slice(at))], [want.body, true, false, true]); await shot('3b-copied');
  await click('#pin');
  await click('.pr-chips .pr-chip:nth-child(2)'); ok('filter', await js(`document.querySelectorAll('.pr-row').length`), 1); await key('Escape', 27); await key('ArrowDown', 40);
  await key('Delete', 46); await sleep(6000); ok('deleted after 5 seconds', prompts(), [want]);
  // Typing, then the app is closed at once: nothing is lost beyond the last half second.
  await key('e', 69, true); await type(' More.'); await sleep(900); ps('Stop-Process -Name hl-desk -Force'); ws.close(); await sleep(2500);
  ok('typing is stored without pressing anything', prompts()[0].body, want.body + ' More.');
  await start(); ok('opens on Prompts again', await js(`!document.getElementById('panel-prompts').hidden`)); ok('still there after a restart', await js(`[...document.querySelectorAll('.pr-row .pr-title')].map((e) => e.textContent)`), ['Reply 回覆']); await shot('4-restart');
  for (const t of ['clipboard', 'screenshot', 'notes']) { await click('#tab-' + t); ok('tab ' + t, await js(`!document.getElementById('panel-${t}').hidden && document.getElementById('panel-${t}').children.length > 0`)); }
  await click('.notes-add'); await type('A note'); await sleep(900); ok('Notes still saves', rows('notes.db', 'SELECT body FROM notes').map((r) => r.body), ['A note']); await shot('5-notes');
} catch (e) { bad++; console.log('FAILED', e.stack); }
writeFileSync('out/app.log', readFileSync(data + 'hl-desk.log')); console.log(readFileSync(data + 'hl-desk.log', 'utf8').split('\n').filter((l) => /prompts|ERROR|error/.test(l)).join('\n'));
console.log(`RESULT ${n - bad} of ${n}`); process.exit(bad ? 1 : 0);
