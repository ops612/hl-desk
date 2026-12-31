// hl-desk-sync Worker entry: the sign-in pages, and every other request to the person's own object.

import { b64, body, json, label, random, refusal, Refused, same } from './util.js';

export { Account } from './account.js';
export { Login } from './login.js';

const COOKIE = '__Host-hl-desk-login';

/** Durable Object calls answer {refused} instead of throwing: errors lose their fields on the way. */
async function ask(promise) {
  const r = await promise;
  if (r?.refused) throw new Refused(r.status ?? 403, r.refused);
  return r;
}

const escape = (s) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

function page(title, text, { status = 200, go = null, cookie = null } = {}) {
  const nonce = random(12);
  const headers = {
    'content-type': 'text/html; charset=utf-8',
    'cache-control': 'no-store',
    'referrer-policy': 'no-referrer',
    'x-content-type-options': 'nosniff',
    'strict-transport-security': 'max-age=31536000',
    'content-security-policy': `default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'; frame-ancestors 'none'; base-uri 'none'`,
  };
  if (cookie) headers['set-cookie'] = cookie;
  return new Response(
    `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${escape(title)}</title>
<style nonce="${nonce}">body{margin:0;min-height:100vh;display:grid;place-items:center;background:#f5f6f8;color:#0b1220;font:16px/1.5 "IBM Plex Sans",-apple-system,"Segoe UI",sans-serif}main{max-width:360px;margin:16px;padding:28px;background:#fff;border:1px solid #e3e6eb;border-radius:12px;text-align:center}h1{margin:12px 0 6px;font-size:20px}p{margin:0;color:#5b6474}a{color:#2f4cc8}</style>
<main><svg width="40" height="40" viewBox="0 0 16 16" aria-hidden="true"><rect width="16" height="16" rx="3.5" fill="#2F4CC8"/><path d="M2 4h2v3h2V4h2v8H6V9H4v3H2zM10 4h2v6h2v2h-4z" fill="#fff"/></svg>
<h1>${escape(title)}</h1><p>${escape(text)}</p>${go ? `<p><a href="${escape(go)}">Go on to HL Desk</a></p><script nonce="${nonce}">location.replace(${JSON.stringify(go)})</script>` : ''}</main></html>`,
    { status, headers },
  );
}

const tooLate = () => page('Please start again', 'This sign-in is too old or was used already. Go back to HL Desk and click Sign in again.', { status: 410 });

async function route(request, env) {
  const url = new URL(request.url);
  const at = `${request.method} ${url.pathname}`;
  const callback = `${url.origin}/callback`;
  const login = (id) => env.LOGIN.get(env.LOGIN.idFromName(id));

  if (at === 'GET /health') return json({ ok: true });

  if (at === 'POST /v1/login') {
    // Every start leaves a small object for 10 minutes.
    const { success } = await env.LOGIN_RATE.limit({ key: request.headers.get('cf-connecting-ip') || 'here' });
    if (!success) throw new Refused(429, 'too-often');
    const b = await body(request, 2000);
    const id = random(24);
    await ask(login(id).start({ challenge: b.challenge, port: b.port }));
    return json({ login: id, url: `${url.origin}/login/${id}` });
  }

  const opened = /^GET \/login\/([A-Za-z0-9_-]{32})$/.exec(at);
  if (opened) {
    // The cookie ties the way back to this browser.
    const tie = random(24);
    const r = await login(opened[1]).open(opened[1], callback, tie);
    if (r.refused) return tooLate();
    return new Response(null, {
      status: 302,
      headers: { location: r.url, 'cache-control': 'no-store', 'set-cookie': `${COOKIE}=${tie}; Path=/; Max-Age=600; HttpOnly; Secure; SameSite=Lax` },
    });
  }

  if (at === 'GET /callback') {
    const state = url.searchParams.get('state') || '';
    const code = url.searchParams.get('code') || '';
    const tie = new RegExp(`(?:^|; )${COOKIE}=([A-Za-z0-9_-]+)`).exec(request.headers.get('cookie') || '')?.[1] || '';
    if (!/^[A-Za-z0-9_-]{32}$/.test(state)) return tooLate();
    if (!code) return page('Not signed in', 'The sign-in was stopped. You can close this page and try again in HL Desk.', { status: 403 });
    const r = await login(state).back(code, callback, tie);
    if (r.refused === 'login-expired') return tooLate();
    if (r.refused) return page('Not signed in', 'The sign-in did not work. Close this page and try again in HL Desk.', { status: 403 });
    return page('You are signed in', 'You can close this page and go back to HL Desk.', {
      go: `http://127.0.0.1:${r.port}/signed-in?login=${state}&code=${r.once}`,
      cookie: `${COOKIE}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax`,
    });
  }

  if (at === 'POST /v1/login/finish') {
    const b = await body(request, 4000);
    const device = b64(b.device, 22);
    const name = label(b.name);
    const who = await ask(login(b64(b.login, 32)).finish(b64(b.code, 43), b64(b.verifier, 43, 128)));
    const secret = random(32);
    // The last token of this computer, when it signs in again as the same person.
    const [person, , previous] = String(b.previous || '').split('.');
    const known = person === who.sub ? previous : undefined;
    await ask(env.ACCOUNT.get(env.ACCOUNT.idFromName(who.sub)).enter({ ...who, device, name, token: secret, previous: known }));
    return json({ token: `${who.sub}.${device}.${secret}`, email: who.email, name });
  }

  if (url.pathname.startsWith('/v1/')) {
    const m = /^Bearer ([A-Za-z0-9_-]{1,64})\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}$/.exec(request.headers.get('authorization') || '');
    if (!m) throw new Refused(401, 'signed-out');
    return env.ACCOUNT.get(env.ACCOUNT.idFromName(m[1])).fetch(request);
  }
  throw new Refused(404, 'not-found');
}

export default {
  async fetch(request, env) {
    try {
      return await route(request, env);
    } catch (e) {
      if (e instanceof Refused) return refusal(e);
      console.error('worker:', e?.stack || String(e));
      return json({ error: 'failed', message: 'failed' }, 500);
    }
  },
};
