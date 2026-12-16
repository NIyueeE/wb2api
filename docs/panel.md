# Control panel contract

> English | [简体中文](panel.zh.md)

This page is the backend contract for the browser control panel. It describes
what is already prepared and what still needs a decision; no frontend code is
part of this repository yet.

The plan is panel-first configuration: `wb2api serve` starts with no
configuration file and no required environment variables, the operator logs in
with the one-time password printed on first start, and the panel becomes the
primary place to add accounts, create API keys and change preferences. The
environment/config remains a deployment and bootstrap layer.

## First run without a configuration file

1. Start `wb2api serve` with an empty `accounts/` directory. It creates
   `accounts/auth.json` and prints a one-time admin password once.
2. `POST /admin/session` with that password returns a session token and
   `mustChange: true`.
3. `POST /admin/password` with the current and a new password replaces the
   password and revokes all sessions; sign in again.
4. Add an account with the device-code flow (`POST /admin/login`, poll
   `GET /admin/login/{state}`) or import an exported credential
   (`POST /admin/accounts`).
5. `POST /admin/api-keys` mints the first client key. The complete key is shown
   once; after that the API requires a key.
6. `PATCH /admin/pool` or `PATCH /admin/settings` chooses the pool mode and
   welfare automation; `GET /admin/models` shows what the upstream catalogue
   currently offers.

No `config.json` is written or required for any of those steps. Panel-managed
state lives in `accounts/panel/settings.json` (mode `0600`, written atomically)
and is created on the first panel change.

## Configuration ownership

| Kind | Source | Examples |
|------|--------|----------|
| Deployment | environment / `config.json` only | bind address, accounts directory, admin keys, CORS origins, global chat cap, upstream test seams |
| Panel-managed | panel state, seeded by environment/`config.json` on a fresh setup | advertised models, pool mode, welfare switch, managed API keys |
| Static API keys | environment / `config.json` | `WB_API_KEYS` / `api_keys`; additive with managed keys, not shown in full or revoked in the panel |

For the panel-managed fields the resolution order is: built-in default, then
`config.json`, then environment (the bootstrap seed), then saved panel state.
A value saved by the panel therefore survives a restart and wins over the seed.
Deployment fields are never written by the panel. Welfare schedule times (the
00:05 reset guard, 23:30 cutoff, retry backoff and the 23:00–08:00 night window)
are internal Beijing-time policy, not panel fields; the panel only exposes the
`welfareEnabled` switch.

State layout under the accounts directory:

| Path | Owner | Contents |
|------|-------|----------|
| `auth.json` | gateway | admin password digest |
| `<uid>.json` | gateway / import | one account credential |
| `panel/settings.json` | gateway | managed API keys and saved panel preferences |
| `config.json` | operator, optional | bootstrap/deployment preferences and static keys |

Back up the accounts directory as one unit; it contains credentials, the
password digest, panel settings and managed keys.

## API keys

- A key created through the panel is stored in `panel/settings.json`; its
  complete value is returned only by `POST /admin/api-keys`.
- `GET /admin/api-keys` returns masked previews (`wb_abc…9f2c`), id, label,
  creation time, and the static/managed counts and `open` flag.
- Revocation is `DELETE /admin/api-keys/{id}`. There is no rename or expiry yet.
- Static keys from `WB_API_KEYS` / `config.json` are additive and are never
  listed or revoked through the panel.
- With no static key and no panel-managed key scope the API is open, matching a
  bare first start. Once a managed key exists, or the panel has taken over key
  management, the API requires a key. Revoking the last managed key leaves the
  API closed rather than reopening it.
- API routes accept `Authorization: Bearer`, `x-api-key`, `api-key` and
  `x-auth-token`. Admin routes only read `Authorization` and remain separate
  from API keys.

## Authentication

- Admin routes take a password session token or a static `WB_ADMIN_KEYS` key in
  `Authorization`. `WB_ADMIN_KEYS` is deployment automation config and is not
  panel-editable.
- `POST /admin/session` returns `{token, expiresInSecs, mustChange}`.
  `GET /admin/session` returns `{valid, expiresInSecs, mustChange}` for the
  presented session token (an admin key is not a session; the panel uses a
  password session).
- Sessions are process-local, live 12 hours, and at most 16 are kept.
- `POST /admin/password` requires the current password even with an admin key,
  then revokes every session.
- Every `/admin/*` response carries `Cache-Control: no-store`. Never put a
  session token in a URL or query string.

## Conventions

- Admin errors are JSON `{"error": "..."}` with a matching HTTP status: `400`
  for invalid input, `401` for a missing/wrong credential, `404` for an unknown
  account/key/path resource, `429` with `Retry-After` for a restriction hold or
  login budget, `500` for persistence failures, `502` for an upstream login
  failure. Per-account refresh and credit-sweep results may be `200` with
  `ok: false` fields because the command itself succeeded.
- JSON request bodies are capped at the fixed 16 MiB and must be valid JSON;
  malformed or oversized bodies use the same family-shaped errors as the public
  API (the admin vocabulary is `{"error": ...}`).
- List endpoints use `data` for rows and, where useful, counts (`count`,
  `managed`, `static`). `GET /admin/models-config` additionally carries
  `advertising`, `shown` and `total`.
- Timestamps are Unix seconds unless the field name ends in `Iso`; login
  `ageSecs` is an age.

## Endpoint map

### Session and configuration

| Method | Path | Purpose |
|--------|------|---------|
| `POST` | `/admin/session` | exchange the admin password for a session token |
| `GET` | `/admin/session` | check the presented session token and `mustChange` |
| `DELETE` | `/admin/session` | revoke the presented session |
| `POST` | `/admin/password` | change the password; revokes held sessions |
| `GET` | `/admin/config` | resolved deployment settings, version, key counts and open flag |
| `GET` | `/admin/settings` | panel-managed preferences in force |
| `PATCH` | `/admin/settings` | save models / pool mode / welfare switch |

`GET /admin/config` returns the operator contract, not internal constants:

```json
{
  "version": "0.1.0",
  "bind": "127.0.0.1:8788",
  "accountsDir": "./accounts",
  "accounts": 1,
  "apiKeys": {"open": false, "static": 1, "managed": 1},
  "adminKeys": 0,
  "corsOrigins": [],
  "maxConcurrentChat": 8,
  "poolMode": "auto",
  "welfareEnabled": true
}
```

`GET /admin/settings` and a successful `PATCH` return the same shape; `PATCH`
accepts any subset of `models`, `poolMode` and `welfareEnabled` and validates
before saving. A pool-mode change clears conversation bindings.

### API keys

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/api-keys` | masked managed keys, static count and `open` |
| `POST` | `/admin/api-keys` | create a key (`{"name": "laptop"}` optional); full key returned once, `201` |
| `DELETE` | `/admin/api-keys/{id}` | revoke a managed key |

### Accounts and login

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/accounts` | full pool with live state, credits and switches |
| `POST` | `/admin/accounts` | import an exported credential; `201` |
| `PATCH` | `/admin/accounts/{uid}` | `enabled`, `tasksEnabled`, `priority` |
| `DELETE` | `/admin/accounts/{uid}` | retire and delete the credential; `204` |
| `POST` | `/admin/accounts/{uid}/refresh` | rotate one account's tokens |
| `POST` | `/admin/accounts/refresh` | rotate every account that needs it |
| `GET` | `/admin/login` | pending device-code logins for a reloaded panel |
| `POST` | `/admin/login` | start a device-code login |
| `GET` | `/admin/login/{state}` | poll one login (`pending`, `completed`, `expired`, `failed`) |
| `DELETE` | `/admin/login/{state}` | cancel one login |
| `POST` | `/admin/welfare` | run a welfare cycle or selected routines now; reports `completed`, `deferred` and `failed` |

`GET /admin/login` lists `{state, authUrl, realm, platform, ageSecs}`. A login
state is valid for ten minutes and is held in memory only.

### Pool, models and credits

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/pool` | mode, effective account order, bindings and restriction hold |
| `PATCH` | `/admin/pool` | set mode, `clearAffinity`, `clearRestrictionHold` |
| `GET` | `/admin/models` | fresh upstream catalogue with provenance and rates |
| `GET` | `/admin/models-config` | advertised-model list plus catalogue preview |
| `POST` | `/admin/models-config` | replace the advertised-model list |
| `DELETE` | `/admin/models-config` | advertise everything again |
| `GET` | `/admin/credits` | aggregate snapshot of the pool |
| `POST` | `/admin/credits` | refresh snapshots; `busy: true` when one is running |
| `GET` | `/admin/credits/{uid}` | one account's packages; `?refresh=1` fetches first |

### Observability and diagnostics

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/stats` | since-start counters, in-flight gauge and route timings |
| `GET` | `/admin/logs?since=&limit=` | log lines not yet seen, bounded ring |
| `GET` | `/admin/logs/stream` | SSE live log tail |
| `GET` | `/admin/throttles` | live per-account/per-model cooldowns |
| `DELETE` | `/admin/throttles` | lift all cooldowns |
| `GET` | `/admin/quotas` | quota windows reported by the upstream |

### Public routes used by the panel

`GET /health` (returns `{status, version}`), `GET /v1/models`, the chat and
Messages/Responses routes, and `GET /v1/balance-summary` (API key rather than
admin credential). The public model list is a display filter, not an access
control; hiding a model from it does not disable requests for that id.

## Suggested panel shape (for discussion)

Not a commitment; this is the natural screen set given the API:

1. **First run / sign in** — password screen; if `mustChange`, change-password
   screen; pending-login recovery after reload.
2. **Overview** — account readiness, `open`/key status, pool mode, balance
   snapshot, since-start counters and recent logs.
3. **Accounts** — device-code login (show `authUrl` and poll), import, enable /
   tasks / priority switches, per-account refresh, delete confirmation, credits
   detail, welfare selected run.
4. **API keys** — create with label, show the key once with copy affordance,
   masked list, revoke with confirmation, warning when `open` is true or the
   last key would be revoked.
5. **Settings** — advertised model picker, pool mode (with a note that changing
   it clears bindings), welfare switch; even when locked? no locks: panel wins
   over env seeds.
6. **Models** — catalogue provenance, free/priced counts and rates.
7. **Logs / Diagnostics** — log tail (`since` polling or SSE), throttles with
   lift, quota windows, stats.

Client notes: keep the session token in memory or `sessionStorage` rather than a
URL; send `Authorization: Bearer`; refresh log polling with `since=seq`; poll a
login state every 1–2 seconds and stop on `completed`/`expired`/`failed`; treat
`401` on an admin call as "sign in again" but do not auto-clear the token on a
`403`/`400`; never cache `/admin/*` responses.

## Open questions for the next discussion

1. **Hosting**: serve the built panel from the gateway itself (same origin, no
   CORS, no static route yet) or host it separately and keep
   `WB_CORS_ORIGINS` as deployment config? Recommendation: same origin.
2. **Open API toggle**: current rule closes the API after revoking the last
   managed key. Should the panel also offer an explicit "no key required"
   switch for loopback use, or is the seed/open-only-from-empty-state rule the
   right one?
3. **Admin automation keys**: keep `WB_ADMIN_KEYS` env-only, or let the panel
   mint/revoke labelled admin automation keys too?
4. **More panel fields**: should `maxConcurrentChat` and CORS origins become
   panel settings (with a restart or live apply)? Current recommendation is to
   keep them deployment-only.
5. **Key lifecycle**: do managed keys need rename, expiry, scopes or last-used
   timestamps? Current: label + id + preview + create time + revoke.
6. **Password recovery**: forgotten admin password still means filesystem access
   (delete `accounts/auth.json` and restart mints a new one). Should the panel
   expose recovery words or require a manual backup?
7. **Static vs managed visibility**: static keys are count-only. Is a masked
   view of static keys needed, or is count enough?

## Not in this preparation

No frontend code, no static-asset route, no dashboard summary endpoint, no
admin-key management, and no key expiry/scopes. Those are for after the
discussion above.
