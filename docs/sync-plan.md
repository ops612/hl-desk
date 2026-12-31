# Sync between your computers: plan

Status: released in 0.1.23, 2027-01-01. Nobody has the tick yet.
Asked for: the clipboard "and stuff" shows on another MacBook when both use the same account.

This changes two earlier decisions (docs/plan.md: "no server, no account"; "all data stays on the
computer"), so it is off until a person signs in.

## What a person sees

1. Settings > Sync > Sign in with Hobbyland: the browser opens the staff sign-in, then comes back.
2. First computer: done. A further computer shows a 6-digit number; the first one asks "MacBook Air wants
   to sync with you" and the person types the number there.
3. Copies, notes and prompts then show on every computer, usually within seconds. An item copied elsewhere says
   which computer it came from. Clicking it copies it, as today: another computer's copy never
   replaces what is on this computer's clipboard by itself.
4. Settings: switches for Clipboard, Notes and Prompts; the list of computers, each with Remove.

## How it works

- Sign-in: a new client `hldesk` on the staff sign-in service (OIDC, PKCE). The sync service is the
  client, so no secret is in the app. Who may use it: the App access tick, as for the other apps.
- Service: one small Cloudflare Worker `hl-desk-sync` in the company account, with one Durable Object
  (its own small SQLite store) per person, WebSocket for "something changed", R2 for pictures.
- Locked before sending: see Protocol. The service sees sizes, times, computer names and the staff ID, never the contents.
- The key is kept in the system's own store (Keychain, Windows Credential Manager).
- Each computer keeps its full local copy. The service is a relay, not a backup.

## Rules for each kind

| | Syncs | Deleting | Two edits at once |
|---|---|---|---|
| Clipboard | text up to 100 KB, images up to 10 MB, pins | a delete by hand: on every computer; the Keep time: each computer for itself | the first one stored stays |
| Notes, prompts | everything | on every computer, after the Undo time | the first one stored keeps its place, the other is kept as "(copy from MacBook Air)" |

Not synced: copied files (their paths mean nothing on another computer), screenshots that were not
copied, settings, and whatever a password manager marks as private.

## Cases to cover

Offline and back; both computers offline with edits; a computer off for weeks; clock wrong; same
text copied on both; first sign-in with data on both sides (they are joined, nothing is replaced);
Remove (that computer loses the key and stops, its local copy stays; the others get a new key);
sign out; other computer lost ("Start again from this one" empties the service, needs a second
click); access ticked off or person left (sync stops when the sign-in runs out, at the latest after 30 days); service down (the app works
as today and says "Not synced since ..."); old app version on one computer; storage limit per person.

## Protocol

Second read by a security reviewer, 2026-12-31 (Opus; the usual second reader was over its limit):
"change, then go". The version below has its changes in it.

**Keys.** Every computer has a random id, a static X25519 key pair and a token for the service (only its
hash is stored there). The account has a random account id and a key ring; each key is 256 random bits
with a random key id. From a key, HKDF makes separate keys for items, roster and pictures. On the
computer all of it is in one file, encrypted with a key kept in the system's store (Keychain, Windows
Credential Manager).

**Sign-in.** The app listens on 127.0.0.1 and opens the browser at the service, which runs the staff
sign-in (authorization code, S256 PKCE, confidential client, state tied to a browser cookie). The last
page goes on to 127.0.0.1 with a one-time code; the app trades it, with the verifier it made at the
start, for its token. A link sent to someone else signs nobody in. A sign-in lasts 30 days; signing in
again keeps the keys.

**First computer.** The service says there is none. The app never decides this alone: it asks "Is this
your first computer?", then makes the account id, the first key and the roster.

**Roster.** The list of the computers, encrypted with the newest key: version, account id, computers (id,
name, public key), removed ids, key ids and the number (seq) each old key ended at. Every computer
refuses a lower version than it has seen. The service changes it only from the version it was made from.

**Allow.** N is the new computer, O one that is already in.
1. N sends commit = hash(protocol, "new", account of the person, idN, nameN, pubN, nonceN).
2. O shows "MacBook Air wants to sync with you" with Not me and Continue. Only on Continue does O send pubO and a
   fresh nonceO, for that one commit. At most 5 unfinished tries an hour, counted on O.
3. N takes the first answer only, sends pubN and nonceN, and shows 6 digits from hash(commit, idO, pubO, nonceO,
   pubN, nonceN). O checks the commit.
4. The person types N's digits into O. Three wrong ones end the try. If they are right, O seals the key ring
   to N (X25519 of the two static keys, HKDF with everything above, AES-256-GCM) and adds N to the roster.
5. N starts only after a click on "My other computer says it is connected": otherwise a dishonest service could play O.
Fields are length-prefixed; equal public keys and an all-zero shared secret are refused.

**Items.** AES-256-GCM, random 96-bit nonce. Additional data: protocol, account id, key id, kind, item id, version,
deleted. Each item has a version; a change must be exactly one higher than the service has, or it is refused with
the stored one, and the computer settles it by the table above. A change carries a random change id: sent
again after a cut, it gets the same answer. Computers refuse a lower version of an item they know. A
delete is an item with an empty body; those of notes and prompts are kept for good, without contents.
A picture is stored apart, encrypted; its hash is inside the item.

**Remove.** The remover makes a new key, seals it to every other computer in the roster and notes where the old
key ends; the service takes it only if nothing changed meanwhile, drops the token and closes the
connection. Changes under an old key are refused; the app encrypts them again. The others show "X was removed".

**A computer's place.** A computer that signs in again keeps its place only with its last token; an id alone gives
nothing. The key list only ever grows: an ended key never comes back into use. The list in Settings is drawn from the
locked roster, not from the service. One sign-in or click is one try to be let in.

**Start again** (no other computer left): needs a sign-in from the last 10 minutes, makes a new account id and empties
the service. Every request names the account id; other computers then stop and ask to be allowed again. They
never read an empty service as "everything was deleted".

**On the computer.** Triggers keep, per store, a map from row to item id, version and a counter of unsent
changes. Remote changes are applied in one transaction with their position (one per store). The Keep
time and the size limit delete quietly: only for this computer. Every other delete is sent. An editor
saves with the version it loaded; if the note changed meanwhile, its text becomes a copy. The same
text on two computers is joined, not doubled. Sign-out removes the keys and stops the triggers but keeps the map,
so signing in again does not double anything.

**What a removed computer and a dishonest service can do together:** change items they already knew for a computer that was
offline since before the Remove, until it has caught up.

**What the service can still do:** hold back or delay changes, show a newly added computer an old state, and see
sizes, times, kinds, computer names and the staff ID.

## Steps

1. [x] Service `sync/` with tests in Cloudflare's local runtime and a pretend staff sign-in (27 tests, 2026-12-31). Not on any server yet.
2. [x] Engine `sync-core/` (Rust, no window, no network): locking, keys, Allow, merging. 30 tests, among them 750 random
   lives of three computers with the line cut anywhere (2026-12-31). Run it with Docker, no Rust needed here:
   `docker run --rm -v "C:/Claude/desktop/hl-desk/sync-core:/w" -v hl-cargo:/usr/local/cargo/registry -v hl-target:/target -e CARGO_TARGET_DIR=/target -w /w rust:1 cargo test`
3. [x] (2026-12-31) App: `src-tauri/src/sync.rs` (thread with its own connections, HTTP and WebSocket, sign-in on 127.0.0.1, key file with its
   key in Keychain / Credential Manager, at most 5 unfinished Allow tries an hour), `quietly` around the clipboard's Keep and size-limit deletes, notes and prompts
   save with the version they loaded, lists refresh on changes, "from MacBook Air" on clipboard rows.
4. [x] (2026-12-31, `test-ui/sync.mjs`, 48 checks) Screens: Settings > Sync, "Is this your first computer?", the number, the Allow card, "My other computer says it is connected".
5. [x] (2027-01-01) STAGING: R2 buckets and the Worker; one client `hldesk` at the staff sign-in with both addresses. PRODUCTION: the App
   access tick (`SSO_APPS` in recruitment-app and `APP_LABELS` in its identity service; that merge restarts sign-in for all apps).
6. [x] The installed Windows app with a second computer (`test-ui/app-sync.mjs`, by hand through `.github/workflows/sync.yml`); the
   Mac app opens and its key store works. Security reader and second reader, 2026-12-31: 6 and 8 finds, all fixed with a test each. Not covered: a person on a real Mac.
7. [x] Released 2027-01-01, off until a person signs in. Open: the App access tick for the testers and the first sign-in with a real staff account.

## Cost

Within Cloudflare's free or included amounts for a team this size: idle connections are not billed. To be
measured on staging before the release.
