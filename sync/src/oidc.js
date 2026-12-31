// The staff sign-in (OpenID Connect): the address to open, and the exchange of the code for a
// checked identity. Authorization code, S256 PKCE and client_secret_basic, as every staff app.

import { Refused, sha256, unb64url } from './util.js';

const CLOCK_SKEW = 60;

async function discover(env) {
  const r = await fetch(`${env.ISSUER}/.well-known/openid-configuration`, { cf: { cacheTtl: 300 } });
  if (!r.ok) throw new Refused(502, 'sign-in-unavailable', `discovery answered ${r.status}`);
  const d = await r.json();
  if (d.issuer !== env.ISSUER) throw new Refused(502, 'sign-in-unavailable', 'discovery names another issuer');
  return d;
}

export async function signInUrl(env, { redirectUri, state, nonce, verifier }) {
  const url = new URL((await discover(env)).authorization_endpoint);
  for (const [k, v] of Object.entries({
    client_id: env.CLIENT_ID,
    response_type: 'code',
    scope: 'openid email',
    redirect_uri: redirectUri,
    state,
    nonce,
    code_challenge: await sha256(verifier),
    code_challenge_method: 'S256',
  })) url.searchParams.set(k, v);
  return url.toString();
}

/** The person behind the code: {sub, email}. */
export async function identify(env, { code, redirectUri, nonce, verifier }) {
  const d = await discover(env);
  const basic = btoa(`${encodeURIComponent(env.CLIENT_ID)}:${encodeURIComponent(env.CLIENT_SECRET)}`);
  const r = await fetch(d.token_endpoint, {
    method: 'POST',
    headers: { authorization: `Basic ${basic}`, 'content-type': 'application/x-www-form-urlencoded' },
    body: new URLSearchParams({ grant_type: 'authorization_code', code, redirect_uri: redirectUri, code_verifier: verifier }),
  });
  if (!r.ok) throw new Refused(403, 'sign-in-refused', `token endpoint answered ${r.status}`);
  const claims = await checkIdToken(env, d, (await r.json()).id_token, nonce);
  return { sub: claims.sub, email: typeof claims.email === 'string' ? claims.email : '' };
}

async function checkIdToken(env, d, token, nonce) {
  const bad = (why) => new Refused(403, 'sign-in-refused', `identity token: ${why}`);
  const parts = String(token || '').split('.');
  if (parts.length !== 3) throw bad('missing');
  const read = (part) => JSON.parse(new TextDecoder().decode(unb64url(part)));
  let head, claims;
  try {
    head = read(parts[0]);
    claims = read(parts[1]);
  } catch {
    throw bad('unreadable');
  }
  if (head.alg !== 'RS256') throw bad('algorithm');
  const { keys } = await (await fetch(d.jwks_uri, { cf: { cacheTtl: 300 } })).json();
  const jwk = keys.find((k) => k.kid === head.kid && k.kty === 'RSA');
  if (!jwk) throw bad('unknown key');
  const alg = { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' };
  const key = await crypto.subtle.importKey('jwk', { kty: 'RSA', n: jwk.n, e: jwk.e }, alg, false, ['verify']);
  const signed = new TextEncoder().encode(`${parts[0]}.${parts[1]}`);
  if (!(await crypto.subtle.verify(alg, key, unb64url(parts[2]), signed))) throw bad('signature');
  const now = Date.now() / 1000;
  const audience = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
  if (claims.iss !== env.ISSUER) throw bad('issuer');
  if (audience.length !== 1 || audience[0] !== env.CLIENT_ID) throw bad('audience');
  if (!(claims.exp > now - CLOCK_SKEW) || !(claims.iat < now + CLOCK_SKEW)) throw bad('time');
  if (claims.nonce !== nonce) throw bad('nonce');
  if (typeof claims.sub !== 'string' || !/^[A-Za-z0-9_-]{1,64}$/.test(claims.sub)) throw bad('subject');
  return claims;
}
