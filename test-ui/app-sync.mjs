// The installed Windows app syncs with a second computer (sync-core/examples/computer.rs) through the
// service running here with a pretend staff sign-in. Real clicks through WebView2's debugging port,
// a real browser for the sign-in. Only on a throwaway machine: it stops HL Desk, uses the real app
// folder and sets a debugging policy. .github/workflows/sync.yml runs it.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

if (!process.env.CI) throw new Error('only on a CI machine');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const root = join(import.meta.dirname, '..');
const exe = process.env.LOCALAPPDATA + '\\HL Desk\\hl-desk.exe', data = process.env.APPDATA + '\\com.hobbyland.hldesk\\';
const out = join(root, 'out');
mkdirSync(out, { recursive: true });
let bad = 0, n = 0;
const ok = (name, got = true, want = true) => { n++; const [a, b] = [JSON.stringify(got), JSON.stringify(want)]; if (a !== b) { bad++; console.log(`FAIL ${name}\n   got  ${a}\n   want ${b}`); } else console.log(`ok   ${name}`); };
const ps = (c) => execFileSync('powershell', ['-NoProfile', '-Command', '[Console]::OutputEncoding=[Text.Encoding]::UTF8;' + c], { encoding: 'utf8' }).trimEnd();
const until = async (what, f, ms = 30000) => { const end = Date.now() + ms; let v; while (Date.now() < end) { try { v = await f(); if (v) return v; } catch (e) { v = e; } await sleep(250); } throw new Error(`no ${what}: ${JSON.stringify(v?.message ?? v)?.slice(0, 600)}`); };
const rows = (file, sql) => { const d = new DatabaseSync(data + file, { readOnly: true }); try { return d.prepare(sql).all().map((r) => Object.values(r)[0]); } finally { d.close(); } };

// ---- the service ----
const service = spawn('node', [join(root, 'sync/test/serve.mjs')], { stdio: ['ignore', 'pipe', 'inherit'] });
const { url, control } = await new Promise((yes) => createInterface(service.stdout).once('line', (l) => yes(JSON.parse(l))));

// ---- the app ----
let ws, id = 0;
const waiting = new Map();
const send = (method, params = {}) => new Promise((o, b) => { waiting.set(++id, { o, b }); ws.send(JSON.stringify({ id, method, params })); });
const js = async (e) => { const r = await send('Runtime.evaluate', { expression: e, awaitPromise: true, returnByValue: true }); if (r.exceptionDetails) throw new Error(`${e.slice(0, 80)}: ${r.exceptionDetails.exception?.description}`); return r.result.value; };
async function start() {
  ps("Stop-Process -Name hl-desk,msedgewebview2 -Force -ErrorAction SilentlyContinue; foreach ($r in 'HKLM','HKCU') { $k = $r + ':\\Software\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments'; New-Item -Force $k | Out-Null; Set-ItemProperty $k -Name 'hl-desk.exe' -Value '--remote-debugging-port=9333' }; Start-Sleep 1");
  spawn(exe, [], { env: { ...process.env, HL_SYNC_URL: url }, detached: true, stdio: 'ignore' }).unref();
  const t = await until('page', async () => (await (await fetch('http://127.0.0.1:9333/json/list')).json()).find((p) => /localhost\/?(index\.html)?$/.test(p.url)));
  ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((o) => (ws.onopen = o));
  ws.onmessage = (e) => { const m = JSON.parse(e.data); const w = waiting.get(m.id); if (w) { waiting.delete(m.id); m.error ? w.b(new Error(m.error.message)) : w.o(m.result); } };
  await send('Runtime.enable');
  await until('window', () => js('!!document.getElementById("settings-sync")'));
  await js(`window.__TAURI_INTERNALS__.invoke('shell_set_pinned', { pinned: true })`);
  await sleep(1000);
  await js(`document.getElementById('welcome').hidden || document.getElementById('welcome-done').click(); 1`);
}
const click = async (what) => {
  const [x, y] = await until(what, () => js(`(() => { const w = ${JSON.stringify(what)}; const seen = (e) => e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }); const e = /^[.#\\[]/.test(w) ? [...document.querySelectorAll(w)].find(seen) : [...document.querySelectorAll('button')].find((b) => seen(b) && b.textContent.trim() === w); if (!e) return null; e.scrollIntoView({ block: 'center' }); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`));
  for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', { type, x, y, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1 });
  await sleep(300);
};
const type = (text) => send('Input.insertText', { text });
const shot = async (name) => writeFileSync(join(out, `${name}.png`), Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
const text = (sel) => js(`document.querySelector(${JSON.stringify(sel)}).innerText`);

// ---- the second computer ----
const second = spawn(join(root, 'sync-core/target/debug/examples/computer.exe'), [url, join(root, 'second'), 'Mac B', control], { stdio: ['pipe', 'pipe', 'inherit'] });
const lines = [];
createInterface(second.stdout).on('line', (l) => lines.shift()?.(JSON.parse(l)));
const b = (line) => new Promise((yes) => { lines.push(yes); second.stdin.write(line + '\n'); });

try {
  await start();
  ps("Set-Clipboard 'copied before sync'");
  await click('#tab-notes'); await click('.notes-add'); await type('From Windows\n一二三'); await sleep(900); await click('.notes-back');
  await click('#tab-prompts'); await click('.pr-new'); await click('.pr-name'); await type('Reply'); await click('.pr-body'); await type('Be kind'); await click('.pr-tag-input'); await type('email'); await click('.pr-done');
  ok('before: no trace of sync in the files', rows('notes.db', "SELECT count(*) FROM sqlite_master WHERE name LIKE 'sync%'"), [0]);

  await click('#settings-open'); await click('Sign in with Hobbyland'); await until('the question', () => js(`document.getElementById('settings-sync').innerText.includes('first computer')`), 90000); await shot('1-first');
  await click('Yes, start here'); await until('on', () => js(`/up to date/i.test(document.getElementById('settings-sync').innerText)`)); await shot('2-on'); ok('signed in with the real browser, and on');

  await b('signin'); await until('request', () => js(`!document.getElementById('sync-card').hidden`));
  await click('#settings-close'); ok('the card names it', (await text('#sync-card')).includes('Mac B wants to sync with you')); await shot('3-asked'); await click('Continue');
  const number = (await until('number', async () => { const s = await b('status'); return s.phase === 'number' && s; })).number;
  await click('.sync-field'); await type(number); await shot('4-number'); await click('Connect'); await until('connected', async () => (await text('#sync-card')).includes('is connected')); await shot('5-connected'); await click('OK');
  await until('confirm', async () => (await b('status')).phase === 'confirm'); await b('connected');
  const d = await until('everything on the second computer', async () => { const d = await b('dump'); return d.note.length && d.prompt.length && d.clip.length && d; });
  ok('notes, prompts and copies are there', [d.note, d.prompt, d.clip.includes('text:copied before sync')], [['From Windows\n一二三'], ['Reply|Be kind|["email"]|0'], true]);

  // From the second computer to here.
  const at = Date.now();
  await b(`sql clip INSERT INTO items (text, created_at) VALUES ('copied on Mac B', ${Math.floor(Date.now() / 1000)})`);
  await click('#tab-clipboard'); await until('the copy', () => js(`[...document.querySelectorAll('.cb-row')].some((r) => r.innerText.includes('copied on Mac B') && r.querySelector('.cb-from')?.textContent === 'Mac B')`));
  console.log(`     it took ${Date.now() - at} ms`);
  ok('the computer’s own clipboard is not touched', ps('Get-Clipboard'), 'copied before sync');
  await js(`[...document.querySelectorAll('.cb-row')].find((r) => r.innerText.includes('copied on Mac B')).click()`); await sleep(800); ok('a click copies it', ps('Get-Clipboard'), 'copied on Mac B');
  await b(`image ${join(root, 'src-tauri/icons/32x32.png')}`); await until('the image', () => js(`[...document.querySelectorAll('.cb-row')].some((r) => r.innerText.includes('Image') && r.querySelector('img')?.naturalWidth > 0)`)); await shot('6-clipboard'); ok('an image, with its thumbnail');

  // An open note follows; typed at the same moment, both stay.
  await click('#tab-notes'); await click('.notes-row'); await b(`sql note UPDATE notes SET body = 'From Windows, edited on Mac B', updated_at = ${Date.now()}`);
  await until('the edit in the open note', () => js(`document.querySelector('.notes-body').value === 'From Windows, edited on Mac B'`)); ok('the open note follows');
  await b(`sql note UPDATE notes SET body = 'theirs', updated_at = ${Date.now() + 1}`); await type(' mine'); await until('both', () => rows('notes.db', 'SELECT body FROM notes').length === 2); await sleep(3000);
  const both = (await until('both there', async () => { const x = (await b('dump')).note; return x.length === 2 && x; }));
  ok('two edits at once: both are on both', [both.includes('theirs'), both.some((x) => x.includes('mine')), rows('notes.db', 'SELECT body FROM notes ORDER BY body')], [true, true, both]);
  await click('.notes-back'); await shot('7-notes');

  // Quit, a change there, open again: the key comes from Credential Manager.
  ps('Stop-Process -Name hl-desk -Force'); ws.close(); await sleep(1500);
  await b(`sql prompt UPDATE prompts SET pinned = 1`); await start(); await click('#tab-prompts');
  await until('the pin', () => rows('prompts.db', 'SELECT pinned FROM prompts')[0] === 1); ok('after a restart it goes on');
  ok('the key file shows nothing', existsSync(data + 'sync.key') && !readFileSync(data + 'sync.key', 'latin1').includes('example.com'));

  // Deleted here, gone there.
  await click('.pr-row'); await click('.pr-del'); await until('gone there', async () => (await b('dump')).prompt.length === 0); ok('a delete goes along');

  // Remove, then sign out.
  await click('#settings-open'); await click('[aria-label="Remove Mac B"]'); await shot('8-remove'); await click('.sync-red'); await until('off', async () => (await b('status')).phase === 'off'); ok('removed: it is out, its notes stay', [(await b('status')).notice.code, (await b('dump')).note.length], ['removed', 2]);
  await click('Sign out'); await until('signed out', () => js(`document.getElementById('settings-sync').innerText.includes('Sign in with Hobbyland')`));
  ok('signed out: no triggers left, the notes stay', [rows('notes.db', "SELECT count(*) FROM sqlite_master WHERE type = 'trigger'"), rows('notes.db', 'SELECT count(*) FROM notes')], [[0], [2]]);
} catch (e) {
  bad++;
  console.log('FAILED', e.stack);
  await shot('failed').catch(() => {});
  console.log('second computer', JSON.stringify(await Promise.race([b('status'), sleep(1000)])));
}
const log = readFileSync(data + 'hl-desk.log', 'utf8');
writeFileSync(join(out, 'app.log'), log);
console.log(log.split('\n').filter((l) => /sync/i.test(l)).slice(-25).join('\n'));
console.log(`RESULT ${n - bad} of ${n}`);
second.kill(); service.kill();
process.exit(bad ? 1 : 0);
