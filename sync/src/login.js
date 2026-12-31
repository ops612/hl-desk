// One sign-in, from the click in the app to its token (a Durable Object per sign-in, 10 minutes).
//
//   app      POST /v1/login {challenge, port}      -> {login, url}; it listens on 127.0.0.1:port
//   browser  GET  /login/<login>                   -> the staff sign-in
//   browser  GET  /callback?code&state             -> a page that goes on to 127.0.0.1:port with a one-time code
//   app      POST /v1/login/finish {login, code, verifier, ...}
//
// The one-time code reaches only the computer where the browser is, and it works only with the
// verifier of the app that started: a sign-in link sent to another person signs nobody in.

import { DurableObject } from 'cloudflare:workers';
import { identify, signInUrl } from './oidc.js';
import { b64, random, Refused, same, sha256 } from './util.js';

const LIFETIME = 10 * 60_000;
/** The one-time code goes from the browser straight to the app. */
const CODE_LIFETIME = 60_000;

/** Refusals travel as values: an error loses its fields between objects. */
async function guard(run) {
  try {
    return await run();
  } catch (e) {
    if (e instanceof Refused) {
      if (e.message !== e.code) console.warn('login:', e.message);
      return { refused: e.code, status: e.status };
    }
    throw e;
  }
}

export class Login extends DurableObject {
  start({ challenge, port }) {
    return guard(async () => {
      b64(challenge, 43);
      if (!Number.isInteger(port) || port < 1024 || port > 65535) throw new Refused(400, 'bad-request');
      await this.ctx.storage.put('s', { challenge, port, nonce: random(16), verifier: random(32), step: 'new' });
      await this.ctx.storage.setAlarm(Date.now() + LIFETIME);
      return { ok: true };
    });
  }

  async alarm() {
    await this.ctx.storage.deleteAll();
  }

  async #state(step) {
    const s = await this.ctx.storage.get('s');
    if (!s || s.step !== step) throw new Refused(410, 'login-expired');
    return s;
  }

  open(id, redirectUri, tie) {
    return guard(async () => {
      const s = await this.#state('new');
      await this.ctx.storage.put('s', { ...s, tie: await sha256(tie) });
      return { url: await signInUrl(this.env, { redirectUri, state: id, nonce: s.nonce, verifier: s.verifier }) };
    });
  }

  /** The staff sign-in came back: the port and the one-time code for the app. */
  back(code, redirectUri, tie) {
    return guard(async () => {
      const s = await this.#state('new');
      if (!s.tie || !same(s.tie, await sha256(tie))) throw new Refused(403, 'sign-in-refused', 'another browser came back');
      // Used up before the exchange, so one sign-in never makes two codes.
      await this.ctx.storage.put('s', { ...s, step: 'checking' });
      const who = await identify(this.env, { code, redirectUri, nonce: s.nonce, verifier: s.verifier });
      const once = random(32);
      await this.ctx.storage.put('s', { step: 'back', challenge: s.challenge, who, once: await sha256(once), at: Date.now() });
      return { port: s.port, once };
    });
  }

  finish(once, verifier) {
    return guard(async () => {
      const s = await this.#state('back');
      await this.ctx.storage.deleteAll();
      if (s.at < Date.now() - CODE_LIFETIME) throw new Refused(410, 'login-expired');
      if (!same(s.once, await sha256(once)) || !same(s.challenge, await sha256(verifier))) {
        throw new Refused(403, 'sign-in-refused');
      }
      return s.who;
    });
  }
}
