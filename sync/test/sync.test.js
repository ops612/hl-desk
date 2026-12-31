import assert from 'node:assert/strict';
import { after, before, beforeEach, test } from 'node:test';
import { createHash } from 'node:crypto';
import { id, rnd, world } from './world.js';

let w;
before(async () => { w = await world(); }, { timeout: 90_000 });
after(() => w?.stop());
beforeEach(() => w.fresh());
const eq = assert.deepEqual;
const sha = (t) => createHash('sha256').update(t).digest('base64url');

// ---- sign-in ----

test('sign-in: PKCE, state and nonce are asked for, and the last page goes only to 127.0.0.1', async () => {
  const { login, url } = await (await w.post('/v1/login', { challenge: sha('v'), port: 40123 })).json();
  const b = await w.browser(url);
  eq(b.asked.searchParams.get('code_challenge_method'), 'S256');
  assert.ok(b.asked.searchParams.get('nonce'));
  eq([b.go.origin, b.go.pathname, b.go.searchParams.get('login')], ['http://127.0.0.1:40123', '/signed-in', login]);
  assert.match(b.headers.get('content-security-policy'), /default-src 'none'/);
  eq(b.headers.get('referrer-policy'), 'no-referrer');
});

test('sign-in: another browser cannot finish it, and an address works once', async () => {
  const start = async () => (await (await w.post('/v1/login', { challenge: sha('v'), port: 40123 })).json()).url;
  eq((await w.browser(await start(), { cookie: `__Host-hl-desk-login=${rnd(24)}` })).status, 403);
  eq((await w.browser(await start(), { cookie: '' })).status, 403);
  const url = await start();
  eq((await w.browser(url)).status, 200);
  eq((await w.browser(url)).status, 410);
});

test('sign-in: the code needs the verifier of the app that started, and works once', async () => {
  const start = async (verifier) => {
    const { login, url } = await (await w.post('/v1/login', { challenge: sha(verifier), port: 40123 })).json();
    return { login, code: (await w.browser(url)).go.searchParams.get('code') };
  };
  const finish = async (s, verifier) => (await w.post('/v1/login/finish', { ...s, verifier, device: id(), name: 'Mac' })).status;
  const mine = rnd(32);
  eq(await finish(await start(mine), rnd(32)), 403);
  const s = await start(mine);
  eq(await finish(s, mine), 200);
  eq(await finish(s, mine), 410);
});

for (const [what, twist] of Object.entries({
  'another app': { aud: 'recruitment' }, 'another issuer': { iss: 'https://evil.example' }, 'an old token': { exp: 1000 },
  'another nonce': { nonce: 'x' }, 'no subject': { sub: undefined }, 'a strange subject': { sub: '../x' },
})) {
  test(`sign-in: an identity token for ${what} is refused`, async () => {
    w.twist = twist;
    const { url } = await (await w.post('/v1/login', { challenge: sha('v'), port: 40123 })).json();
    const b = await w.browser(url);
    eq([b.status, b.go], [403, undefined]);
  });
}

test('sign-in: bad requests', async () => {
  for (const b of [{}, { challenge: sha('v'), port: 80 }, { challenge: 'short', port: 40123 }, { challenge: sha('v'), port: '40123' }]) {
    eq((await w.post('/v1/login', b)).status, 400);
  }
  eq((await fetch(`${w.url}/v1/state`)).status, 401);
  eq((await fetch(`${w.url}/v1/state`, { headers: { authorization: `Bearer staff-1.${id()}.${rnd(32)}` } })).status, 401);
  eq((await fetch(`${w.url}/nothing`)).status, 404);
});

// ---- who is in ----

test('first computer: only when there is none', async () => {
  const a = await w.first('Mac A');
  eq(a.answer.status, 200);
  const s = await a.call('GET', 'state');
  eq([s.member, s.account, s.key, s.rosterVersion, s.computers.map((c) => c.name)], [true, a.account, a.key, 1, ['Mac A']]);
  const b = await w.first('Mac B');
  eq([b.answer.status, b.answer.error], [409, 'not-first']);
});

test('a computer that is not in sees no roster and gets no items', async () => {
  const a = await w.first('Mac A');
  await w.push(a, w.item());
  const b = await w.computer('Mac B');
  b.account = a.account;
  const s = await b.call('GET', 'state');
  eq([s.member, s.roster, s.seals], [false, null, []]);
  for (const [m, p, body] of [['GET', 'changes?since=0&kind=note'], ['POST', 'items', { key: a.key, items: [w.item()] }], ['PUT', `pictures/${id()}`, new Uint8Array(9)], ['POST', 'remove', {}], ['POST', 'pair/allow', {}]]) {
    eq((await b.call(m, p, body)).error, 'not-in', p);
  }
});

test('two people never meet', async () => {
  const a = await w.first('Mac A');
  await w.push(a, w.item());
  w.fresh();
  const b = await w.first('Mac B');
  eq((await b.call('GET', 'changes?since=0&kind=note')).items, []);
  // A token of one person with the name of the other in it.
  b.token = [a.token.split('.')[0], ...b.token.split('.').slice(1)].join('.');
  eq((await b.call('GET', 'state')).status, 401);
});

test('Allow: the steps in order, and only the helper that answered may allow', async () => {
  const a = await w.first('Mac A');
  const b = await w.computer('Mac B');
  eq((await w.allow(a, b)).status, 200);
  const c = await w.computer('Mac C');
  const commit = rnd(32);
  await c.call('POST', 'pair/ask', { commit });
  const allow = (o) => o.call('POST', 'pair/allow', { computer: c.device, seal: rnd(90), roster: rnd(80), rosterVersion: 3 });
  eq((await allow(a)).error, 'pair-over');
  eq((await c.call('POST', 'pair/reveal', { pub: rnd(32), nonce: rnd(32) })).error, 'pair-over');
  eq((await a.call('POST', 'pair/answer', { computer: c.device, commit: rnd(32), pub: rnd(32), nonce: rnd(32) })).error, 'pair-over');
  const answer = { computer: c.device, commit, pub: rnd(32), nonce: rnd(32) };
  eq((await a.call('POST', 'pair/answer', answer)).status, 200);
  eq((await b.call('POST', 'pair/answer', answer)).error, 'pair-over');
  eq((await b.call('GET', 'state')).asking, []);
  const mine = (await c.call('GET', 'state')).pair;
  eq([mine.step, mine.answer.name, mine.answer.nonce], ['answered', 'Mac A', answer.nonce]);
  await c.call('POST', 'pair/reveal', { pub: rnd(32), nonce: rnd(32) });
  eq((await allow(b)).error, 'pair-over');
  eq((await allow(a)).status, 200);
  const s = await c.call('GET', 'state');
  eq([s.member, s.pair.step, typeof s.pair.seal], [true, 'allowed', 'string']);
  await c.call('POST', 'pair/stop', { computer: c.device });
  eq((await c.call('GET', 'state')).pair, null);
});

test('Allow: an outsider cannot stop another computer’s request', async () => {
  const a = await w.first('Mac A');
  const [b, c] = [await w.computer('Mac B'), await w.computer('Mac C')];
  await b.call('POST', 'pair/ask', { commit: rnd(32) });
  await c.call('POST', 'pair/stop', { computer: b.device });
  eq((await a.call('GET', 'state')).asking.length, 1);
  await a.call('POST', 'pair/stop', { computer: b.device });
  eq((await b.call('GET', 'state')).pair, null);
});

test('Remove: new key, the removed computer is out, a race is refused', async () => {
  const a = await w.first('Mac A');
  const [b, c] = [await w.computer('Mac B'), await w.computer('Mac C')];
  await w.allow(a, b);
  await w.allow(a, c);
  const s = await a.call('GET', 'state');
  const go = (over) => ({ computer: b.device, key: rnd(8), head: s.head, roster: rnd(80), rosterVersion: s.rosterVersion + 1, seals: { [c.device]: rnd(90) }, ...over });
  await w.push(c, w.item());
  eq((await a.call('POST', 'remove', go())).error, 'roster-moved');
  const key = rnd(8);
  eq((await a.call('POST', 'remove', go({ key, head: s.head + 1 }))).status, 200);
  eq((await a.call('POST', 'remove', go({ head: s.head + 1 }))).error, 'roster-moved');
  eq((await b.call('GET', 'state')).error, 'signed-out');
  eq((await w.push(c, w.item())).error, 'old-key');
  const seen = await c.call('GET', 'state');
  eq([seen.key, seen.seals.map((x) => [x.key, x.sender]), seen.computers.map((x) => x.name)], [key, [[key, a.device]], ['Mac A', 'Mac C']]);
});

test('Start again: empties the service and puts everyone else out', async () => {
  const a = await w.first('Mac A');
  await w.push(a, w.item());
  const b = await w.first('Mac B', 'again');
  eq(b.answer.status, 200);
  eq((await a.call('GET', 'state')).status, 401);
  eq((await b.call('GET', 'changes?since=0&kind=note')).items, []);
  eq((await b.call('GET', 'state')).head, 0);
});

test('a computer that knows another account is told so, not shown an empty list', async () => {
  const a = await w.first('Mac A');
  a.account = id();
  eq((await a.call('GET', 'changes?since=0&kind=note')).error, 'other-account');
  eq((await w.push(a, w.item())).error, 'other-account');
});

test('signing out ends the token but the computer stays listed; signing in again keeps its place', async () => {
  const a = await w.first('Mac A');
  const b = await w.computer('Mac B');
  await w.allow(a, b);
  eq((await b.call('POST', 'leave')).status, 200);
  eq((await b.call('GET', 'state')).status, 401);
  eq((await a.call('GET', 'state')).computers.map((c) => [c.name, c.signedOut]), [['Mac A', false], ['Mac B', true]]);
  const again = await w.computer('Mac A new name', a.device, a.token);
  const s = await again.call('GET', 'state');
  eq([s.member, s.computers[0].name], [true, 'Mac A new name']);
  eq((await a.call('GET', 'state')).status, 401);
});

test('an id alone does not take a computer’s place, and a signed-out place is free for nobody', async () => {
  const a = await w.first('Mac A');
  const b = await w.computer('Mac B');
  await w.allow(a, b);
  const lost = b.token;
  await b.call('POST', 'leave');
  for (const [device, previous] of [[a.device], [a.device, a.token.replace(/.$/, (c) => (c === 'A' ? 'B' : 'A'))], [a.device, b.token], [b.device], [b.device, lost]]) {
    const x = await w.computer('Stranger', device, previous);
    eq([x.token, x.error], [undefined, 'other-computer']);
  }
  eq((await a.call('GET', 'state')).member, true);
  // Another person's token is no proof either.
  const mine = w.person;
  w.fresh();
  const c = await w.first('Mac C');
  w.person = mine;
  eq((await w.computer('Stranger', a.device, c.token)).error, 'other-computer');
});

test('a made-up token leaves nothing behind', async () => {
  const r = await fetch(`${w.url}/v1/state`, { headers: { authorization: `Bearer nobody-${rnd(6)}.${id()}.${rnd(32)}` } });
  eq([r.status, (await r.json()).error], [401, 'signed-out']);
});

test('at most 10 computers', async () => {
  await w.first('1');
  for (let i = 2; i <= 10; i++) assert.ok((await w.computer(String(i))).token);
  eq((await w.computer('11')).error, 'too-many-computers');
});

// ---- items ----

test('items: numbered in order, read per kind, page by page', async () => {
  const a = await w.first('Mac A');
  const list = [w.item(), w.item({ kind: 'prompt' }), w.item({ body: 'x'.repeat(1_400_000) })];
  eq((await w.push(a, ...list)).answers.map((x) => x.seq), [1, 2, 3]);
  await w.push(a, w.item({ body: 'y'.repeat(1_400_000) }));
  const one = await a.call('GET', 'changes?since=0&kind=note');
  eq([one.items.map((i) => i.seq), one.more, one.next], [[1, 3], true, 3]);
  const two = await a.call('GET', `changes?since=${one.next}&kind=note`);
  eq([two.items.map((i) => i.seq), two.more, two.next], [[4], false, 4]);
  eq((await a.call('GET', 'changes?since=0&kind=prompt')).items[0].body, list[1].body);
});

test('items: a change must be one version higher; the refusal carries the stored one', async () => {
  const a = await w.first('Mac A');
  const i = w.item();
  await w.push(a, i);
  const two = { ...i, ver: 2, change: id(), body: rnd(40) };
  eq((await w.push(a, two)).answers, [{ seq: 2 }]);
  const late = { ...i, ver: 2, change: id(), body: rnd(40) };
  const other = w.item();
  const r = (await w.push(a, late, other)).answers;
  eq([r[0].conflict.ver, r[0].conflict.body, r[1]], [2, two.body, { seq: 3 }]);
  eq((await w.push(a, w.item({ ver: 5 }))).answers, [{ conflict: null }]);
  eq((await a.call('GET', 'changes?since=0&kind=note')).items.map((x) => x.body), [two.body, other.body]);
});

test('items: sent again after a cut, the same answer and no second change', async () => {
  const a = await w.first('Mac A');
  const i = w.item();
  eq((await w.push(a, i)).answers, (await w.push(a, i)).answers);
  eq((await a.call('GET', 'state')).head, 1);
});

test('items: a delete stays as an empty item, an edit may bring it back', async () => {
  const a = await w.first('Mac A');
  const i = w.item();
  await w.push(a, i, );
  await w.push(a, { ...i, ver: 2, change: id(), deleted: true, body: rnd(20) });
  eq((await a.call('GET', 'changes?since=1&kind=note')).items.map((x) => [x.deleted, x.ver]), [[true, 2]]);
  await w.push(a, { ...i, ver: 3, change: id() });
  eq((await a.call('GET', 'changes?since=2&kind=note')).items.map((x) => x.deleted), [false]);
});

test('items: bad ones refuse the whole request and store nothing', async () => {
  const a = await w.first('Mac A');
  for (const over of [{ kind: 'file' }, { ver: 0 }, { ver: 1.5 }, { id: 'x' }, { body: 'not base64!!!!!!!!!!' }, { body: 'x'.repeat(1_500_001) }, { change: 7 }]) {
    eq((await w.push(a, w.item(), w.item(over))).status, 400, JSON.stringify(over).slice(0, 60));
  }
  const i = w.item();
  await w.push(a, i);
  eq((await w.push(a, { ...i, kind: 'prompt', ver: 2, change: id() })).status, 400);
  eq((await a.call('GET', 'state')).head, 1);
});

test('items: a delete cannot fill the store', async () => {
  const a = await w.first('Mac A');
  eq((await w.push(a, w.item({ deleted: true, body: rnd(20) }))).answers, [{ conflict: null }]);
  const i = w.item();
  await w.push(a, i);
  eq((await w.push(a, { ...i, ver: 2, change: id(), deleted: true, body: 'x'.repeat(101) })).status, 400);
  eq((await a.call('GET', 'state')).head, 1);
});

test('pictures: stored apart, named by the item, gone with it', async () => {
  const a = await w.first('Mac A');
  const pic = id();
  const bytes = crypto.getRandomValues(new Uint8Array(50_000));
  eq((await w.push(a, w.item({ kind: 'clip', picture: pic }))).answers, [{ missing: 'picture' }]);
  eq((await a.call('PUT', `pictures/${pic}`, bytes)).status, 200);
  const i = w.item({ kind: 'clip', picture: pic });
  eq((await w.push(a, i)).answers, [{ seq: 1 }]);
  eq((await a.call('GET', `pictures/${pic}`)).bytes, bytes);
  await w.push(a, { ...i, ver: 2, change: id(), deleted: true });
  eq((await a.call('GET', `pictures/${pic}`)).error, 'no-picture');
  // Too large: refused before it is all sent, so the answer is 413 or a closed line. Never stored.
  const big = id();
  const answer = await a.call('PUT', `pictures/${big}`, new Uint8Array(12 * 1024 * 1024 + 1)).catch((e) => ({ status: 413, cut: e.message }));
  eq(answer.status, 413);
  eq((await a.call('GET', `pictures/${big}`)).error, 'no-picture');
  eq((await a.call('GET', 'pictures/..%2Fx')).status, 400);
});

// ---- the connection ----

test('the connection tells the others, not the sender, and closes on Remove', async () => {
  const a = await w.first('Mac A');
  const b = await w.computer('Mac B');
  await w.allow(a, b);
  const open = (c) => new Promise((ok, no) => {
    const ws = new WebSocket(`${w.url.replace('http', 'ws')}/v1/socket`, { headers: { authorization: `Bearer ${c.token}`, 'x-account': c.account } });
    ws.got = [];
    ws.onmessage = (e) => ws.got.push(e.data);
    ws.closed = new Promise((done) => { ws.onclose = (e) => done(e.code); });
    ws.onopen = () => ok(ws);
    ws.onerror = no;
  });
  const [sa, sb] = [await open(a), await open(b)];
  const until = async (f) => { for (let i = 0; i < 100 && !f(); i++) await new Promise((ok) => setTimeout(ok, 30)); return f(); };
  assert.ok(await until(() => sa.got.length && sb.got.length));
  sa.got.length = sb.got.length = 0;
  await w.push(a, w.item());
  assert.ok(await until(() => sb.got.length));
  eq([sa.got.length, JSON.parse(sb.got[0]).head], [0, 1]);
  sb.send('ping');
  assert.ok(await until(() => sb.got.includes('pong')));
  eq((await a.call('GET', 'state')).computers.map((c) => c.online), [true, true]);
  await a.call('POST', 'remove', { computer: b.device, key: rnd(8), head: 1, roster: rnd(80), rosterVersion: 3, seals: {} });
  eq(await sb.closed, 4001);
  sa.close();
});
