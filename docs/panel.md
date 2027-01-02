# Control panel

> English | [简体中文](panel.zh.md)

The gateway ships an embedded browser control panel. It is a bilingual,
single-screen console served from `/`, built with Bun + Vite + React + TypeScript
and Tailwind, and compiled into the binary. `wb2api serve` with an empty
`accounts/` directory is the primary configuration path: sign in with the
one-time password printed on first start, replace it, add accounts, create API
keys and change the panel-managed preferences. Deployment configuration remains
environment / optional `config.json`; the UI is one page with overlays, not a
multi-page dashboard.

## First run without a configuration file

1. Start `wb2api serve` with an empty `accounts/` directory. It creates
   `accounts/auth.json` and prints a one-time admin password once.
2. Open `http://<bind>/` (default `http://127.0.0.1:8788/`). The sign-in card
   exchanges the password with `POST /admin/session` and returns a session token
   and `mustChange: true` on a bootstrap password.
3. The forced-change screen calls `POST /admin/password` with the current and a
   new password. The server revokes every session; the UI clears its token and
   asks for a fresh sign-in with the new password.
4. Add an account through the device-code flow (`POST /admin/login`, poll
   `GET /admin/login/{state}`) or import an exported credential
   (`POST /admin/accounts`).
5. Create the first API key in the API-keys card. The complete key is shown once;
   after that the API requires a key.
6. The Service settings card switches the pool mode, welfare automation and
   advertised models. No `config.json` is written or required.

Panel-managed state lives in `accounts/panel/settings.json` (mode `0600`, written
atomically) and is created on the first panel change.

## Configuration ownership

| Kind | Source | Examples |
|------|--------|----------|
| Deployment | environment / `config.json` only | bind address, accounts directory, admin keys, CORS origins, global chat cap, upstream test seams |
| Panel-managed | panel state, seeded by environment/`config.json` on a fresh setup | advertised models, pool mode, welfare switch, managed API keys |
| Static API keys | environment / `config.json` | `WB_API_KEYS` / `api_keys`; additive with managed keys, not shown in full or revoked in the panel |

For the panel-managed fields the resolution order is: built-in default, then
`config.json`, then environment (the bootstrap seed), then saved panel state.
A value saved by the panel survives a restart and wins over the seed. Deployment
fields are never written by the panel. Welfare schedule times (the 00:05 reset
guard, 23:30 cutoff, retry backoff and the 23:00–08:00 night window) are internal
Beijing-time policy, not panel fields; the panel only exposes the
`welfareEnabled` switch.

Theme (`system` / `light` / `dark`) and language (`zh` / `en`) are browser-local
preferences in `localStorage`; they are never sent to or stored by the gateway.
The session token is memory + `sessionStorage`, or memory + `localStorage` when
the sign-in form's “remember this browser” option is selected; it is never a URL
or cookie. The remembered token keeps the same 12-hour lifetime and still ends
on sign-out, password change or a gateway restart.

State layout under the accounts directory:

| Path | Owner | Contents |
|------|-------|----------|
| `auth.json` | gateway | admin password digest |
| `<uid>.json` or `acct-<hash>.json` | gateway / import | one account credential, including internal `welfare` progress; reserved or unsafe uids use the hashed name |
| `panel/settings.json` | gateway | managed API keys and saved panel preferences |
| `config.json` | operator, optional | bootstrap/deployment preferences and static keys |

Back up the accounts directory as one unit; it contains credentials, the
password digest, panel settings and managed keys.

## API keys

- A key created through the panel is stored in `panel/settings.json`; its
  complete value is returned only by `POST /admin/api-keys` and the UI shows it
  once with copy actions and connection info.
- `GET /admin/api-keys` returns masked previews (`wb_abc…9f2c`), id, label,
  creation time, and the static/managed counts and `open` flag.
- Revocation is `DELETE /admin/api-keys/{id}`. There is no rename or expiry yet.
- Static keys from `WB_API_KEYS` / `config.json` are additive and are never
  listed or revoked through the panel.
- With no static key and no panel-managed key scope the API is open, matching a
  bare first start. Once a managed key exists, or the panel has taken over key
  management, the API requires a key. Revoking the last managed key leaves the
  API closed rather than reopening it; the UI says so before confirming.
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
  then revokes every session. A failed disk write still returns `ok: true` with a
  `warning`; the UI surfaces that warning on the sign-in screen.
- Every `/admin/*` response carries `Cache-Control: no-store`. Never put a
  session token in a URL or query string.
- The panel treats a 401 from an ordinary admin call as an expired session: it
  clears the token and returns to sign-in with a notice. A 401 from
  `POST /admin/password` is a wrong-current-password field error and does not
  clear the session; 400/403/429/5xx keep the session.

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
  `ageSecs` is an age. Display times are rendered in Beijing time (UTC+8), like
  the scheduler and logs.
- The panel keeps raw backend `error` text for troubleshooting and wraps it in
  localized copy. It does not cache admin responses.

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
  "version": "0.1.6",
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

`GET /admin/settings` and a successful `PATCH` return `{models, poolMode,
welfareEnabled}`. `PATCH` accepts any non-empty subset of those fields and
validates before saving. A pool-mode change clears conversation bindings.

### API keys

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/api-keys` | masked managed keys, static count and `open` |
| `POST` | `/admin/api-keys` | create a key (`{"name": "laptop"}` optional); full key returned once, `201` |
| `DELETE` | `/admin/api-keys/{id}` | revoke a managed key |

### Accounts and login

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/accounts` | full pool with live state, credits, switches and welfare progress |
| `POST` | `/admin/accounts` | import an exported credential; `201` |
| `PATCH` | `/admin/accounts/{uid}` | `enabled`, `tasksEnabled`, `priority` |
| `DELETE` | `/admin/accounts/{uid}` | retire and delete the credential; `204` |
| `POST` | `/admin/accounts/{uid}/refresh` | rotate one account's tokens |
| `POST` | `/admin/accounts/refresh` | rotate every account that needs it, including refused credentials and tokens with no known expiry |
| `GET` | `/admin/login` | pending device-code logins for a reloaded panel, with the target `uid` for a re-login |
| `POST` | `/admin/login` | start a device-code login; an optional `uid` reconnects that existing account |
| `GET` | `/admin/login/{state}` | poll one login (`pending`, `completed`, `expired`, `failed`; `mismatch: true` when a re-login approves another account) |
| `DELETE` | `/admin/login/{state}` | cancel one login |
| `POST` | `/admin/welfare` | run a welfare cycle or selected routines now; reports `completed`, `deferred` and `failed` |

`GET /admin/accounts` rows carry a read-only welfare summary derived from the
internal per-account progress (always present, empty when the account has never
run welfare), the `personalWelfare` eligibility flag, and the top-level activity
ledger as `tasks: {entries, scan}`. They also carry the live account-wide
windows (`cooldownUntil`/`cooldownSecondsLeft`, `restrictedUntil`/
`restrictedSecondsLeft`), `modelCooldowns` (the subset of `GET /admin/throttles`
for that account) and `modelQuotas` (the full quota windows dispatch is
skipping):

`hasRefreshToken` says whether the credential can renew itself; an account
without one warns in the expanded detail that it will need a sign-in when its
access token expires. The account's `state` and `lastError` distinguish a dead
login from a transient failure, and a refused credential keeps the upstream's
own reason (for example `code 12153`, `invalid_grant`) instead of a generic
error page.

```json
"welfare": {
  "day": "2026-12-17",
  "done": ["checkin", "activity"],
  "attempts": {
    "travel": {"lastAt": 1766000000, "failures": 1, "nextAt": 1766000600}
  }
},
"tasks": {
  "entries": [{
    "code": "first_buddy", "title": "领取一只 Buddy", "reward": 300,
    "target": 1, "progress": 1, "status": "claimed", "disposition": "auto",
    "present": true, "claimedAt": 1766000100
  }],
  "scan": {"lastAt": 1766000000, "lastOk": true, "nextAt": 1766000900,
           "failures": 0, "lastError": ""}
}
```

`day` is the Beijing date the persisted progress belongs to. The UI treats a
different day as "not started today" and never presents old `done` entries as
today's progress. `attempts` are retry backoffs for the five daily routines;
`nextAt` is a Unix instant. The task entry in the example is abbreviated; see
[Usage](usage.md#activity-task-ledger-and-scanner) for every ledger field and
scan rule. `personalWelfare` is true only for a China account with the personal
welfare system (not enterprise or a static API key). A model-scoped `429`
leaves the row `ready` for its other models; `modelCooldowns` is how the panel
shows that limit instead of hiding it in the diagnostics sheet. `modelQuotas`
does the same for a quota window the upstream declared full.
Login states are held in memory only, valid for ten minutes; credentials are
written only after a login completes. No credential or token is ever included in
the summary.

### Pool, models and credits

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/pool` | mode, effective account order, bindings and restriction hold |
| `PATCH` | `/admin/pool` | set mode, `clearAffinity`, `clearRestrictionHold` |
| `GET` | `/admin/models` | fresh upstream catalogue with provenance, staleness, snapshot date, rates, limits, input types and reasoning controls |
| `GET` | `/admin/models-config` | advertised-model list plus catalogue preview |
| `POST` | `/admin/models-config` | replace the advertised-model list |
| `DELETE` | `/admin/models-config` | advertise everything again |
| `GET` | `/admin/credits` | aggregate snapshot of the pool |
| `POST` | `/admin/credits` | refresh snapshots; `busy: true` when one is running |
| `GET` | `/admin/credits/{uid}` | one account's packages; `?refresh=1` fetches first |

Models semantics: an empty list means "advertise everything"; saving a non-empty
list fixes the advertised set. The panel's model dialog prevents submitting an
empty selection and offers an explicit "Show all" action (`DELETE`). IDs already
selected but absent from the current catalogue are preserved and called out.
Hiding a model is a display filter only; it does not disable calls to that id.

### Observability and diagnostics

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/admin/stats` | since-start counters, credits used, in-flight gauge and route timings |
| `GET` | `/admin/logs?since=&limit=` | log lines not yet seen, bounded ring |
| `GET` | `/admin/logs/stream` | SSE live log tail (kept for shells; the panel polls) |
| `GET` | `/admin/throttles` | live per-account/per-model cooldowns |
| `DELETE` | `/admin/throttles` | lift all cooldowns |
| `GET` | `/admin/quotas` | quota windows reported by the upstream |

`GET /admin/logs` returns `{seq, lines}`; `since` is exclusive and `limit` is
bounded by the 500-line ring. `seq` is the last line returned in this page (or
the current tail when the page is empty), so paging with a small limit never
skips lines. The panel polls `since=seq` from console load, faster while the
diagnostics drawer is open, and stops while the tail is paused or the tab is
hidden. The SSE endpoint remains available for a shell (`curl -N`). Logs are
process-local and bounded; there is no history, download or server-side search.

## Control panel behaviour

The UI is a single page at `/` with no client-side router or sidebar. It has a
top bar (brand, version, API state, language and theme controls, change-password
and sign-out menu), a two-column main area (accounts on the left; API keys,
service settings and a runtime overview on the right), a bottom status strip
(in-flight, failures, cooldowns, latest log line, diagnostics button) and
overlays. Overlay components are accessible modals (`role="dialog"`, focus
trap, Esc/backdrop rules, restored focus); the diagnostics view is a bottom
sheet.

- **Sign-in and passwords**: first-run hint, password error mapping, 429 wait,
  forced password change for a bootstrap password, later password change from the
  top-bar menu, sign-out, and session-expiry return to sign-in. The sign-in form
  has an opt-in “remember this browser” checkbox that stores the session in
  `localStorage` for this browser; the 12-hour lifetime, sign-out, password
  change and a gateway restart still end it, and sign-out clears both stores.
  The password change form validates length (≥12), confirmation and difference
  before calling the server; the server remains authoritative.
- **Accounts**: empty state with device-login/import actions; pending logins
  shown as a strip (continue/cancel) recovered from `GET /admin/login` and
  refreshed by the same five-second poll; rows with state, welfare summary,
  credits, enabled/tasks switches, refresh and overflow menu. An account whose
  model is cooling shows a “model cooling” chip in the row and lists each
  affected model with its remaining window when expanded; a model parked by a
  full upstream quota window shows a “quota exhausted” chip and the affected
  models/reset times in the expanded detail, with the reset shown as a live
  countdown to the remaining wait (the Beijing time stays as secondary
  information; a passed reset reads “resets now” and an unknown instant is
  named). An account-wide cooldown shows its remaining seconds in the state
  chip, ticking every second between the five-second polls; model cooldowns do
  the same. The toolbar's “Refresh all tokens” covers the renew window plus
  credentials the upstream refused or whose expiry is unknown, and the row's
  refresh action always attempts rotation. An account without a refresh token
  shows a “cannot renew automatically” warning in the expanded detail. An
  account in the `login expired` or
  `token expired` state shows a primary “Sign in again” button in the row and a
  matching notice in the expanded detail; the same action is in the overflow
  menu for every account. The
  rows are ordered by priority (highest first) and each row carries a
  drag handle: dragging a block above or below another (or focusing a handle
  and pressing ↑/↓) moves it and saves descending integer priorities (+100 at
  the top to −100 at the bottom, distinct for up to 201 accounts) through
  per-account `PATCH`es. The displayed order updates optimistically, is locked
  until the writes and a fresh accounts read complete, rolls back on failure and
  announces the new position to assistive technology. Expanding a row shows
  UID (copy), realm/client/source, token expiry, last check-in/activity, last
  error, the five daily-routine welfare breakdown, the account's activity tasks
  and credit packages (loaded on demand; per-account packages support an
  explicit refresh). Removing an account asks for confirmation.
- **Add account**: one dialog with device-code and import panes. Device login
  starts explicitly, shows the authorization URL with open/copy controls, polls
  every 1.5 s, backs off up to 10 s and keeps polling through transient
  transport/5xx failures with a warning, and stops on a hard 4xx or terminal
  state; cancel/restart and expiry/failure are reported. Import accepts
  pasted JSON or a `.json` file; the credential is sent only to the gateway and
  cleared from the form. The same dialog handles a targeted re-login: opened
  with an account, it shows only the device-code pane, posts that `uid`, and
  reports success as replacing that account; approving a different account
  reports a mismatch and stores nothing.
- **Activity tasks**: each task-enabled personal China account shows its
  persistent growth-task ledger inside its expanded detail, and the collapsed
  account row carries a compact summary (not checked, none pending, or
  pending/attention counts). Active tasks show reward, progress, deadline, live
  instruction and the automatic/manual/desktop disposition; claimed, expired
  and retired tasks are collapsed into a history group by default. The section
  has one Check tasks button and a last/next scan summary per account. The
  scanner runs every 15 minutes independently of the daily routines and keeps
  discovering new tasks while a night task is deferred; claimed one-time tasks
  stay as history and never regress on a stale scan.
- **Manual welfare**: a dialog selects any subset of the five daily routines and
  whether to claim rewards; it can target one account or every task-enabled
  China account with personal welfare. Results list completed/deferred/failed
  routines, earned credit and errors per account; a restriction hold (429) is
  explained.
  Activity tasks are checked from the account's task section. The request locks
  while running so it cannot be submitted twice. The per-account run action is
  disabled for login-expired, restricted or cooling accounts, and a bulk run
  skips them instead of spending requests on refusals.
- **API keys**: create with an optional label; the complete key is revealed once
  with copy, Base URL and a curl example, and the dialog cannot be dismissed by
  Esc/backdrop. An open API shows a warning; static keys are stated as count-only.
  Revoking asks for confirmation and warns when the last managed key with no
  static key is being revoked (the API stays closed).
  The top-bar chip reads API open while the API is open and API protected once
  a key is configured.
- **Service settings**: pool-mode segmented control (with the binding-clearing
  note), welfare automation switch and model manager. The model manager loads
  the fresh catalogue and the current list, supports search, and saves an
  explicit list or "Show all". Each model shows its input modalities and
  thinking-effort controls (selectable levels with the default and whether
  thinking can be disabled, or a pinned single level) on one line, and its
  context/output limits with tool/reasoning capabilities on the next. The
  header names the catalogue source and fetch time; a bundled fallback shows the
  snapshot date and a warning, and a failed refresh says it is showing the last
  successful list rather than presenting it as fresh. Saved entries that match
  no model in the current catalogue appear in a separate expired section with
  their own checkboxes; unchecking and saving removes them while at least one
  current model remains selected, and with nothing selected the dialog asks for
  a choice instead of clearing the list. Only current-catalogue models count
  toward "selected N of M", and a listed set that happens to cover every
  current model stays listed rather than silently becoming "all". A `prefix*`
  rule is expanded for display and kept while its matches are unchanged.
  Metadata the catalogue omits is not invented.
- **Runtime overview**: a compact card below service settings shows since-start
  chat request and failure counts, input/output token totals, in-flight
  requests (including the panel's own polling), uptime, the busiest models by
  token count and the top accounts by upstream-reported credits used; the top
  four of each are listed and any remaining models/accounts are summed in a
  note below, so nothing is silently dropped. The account tally counts only
  requests attributed to an account, which is why it can be smaller than the
  chat total. The account rows show request count and credits; a `null` credit
  report is shown
  as not reported, never as a zero-cost estimate. It reuses the existing
  5-second stats poll and states that the numbers reset on restart; the route
  breakdown stays in the diagnostics sheet.
- **Pool hold**: the console polls `GET /admin/pool` with the other five-second
  resources. While a restriction wave holds the pool, a warning bar above the
  workspace shows the remaining seconds (ticking every second locally from the
  last poll) and offers “Lift the hold now”, which
  sends `PATCH /admin/pool {"clearRestrictionHold":true}`. The bar disappears
  after the hold expires or is lifted; individual `restrictedUntil` windows
  remain visible on their accounts.
- **Activity & diagnostics**: pause/resume for the log tail, level filter and
  text filter, auto-follow while scrolled to the bottom, overflow notice when the
  ring skipped lines. The right side shows route statistics (with the note that
  the panel's own polling is included), model cooldowns with an inline "lift
  all" confirmation, quota windows (with live reset countdowns), and read-only
  deployment info. Once a section has data, a failed poll shows a stale-data
  notice next to the last known values instead of hiding the error; the top bar
  covers accounts, credits, settings, keys, stats, cooldowns, pool, pending
  logins, the log tail and the one-shot config read, and quotas while the
  diagnostics sheet is open. The retry action refreshes them; settings and API
  key lists are refreshed by their own mutations instead of every five seconds.
- **Theme and language**: the theme control is a three-state system/light/dark
  styled menu stored in `localStorage`; `prefers-color-scheme` changes apply live.
  A blocking `theme-init.js` sets the initial theme and `<html lang>` before
  first paint. Language is Chinese/English, defaulting to the browser language;
  dates use `Intl` fixed to Asia/Shanghai. The mark is an original rounded-square
  yellow cat adapted from the official cat silhouette.

## Embedded serving and assets

`web/` is built by `bun run build` (strict typecheck, then Vite). `build.rs`
watches the frontend sources, fails with an actionable message when Bun or
`web/node_modules` is missing, runs the build, and the Rust crate embeds
`web/dist` via `include_dir!`. `web/dist` and `node_modules` are not committed.
`cargo build`, `cargo test`, `cargo clippy` and the release/image recipes
therefore require Bun and frontend dependencies at build time; the resulting
binary needs neither at runtime.

The embedded routes are merged outside the API's stats, CORS and auth layers:

- `GET /` serves `index.html` with `Cache-Control: no-cache`.
- `GET /theme-init.js` serves the pre-paint bootstrap with `no-cache`.
- `GET /assets/*` serves content-hashed Vite output with
  `Cache-Control: public, max-age=31536000, immutable`.
- Unknown paths are 404; there is no SPA fallback and no `/panel/` route.

Static responses add `X-Content-Type-Options: nosniff`,
`Referrer-Policy: no-referrer` and `X-Robots-Tag: noindex, nofollow`; the shell
also carries the matching robots meta tag and a self-only CSP:
`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline';
img-src 'self' data:; font-src 'self'; connect-src 'self'; base-uri 'none';
form-action 'self'; frame-ancestors 'none'; object-src 'none'`. There are no
external fonts, scripts, analytics or assets. The panel is same-origin, so no
CORS configuration is required for it; `WB_CORS_ORIGINS` remains for other
browser clients.

For development, run `just web-dev` (Vite on `127.0.0.1:5173`) beside
`wb2api serve` (default `127.0.0.1:8788`); Vite proxies `/admin`, `/v1`,
`/models`, `/chat`, `/messages`, `/responses` and `/health` to `WB_DEV_PROXY`
(default `http://127.0.0.1:8788`). The same-origin production path is the
gateway itself. `just web-check` runs `tsc --noEmit`,
`biome ci --error-on-warnings .` and `bun test`; the pure tests cover API
error/session semantics, message-key parity, Beijing formatting and welfare
progress. `just fmt` also formats the console with Biome. Frontend lint
strictness mirrors the backend clippy profile (see [Lint policy](lint-policy.md));
browser checks are manual.

## Not in v1

- No open-API toggle: the existing rule (open only with no static and no managed
  key scope; revoking the last managed key keeps the API closed) is unchanged.
- No admin-key management, key rename/expiry/scopes, static-key listing,
  CORS/global-cap editing or password recovery in the panel; those remain
  deployment configuration or filesystem recovery.
- No server-side theme/language preferences, no multi-page routes, no log
  persistence, export or server-side search.
- No frontend test framework beyond `bun test` for pure logic; no Playwright
  suite in v1.
