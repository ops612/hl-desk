// The real Worker in wrangler's local runtime, with a small staff sign-in of our own (no network).
import { spawn, execSync } from 'node:child_process';
import { createHash, createSign, generateKeyPairSync, randomBytes } from 'node:crypto';
import { mkdtempSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export const rnd = (n) => randomBytes(n).toString('base64url');
export const id = () => rnd(16);
const sha = (t) => createHash('sha256').update(t).digest('base64url');

export async function world() {
  const { publicKey, privateKey } = generateKeyPairSync('rsa', { modulusLength: 2048 });
  const jwk = { ...publicKey.export({ format: 'jwk' }), kid: 'k1', alg: 'RS256', use: 'sig' };
  const codes = new Map();
  /** A test may change the claims of the next identity token. */
  const w = { person: { sub: 'staff-1', email: 'one@example.com' }, twist: {} };
  const server = createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    const send = (v, s = 200) => { res.writeHead(s, { 'content-type': 'application/json' }); res.end(JSON.stringify(v)); };
    if (u.pathname === '/.well-known/openid-configuration') {
      return send({ issuer: w.issuer, authorization_endpoint: `${w.issuer}/auth`, token_endpoint: `${w.issuer}/token`, jwks_uri: `${w.issuer}/jwks` });
    }
    if (u.pathname === '/jwks') return send({ keys: [jwk] });
    if (u.pathname === '/auth') {
      // A real browser comes here: the person is signed in at once.
      const q = u.searchParams, code = rnd(16);
      codes.set(code, { challenge: q.get('code_challenge'), nonce: q.get('nonce'), redirect: q.get('redirect_uri') });
      res.writeHead(302, { location: `${q.get('redirect_uri')}?code=${code}&state=${q.get('state')}` });
      return res.end();
    }
    if (u.pathname === '/token') {
      let text = '';
      req.on('data', (d) => (text += d));
      return req.on('end', () => {
        const f = new URLSearchParams(text);
        const c = codes.get(f.get('code'));
        codes.delete(f.get('code'));
        const basic = `Basic ${Buffer.from('hldesk:secret').toString('base64')}`;
        if (!c || req.headers.authorization !== basic || sha(f.get('code_verifier') || '') !== c.challenge || f.get('redirect_uri') !== c.redirect) return send({ error: 'invalid_grant' }, 400);
        const now = Math.floor(Date.now() / 1000);
        const part = (v) => Buffer.from(JSON.stringify(v)).toString('base64url');
        const head = part({ alg: 'RS256', kid: 'k1' });
        const claims = part({ iss: w.issuer, aud: 'hldesk', sub: w.person.sub, email: w.person.email, nonce: c.nonce, iat: now, exp: now + 300, ...w.twist });
        send({ id_token: `${head}.${claims}.${createSign('RSA-SHA256').update(`${head}.${claims}`).sign(privateKey, 'base64url')}` });
      });
    }
    send({}, 404);
  });
  await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
  w.issuer = `http://127.0.0.1:${server.address().port}`;

  const dir = mkdtempSync(join(tmpdir(), 'hl-sync-'));
  const port = 20000 + Math.floor(Math.random() * 20000);
  let out = '';
  const dev = spawn(`npx wrangler@4 dev --env staging --local --port ${port} --inspector-port 0 --persist-to "${dir}" --var ISSUER:${w.issuer} --var CLIENT_SECRET:secret --show-interactive-dev-session=false`, { cwd: join(import.meta.dirname, '..'), shell: true, detached: process.platform !== 'win32' });
  dev.stdout.on('data', (d) => (out += d));
  dev.stderr.on('data', (d) => (out += d));
  w.url = `http://127.0.0.1:${port}`;
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(`${w.url}/health`)).ok) break;
    } catch {
      if (i > 240) throw new Error(`the Worker did not start:\n${out}`);
      await new Promise((ok) => setTimeout(ok, 250));
    }
  }
  w.log = () => out;
  w.stop = () => {
    server.close();
    server.closeAllConnections();
    try {
      if (process.platform === 'win32') execSync(`taskkill /pid ${dev.pid} /T /F`, { stdio: 'ignore' });
      else process.kill(-dev.pid);
    } catch {
      // Gone already.
    }
    try {
      rmSync(dir, { recursive: true, force: true });
    } catch {
      // Still held for a moment: the system cleans its temp folder.
    }
  };

  const post = (path, body, headers = {}) => fetch(`${w.url}${path}`, { method: 'POST', body: JSON.stringify(body), headers });
  w.post = post;

  /** The browser's part: from the login address to the last page. Returns that page. */
  w.browser = async (url, { cookie } = {}) => {
    const opened = await fetch(url, { redirect: 'manual' });
    if (opened.status !== 302) return { status: opened.status, html: await opened.text() };
    const to = new URL(opened.headers.get('location'));
    const code = rnd(16);
    codes.set(code, { challenge: to.searchParams.get('code_challenge'), nonce: to.searchParams.get('nonce'), redirect: to.searchParams.get('redirect_uri') });
    const back = await fetch(`${w.url}/callback?code=${code}&state=${to.searchParams.get('state')}`, {
      headers: { cookie: cookie ?? opened.headers.get('set-cookie').split(';')[0] },
    });
    const html = await back.text();
    const go = /location\.replace\("([^"]+)"\)/.exec(html)?.[1];
    return { status: back.status, html, headers: back.headers, asked: to, go: go && new URL(go) };
  };

  /** A computer that signed in: call(method, path, body) with its token and account. */
  w.computer = async (name, device = id(), previous) => {
    const verifier = rnd(32);
    const { login, url } = await (await post('/v1/login', { challenge: sha(verifier), port: 40123 })).json();
    const { go } = await w.browser(url);
    const r = await post('/v1/login/finish', { login, code: go.searchParams.get('code'), verifier, device, name, previous });
    const { token, error } = await r.json();
    const c = { name, device, token, error, account: null };
    c.call = async (method, path, body, extra = {}) => {
      const res = await fetch(`${w.url}/v1/${path}`, {
        method,
        body: body === undefined ? undefined : body instanceof Uint8Array ? body : JSON.stringify(body),
        headers: { authorization: `Bearer ${c.token}`, 'x-account': c.account ?? '', ...extra },
      });
      const type = res.headers.get('content-type') || '';
      return { status: res.status, ...(type.includes('json') ? await res.json() : { bytes: new Uint8Array(await res.arrayBuffer()) }) };
    };
    return c;
  };

  /** The person's first computer, in. */
  w.first = async (name, path = 'first') => {
    const c = await w.computer(name);
    c.account = id();
    c.key = rnd(8);
    c.answer = await c.call('POST', path, { account: c.account, key: c.key, roster: rnd(60) });
    return c;
  };

  /** Lets `n` in with the help of `o`. */
  w.allow = async (o, n) => {
    const commit = rnd(32);
    await n.call('POST', 'pair/ask', { commit });
    await o.call('POST', 'pair/answer', { computer: n.device, commit, pub: rnd(32), nonce: rnd(32) });
    await n.call('POST', 'pair/reveal', { pub: rnd(32), nonce: rnd(32) });
    const s = await o.call('GET', 'state');
    const r = await o.call('POST', 'pair/allow', { computer: n.device, seal: rnd(90), roster: rnd(80), rosterVersion: s.rosterVersion + 1 });
    n.account = o.account;
    n.key = o.key;
    return r;
  };

  w.item = (over = {}) => ({ id: id(), kind: 'note', ver: 1, change: id(), body: rnd(40), ...over });
  w.push = (c, ...items) => c.call('POST', 'items', { key: c.key, items });
  w.fresh = () => {
    w.person = { sub: `staff-${rnd(6)}`, email: 'x@example.com' };
    w.twist = {};
  };
  return w;
}
