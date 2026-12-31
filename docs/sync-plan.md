# Sync between your computers: plan

Status: draft 2026-12-31, waiting for a go. Nothing built yet.
Asked for: the clipboard "and stuff" shows on another MacBook when both use the same account.

This changes two earlier decisions (docs/plan.md: "no server, no account"; "all data stays on the
computer"), so it is off until a person signs in.

## What a person sees

1. Settings > Sync > Sign in with Hobbyland: the browser opens the staff sign-in, then comes back.
2. First computer: done. A further computer waits and shows a number; the first one asks "Allow
   MacBook Air to sync with you?" with the same number. One click on Allow.
3. Copies, notes and prompts then show on every computer, usually within seconds. An item copied elsewhere says
   which computer it came from. Clicking it copies it, as today: another computer's copy never
   replaces what is on this computer's clipboard by itself.
4. Settings: switches for Clipboard, Notes and Prompts; the list of computers, each with Remove.

## How it works

- Sign-in: a new client `hldesk` on the staff sign-in service (OIDC, PKCE). The sync service is the
  client, so no secret is in the app. Who may use it: the App access tick, as for the other apps.
- Service: one small Cloudflare Worker `hl-desk-sync` in the company account, with one Durable Object
  (its own small SQLite store) per person, WebSocket for "something changed", R2 for pictures.
- Locked before sending: a random account key encrypts every item (AES-256-GCM; `ring` is already in the app).
  The key is passed to a new computer only on Allow, sealed to that computer's own key (X25519). The
  number shown on both comes from both public keys, so the service cannot slip in another computer.
  The service sees sizes, times, computer names and the staff ID, never the contents.
- The key is kept in the system's own store (Keychain, Windows Credential Manager).
- Each computer keeps its full local copy. The service is a relay, not a backup.

## Rules for each kind

| | Syncs | Deleting | Two edits at once |
|---|---|---|---|
| Clipboard | text up to 100 KB, images up to 10 MB, pins | on every computer; also when the shortest Keep of the computers ends | not possible |
| Notes, prompts | everything | on every computer, after the Undo time | the later one wins, the other is kept as "(copy from MacBook Air)" |

Not synced: copied files (their paths mean nothing on another computer), screenshots that were not
copied, settings, and whatever a password manager marks as private.

## Cases to cover

Offline and back; both computers offline with edits; a computer off for weeks; clock wrong; same
text copied on both; first sign-in with data on both sides (they are joined, nothing is replaced);
Remove (that computer loses the key and stops, its local copy stays; the others get a new key);
sign out; other computer lost ("Start again from this one" empties the service, needs a second
click); access ticked off or person left (sync stops at the next check); service down (the app works
as today and says "Not synced since ..."); old app version on one computer; storage limit per person.

## Steps

1. [ ] Service with tests, on STAGING.
2. [ ] Sign-in client: staging first, then PRODUCTION (every merge there restarts sign-in for all apps).
3. [ ] App: change log and ids in the three stores, sync engine, Settings, Allow card.
4. [ ] Tests: two installed apps on two machines, Windows and Mac, with the network cut; security review; second opinion on the key design.
5. [ ] Release off by default; the App access tick for the testers.

## Cost

Within Cloudflare's free or included amounts for a team this size: idle connections are not billed. To be
measured on staging before the release.
