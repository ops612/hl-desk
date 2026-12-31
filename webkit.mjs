// The Prompts tab in WebKit (the engine the Mac app uses), with the mock back end.
import { webkit } from 'playwright';
let bad = 0, n = 0;
const ok = (name, got, want = true) => { n++; const a = JSON.stringify(got), b = JSON.stringify(want); if (a !== b) { bad++; console.log(`FAIL ${name}\n   got  ${a}\n   want ${b}`); } else console.log(`ok   ${name}`); };
const b = await webkit.launch(); const p = await b.newPage({ viewport: { width: 420, height: 540 }, deviceScaleFactor: 2 });
const errors = []; p.on('pageerror', (e) => errors.push(String(e)));
await p.goto('http://localhost:1532/.claude/harness/p-index.html'); await p.waitForSelector('.pr-row'); await p.waitForTimeout(500); await p.screenshot({ path: '../out/1-list.png' });
const titles = () => p.$$eval('.pr-row .pr-title', (l) => l.map((e) => e.textContent));
const M = 'Meta';
await p.keyboard.press(M + '+n'); await p.keyboard.type('Hello text'); await p.fill('.pr-name', 'From Mac'); await p.click('.pr-tag-input'); await p.keyboard.type('Email'); await p.keyboard.press('Enter'); await p.keyboard.type('新'); await p.keyboard.press('Enter'); await p.screenshot({ path: '../out/2-editor.png' });
// Safari ends a composition before the Enter's keydown, which then says isComposing false but keyCode 229.
await p.fill('.pr-tag-input', 'half'); await p.dispatchEvent('.pr-tag-input', 'keydown', { key: 'Enter', keyCode: 229, which: 229, bubbles: true, cancelable: true });
ok('the Enter that picks a character adds no tag', await p.$$eval('.pr-tagbox .pr-tag', (l) => l.length), 2); await p.fill('.pr-tag-input', '');
await p.click('.pr-done'); await p.waitForTimeout(400);
ok('saved once, with tags', await p.evaluate(() => window.__rows().filter((r) => r.name === 'From Mac').map((r) => [r.body, r.tags])), [['Hello text', ['email', '新']]]);
await p.click('.pr-row:has-text("From Mac") .pr-title'); await p.waitForTimeout(200); ok('click copies and hides', await p.evaluate(() => [window.__copied, window.__hidden]), ['Hello text', 1]);
await p.click('.pr-chips .pr-chip:has-text("email")'); ok('filter', (await titles()).length, 3); await p.keyboard.press('Escape'); ok('Esc clears', (await titles()).length, 6);
await p.keyboard.press(M + '+p'); await p.waitForTimeout(200); await p.keyboard.press(M + '+e'); ok('edit', await p.isVisible('.pr-editor-view')); await p.keyboard.press('Escape'); await p.waitForTimeout(300);
await p.keyboard.press('Delete'); await p.waitForTimeout(200); ok('delete, undo', (await titles()).length, 5); await p.click('#panel-prompts .undo-bar button'); await p.waitForTimeout(200); ok('back', (await titles()).length, 6);
await p.goto('http://localhost:1532/.claude/harness/p-index.html?seed=many'); await p.waitForSelector('.pr-more'); await p.screenshot({ path: '../out/3-many.png' });
ok('no script errors', errors, []); console.log(`RESULT ${n - bad} of ${n}`); await b.close(); process.exit(bad ? 1 : 0);
