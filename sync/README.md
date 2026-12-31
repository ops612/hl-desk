# hl-desk-sync

Cloudflare Worker between one person's computers: it stores locked changes, tells the other computers
that there is something new, and carries the messages of Allow. It cannot open what it stores.
Design, keys and rules: `../docs/sync-plan.md`.

| | Staging | Production |
|---|---|---|
| Worker | `hl-desk-sync-staging` | `hl-desk-sync` |
| Address | https://hl-desk-sync-staging.hobbyland-ai.workers.dev | https://hl-desk-sync.hobbyland-ai.workers.dev |
| Pictures (R2) | `hl-desk-sync-staging` | `hl-desk-sync` |
| Deploy | `npx wrangler@4 deploy --env staging` | `npx wrangler@4 deploy --env production` |

Nothing deploys on merge. Sign-in: client `hldesk` of the staff sign-in, with `<address>/callback` for both
addresses; the secret is `CLIENT_SECRET` on each Worker (`CLOUDFLARE_ENV=<env> set-secret.sh wrangler CLIENT_SECRET FILE`).

- `npm test`: the Worker in wrangler's local runtime with a pretend staff sign-in (`test/world.js`).
- `node test/serve.mjs`: the same, left running, for tests of the app (`sync-core/tests/live.rs`, `test-ui/app-sync.mjs`).

Limits (`src/account.js`): 10 computers, 20,000 items, 500 MB of pictures per person; a sign-in lasts 30 days;
clipboard items go after the Keep time of the computer they came from, at most 31 days. A person whose tick
"HL Desk sync" is taken away stops at the end of their sign-in, at the latest after 30 days; nobody else can open
their items in the meantime.
