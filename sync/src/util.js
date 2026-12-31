// Small helpers without dependencies: base64url, hashes, JSON answers and input checks.

const te = new TextEncoder();

export function b64url(bytes) {
  let s = '';
  for (const b of new Uint8Array(bytes)) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function unb64url(text) {
  const s = atob(String(text).replace(/-/g, '+').replace(/_/g, '/'));
  return Uint8Array.from(s, (c) => c.charCodeAt(0));
}

export const random = (bytes) => b64url(crypto.getRandomValues(new Uint8Array(bytes)));

export async function sha256(text) {
  return b64url(await crypto.subtle.digest('SHA-256', te.encode(String(text))));
}

/** Compares two texts without stopping at the first difference. */
export function same(a, b) {
  a = String(a ?? '');
  b = String(b ?? '');
  let diff = a.length ^ b.length;
  for (let i = 0; i < Math.max(a.length, b.length); i++) diff |= (a.charCodeAt(i) || 0) ^ (b.charCodeAt(i) || 0);
  return diff === 0;
}

/** An answer the app understands: a code to act on and a line to log. */
export class Refused extends Error {
  constructor(status, code, message = code) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export const json = (value, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { 'content-type': 'application/json', 'cache-control': 'no-store' },
  });

export const refusal = (e) => json({ error: e.code, message: e.message }, e.status);

/** Reads a JSON body of at most `max` bytes. */
export async function body(request, max) {
  if (Number(request.headers.get('content-length') || 0) > max) throw new Refused(413, 'too-large');
  const text = await request.text();
  if (text.length > max) throw new Refused(413, 'too-large');
  try {
    const v = JSON.parse(text);
    if (v && typeof v === 'object' && !Array.isArray(v)) return v;
  } catch {
    // Falls through.
  }
  throw new Refused(400, 'bad-request');
}

const B64 = /^[A-Za-z0-9_-]+$/;

/** A base64url text of `min` to `max` characters. */
export function b64(value, min, max = min) {
  if (typeof value !== 'string' || value.length < min || value.length > max || !B64.test(value)) {
    throw new Refused(400, 'bad-request');
  }
  return value;
}

/** A name shown to people: one line, at most 60 characters. */
export function label(value) {
  const s = Array.from(String(value ?? '').replace(/[\p{C}\s]+/gu, ' ').trim()).slice(0, 60).join('');
  if (!s) throw new Refused(400, 'bad-request');
  return s;
}
