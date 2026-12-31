// Sync in the window: every step in Settings, the card on the other computer, and an open note or
// prompt that another computer changes.
import { open, sleep } from './page.mjs';

const p = await open(process.argv[2]);
const S = (over) => ({ phase: 'off', email: 'name@hobbyland-group.com', number: '', helper: '', computers: [], kinds: { clip: true, note: true, prompt: true }, asking: null, notice: null, upToDate: false, syncedAt: 0, signInAgain: false, tooLong: 0, noRoom: 0, ...over });
const pro = { id: 'a', name: 'MacBook Pro', this: false, seen: Date.now() - 120000, online: true, signedOut: false };
const air = { id: 'b', name: 'MacBook Air', this: true, seen: Date.now(), online: true, signedOut: false };
const put = async (over) => { await p.js(`window.__emit('sync://status', ${JSON.stringify(S(over))}); 1`); await sleep(80); };
const did = () => p.js(`(() => { const c = window.__calls.filter((c) => c[0] === 'sync_do').map((c) => c[1].ask); window.__calls = []; return c.filter((a) => a.do !== 'look'); })()`);
const text = (sel) => p.js(`document.querySelector(${JSON.stringify(sel)}).innerText.replace(/\\s+/g, ' ').trim()`);

try {
  await p.go('clipboard');
  p.ok('no service: no Sync in Settings, no card', await p.js(`document.getElementById('settings-sync').hidden && document.getElementById('sync-card').hidden`));
  p.ok('the other computer’s name is on its rows only', await p.js(`[...document.querySelectorAll('.cb-row')].map((r) => r.querySelector('.cb-from')?.textContent.slice(0, 11) ?? '')`), ['MacBook Air', 'Office PC w', '']);
  await p.shot('1-clipboard'); p.ok('clipboard layout', await p.layout(), []);

  // The new computer.
  await p.click('#settings-open'); await put({});
  await p.js(`document.getElementById('settings-sync').scrollIntoView(); 1`); await p.shot('2-off'); p.ok('off layout', await p.layout(), []);
  await p.click('Sign in with Hobbyland'); p.ok('sign in', await did(), [{ do: 'sign-in' }]);
  await put({ phase: 'signing-in' }); await p.click('Cancel'); p.ok('cancel the sign-in', await did(), [{ do: 'cancel-sign-in' }]);
  await put({ notice: { code: 'no-connection', name: '' } }); p.ok('no connection says so', (await text('#settings-sync')).includes("Sync can't be reached"));
  await put({ phase: 'first' }); await p.shot('3-first'); await p.click('Yes, start here'); p.ok('first', await did(), [{ do: 'first' }]);
  await put({ phase: 'waiting', computers: [pro] }); await p.shot('4-waiting'); p.ok('waiting names the helper', (await text('.sync-box')).includes('On MacBook Pro, open HL Desk and click Continue.'));
  await p.click('Start again from this one'); p.ok('start again asks first', await did(), []); await p.click('No');
  await p.click('Start again from this one'); await p.shot('5-again'); await p.click('Start again'); p.ok('then starts', await did(), [{ do: 'again' }]);
  await put({ phase: 'waiting', computers: [pro], notice: { code: 'sign-in-fresh', name: '' } }); await p.click('Sign in again'); p.ok('needs a fresh sign-in', await did(), [{ do: 'sign-in' }]);
  await put({ phase: 'waiting', computers: [pro], notice: { code: 'not-let-in', name: '' } }); await p.click('Ask again'); p.ok('ask again', await did(), [{ do: 'ask' }]);
  await put({ phase: 'number', number: '482913', helper: 'MacBook Pro' }); await p.shot('6-number'); p.ok('the number', await text('.sync-number'), '482 913');
  await put({ phase: 'confirm', number: '482913', helper: 'MacBook Pro' }); await p.shot('7-confirm'); await p.click('Yes'); p.ok('yes', await did(), [{ do: 'connected' }]);
  await put({ phase: 'alone', computers: [{ ...pro, signedOut: true }] }); await p.shot('8-alone'); p.ok('alone layout', await p.layout(), []);

  // On.
  await put({ phase: 'on', computers: [air, pro, { ...pro, id: 'c', name: 'Office PC with a very long computer name that does not fit', online: false }], upToDate: true, syncedAt: Date.now() });
  await p.js(`document.getElementById('settings-sync').scrollIntoView(); 1`); await p.shot('9-on'); p.ok('on layout', await p.layout(), []);
  await p.click('[aria-label="Sync Notes"]'); p.ok('a switch', await did(), [{ do: 'set-kind', kind: 'note', on: false }]);
  await p.click('[aria-label="Remove MacBook Pro"]'); p.ok('remove asks first', await did(), []); await p.shot('10-remove'); await p.click('.sync-red'); p.ok('then removes', await did(), [{ do: 'remove', computer: 'a' }]);
  await put({ phase: 'on', computers: [air], signInAgain: true }); p.ok('sign in again', (await text('#settings-sync')).toLowerCase().includes('sign in again'));
  await p.click('#settings-sync .btn-primary'); await put({ phase: 'on', computers: [air] }); await p.click('Sign out'); p.ok('sign out', await did(), [{ do: 'sign-in' }, { do: 'sign-out' }]);
  await p.click('#settings-close');

  // The computer that is asked.
  const ask = (step) => put({ phase: 'on', computers: [pro], asking: { computer: 'n', name: 'MacBook Air', step } });
  await ask('asked'); await p.shot('11-asked'); p.ok('asked layout', await p.layout(), []);
  await p.click('Not me'); await p.click('Continue'); p.ok('not me, continue', await did(), [{ do: 'not-me', computer: 'n' }, { do: 'continue', computer: 'n' }]);
  await ask('busy'); await ask('number'); await p.type('482'); await ask('number'); await p.type('913');
  p.ok('a new status leaves the digits', await p.js(`document.querySelector('.sync-field').value`), '482913'); await p.shot('12-type');
  await p.key('Enter', 13); p.ok('Enter sends the number', await did(), [{ do: 'number', computer: 'n', number: '482913' }]);
  await ask('wrong'); p.ok('wrong: empty, with a word', [await p.js(`document.querySelector('.sync-field').value`), (await text('#sync-card')).includes('That is not the number')], ['', true]);
  await p.type('12 3'); await ask('wrong'); p.ok('typing after wrong stays', await p.js(`document.querySelector('.sync-field').value`), '12 3'); await p.shot('13-wrong');
  await p.click('Connect'); p.ok('too short is not sent', await did(), []);
  await put({ phase: 'on', notice: { code: 'connected', name: 'MacBook Air' } }); await p.shot('14-done'); await p.click('OK'); p.ok('ok', await did(), [{ do: 'seen-notice' }]);
  await put({ phase: 'on' }); p.ok('the card is gone', await p.js(`document.getElementById('sync-card').hidden`));
  await put({ phase: 'on', signInAgain: true }); await p.shot('15-again'); p.ok('the card asks to sign in again', (await text('#sync-card')).includes('Sign in again to go on syncing'));
  await p.click('Later'); await put({ phase: 'on', signInAgain: true, syncedAt: 5 }); p.ok('later is later', await p.js(`document.getElementById('sync-card').hidden`));
  await put({ phase: 'off', notice: { code: 'removed', name: '' } }); p.ok('removed is said outside Settings', (await text('#sync-card')).includes('no longer syncs')); await put({ phase: 'on' });

  // An open note.
  const note = (id, body) => p.js(`(() => { const n = window.__db.notes.find((n) => n.id === ${id}); n.body = ${JSON.stringify(body)}; n.updatedAt = Date.now() + 5; window.__emit('notes://changed', { rows: [${id}], moved: [] }); return 1; })()`);
  const shown = () => p.js(`document.querySelector('.notes-body').value`);
  await p.click('#tab-notes'); await p.click('.notes-row'); await note(1, 'Shopping\nmilk, eggs'); await sleep(150); p.ok('the open note follows, the cursor stays', await shown(), 'Shopping\nmilk, eggs');
  await p.type('!'); await sleep(600); p.ok('and saves in its place', await p.js(`window.__db.notes.map((n) => [n.id, n.body])`), [[1, 'Shopping\nmilk!, eggs'], [2, 'Ideas']]);
  await p.type('?'); await note(1, 'theirs'); await sleep(700);
  p.ok('typed at the same moment: both are kept', await p.js(`window.__db.notes.map((n) => n.body)`), ['theirs', 'Ideas', 'Shopping\nmilk!?, eggs']); p.ok('and mine is still open', await shown(), 'Shopping\nmilk!?, eggs');
  await p.type('+'); await sleep(600); p.ok('typing goes on in the copy', await p.js(`window.__db.notes.at(-1).body`), 'Shopping\nmilk!?+, eggs');
  await p.js(`(() => { const n = window.__db.notes.at(-1); const id = n.id; window.__db.notes.push({ id: 500, body: 'moved copy', updatedAt: 7 }); window.__emit('notes://changed', { rows: [id, 500], moved: [[id, 500]] }); })()`); await sleep(150); p.ok('it follows its text into a copy', await shown(), 'moved copy');
  await p.js(`window.__db.notes = window.__db.notes.filter((n) => n.id !== 500); window.__emit('notes://changed', { rows: [500], moved: [] }); 1`); await sleep(200); p.ok('deleted elsewhere: back to the list', await p.js(`document.querySelector('.notes-editor-view').hidden`));

  // Deleted here while it is edited there: the edit wins.
  await p.js(`window.__db.notes = [{ id: 1, body: 'one', updatedAt: 5 }]; window.__emit('notes://changed', { rows: [], moved: [] }); 1`); await sleep(150);
  await p.click('.notes-row'); await p.click('.notes-trash'); await note(1, 'edited there'); await sleep(300); p.ok('an edit there ends the delete here', [await p.js(`document.querySelector('#panel-notes .undo-bar').hidden`), (await text('#notes-rows')).includes('edited there')], [true, true]);
  await sleep(5300); p.ok('and it stays', await p.js(`window.__db.notes.length`), 1);
  // Typing while a copy is made: two notes, not three.
  await p.click('.notes-row'); await p.type('x'); await p.js(`(() => { const n = window.__db.notes; n.push({ id: 700, body: 'my copy', updatedAt: 9 }); Object.assign(n[0], { body: 'theirs', updatedAt: 99 }); window.__emit('notes://changed', { rows: [1, 700], moved: [[1, 700]] }); })()`); await sleep(700);
  p.ok('typing goes on in the copy that was made', await p.js(`window.__db.notes.map((n) => [n.id, n.body.includes('x')])`), [[1, false], [700, true]]);
  await p.click('.notes-back');

  // An open prompt.
  const prompt = (body) => p.js(`(() => { Object.assign(window.__db.prompts[0], { body: ${JSON.stringify(body)}, tags: ['email', 'new'], pinned: true, updatedAt: Date.now() + 5 }); window.__emit('prompts://changed', { rows: [1], moved: [] }); return 1; })()`);
  await p.click('#tab-prompts'); await p.click('.pr-row .pr-icon'); await prompt('theirs'); await sleep(150);
  p.ok('the open prompt follows, with tags and pin', await p.js(`[document.querySelector('.pr-body').value, document.querySelectorAll('.pr-tagbox .pr-tag').length, document.querySelector('.pr-pin').getAttribute('aria-pressed')]`), ['theirs', 2, 'true']);
  await p.click('.pr-back'); await p.click('.pr-row .pr-del'); await prompt('theirs'); await sleep(200); p.ok('a prompt too', await p.js(`document.querySelectorAll('.pr-row').length`), 1); await p.click('.pr-row .pr-icon');
  await p.type('!'); await prompt('again theirs'); await sleep(700); p.ok('both prompts are kept', await p.js(`window.__db.prompts.map((x) => x.body)`), ['again theirs', 'theirs!']);
} catch (e) {
  p.bad++;
  console.log('FAILED', e.stack);
}
await p.end();
