// One person's sync (a Durable Object per staff ID, SQLite). It stores locked changes, tells the
// person's other computers that there is something new, and carries the messages of Allow. What it
// stores it cannot open; what it decides (order, versions, who may connect) the computers check
// again as far as they can. Protocol: ../docs/sync-plan.md.

import { DurableObject } from 'cloudflare:workers';
import { b64, body, json, refusal, Refused, same, sha256 } from './util.js';

const DAY = 86_400_000;
/** A sign-in works this long; then the app asks for a new one. */
const SIGN_IN_MS = 30 * DAY;
/** "Start again" needs a sign-in this recent. */
const FRESH_MS = 10 * 60_000;
const PAIR_MS = 10 * 60_000;
/** Clipboard items never stay longer than the longest Keep (30 days) and a day. */
const CLIP_MAX_MS = 31 * DAY;
const MAX_COMPUTERS = 10;
const MAX_ITEMS = 20_000;
const MAX_ITEM_BYTES = 200_000_000;
/** Longest locked body (base64url): a SQLite row here holds 2 MB. */
const MAX_BODY = 1_500_000;
/** A delete is an empty body, locked. */
const MAX_DELETE = 100;
const MAX_REQUEST = 4_000_000;
const PAGE_BYTES = 2_000_000;
export const MAX_PICTURE = 12 * 1024 * 1024;
const MAX_PICTURES = 500 * 1024 * 1024;
const KINDS = ['clip', 'note', 'prompt'];

const SCHEMA = [
  'CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT)',
  `CREATE TABLE IF NOT EXISTS computers (id TEXT PRIMARY KEY, name TEXT NOT NULL, token TEXT,
     member INTEGER NOT NULL DEFAULT 0, signed_in INTEGER NOT NULL, seen INTEGER NOT NULL)`,
  `CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY, seq INTEGER NOT NULL, kind TEXT NOT NULL,
     ver INTEGER NOT NULL, key TEXT NOT NULL, change TEXT NOT NULL, deleted INTEGER NOT NULL,
     expires INTEGER, picture TEXT, body TEXT NOT NULL, size INTEGER NOT NULL)`,
  'CREATE UNIQUE INDEX IF NOT EXISTS items_seq ON items (seq)',
  // The totals are read from this, not from the rows with their bodies.
  'CREATE INDEX IF NOT EXISTS items_size ON items (size)',
  'CREATE INDEX IF NOT EXISTS items_expires ON items (expires) WHERE expires IS NOT NULL',
  // ready: 0 while it is on its way to R2; it counts for the limit from the start.
  'CREATE TABLE IF NOT EXISTS pictures (id TEXT PRIMARY KEY, size INTEGER NOT NULL, at INTEGER NOT NULL, ready INTEGER NOT NULL)',
  `CREATE TABLE IF NOT EXISTS seals (computer TEXT NOT NULL, key TEXT NOT NULL, sender TEXT NOT NULL,
     body TEXT NOT NULL, PRIMARY KEY (computer, key))`,
  // Allow, one row per computer that asks.
  `CREATE TABLE IF NOT EXISTS pairs (computer TEXT PRIMARY KEY, step TEXT NOT NULL, at INTEGER NOT NULL,
     asked TEXT NOT NULL, helper TEXT, answer TEXT, reveal TEXT, seal TEXT)`,
];

export class Account extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    // Tables come with the first sign-in: a made-up token must not leave anything behind.
    this.known = this.row("SELECT 1 FROM sqlite_master WHERE name = 'computers'") !== undefined;
    if (this.known) this.#tables();
  }

  #tables() {
    for (const s of SCHEMA) this.sql.exec(s);
    this.known = true;
  }

  // ---- small storage helpers ----

  rows(q, ...a) {
    return this.sql.exec(q, ...a).toArray();
  }

  row(q, ...a) {
    return this.rows(q, ...a)[0];
  }

  get(k) {
    return this.row('SELECT v FROM meta WHERE k = ?', k)?.v ?? null;
  }

  set(k, v) {
    this.sql.exec('INSERT INTO meta (k, v) VALUES (?, ?) ON CONFLICT (k) DO UPDATE SET v = excluded.v', k, String(v));
  }

  head() {
    return Number(this.get('head') ?? 0);
  }

  nextSeq() {
    const seq = this.head() + 1;
    this.set('head', seq);
    return seq;
  }

  // ---- sign-in (called by index.js after the staff sign-in) ----

  /** Gives a computer its token. One that is known keeps its place, but only if it shows its last
   *  token (an expired one is fine): ids are no secret, and being signed in is not being let in. */
  async enter({ sub, email, device, name, token, previous }) {
    const now = Date.now();
    if (!this.known) this.#tables();
    this.set('sub', sub);
    this.set('email', email);
    const known = this.row('SELECT token FROM computers WHERE id = ?', device);
    if (known && (!known.token || !previous || !same(known.token, await sha256(previous)))) {
      return { refused: 'other-computer', status: 403 };
    }
    if (!known) {
      // A computer that signed in but never got in gives its place up.
      this.sql.exec('DELETE FROM computers WHERE member = 0 AND seen < ?', now - DAY);
      if (this.row('SELECT COUNT(*) AS n FROM computers').n >= MAX_COMPUTERS) return { refused: 'too-many-computers' };
    }
    this.sql.exec(
      `INSERT INTO computers (id, name, token, signed_in, seen) VALUES (?, ?, ?, ?, ?)
       ON CONFLICT (id) DO UPDATE SET name = excluded.name, token = excluded.token,
         signed_in = excluded.signed_in, seen = excluded.seen`,
      device, name, await sha256(token), now, now,
    );
    return { ok: true };
  }

  async #computer(request) {
    if (!this.known) throw new Refused(401, 'signed-out');
    const [, device, secret] = (request.headers.get('authorization') || '').replace(/^Bearer /, '').split('.');
    const c = this.row('SELECT * FROM computers WHERE id = ?', device || '');
    if (!c || !c.token || !secret || !same(c.token, await sha256(secret))) throw new Refused(401, 'signed-out');
    if (c.signed_in < Date.now() - SIGN_IN_MS) throw new Refused(401, 'sign-in-again');
    this.sql.exec('UPDATE computers SET seen = ? WHERE id = ?', Date.now(), c.id);
    return c;
  }

  // ---- requests ----

  async fetch(request) {
    try {
      const url = new URL(request.url);
      const me = await this.#computer(request);
      const route = `${request.method} ${url.pathname.replace(/^\/v1\/pictures\/[^/]+$/, '/v1/pictures/:id')}`;
      if (route === 'GET /v1/state') return json(this.state(me));
      if (route === 'GET /v1/socket') return this.socket(request, me);
      if (route === 'POST /v1/leave') return json(await this.leave(me));
      if (route === 'POST /v1/first') return json(await this.first(me, await body(request, MAX_REQUEST), false));
      if (route === 'POST /v1/again') return json(await this.first(me, await body(request, MAX_REQUEST), true));
      if (route === 'POST /v1/pair/ask') return json(this.pairAsk(me, await body(request, 10_000)));
      if (route === 'POST /v1/pair/reveal') return json(this.pairReveal(me, await body(request, 10_000)));
      if (route === 'POST /v1/pair/stop') return json(this.pairStop(me, await body(request, 10_000)));

      // From here on: only computers that are in, and only for the account they know.
      if (!me.member) throw new Refused(403, 'not-in');
      if (request.headers.get('x-account') !== this.get('account')) throw new Refused(409, 'other-account');
      if (route === 'POST /v1/pair/answer') return json(this.pairAnswer(me, await body(request, 10_000)));
      if (route === 'POST /v1/pair/allow') return json(this.pairAllow(me, await body(request, MAX_REQUEST)));
      if (route === 'POST /v1/remove') return json(this.remove(me, await body(request, MAX_REQUEST)));
      if (route === 'GET /v1/changes') return json(this.changes(url.searchParams));
      if (route === 'POST /v1/items') return json(await this.push(me, await body(request, MAX_REQUEST)));
      if (url.pathname.startsWith('/v1/pictures/')) return await this.picture(request, url.pathname.split('/')[3]);
      throw new Refused(404, 'not-found');
    } catch (e) {
      if (e instanceof Refused) return refusal(e);
      console.error('account:', e?.stack || String(e));
      return json({ error: 'failed', message: 'failed' }, 500);
    }
  }

  // ---- state ----

  /** Everything a computer needs besides the items. */
  state(me) {
    this.#dropOldPairs();
    const online = new Set(this.ctx.getWebSockets().flatMap((ws) => this.ctx.getTags(ws)));
    const mine = this.row('SELECT * FROM pairs WHERE computer = ?', me.id);
    const computers = this.rows('SELECT id, name, token, member, seen FROM computers ORDER BY name, id');
    return {
      email: this.get('email'),
      you: me.id,
      member: !!me.member,
      signedInUntil: me.signed_in + SIGN_IN_MS,
      account: this.get('account'),
      key: this.get('key'),
      head: this.head(),
      roster: me.member ? this.get('roster') : null,
      rosterVersion: Number(this.get('rosterVersion') ?? 0),
      computers: computers.filter((c) => c.member).map((c) => ({ id: c.id, name: c.name, seen: c.seen, online: online.has(c.id), signedOut: !c.token })),
      seals: me.member ? this.rows('SELECT key, sender, body FROM seals WHERE computer = ?', me.id) : [],
      pair: mine ? this.#pairView(mine) : null,
      asking: me.member
        ? this.rows('SELECT * FROM pairs WHERE helper IS NULL OR helper = ? ORDER BY at', me.id).map((p) => this.#pairView(p))
        : [],
    };
  }

  #pairView(p) {
    const read = (t) => (t ? JSON.parse(t) : null);
    return { computer: p.computer, step: p.step, helper: p.helper, asked: read(p.asked), answer: read(p.answer), reveal: read(p.reveal), seal: read(p.seal) };
  }

  // ---- first computer, start again, leave ----

  async first(me, b, again) {
    const account = b64(b.account, 22);
    const key = b64(b.key, 11);
    const roster = b64(b.roster, 40, 200_000);
    if (again) {
      if (me.signed_in < Date.now() - FRESH_MS) throw new Refused(403, 'sign-in-fresh');
    } else if (this.row('SELECT 1 FROM computers WHERE member = 1')) {
      throw new Refused(409, 'not-first');
    }
    const pictures = this.rows('SELECT id FROM pictures').map((p) => p.id);
    const old = this.get('account');
    this.ctx.storage.transactionSync(() => {
      for (const t of ['items', 'pictures', 'seals', 'pairs']) this.sql.exec(`DELETE FROM ${t}`);
      this.sql.exec('DELETE FROM computers WHERE id <> ?', me.id);
      this.sql.exec('UPDATE computers SET member = 1 WHERE id = ?', me.id);
      this.set('account', account);
      this.set('key', key);
      this.set('roster', roster);
      this.set('rosterVersion', 1);
      this.set('head', 0);
    });
    this.#close(me.id);
    if (pictures.length) await this.#dropPictures(old, pictures);
    await this.#schedule();
    return { ok: true };
  }

  /** Signing out: the computer has wiped its keys. It stays in the roster until someone removes it. */
  async leave(me) {
    this.sql.exec('UPDATE computers SET token = NULL WHERE id = ?', me.id);
    if (!me.member) this.sql.exec('DELETE FROM computers WHERE id = ?', me.id);
    this.sql.exec('DELETE FROM pairs WHERE computer = ? OR helper = ?', me.id, me.id);
    for (const ws of this.ctx.getWebSockets(me.id)) ws.close(4001, 'signed out');
    this.#tell();
    return { ok: true };
  }

  // ---- Allow ----

  #dropOldPairs() {
    this.sql.exec('DELETE FROM pairs WHERE at < ?', Date.now() - PAIR_MS);
  }

  #pair(computer, step) {
    this.#dropOldPairs();
    const p = this.row('SELECT * FROM pairs WHERE computer = ?', computer);
    if (!p || p.step !== step) throw new Refused(409, 'pair-over');
    return p;
  }

  pairAsk(me, b) {
    if (me.member) throw new Refused(409, 'already-in');
    this.sql.exec(
      `INSERT OR REPLACE INTO pairs (computer, step, at, asked) VALUES (?, 'asked', ?, ?)`,
      me.id, Date.now(), JSON.stringify({ commit: b64(b.commit, 43), name: me.name }),
    );
    this.#tell();
    return { ok: true };
  }

  /** The person pressed Continue on `me`. The first helper keeps the request. */
  pairAnswer(me, b) {
    const p = this.#pair(String(b.computer), 'asked');
    if (JSON.parse(p.asked).commit !== b.commit) throw new Refused(409, 'pair-over');
    this.sql.exec(
      `UPDATE pairs SET step = 'answered', helper = ?, answer = ? WHERE computer = ?`,
      me.id, JSON.stringify({ computer: me.id, name: me.name, pub: b64(b.pub, 43), nonce: b64(b.nonce, 43) }), p.computer,
    );
    this.#tell();
    return { ok: true };
  }

  pairReveal(me, b) {
    const p = this.#pair(me.id, 'answered');
    this.sql.exec(
      `UPDATE pairs SET step = 'revealed', reveal = ? WHERE computer = ?`,
      JSON.stringify({ pub: b64(b.pub, 43), nonce: b64(b.nonce, 43) }), p.computer,
    );
    this.#tell();
    return { ok: true };
  }

  pairAllow(me, b) {
    const p = this.#pair(String(b.computer), 'revealed');
    if (p.helper !== me.id) throw new Refused(409, 'pair-over');
    this.ctx.storage.transactionSync(() => {
      this.#newRoster(b);
      this.sql.exec('UPDATE computers SET member = 1 WHERE id = ?', p.computer);
      this.sql.exec(`UPDATE pairs SET step = 'allowed', at = ?, seal = ? WHERE computer = ?`, Date.now(), JSON.stringify(b64(b.seal, 40, 100_000)), p.computer);
    });
    this.#tell();
    return { ok: true };
  }

  /** Not me, a wrong number, Cancel, or (on the new computer) done. */
  pairStop(me, b) {
    this.sql.exec('DELETE FROM pairs WHERE computer = ? AND (computer = ? OR ?)', String(b.computer), me.id, me.member);
    this.#tell();
    return { ok: true };
  }

  // ---- roster and Remove ----

  /** The roster changes only from the version it was made from. */
  #newRoster(b) {
    if (b.rosterVersion !== Number(this.get('rosterVersion')) + 1) throw new Refused(409, 'roster-moved');
    this.set('roster', b64(b.roster, 40, 200_000));
    this.set('rosterVersion', b.rosterVersion);
  }

  remove(me, b) {
    const gone = String(b.computer);
    if (gone === me.id) throw new Refused(400, 'bad-request');
    const key = b64(b.key, 11);
    const seals = b.seals && typeof b.seals === 'object' ? b.seals : {};
    this.ctx.storage.transactionSync(() => {
      if (b.head !== this.head()) throw new Refused(409, 'roster-moved');
      this.#newRoster(b);
      this.sql.exec('DELETE FROM computers WHERE id = ?', gone);
      this.sql.exec('DELETE FROM seals WHERE computer = ?', gone);
      this.sql.exec('DELETE FROM pairs WHERE computer = ? OR helper = ?', gone, gone);
      this.set('key', key);
      for (const c of this.rows('SELECT id FROM computers WHERE member = 1 AND id <> ?', me.id)) {
        // A computer the remover left out has no way in any more.
        if (seals[c.id]) this.sql.exec('INSERT OR REPLACE INTO seals VALUES (?, ?, ?, ?)', c.id, key, me.id, b64(seals[c.id], 40, 10_000));
        else this.sql.exec('DELETE FROM computers WHERE id = ?', c.id);
      }
    });
    this.#close(...this.rows('SELECT id FROM computers').map((c) => c.id));
    this.#tell();
    return { ok: true };
  }

  // ---- items ----

  #view(i) {
    return { id: i.id, seq: i.seq, kind: i.kind, ver: i.ver, key: i.key, change: i.change, deleted: !!i.deleted, picture: i.picture, body: i.body };
  }

  changes(query) {
    const since = Number(query.get('since'));
    if (!Number.isInteger(since) || since < 0) throw new Refused(400, 'bad-request');
    const kind = query.get('kind');
    if (!KINDS.includes(kind)) throw new Refused(400, 'bad-request');
    const items = [];
    let size = 0;
    let more = false;
    for (const i of this.sql.exec('SELECT * FROM items WHERE kind = ? AND seq > ? ORDER BY seq', kind, since)) {
      if (size + i.body.length > PAGE_BYTES && items.length) {
        more = true;
        break;
      }
      size += i.body.length;
      items.push(this.#view(i));
    }
    // Without more to come the position is the head: seqs of other kinds are not waited for.
    return { items, more, next: more ? items[items.length - 1].seq : this.head() };
  }

  /** Each change is taken or refused on its own; the answers are in the same order. */
  async push(me, b) {
    if (!Array.isArray(b.items) || b.items.length > 200) throw new Refused(400, 'bad-request');
    if (b.key !== this.get('key')) throw new Refused(409, 'old-key');
    const before = this.head();
    const dropped = [];
    const room = this.row('SELECT COUNT(*) AS n, COALESCE(SUM(size), 0) AS bytes FROM items');
    const answers = this.ctx.storage.transactionSync(() => b.items.map((i) => this.#take(i, b.key, dropped, room)));
    if (dropped.length) await this.#dropPictures(this.get('account'), dropped);
    if (this.head() !== before) {
      this.#tell(me.id);
      await this.#schedule();
    }
    return { answers };
  }

  #take(i, key, dropped, room) {
    const id = b64(i.id, 22);
    const change = b64(i.change, 22);
    if (!KINDS.includes(i.kind) || !Number.isInteger(i.ver) || i.ver < 1) throw new Refused(400, 'bad-request');
    const deleted = i.deleted === true;
    const text = b64(i.body, 16, deleted ? MAX_DELETE : MAX_BODY);
    const picture = i.picture == null || deleted ? null : b64(i.picture, 22);
    const had = this.row('SELECT * FROM items WHERE id = ?', id);
    // Sent again after a cut connection: the same answer as the first time.
    if (had && had.change === change) return { seq: had.seq };
    if (had && had.kind !== i.kind) throw new Refused(400, 'bad-request');
    // Nothing to delete, nothing to keep.
    if (!had && deleted) return { conflict: null };
    if (i.ver !== (had?.ver ?? 0) + 1) return { conflict: had ? this.#view(had) : null };
    if (picture && !this.row('SELECT 1 FROM pictures WHERE id = ? AND ready = 1', picture)) return { missing: 'picture' };
    const [n, bytes] = [room.n + (had ? 0 : 1), room.bytes - (had?.size ?? 0) + text.length];
    // A delete always goes through: it makes room.
    if (!deleted && (n > MAX_ITEMS || bytes > MAX_ITEM_BYTES)) return { full: true };
    [room.n, room.bytes] = [n, bytes];
    const now = Date.now();
    let expires = null;
    if (i.kind === 'clip') {
      expires = deleted ? now + CLIP_MAX_MS : Number.isInteger(i.expires) ? Math.min(Math.max(i.expires, now), now + CLIP_MAX_MS) : null;
    }
    const seq = this.nextSeq();
    this.sql.exec('INSERT OR REPLACE INTO items VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
      id, seq, i.kind, i.ver, key, change, deleted ? 1 : 0, expires, picture, text, text.length);
    if (had?.picture && had.picture !== picture) dropped.push(had.picture);
    return { seq };
  }

  // ---- pictures (R2; the item names its picture) ----

  #name(account, id) {
    return `${this.get('sub')}/${account}/${id}`;
  }

  async picture(request, id) {
    b64(id, 22);
    const account = this.get('account');
    if (request.method === 'GET') {
      const o = this.row('SELECT 1 FROM pictures WHERE id = ? AND ready = 1', id) && (await this.env.PICTURES.get(this.#name(account, id)));
      if (!o) throw new Refused(404, 'no-picture');
      return new Response(o.body, { headers: { 'content-type': 'application/octet-stream', 'cache-control': 'no-store' } });
    }
    if (request.method !== 'PUT') throw new Refused(404, 'not-found');
    if (Number(request.headers.get('content-length') || 0) > MAX_PICTURE) {
      await request.body?.cancel();
      throw new Refused(413, 'too-large');
    }
    const bytes = await request.arrayBuffer();
    if (!bytes.byteLength || bytes.byteLength > MAX_PICTURE) throw new Refused(413, 'too-large');
    const had = this.row('SELECT ready FROM pictures WHERE id = ?', id);
    if (had?.ready) return json({ ok: true });
    if (this.row('SELECT COALESCE(SUM(size), 0) AS n FROM pictures WHERE id <> ?', id).n + bytes.byteLength > MAX_PICTURES) throw new Refused(507, 'full');
    // Its room is taken before the upload, so many at once cannot pass the limit.
    this.sql.exec('INSERT OR REPLACE INTO pictures VALUES (?, ?, ?, 0)', id, bytes.byteLength, Date.now());
    await this.#schedule();
    await this.env.PICTURES.put(this.#name(account, id), bytes);
    // "Start again" may have come in between.
    if (this.get('account') !== account) {
      await this.env.PICTURES.delete(`${this.get('sub')}/${account}/${id}`);
      throw new Refused(409, 'other-account');
    }
    this.sql.exec('UPDATE pictures SET ready = 1 WHERE id = ?', id);
    return json({ ok: true });
  }

  async #dropPictures(account, ids) {
    for (let i = 0; i < ids.length; i += 1000) {
      await this.env.PICTURES.delete(ids.slice(i, i + 1000).map((id) => this.#name(account, id)));
    }
    for (const id of ids) this.sql.exec('DELETE FROM pictures WHERE id = ?', id);
  }

  // ---- cleaning up ----

  async #schedule() {
    if ((await this.ctx.storage.getAlarm()) === null) await this.ctx.storage.setAlarm(Date.now() + DAY / 4);
  }

  /** Clipboard items past their time go without a trace: every computer keeps its own time. */
  async alarm() {
    const now = Date.now();
    this.sql.exec('DELETE FROM items WHERE expires < ?', now);
    this.#dropOldPairs();
    // Also a picture whose item never came (the app stopped in between).
    const loose = this.rows(
      'SELECT id FROM pictures WHERE at < ? AND id NOT IN (SELECT picture FROM items WHERE picture IS NOT NULL)', now - DAY,
    ).map((p) => p.id);
    if (loose.length) await this.#dropPictures(this.get('account'), loose);
    if (this.row('SELECT 1 FROM items WHERE expires IS NOT NULL') || this.row('SELECT 1 FROM pictures')) await this.#schedule();
  }

  // ---- telling the other computers ----

  socket(request, me) {
    if (request.headers.get('upgrade')?.toLowerCase() !== 'websocket') throw new Refused(426, 'not-a-socket');
    const { 0: client, 1: server } = new WebSocketPair();
    // One connection per computer; hibernation keeps idle ones free.
    for (const ws of this.ctx.getWebSockets(me.id)) ws.close(4000, 'opened again');
    this.ctx.acceptWebSocket(server, [me.id]);
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
    server.send(this.#news());
    return new Response(null, { status: 101, webSocket: client });
  }

  #news() {
    return JSON.stringify({ head: this.head(), roster: Number(this.get('rosterVersion') ?? 0), pairs: this.row('SELECT COUNT(*) AS n FROM pairs').n });
  }

  /** "Something is new": the computers then ask. */
  #tell(except) {
    const news = this.#news();
    for (const ws of this.ctx.getWebSockets()) {
      if (except && this.ctx.getTags(ws).includes(except)) continue;
      try {
        ws.send(news);
      } catch {
        // Closing already.
      }
    }
  }

  /** Closes the connection of every computer that is not in `stay`. */
  #close(...stay) {
    for (const ws of this.ctx.getWebSockets()) {
      if (!this.ctx.getTags(ws).some((t) => stay.includes(t))) ws.close(4001, 'removed');
    }
  }

  webSocketMessage() {
    // Nothing is said over the connection by the computers ("ping" is answered without waking up).
  }

  webSocketClose(ws, code) {
    try {
      ws.close(code === 1005 || code === 1006 ? 1000 : code);
    } catch {
      // Closed already.
    }
  }
}
