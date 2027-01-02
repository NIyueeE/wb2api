# Usage

> English | [简体中文](usage.zh.md)

This page is the operator's path through `wb2api`: start the service, put a
credential in, ask it what it can serve, and call it. Every command and request
below was run end to end while the gateway was being verified — the login, the
catalogue and the API calls against a local stub upstream. The configuration
reference lives in [Architecture](architecture.md).

The service is meant to stay up, so everything an operator can do is an HTTP
route rather than a command. There is exactly one subcommand, `serve`, and its
only arguments are the bind options.

## Start the service

```bash
wb2api serve                       # 127.0.0.1:8788
wb2api serve --host 0.0.0.0 --port 9000
```

```
wb2api: serving 0 account(s) from ./accounts on 127.0.0.1:8788
wb2api: control panel at http://127.0.0.1:8788/
wb2api: API is open — no API key is configured; create one in the control panel or set WB_API_KEYS
wb2api: no admin key configured — the panel signs in with the admin password; set WB_ADMIN_KEYS for automation keys
```

A fresh start needs no configuration file and no environment variables. The
admin password printed below is the bootstrap login; the admin API (the control
panel's backend) then becomes the primary place to add accounts, create API
keys and change the panel preferences. Deployment overrides such as bind
address and CORS origins stay environment/config; see [the panel contract](panel.md).

`--host` and `--port` (or `WB_HOST` / `WB_PORT`) decide where it listens; the
default is the loopback interface, which is what a single-machine deployment
wants and what a public bind must override deliberately.

Two key sets guard the two halves of the surface, and they are deliberately
separate:

| Variable | Guards |
|----------|--------|
| `WB_API_KEYS` | static LLM keys (`/v1/*`); additive with keys created in the panel |
| `WB_ADMIN_KEYS` | `/admin/*` automation keys, for callers that cannot sign in with a session |

```bash
WB_API_KEYS=key-one WB_ADMIN_KEYS=admin-key wb2api serve
```

An API key never opens an admin route, and an admin key never opens a chat: the
two halves have different blast radii — one spends a conversation, the other
imports and retires accounts. With no static or panel-managed API key the LLM
routes are open (fine on a loopback bind, never on a public one); the admin
routes are closed until the password session opens them, which is what the next
section is about.

`Ctrl-C` shuts down cleanly: the HTTP server drains, the welfare loop is
cancelled, and the process prints `wb2api: stopped`.

## Let a browser page call the gateway

The embedded control panel is served by the gateway on its own origin, so it
needs no CORS policy. A separate browser client hosted elsewhere — a dev server,
a static host, sometimes a `file://` page — is a different origin from the
gateway, and a browser refuses to let such a page read a cross-origin answer
unless the gateway says it may. The list of pages that may is configured:

```bash
WB_CORS_ORIGINS=http://localhost:5173,https://panel.example wb2api serve
```

An entry is compared on the whole `scheme://host[:port]`, lowercased, with a
trailing slash ignored — that is what a browser sends and what an operator
copies out of the address bar. `*` covers any origin. An origin that is not
listed gets no policy header at all, so the browser refuses the response itself:

```bash
# the preflight a browser sends before the real request
curl -i -X OPTIONS -H 'Origin: http://localhost:5173' \
  http://127.0.0.1:8788/admin/accounts
```

```
HTTP/1.1 204 No Content
access-control-allow-origin: http://localhost:5173
access-control-allow-methods: GET, POST, PATCH, DELETE, OPTIONS
access-control-allow-headers: Authorization, Content-Type
access-control-max-age: 600
vary: Origin
```

With nothing configured the gateway answers exactly as it did before: same-origin
only, so a fresh install is not quietly turned into a cross-origin API. The
session token travels in the `Authorization` header rather than a cookie, so
allowing an origin lets a page *send* a token it already holds — the same power
a `curl` from that machine has. There is deliberately no `Allow-Credentials`.

## Use the embedded control panel

Open `http://127.0.0.1:8788/` (or the configured bind) after `wb2api serve`
starts. The console is one page compiled into the binary: no static directory,
Bun or Node is needed at runtime. It is bilingual (Chinese/English, defaulting to
the browser language) and has system/light/dark themes (system by default).

- Sign in with the password printed on first start; the first sign-in forces a
  password change, after which the UI returns to sign-in with the new password.
- The Accounts card adds accounts by device-code login or credential import,
  shows pending logins after a reload, and exposes enabled/tasks switches,
  drag-to-order priority, token refresh, removal, credit packages, welfare
  progress and a manual welfare run (selected routines, claim on/off, per
  account or all eligible accounts).
- The API keys card creates one-time-revealed keys, warns while the API is open
  and handles the last-managed-key rule. Service settings change pool mode,
  welfare automation and the advertised-model list.
- The bottom status strip summarizes live counters and the latest log. Its
  **Activity & diagnostics** drawer polls the last 500 log lines (`since=seq`),
  with level/text filters and pause/resume, alongside route statistics, model
  cooldowns (with lift-all), quota windows and read-only deployment info. The
  runtime overview card (requests, tokens, in-flight, uptime, top models and
  accounts by reported credits) sits below service settings. The SSE endpoint
  remains for shells.
- Preferences (theme and language) stay in `localStorage`; the session token is
  memory + `sessionStorage` and is never put in a URL. The sign-in form can opt
  into remembering the session in `localStorage` for this browser.

The panel is built from `web/` with Bun and Vite; `cargo build` and `cargo test`
therefore need the pinned Bun and installed frontend dependencies (`just setup`
handles both), while the compiled binary does not. See [Control panel](panel.md)
for the full contract, design decisions and development workflow
(`just web-dev`, `just web-check`, `just web-build`).

## Sign in

A fresh install has no keys and no password, so the first start mints one:

```
wb2api: no admin password was set, so one was generated. It is shown once:
wb2api:   951737ec04b24a4ebf2a016ae730edd0
wb2api: sign in with POST /admin/session {"password":"…"}, then change it with POST /admin/password
```

It is random (122 bits), it is printed exactly once, and it lives in
`accounts/auth.json` as a PBKDF2-HMAC-SHA256 digest — 600,000 iterations, a
per-password salt, never the password itself. The reference implementation
ships a default password of `admin` instead; a well-known credential on a
port-mapped service is not a control, so this gateway has no default.

The listener is bound before the password is minted, so a failed start (for
example a busy port) never consumes the one-time print. An existing
`accounts/auth.json` that cannot be read or parsed stops startup with an error
instead of being replaced by a fresh password; fix the file or its permissions
and restart. Deleting it intentionally mints a new password.

Exchange it for a session token:

```bash
curl -s -X POST localhost:8788/admin/session \
  -H 'Content-Type: application/json' -d '{"password":"…"}'
```

```json
{"token":"f2cd407ca5a94115…","expiresInSecs":43200,"mustChange":true}
```

The token goes in the `Authorization` header of every later admin call, and
only there. A reloaded panel can check it with `GET /admin/session`, which
answers `{"valid":true,"expiresInSecs":…,"mustChange":true|false}`; when
`mustChange` is true, send the operator to `POST /admin/password` before using
the rest of the panel. A session in a query string leaks through browser history, the
`Referer` header and every proxy access log in the path, so no route accepts
one.

Three properties are worth knowing before a dashboard is built on this:

- **Twelve hours, not seven days.** A dashboard session is not a refresh token;
  the shorter the window, the less a leaked token is worth. The 12-hour lifetime
  is fixed; use an admin key for automation that must outlive it.
- **Nothing survives a restart.** Sessions are process-local by design, so
  restarting the gateway logs every browser out. The password does survive —
  only the tokens die.
- **At most sixteen at once.** A forgotten dashboard cannot lock an operator
  out of their own gateway; the session closest to expiry is evicted instead.

The sign-in form's optional “remember this browser” checkbox stores the same
session token in `localStorage` instead of `sessionStorage`. It does not extend
the fixed 12-hour lifetime, is revoked by a password change like every other
session, and a gateway restart still logs it out. Signing out clears both
stores.

`mustChange: true` means the password in use is still the first-start one. The
gateway repeats the warning on every start while that is true and the bind is
not loopback, because a public bind with an unchanged password is the one
configuration this whole mechanism exists to prevent.

Check a token, or drop one:

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/session
curl -s -X DELETE -H 'Authorization: Bearer <token>' localhost:8788/admin/session
```

Change the password:

```bash
curl -s -X POST localhost:8788/admin/password \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"current":"…","new":"a much longer passphrase"}'
```

The current password is required even for a caller holding an admin key:
changing the door should need the key that is already in it. The only rule on
the new one is length — twelve characters or more — because composition rules
push people towards predictable substitutions, while a passphrase is both easier
to remember and harder to guess. Every session is revoked when the password
changes, so a token issued before it cannot outlive it.

Failed logins are rate-limited as a single global budget: five per rolling
minute, across all clients, and a success clears it. Keying the budget on the
peer address would mean trusting whatever the socket says — or, behind a proxy,
trusting a header an attacker controls. A global budget cannot be walked around
by rotating source addresses. The cost of that choice is that a legitimate
operator who fat-fingers five times waits a minute; the answer is a `429` with
a `Retry-After`, not a silent lockout.

The derivation runs on a blocking thread, so 600,000 PBKDF2 iterations never
occupy an async worker — which matters, because a login is a request like any
other and the gateway keeps serving chats while one is being checked. A wrong
current password on `POST /admin/password` is `401` with its own message, and
every `/admin/*` answer carries `Cache-Control: no-store`.

## Create and manage API keys

API routes accept a static key from `WB_API_KEYS` / `config.json` and any key
created through the panel. A first start has neither and is open on loopback;
after creating the first managed key the API requires one. Managed keys are
stored in `accounts/panel/settings.json` (mode `0600`), listed only as a short
preview, and revoked by id; the complete secret appears once in the creation
answer.

```bash
# list (admin session or admin key)
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/api-keys

# create; the complete key is returned once
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"name":"laptop"}' \
  localhost:8788/admin/api-keys

# revoke by id
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  localhost:8788/admin/api-keys/<id>
```

```json
{"id":"key_…","name":"laptop","key":"wb_…","preview":"wb_abc…9f2c",
 "createdAt":1797444000}
```

Listings answer `{"data":[{"id","name","preview","createdAt"}],"managed":N,
"static":N,"open":false}`. `open` is true only when there are no static keys
and the panel has never managed keys. Revoking the last managed key leaves the
API closed (create a new key or add a static key), rather than silently
reopening it. Static keys and `WB_ADMIN_KEYS` are deployment configuration and
are not listed or revoked here.

## Sign an account in

```bash
curl -s -X POST http://127.0.0.1:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn","platform":"CLI"}'
```

```json
{"state":"st-…","authUrl":"https://copilot.tencent.com/authorize?state=st-…",
 "realm":"cn","platform":"CLI","uid":null}
```

Open that URL in a browser and approve it, then poll the state:

```bash
curl -s -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/login/st-…
```

```json
{"status":"completed",
 "account":{"uid":"demo-uid-0001","nickname":"演示账号","realm":"cn",
            "product":"workbuddy","enabled":true,"tasksEnabled":true,
            "ready":true,"state":"ready"}}
```

`status` is `pending` until the browser finishes, `expired` once the ten-minute
window passes, and `failed` with a reason when the upstream refuses. Nothing is
stored until `completed`, so a login that is started and abandoned leaves the
pool untouched — and `DELETE /admin/login/{state}` abandons one on purpose.

`platform` is the string the upstream records; the stored identity is always the
desktop one (`"product": "workbuddy"`). What decides the outbound identity is the
credential's own `product` field, so a credential edited to `cli` or `vscode` is
dispatched as that client — headers, chat host and body compression included.

A reloaded panel can recover a started login with `GET /admin/login`, which
lists pending `state`, `authUrl`, `realm`, `platform`, the target `uid` (null
for an ordinary add-account login) and `ageSecs`; poll each with
`GET /admin/login/{state}` as above.

To reconnect one existing account, send its `uid` with the login:

```bash
curl -s -X POST http://127.0.0.1:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn","platform":"CLI","uid":"demo-uid-0002"}'
```

That `state` is bound to the account: if the browser approves a different
account the poll answers `{"status":"failed","mismatch":true,...}` and
nothing is stored; it also fails if the account was removed while waiting. A
successful re-login replaces the credential while keeping the operator's
switches, priority, restriction window and welfare progress. The console
exposes the same flow as a “Sign in again” action on an account in the
`login expired` state (and in its overflow menu for any account).

## Add an account without a restart

`POST /admin/accounts` takes the on-disk camelCase shape, so a credential
exported from the desktop client can be posted as-is:

```bash
curl -s -X POST http://127.0.0.1:8788/admin/accounts \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"uid":"demo-uid-0002","nickname":"二号账号","realm":"cn",
       "product":"workbuddy","accessToken":"…","refreshToken":"…",
       "expiresAt":4102444800,"source":"import"}'
```

```json
{"uid":"demo-uid-0002","ready":true,"state":"ready","enabled":true}
```

The account is written to `accounts/<uid>.json` **and** added to the pool the
dispatcher reads, so the next request can use it. Two new conversations after
this import start alternating between the two accounts (one conversation
prefers the account that served its previous turn):

```
POST /v1/chat/completions  Conversation-Id: conv-1
POST /v1/chat/completions  Conversation-Id: conv-2
```

The filename is `<uid>.json` for ordinary ASCII uids. Reserved stems (`auth`,
`config`), uids that need sanitising, and over-long uids use a deterministic
`acct-<hash>.json` name instead, so an imported account can never overwrite the
password or configuration file or collide with another account.

A credential with no `uid` and no readable access token is refused rather than
stored as an empty account. Static `ck_` / `pt_` API keys are refused with a
clear `400`: only device-code or exported OAuth credentials are supported.
On load, a wrong-typed scalar field is coerced when possible instead of
discarding the credential, and duplicate files for one uid keep the newer file
by mtime.

Re-importing or signing in again for an existing uid keeps the operator's
`enabled`, `tasksEnabled`, `priority`, restriction window, credit snapshot,
welfare timestamps and the internal daily `welfare` progress; only the
credential and identity fields are replaced. To enable or disable an account,
use `PATCH`.

## Read and change the pool

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/accounts
```

```json
{"data":[{"uid":"demo-uid-0001","nickname":"演示账号","realm":"cn",
          "product":"workbuddy","enabled":true,"tasksEnabled":true,
          "personalWelfare":true,"ready":true,"state":"ready",
          "expiresAt":4102444800,
          "welfare":{"day":"2026-12-17","done":["checkin"],
                     "attempts":{"travel":{"lastAt":1766000000,
                                           "failures":1,"nextAt":1766000600}}},
          "tasks":{"entries":[{"code":"first_buddy","title":"领取一只 Buddy",
                     "description":"新建 1 个任务并发起对话","reward":300,
                     "target":1,"progress":1,"status":"claimed",
                     "taskType":"single","disposition":"auto","jumpUrl":"",
                     "validStart":null,"validEnd":null,"locked":false,
                     "present":true,"firstSeenAt":1766000000,
                     "lastSeenAt":1766000900,"claimedAt":1766000100}],
                   "scan":{"lastAt":1766000000,"lastOk":true,
                           "nextAt":1766000900,"failures":0,"lastError":""}}},
         {"uid":"demo-uid-0002","nickname":"备用账号","realm":"cn",
          "product":"workbuddy","enabled":true,"tasksEnabled":true,
          "personalWelfare":true,
          "ready":false,"state":"login expired — sign in again with POST /admin/login",
          "expiresAt":4102444800,
          "welfare":{"day":"","done":[],"attempts":{}},
          "tasks":{"entries":[],"scan":{"lastAt":0,"lastOk":false,
                                         "nextAt":0,"failures":0,
                                         "lastError":""}}}]}
```

The listing never carries a token: it has to be safe to log and to hand to a
browser. `welfare` is a read-only summary of the account's persisted Beijing-day
progress (the internal block also stored on its credential file): `day` is the
date it belongs to, `done` lists the five daily routines that finished, and
`attempts` maps a daily routine to its last attempt, consecutive failures and
next retry instant. `personalWelfare` says whether the account has the personal
(non-enterprise, non-static-key) China welfare system. `tasks` is the activity
ledger with its `entries` and `scan` state; `entries` is empty on an account
that has never scanned. An account that has never run welfare carries the empty
shape. `state` is the
account's own explanation of why it cannot serve —
`ready`, `disabled`, `access token expired`, `login expired — sign in again
with POST /admin/login`, `cooling down for Ns`, `restricted by upstream for Ns`,
or the explicit rejection of a static `ck_`/`pt_` key. `hasRefreshToken` says
whether the credential can renew itself; an account without one works until its
access token expires and then needs a fresh sign-in, and the console warns about
that in the expanded detail.

Change one in place, without touching the file:

```bash
# keep it out of API dispatch
curl -s -X PATCH http://127.0.0.1:8788/admin/accounts/demo-uid-0002 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"enabled":false}'

# keep it out of the welfare cycle instead
curl -s -X PATCH http://127.0.0.1:8788/admin/accounts/demo-uid-0002 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"tasksEnabled":false}'
```

A disabled account drops out of the rotation on the next request. A new
conversation after this PATCH no longer has `demo-uid-0002` as a candidate:

```
POST /v1/chat/completions  Conversation-Id: conv-3
```

Retire one for good:

```bash
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/demo-uid-0002      # 204, file deleted
```

## Change panel settings

`GET /admin/settings` reads the three preferences the panel owns;
`PATCH /admin/settings` accepts any subset in one atomic save:

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/settings

curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"models":["hy3","glm-5*"],"poolMode":"manual","welfareEnabled":false}' \
  localhost:8788/admin/settings
```

```json
{"models":["hy3","glm-5*"],"poolMode":"manual","welfareEnabled":false}
```

- `models` uses the same entry rules as `/admin/models-config` (exact id or
  `prefix*`, at most 200); an empty list advertises everything.
- `poolMode` is `manual` or `auto`; changing it clears conversation bindings and
  resets the rotation cursor, exactly as `PATCH /admin/pool` does.
- `welfareEnabled` toggles the daily welfare routines immediately.

Panel-saved values persist in `accounts/panel/settings.json` and win over
`WB_MODELS` / `WB_POOL_MODE` / `WB_WELFARE_ENABLED` and `config.json` seeds for
the same field after a restart. The specialized `/admin/models-config` and
`/admin/pool` routes write the same store and remain available for catalogue
preview, pool diagnostics, affinity clearing and the restriction-wave hold.

## Refresh a token

```bash
# one account
curl -s -X POST -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/demo-uid-0001/refresh

# every account that needs it
curl -s -X POST -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/refresh
```

```json
{"ok":true,"uid":"demo-uid-0001","expiresAt":4102444800,"ready":true}
```

The upstream rotates the refresh token on every success (the offline token
slides to 30 days from the refresh while the access token lasts 28 days), so the
returned pair is written back to the file. A refresh that comes back `401`
answers `"ok":false` with `"tokenExpired":true` and records the upstream's
reason in `lastError`; the account is marked `login expired` and stays out of
dispatch and welfare until a successful refresh, a fresh login or an import
replaces the credential.

Renewal is proactive, not only a reaction to a failed call. The minute loop
refreshes every account whose token is within 24 hours of expiry, whether or not
welfare is enabled, and retries a failed attempt after 15 minutes. A request
also renews an already-expired token that still has a refresh token before
choosing an account (at most one attempt per account every five minutes). When
the upstream refuses the credential itself — a JSON `401` on refresh, a `401`
whose `WWW-Authenticate` challenge names `invalid_token`, or a token-less error
envelope whose code or message names an authentication failure — the account is
marked `login expired`, its state records the reason, and it stays out of
dispatch and welfare. A proxy's HTML `401` without that challenge, a
busy/server-style envelope and a `200` refresh answer with neither a token nor
an error code are transient and do not kill the credential. A refused credential
that still has a refresh token is re-checked every six hours (the first check is
due right after startup), so a stale refusal recovers without a manual login;
`POST /admin/accounts/refresh` and the console's “Refresh all tokens” include
refused credentials too. A token whose expiry is unknown is renewed on the same
bounded interval instead of waiting for a `401`. If the rotated pair cannot be
written to disk after a successful refresh, the write is retried; a persistent
failure is logged with the fact that the old refresh token is already consumed
upstream.

## List the available models

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models
```

`/v1/models` (and the unversioned `/models`) answers even when no account can
serve the region, but it prefers one: it asks the upstream's `/v3/config` with a
usable credential, reshapes the answer into `OpenAI` model entries, and caches it
for five minutes.

The catalogue on the wire carries one model list per agent, and the agents
disagree. The gateway takes the `cli` agent's list when there is one and falls
back to the widest other list, because those are the ids a client can actually
call. Per-model metadata is then merged in by id from anywhere in the answer,
which is where `supportsReasoning`, `supportsImages` and the token limits come
from:

```json
{
  "id": "mock-model-a",
  "object": "model",
  "created": 1794236820,
  "owned_by": "workbuddy",
  "name": "Mock A",
  "description": "The stub reasoning model",
  "capabilities": {"reasoning": true, "tool_calls": true, "vision": false},
  "supports_reasoning": true,
  "supports_tool_calls": true,
  "supports_vision": false,
  "input_modalities": ["text"],
  "reasoning_efforts": ["low", "high", "max"],
  "reasoning_default_effort": "high",
  "reasoning_can_disable": false,
  "context_length": 128000,
  "max_output_tokens": 8192
}
```

`input_modalities` is `["text"]` or `["text", "image"]`, derived from the
catalogue's `supportsImages` and `disabledMultimodal`. The reasoning controls
come from the per-model `reasoning` object: `reasoning_efforts` lists the
selectable levels (`supportedEfforts`), `reasoning_default_effort` is the
default, `reasoning_fixed_effort` names a pinned single level when no selectable
list exists (for example the `fast-model` alias's `medium`), and
`reasoning_can_disable` appears when the catalogue names `canDisableThinking`.
A model whose catalogue carries none of these is reported as unknown rather
than guessed.

### What each model costs

The catalogue publishes a credit multiplier per model, as a string like
`x0.34 credits` or `x0.11`. It rides along on every `/v1/models` entry:

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models \
  | grep -A2 deepseek-v4.1-flash
```

```json
{"id":"deepseek-v4.1-flash","credits":"x0.11","creditMultiplier":0.11,"isFree":false}
```

Three keys, and the third one is the one to read carefully:

- `credits` is the upstream's own string, verbatim. If it says something the
  parser cannot read — a phrase rather than a number — that is what you see.
- `creditMultiplier` is that string as a number, or `null` when it carries none.
- `isFree` appears only when a number was read, and is true only for an explicit
  `x0.00`. **A model the catalogue says nothing about has no `isFree` key at
  all**: an unknown rate is not a zero rate, and reporting it as free would
  understate what a request on it costs.

This is the catalogue's figure, not a measurement. It says what the upstream
*charges* per model, not what a given request cost — that number is on the usage
row the upstream returns, and the gateway keeps no ledger of them.

To see the rates as they are *now*, rather than as the five-minute cache last
saw them:

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/models
```

```json
{"realm":"cn","source":"remote","stale":false,
 "fetchedAt":1798859449000,"snapshotDate":"2027-01-02",
 "models":[{"id":"glm-5.3","name":"GLM-5.3","context_length":1000000,
            "max_output_tokens":64000,"vision":true,
            "supports_tool_calls":true,"supports_reasoning":true,
            "input_modalities":["text","image"],
            "reasoning_efforts":["low","high","max"],
            "reasoning_default_effort":"high",
            "reasoning_can_disable":false,
            "credits":"x0.69","creditMultiplier":0.69,
            "isFree":false}],
 "counts":{"models":25,"priced":25,"free":1}}
```

`source` says where the rows came from — `remote` when the upstream has answered
at some point, `bundled` when no remote answer is available for this run and the
cold-start snapshot is serving instead. `stale` is `true` when the latest
refresh attempt failed: with `source: remote` the rows are the last successful
live list and `fetchedAt` is that earlier fetch time, while a bundled answer
dates `fetchedAt` to the day the snapshot was taken. `snapshotDate` names that
day as a plain date so a panel can say how old the fallback is. The snapshot
carries the rates and token limits the live fetch returned, so a cold start can
price as well as name its models; a model whose entry publishes no readable rate
still reports none, never free. `counts` totals the three cases so a panel can
show "25 of 25 models priced" without walking the list.

A rate change takes effect for `/v1/models` within five minutes; `/admin/models`
fetches immediately and, because the catalogue is shared, leaves the fresh
answer in the cache the public route reads.

The same entries also carry the context/output limits, input modalities,
tool-call and reasoning flags from the upstream catalogue (with the bundled
snapshot as the field-level fallback), plus the reasoning controls described
above. The advertised-models dialog shows the input types and the number/list of
thinking levels (with the default and whether thinking can be disabled) on the
first metadata line, and the limits with tool/reasoning flags on the second; it
labels the catalogue source and fetch time. A bundled answer shows the snapshot
date and a warning instead of presenting the snapshot as freshly fetched, and a
failed refresh says it is showing the last successful list. Fields the merged
catalogue cannot supply are omitted rather than guessed.

### Choose which models are advertised

`/v1/models` lists whatever the catalogue holds. To advertise a shorter list —
because a client's picker is easier to read with six entries than with
twenty-five — set one:

```bash
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"models":["glm-5.3","deepseek-v4.1-flash","minimax-m4"]}' \
  http://127.0.0.1:8788/admin/models-config
```

```json
{"models":["glm-5.3","deepseek-v4.1-flash","minimax-m4"],"advertising":"listed",
 "shown":3,"total":25}
```

An entry is an exact model id or a prefix ending in `*`, so `glm-5*` covers the
family without naming every member. `GET` reads the list back, `DELETE` clears it
and advertises everything again. The list is saved in the panel settings file
and wins over `config.json`/`WB_MODELS`, which only seed a fresh deployment; a
restart keeps the panel value.

Two things are worth knowing. A list that matches nothing advertises **nothing**,
so a typo shows an empty picker rather than silently showing everything. And this
is a *display* filter: a model that is not advertised still answers a request
that names it, so hiding one from a picker cannot break a client that already
knows its id.

A saved entry that matches no model in the current catalogue is an expired
selection. It cannot put a model into `/v1/models` — the filter only keeps
catalogue entries — and the dialog lists such entries in a separate expired
section, each with its saved checkbox, instead of hiding them behind a count.
Unchecking one and saving is how it is removed, as long as at least one current
model remains selected; with nothing selected the dialog asks for a choice
rather than clearing the list, because an empty explicit list would mean
"advertise everything" — use "Show all" for that. A fetch never deletes a saved
selection on its own. Only models the catalogue actually holds count toward
"selected N of M". A `prefix*` rule is expanded for display and kept as a rule
while all of its matches stay selected; unchecking one of them saves the
remaining models by id. A listed configuration that happens to have every
current model checked is saved as that listed set rather than silently becoming
"all", so a model the upstream adds later is not advertised unrequested.

`/v1/models` has no standard for capabilities, so the flags are emitted under
every spelling the common clients read (`capabilities`, `abilities`,
`supports_*`, `input_modalities`, …).

When the upstream cannot be reached — a cold start with no network, or no account
that can serve the region — the gateway answers from a bundled snapshot of the
live catalogue (25 ids, taken on 2027-01-02) instead of an empty list, so a
client never concludes "this instance has no models" and gives up. The snapshot
carries the rates, token limits and reasoning controls the live fetch returned,
so a cold start can price and describe its models as well as name them; it is
the catalogue's current list, with the ids it no longer publishes removed. A
live fetch always wins; the snapshot is a floor, not a ceiling.

`GET /admin/config` reports the operator-facing settings this process resolved,
with keys shown as counts rather than values:

```json
{"version":"0.1.5","bind":"127.0.0.1:8788","accountsDir":"./accounts","accounts":1,
 "apiKeys":{"open":false,"static":1,"managed":0},"adminKeys":1,
 "corsOrigins":[],"maxConcurrentChat":8,"poolMode":"auto",
 "welfareEnabled":true}
```

Internal paces, limits and the welfare schedule policy are deliberately absent:
they are not knobs, so the endpoint does not present them as one.

## Call the endpoints

| Route | Family |
|-------|--------|
| `GET /health` | liveness, no credentials |
| `GET /v1/models` | `OpenAI` |
| `POST /v1/chat/completions` | `OpenAI` |
| `POST /v1/messages` | Anthropic Messages |
| `POST /v1/messages/count_tokens` | Anthropic Messages |
| `POST /v1/responses` | `OpenAI` Responses |
| `POST /v1/responses/compact` | `OpenAI` Responses (compaction) |

Each route is also mounted without the `/v1` prefix, so a client configured with
either base URL works. The key goes in `Authorization: Bearer <key>` (the scheme
is matched case-insensitively and quotes are unwrapped) or in `x-api-key`,
`api-key` or `x-auth-token`; every API route accepts all four, so an Anthropic
SDK sending `x-api-key` works as readily as an `OpenAI` client sending a bearer.
Admin routes read only `Authorization`.

A JSON request body is read up to the fixed 16 MiB cap. A larger one answers
`413` and malformed JSON answers `400`, both in the route family's JSON error
shape; authentication is checked before the body, so an unauthenticated caller
gets `401` instead. Up to `WB_MAX_CONCURRENT_CHAT` chats (8 by default) may be in
flight; beyond that a request answers `503` at once rather than queueing.

Non-streaming chat folds the upstream's stream into one object:

```bash
curl -s http://127.0.0.1:8788/v1/chat/completions \
  -H 'Authorization: Bearer key-one' -H 'Content-Type: application/json' \
  -d '{"model":"mock-model-a","messages":[{"role":"user","content":"你好"}]}'
```

```json
{
  "id": "chatcmpl-…",
  "object": "chat.completion",
  "model": "mock-model-a",
  "choices": [{
    "index": 0,
    "message": {"role": "assistant", "content": "Hello from the mock",
                "reasoning_content": "先想一下……"},
    "finish_reason": "stop"
  }],
  "usage": {"prompt_tokens": 11, "completion_tokens": 4, "total_tokens": 15}
}
```

The upstream always answers `stream=true`, so both client paths read the same
wire format. `stream: true` mints one `chatcmpl-wb-*` id per reply — the upstream
has none to offer yet when the first frame goes out — and the usage block is
hoisted into a trailing frame with no `choices`, which is what
`stream_options.include_usage` asks for. The non-streaming fold keeps the
upstream's own id when it sends one:

```
data: {"choices":[{"delta":{"role":"assistant"},…}]}
data: {"choices":[{"delta":{"reasoning_content":"先想一下……"},…}]}
data: {"choices":[{"delta":{"content":"Hello from the mock"},…}]}
data: {"choices":[{"delta":{},"finish_reason":"stop",…}]}
data: {"choices":[],"usage":{"prompt_tokens":11,"completion_tokens":4,"total_tokens":15}}
data: [DONE]
```

The Messages route speaks Anthropic, including `thinking` blocks and the
`end_turn` stop reason:

```bash
curl -s http://127.0.0.1:8788/v1/messages \
  -H 'Authorization: Bearer key-one' -H 'Content-Type: application/json' \
  -d '{"model":"mock-model-a","max_tokens":1024,"system":"You are terse.",
       "messages":[{"role":"user","content":"你好"}]}'
```

```json
{
  "id": "msg_chatcmpl-…",
  "type": "message",
  "role": "assistant",
  "content": [
    {"type": "thinking", "thinking": "先想一下……"},
    {"type": "text", "text": "Hello from the mock"}
  ],
  "stop_reason": "end_turn",
  "usage": {"input_tokens": 11, "output_tokens": 4,
            "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
}
```

Its stream emits the `message_start … message_stop` sequence a Claude client
expects, with one `content_block_start` / `content_block_delta` /
`content_block_stop` triple per block, and `count_tokens` answers with an
estimate rather than a real tokenizer: `{"input_tokens":9}`.

### The Responses API

`POST /v1/responses` is a translation, not a pass-through: the upstream speaks
Chat Completions only. The request's `input` becomes messages, `instructions`
becomes the system prompt, `text.format` becomes `response_format`, and
`reasoning.effort` lands on the field the upstream reads:

```bash
curl -s http://127.0.0.1:8788/v1/responses \
  -H 'Authorization: Bearer key-one' -H 'Content-Type: application/json' \
  -d '{"model":"mock-model-a","instructions":"be terse",
       "input":[{"type":"message","role":"user","content":"你好"}]}'
```

```json
{
  "id": "resp_…",
  "object": "response",
  "status": "completed",
  "model": "mock-model-a",
  "output_text": "Hello from the mock",
  "output": [
    {"type": "reasoning", "status": "completed",
     "summary": [{"type": "summary_text", "text": "先想一下……"}]},
    {"type": "message", "role": "assistant", "status": "completed",
     "content": [{"type": "output_text", "text": "Hello from the mock"}]}
  ],
  "usage": {"input_tokens": 11, "output_tokens": 4, "total_tokens": 15,
            "output_tokens_details": {"reasoning_tokens": 0}}
}
```

Streaming emits the item lifecycle a client stitches its items from — one
reasoning item, one message item, one per tool call — each announced before its
first delta and closed after its last, with a monotonic `sequence_number` on
every frame:

```
event: response.created            → response.in_progress
event: response.output_item.added  (reasoning, output_index 0)
event: response.reasoning_summary_part.added / …text.delta
event: response.output_item.added  (message, output_index 1)
event: response.content_part.added / response.output_text.delta
event: response.reasoning_summary_text.done / …part.done
event: response.output_item.done   (reasoning)
event: response.output_text.done / response.content_part.done
event: response.output_item.done   (message)
event: response.completed          (response.output carries every item)
```

The `response.completed` envelope includes the same full `output` list a
non-streaming turn returns, so a client that reads only the terminal event does
not see an empty response. A turn that produced reasoning but no text or tool
call ends in `response.failed` with `empty_reasoning_only` for the client to
retry; a length stop remains `incomplete` with `max_output_tokens`.

Behaviours worth knowing before building on it:

- **The gateway stores no response state.** A turn carrying
  `previous_response_id` is answered `400` with that reason rather than being
  served with the context quietly missing — the one exception is
  `/v1/responses/compact`, which asks for a handoff summary instead of a
  continuation and therefore has nothing to replay.
- **Compaction returns a compaction item.** A `/v1/responses/compact` turn (or a
  `compaction_trigger` input) answers with one `{"type":"compaction"}` item in
  `output`; its `encrypted_content` is the gateway's own opaque base64 summary.
  Sending that item back in `input` replays the summary as a system message.
- **Namespace tools are flattened.** A client that declares
  `{"type":"namespace","name":"db","tools":[…]}` has those calls sent upstream as
  `db__query`, because the upstream only understands flat functions; the call is
  renamed back to `query` with `"namespace":"db"` on the way out, and the
  response echoes the tool list the client actually sent. Replayed calls carrying
  `namespace` are flattened the same way.
- **Custom tools are downgraded and restored.** A `{"type":"custom"}` tool is
  offered upstream as a function with a single string `input`; a call to it comes
  back as `custom_tool_call` with the raw payload in `input`, and a replayed
  `custom_tool_call`/`custom_tool_call_output` pair is accepted. `agent_message`
  and compaction items in the input are replayed too, and image parts survive
  history replay.
- **Reasoning history is replayed where it belongs.** `reasoning` items attach to
  the assistant turn they explain; a trailing reasoning item attaches to the
  preceding assistant turn; a user or tool turn in between does not inherit it.
  Inline `reasoning_content` and `tool_calls` on a message item are preserved.

A request that cannot be served is answered in the vocabulary of the route it
came in from, so a client's own error parser keeps working. With no usable
account:

```json
{"error":{"code":null,
          "message":"no usable account: no usable cn account (3 of 3 loaded): demo-uid: disabled; …",
          "type":"server_error"}}
```

## How the queue picks an account

Dispatch filters to enabled accounts that can serve China right now (not
restricted, not cooling, token valid, and not ruled out by a model cooldown or a
full quota window). One account may hold two requests at a time
(`MAX_IN_FLIGHT_PER_ACCOUNT`); when every eligible account is busy the request
waits asynchronously up to 20 seconds before failing, because a busy pool is a
transient state rather than a configuration error.

### Session stickiness and the two ordering modes

A conversation's warm account comes first. Each conversation remembers its last
three accounts for two hours (at most 5,000 conversations); the most recent one
wins whenever it is eligible and has a free slot, regardless of its priority or
credit expiry. If it is not available, the next remembered account is tried
before any cold choice. That is what lets the upstream prompt cache survive
across turns and saves credits. The conversation key is the `x-conversation-id`
/ `x-session-id` headers (and their `conversation-id` / `session-id` spellings),
`x-claude-code-session-id` / `x-deepseek-harness-session-id`, the payload's or
`metadata`'s `conversation_id` / `session_id`, or `prompt_cache_key`; with none
of those, it is derived from the first system message, the first user message
and the first assistant reply. The key can change once when that first reply
arrives, then stays stable for the rest of the conversation; even two
conversations with the same opening line stop sharing an account after that
reply. A failed account is demoted, not forgotten.

When no remembered account can serve, the pool applies one of two modes to new
conversations:

- **`auto` (default)** drains expiring credits first. Ready accounts are ordered
  as:
  1. spendable credits with the earliest known expiry (soonest absolute
     deadline first);
  2. unknown — no snapshot, or a legacy empty snapshot — so the account is used
     while the background sweep learns its balance;
  3. spendable credits with no parseable expiry (permanent grants);
  4. known-empty accounts.
  `priority` only breaks ties inside the same expiry (or the same unknown /
  permanent band), and accounts with the same expiry and priority round-robin.
  Known-empty accounts are **not** used while any non-empty candidate exists:
  if the funded accounts are merely busy, the request waits for a slot (up to
  20 seconds) instead of spending a request on an empty one.
  When every candidate is known-empty, they are used with the normal stickiness
  and ordering.
- **`manual`** uses the operator's [`priority`](#read-and-change-the-pool): the
  highest priority band with a free account wins, accounts inside the band
  round-robin, and a lower band is reached only when every account above it is
  at its in-flight limit. `priority` is clamped to ±100 and defaults to 0.

Both modes share the same eligibility, in-flight and stickiness rules. A manual
priority change therefore affects the next new conversation immediately, while
an existing conversation keeps its warm account until its binding expires or the
account becomes unusable. To force every conversation onto the new order, clear
the bindings.

Auto mode reads the credit snapshot stored on each credential. The background
loop checks each enabled, non-restricted account while `auto` is active: a
missing snapshot, or one older than the fixed 12-hour interval, is refreshed,
while a fresh one is left alone. A newly added account is therefore picked up on
the next tick; failed attempts retry after at most 15 minutes. Accounts are
spaced by the fixed one-second upstream pace and share a lock with
`POST /admin/credits`. A `402` response also parks the failed account for 60
seconds, rotates the request to another account, and refreshes that account's
snapshot in the background, so auto ranking corrects a stale balance promptly.
Ranking recomputes each package's expiry from its stored deadline, so a package
that lapsed after the last snapshot is not treated as spendable.

The mode, its configured default and the effective order are visible without
guessing:

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/pool
```

```json
{"mode":"auto","modes":["manual","auto"],"sessionBindings":2,
 "restrictionHoldSecs":null,
 "accounts":[
   {"uid":"demo-uid-0001","priority":0,"fundingTier":"expiring","expiresAt":1797200000},
   {"uid":"demo-uid-0002","priority":50,"fundingTier":"unknown","expiresAt":null},
   {"uid":"demo-uid-0003","priority":0,"fundingTier":"permanent","expiresAt":null},
   {"uid":"demo-uid-0004","priority":100,"fundingTier":"empty","expiresAt":null}]}
```

`accounts` lists the ready accounts in the order the current mode ranks them
(known-empty accounts appear at the end; auto skips them while a non-empty
candidate exists). Switch mode (saved to panel state and applied live) or drop
bindings with:

```bash
curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"mode":"manual"}' \
  localhost:8788/admin/pool

curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"clearAffinity":true}' \
  localhost:8788/admin/pool

curl -s -X PATCH -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"clearRestrictionHold":true}' \
  localhost:8788/admin/pool
```

A mode change clears all conversation bindings (so the new policy is not
diluted by warm conversations) and resets the rotation cursor; the response
reports `changed`, `affinityCleared`, `restrictionHoldCleared` and the remaining
`sessionBindings`/`restrictionHoldSecs`. `clearRestrictionHold` is the operator
escape hatch for the 30-minute wave hold; it does not clear the per-account
`restrictedUntil` windows. While the hold is active, the scheduled welfare cycle
and the automatic credit sweep skip their passes as well, and manual welfare
answers `429`, so background traffic does not keep hitting the accounts in the
wave. The console polls this route and shows an active hold
as a warning bar with the same clear action. A mode change is saved in the panel settings file
and survives a restart; `WB_POOL_MODE` (`manual` or `auto`, default `auto`) and
`pool_mode` in `config.json` only seed a deployment before the panel saves one.

In the control panel, priority is an account-block order: drag a row by its
handle (or focus the handle and press ↑/↓), with the top row highest. Each drop
rewrites the integer priorities descending from +100 at the top to −100 at the
bottom (distinct for up to 201 accounts); the order is saved optimistically and
rolled back if a write fails. Automation can still set one account's value over
HTTP:

```bash
curl -s -X PATCH localhost:8788/admin/accounts/demo-uid-0001 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"priority":50}'
```

That value lands in the credential file; in manual mode it decides new
conversations, and in auto mode it is only a tie-breaker inside the same expiry
band.

A request that fails moves to the next account, so one throttled credential
never fails a whole turn — up to `MAX_ATTEMPTS` (4) tries. A `401` refreshes the
token once (serialised per account, and skipped if another request already
refreshed it) and retries the same account before rotating away. A failed
account is parked for 60 seconds and the reason recorded on the file, which is
what `/admin/accounts` then shows. If that refresh proves the credential dead,
the account is removed from rotation and, when no other account can serve, the
client gets a `401` naming the account. A host with no network path is treated
as this machine's problem, not the account's, so it does not park anything.

A `403` with the upstream's account-restriction code (`11140`) is different: the
credential is parked for two hours and the request is **not** rotated to another
account, because retrying the same request across the pool is how one
restriction becomes a wave. Two distinct accounts restricted within 15 minutes
pause dispatch for 30 minutes; a `403` with any other body is passed back as a
request error without parking the account. The same rule is what makes
`400` / `404` / `405` / `413` / `415` / `422` cheap to answer: those are the
caller's mistake, not the credential's.

A `402` is account-scoped: that account is parked for 60 seconds, the request
rotates to the next account, and its credit snapshot is refreshed in the
background. Only when every attempt ends in `402` does the client receive a
`402` with OpenAI error type/code `insufficient_quota` (Anthropic type
`rate_limit_error`).

### A rate limit is about a model, not an account

A `429` is the one failure that is *not* recorded as an account failure. The
upstream refuses one model on one account while every other model on that same
account keeps working, so parking the whole account would take a healthy
credential out of the rotation for models that were never limited — and it would
do so only after a request had already been spent to discover the limit.

Instead a `429` records a **model cooldown**: that account, that model, until the
window lapses. The window is the upstream's own `Retry-After` when it sends one
and 60 seconds when it does not, clamped to six hours so a malformed header
cannot park a model for a day. A success through the same account and model
lifts it immediately, because that is the upstream saying the limit is gone.

The dispatcher consults the registry *before* it leases an account:

- An account already cooling this model is skipped, not tried — the request goes
  to an account that can serve it instead of failing first and rotating
  afterwards.
- When **every** account of the region is cooling the same model, nothing can
  serve it and the answer is a `429` with a `Retry-After` straight away, without
  spending a single upstream call. Four requests that each come back refused
  would only tell the client what it could have been told for free.

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/throttles
```

```json
{"data":[{"uid":"demo-uid-0001","model":"glm-5.3","expiresAt":1766000119,"secondsLeft":119}],"count":1}
```

The route reads the same registry the dispatcher consults, so it shows the
windows dispatch is acting on. A window installed from a header the upstream
later changed its mind about can be lifted without a restart. The same rows
travel as each account's `modelCooldowns` on `GET /admin/accounts`, and the
console shows them next to that account without marking the whole credential
unavailable. A quota window the upstream declared full travels with the same
account as `modelQuotas`, so dispatch skipping that model is visible too. A
window whose reported reset instant is missing or already past is dropped, and a
later report for the same account and model replaces a stale full row; the
console counts the remaining wait down every second (and names an unknown reset
instant instead of showing a clock):

```bash
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  localhost:8788/admin/throttles                        # {"lifted":2}
```

The cost of lifting is one wasted request per model the next time each is
called, which is cheaper than a restart and far cheaper than a model that stays
parked for hours.

Cooldowns and quota windows are process-local and deliberately not persisted:
a restart can spend one more request on a model that was still cooling, which
is cheaper than writing a file for every window. The long-lived account
restriction (`restrictedUntil`) is the exception and is persisted in the
credential file. The reference's persistent quota-window file and active
window probe are not ported.

### What the upstream says about a model's quota

Every answer carries a `quota` block naming the share of the window's allowance
already spent and the instant it comes back — the one rate-limit signal that
costs nothing to have, because it rides along on a response that was happening
anyway:

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/quotas
```

```json
{"count":2,"full":0,"data":[
 {"uid":"demo-uid-0001","model":"glm-5.3","percent":0.0,
  "resetAt":1794312646,"resetIso":"2026-11-10 12:10:46","secondsLeft":17146,
  "full":false,"seenAt":1794295498}]}
```

Each model has its own window: two models called minutes apart reported reset
instants hours apart. Dispatch reads this before it leases an account, and a
window the upstream has declared **full** is treated as the refusal it is — the
model is not tried until the window resets, and the client gets a `429` with a
`Retry-After` naming that instant. A window that is merely *high* is not acted
on: the upstream has not said the model is unavailable, and refusing a request it
would have served would be this gateway inventing a limit.

A model the upstream has never described a window for is absent rather than
zero — an unknown share is not an empty one.

## Read the credit balance

```bash
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/credits
```

```json
{
  "balance": 320.5,
  "unit": "credit",
  "accounts": 1,
  "accountsWithCreditData": 1,
  "updatedAt": 1794244477,
  "updatedIso": "2026-11-09 17:14:37",
  "data": [{
    "uid": "demo-uid-0001", "nickname": "演示账号", "realm": "cn",
    "remain": 320.5, "used": 879.5, "size": 1200.0,
    "isPaidUser": false, "enterprise": false, "packages": 2,
    "earliestExpiring": null
  }]
}
```

This route reads the snapshot already on the credential and sends nothing
upstream: a balance widget may poll it often, and each refresh would spend a
billing request per account. An account whose snapshot has never been taken
stays unknown — `balance: null` with `accountsWithCreditData: 0` — rather than
being reported as a zero balance.

An API client can read the same aggregate under its own key, on
`/v1/balance-summary`:

```bash
curl -s -H 'Authorization: Bearer key-one' localhost:8788/v1/balance-summary
```

```json
{"balance":320.5,"unit":"credit","realm":"cn","accountsEnabled":1,
 "accountsWithCreditData":1,"updatedAt":1794244477}
```

The aggregate only: a caller holding a chat key has no business learning which
account served it, so no per-account rows travel on that route. It counts only
`enabled` accounts, so a retired account's stale balance is not offered as
spendable. Refresh it the same way, with `POST /admin/credits`.

To take or renew the snapshots:

```bash
curl -s -X POST -H 'Authorization: Bearer <token>' localhost:8788/admin/credits
```

```json
{"busy": false, "refreshed": 1, "failed": 0, "balance": 320.5}
```

The sweep walks eligible accounts with the same pause the welfare loop uses;
skipped accounts cost no pause. One sweep already in flight is reported as
`busy: true` and answered immediately with the current snapshots, rather than
queuing a second sweep behind it. It attempts an expired
token when a refresh token is present, so one billing `401` can recover the
credential; a cycle that earns credits refreshes that account's snapshot before
returning, so the balance route is not stale after the routine that changed it.

While auto mode is active, the background loop runs the same per-account check
for snapshots missing or older than 12 hours, with failures retried sooner. It
shares the sweep lock, so `POST /admin/credits` during a background sweep answers
`busy: true` with the current snapshots. Manual mode does not sweep in the
background; switching from manual to auto resumes it on the next tick.

### What the balance is made of, and when it lapses

```bash
curl -s -H 'Authorization: Bearer <token>' \
  'localhost:8788/admin/credits/demo-uid-0001'
```

```json
{
  "ok": true,
  "uid": "demo-uid-0001",
  "credits": {
    "remain": 320.5, "used": 879.5, "size": 1200.0,
    "usedPercent": 73.29, "remainPercent": 26.71,
    "isPaidUser": false, "enterprise": false,
    "earliestExpiring": null,
    "packages": [
      {"name": "免费包", "packageCode": "free-001", "remain": 320.5,
       "used": 679.5, "size": 1000.0, "unit": "credits",
       "grantReason": "官方活动发放", "state": "active",
       "daysLeft": null, "isExpired": false,
       "expireTime": "2034-11-30 00:00:00"},
      {"name": "体验包", "packageCode": "trial-001", "remain": 0.0,
       "used": 200.0, "size": 200.0, "unit": "credits",
       "state": "expired", "daysLeft": -8.7, "isExpired": true,
       "expireTime": "2026-11-01 00:00:00"}
    ],
    "updatedAt": 1794244477, "updatedIso": "2026-11-09 17:14:37"
  }
}
```

`state` is one of `active` (the upstream is drawing from it), `available`
(credits left, not being drawn), `used_up` or `expired`. The packages are
ordered for reading: in use first, then the ones that lapse soonest, then
whatever has already lapsed.

Four things about expiry are worth knowing before showing this to anyone:

- **`expireTime` is the deduction deadline, not the billing period's end.** The
  upstream reports both, and for a free package they can be eight years apart —
  the cycle end is only when the meter resets. Reading the cycle end as the
  expiry would report every free account as expiring at the end of the month.
- **`daysLeft: null` means "no expiry worth planning around"**, either because
  the upstream named no deadline or because the one it named is more than 730
  days out. A far deadline still shows its date in `expireTime`.
- **An enterprise account has no personal packages.** Its credit comes from the
  enterprise usage endpoint and is synthesised into one package with
  `enterprise: true`; asking the personal endpoint for one answers `0/0`, which
  reads as "out of credits" rather than "wrong endpoint".
- **`daysLeft` and `isExpired` are flags from fetch time.** Auto ranking
  recomputes each package's deadline against the current clock, and a package
  marked `isExpired: true` with no parsable deadline is still not spendable, so
  ranking and `earliestExpiring` agree. A snapshot where one package list failed
  or was refused is stored as `partial` and cannot replace a detailed one; the
  background scan keeps the list fresh.

`?refresh=1` on the detail route fetches first and shares the sweep lock; without
it the route reads the stored snapshot and sends nothing upstream. An account
with no snapshot answers `credits: null` with `neverRefreshed: true` and a `note`
rather than inventing zeros; request `?refresh=1` or run `POST /admin/credits` to
take one. A refresh that fails keeps the last snapshot and says so — `ok: false`
with the reason and the previous numbers — rather than replacing a usable
balance with zeros.

## Run the welfare cycle

The background loop runs inside `serve`, wakes once a minute, and also does one
due pass at startup. It uses a fixed **Beijing (UTC+8)** clock, independent of
the host or container timezone (a scratch image without tzdata would otherwise
be UTC). There is no hour table and no schedule setting: the scheduler derives
what to run from per-account progress stored in the internal `welfare` block of
the credential file.

Daily scheduling works like this:

- Attempts are allowed from 00:05 to 23:30 Beijing time. The 00:05 guard avoids
  racing the upstream's 00:00 reset; the 23:30 cutoff leaves a margin before the
  next reset.
- The daily routine set is check-in, activity report, cat travel, buddy boxes
  and streak butler. Growth tasks are not a daily routine: they are one-time or
  limited campaigns, so a separate scanner checks them at startup and every 15
  minutes while the attempt window is open (see below).
- The task scanner's state lives with the per-account ledger, not in the daily
  `done` list. A successful scan schedules the next check 15 minutes later; a
  failed scan backs off 5 minutes, 15 minutes, 30 minutes, one hour, then two
  hours; a scan whose only remaining work is the night task keeps its 15-minute
  discovery cadence while waking at the next 23:00 opening when that comes
  sooner. The next-check instant is clamped to the attempt window, so a scan at
  23:25 schedules 00:05 rather than a time the scheduler cannot use. A scan
  runs even when all five daily routines are already done, and a new Beijing
  day does not reset the ledger.
- A routine is due when its Beijing day has not recorded it as done and its
  retry time has passed. At startup, or on any tick, a late process catches up
  immediately instead of waiting for another slot.
- A failed routine retries after 5 minutes, 15 minutes, 30 minutes, one hour,
  then every two hours, until the cutoff. A retry instant that would fall
  outside the 00:05–23:30 window is moved to the next opening (00:05, or 23:00
  for work that would cross the 08:00 night-window close), so a persisted retry
  time is always one the scheduler can act on; a retry crossing 23:30 waits for
  the 00:05 guard. A new Beijing day resets the progress; a missed day is not
  replayed because the upstream has already reset it.
- A success is remembered on the account file across restarts. The upstream is
  still the final truth: routines check their own state or are idempotent, so an
  already claimed reward counts as success rather than a duplicate.
- Token renewal is independent of the welfare pass: the minute loop refreshes a
  token that enters its 24-hour refresh margin even when
  `WB_WELFARE_ENABLED=false`, with a 15-minute retry after a failure and a
  six-hour re-check of a refused credential. That covers every account,
  including one whose task switch is off.
- Each account is staggered by two seconds and upstream calls are spaced by the
  fixed one-second anti-bot gap.

The one real upstream clock window is the night-only `black_cat` growth task:
it only counts between 23:00 and 08:00 Beijing time. Growth still runs for its
ordinary tasks during the day; when only night-only work remains outside that
window, the routine is reported as `deferred`, the scanner keeps looking for
new daytime campaigns every 15 minutes, and it wakes at the next 23:00 opening
to attempt the night task (with the 23:00–23:30 fallback on the same day). A
growth routine that leaves work unclaimed or unfinished is reported as `failed`
and retried with the normal backoff. Deferred is not a failure. The official
[WorkBuddy night-plan page](https://cloud.tencent.com/act/pro/workbuddy)
describes the window as 23:00–next day 08:00 for new conversations on GLM-5.2,
and the growth task card at `/profile/growth-center` states “夜间23点-次日8点，
新建对话并成功使用「GLM-5.2」，每天1次，累计3天”; treating 23:00–23:30 as the
same Beijing day's last chance follows that daily wording.

`WB_WELFARE_ENABLED=false` or `PATCH /admin/settings {"welfareEnabled":false}`
pauses the loop immediately without touching the API; the panel saves that
choice. Re-enabling it the same day catches up from the persisted progress.
Auto mode's credit sweep still follows `WB_POOL_MODE`. Schedule times and retry
constants are internal product behaviour, not settings; trigger a cycle by hand
if you need one outside the daily window.

`tasksEnabled` selects the accounts the cycle may touch; `enabled` controls API
dispatch only, so a dispatch-disabled account can still run its daily welfare
when its task switch is on. Enterprise accounts and static API keys have no
personal welfare system and are skipped. The background loop and a manual
`POST /admin/welfare` share one process-local run lock; manual runs also stagger
their accounts, refresh near-expiry tokens before running, skip accounts the
scheduler would skip (login expired, restricted or cooling) instead of spending
requests on refusals, and refuse an explicit `uid` that is not a personal
task-enabled account or cannot run right now with `400`. A merely expired token
with a refresh token is still renewed first.

The live `GET /v2/activity/growth/tasks` list is the authority on which
campaigns run; `welfare::tasks` keeps the event-building and manual-action
knowledge for known codes and uses its catalogue only as fallback for missing
titles and rewards. Each task's upstream title, target, reward and progress are
used, and campaign validity is enforced: tasks marked `locked`, past
`valid_end`, or before `valid_start` are skipped (locked or expired as done,
not-yet-started with a retry), with the reason in the log. An unknown code is
logged with its title and skipped rather than guessed. Campaigns come and go,
so a code absent from the live list is never run; the static catalogue retains
older codes so a returning campaign keeps its event builder. The
mini-program-only task set is not implemented.

### Growth tasks: automated and manual

The growth routine accepts, lights and claims everything the live list returns
whose progress can be generated from desktop events (for example
`RichMeow_Chat`, `first_buddy`, `chat_5`, expert/team/skill/canvas/template,
library, theme, automation and playbook tasks, and the night-only `black_cat`
inside 23:00–08:00 Beijing). `claim: false` stops before claiming; an already
claimed task is left alone.

**No model calls, and no hard-coded paid models.** Welfare completes growth
tasks by reporting desktop-shaped events to the growth report endpoint; it
never calls a chat/model endpoint, so completing a task spends no credits.
Canvas and expert reports carry `cost: 0`. Generic chat, expert, automation
and desktop-chain events name a zero-credit model resolved from the live
catalogue once per cycle (the bundled free model is the fallback), instead of
fixed possibly billed ids such as `deepseek-v4-flash` or `fast-model`. The
model-specific `Model_chat_GLM5.2` and night-only `black_cat` campaigns name
the model they require, but still only in the report metadata — no model is
invoked. The buddy-box routine spends growth energy, not credits.

**Live metadata before constants.** The task title, instruction, target,
reward, progress and validity window come from the live API and drive the logs.
The expert id is read from the task's deep link (including a nested
`deeplink`) or description before the fallback table, so a moved campaign or a
new `expert_use_*` task can run without a catalogue row. Library, playbook,
skill, theme and template resource values are likewise read from query
parameters in the task link or instruction first, then fall back to the
constants in `welfare::events`. Unknown non-expert codes are logged with their
title and skipped rather than guessed.

Three groups need manual work:

- **Desktop-client actions**: `Buddy_App`, `Buddy_App_QQ` and
  `Buddy_APP_Click`. The gateway may accept them but never fabricates their
  progress; the log names the desktop action and deep link. Do the action in
  WorkBuddy desktop; if upstream then reports it completed, a later growth run
  with claiming enabled can claim it, otherwise claim in WorkBuddy.
- **Real-world actions**: `wb_wechat_oa_subscribe_task`, `wb_finder_follow` and
  `Expert_Philanthropy` need an official-account/video-channel follow through
  WeChat or the WorkBuddy mini-program for 24 hours, or a real donation.
  Their `unforgeable_reason` is set, so the gateway never accepts them or
  fabricates progress. Complete the action in WorkBuddy/WeChat; once the
  upstream reports the task completed, a later growth run with claiming enabled
  claims it automatically.
- **Unknown or retired codes**: an unknown code is logged and left alone while
  incomplete; a code absent from the live list is never run. Once the upstream
  reports an unknown code completed, a later claiming run can claim its reward.
  Add automation only after a campaign returns and its action is verified.

A live read on 2026-12-17 returned four desktop tasks:
`RichMeow_Chat` ("桌面端对话1次", 50 credits, valid until 23:59 Beijing that
day), `first_buddy` ("领取一只 Buddy", 300), `Buddy_APP_Click` ("体验
WorkBuddy「发现应用」", 50, desktop-only) and `wb_finder_follow` ("关注
「腾讯 WorkBuddy」公众号与视频号", 50, manual WeChat action). The first two
and `wb_finder_follow` were already claimed; `Buddy_APP_Click` was accepted but
still needs the desktop action. No new task code appeared in that read; older
catalogue rows absent from it are retired campaigns and are not run.

### Activity task ledger and scanner

`GET /admin/accounts` now includes a top-level `tasks` block for each account:
`entries` and `scan`. `entries` is the persistent account-level ledger: code,
title, instruction, reward, target and progress, upstream status, disposition
(`auto`, `desktop`, `manual` or `unknown`), jump URL, validity window, lock,
presence in the latest scan, first and last seen time, and claimed time.
Claimed records stay as history even after the campaign disappears from the live
list; one-time tasks are never claimed twice, and deleting local state cannot
make the upstream grant them again. `scan` records the last check, next check,
failure count and last error. A claimed task is terminal in both the ledger and
the panel: a stale scan that still reports the pre-claim status cannot regress
its claimed status or progress. Expiry and absence likewise win over manual or
locked presentation, so retired work does not stay in the active count. The
ledger lives inside the account's internal `welfare` block and survives the
Beijing-day reset; the five daily `done`/`attempts` fields no longer include
growth.

The scanner runs at startup and every 15 minutes between 00:05 and 23:30
Beijing time, independently of the five daily routines. `POST /admin/welfare`
with `routine=growth` (the account task section's Check tasks button) triggers
the same scan immediately; the default no-routine request still runs all six
routines for API compatibility, while the panel's daily dialog sends only the
five daily routines. The panel's account detail shows the account's pending,
manual, claimed, expired and retired tasks with reward, deadline and the live
instruction; `GET /admin/accounts` carries the same data. Tasks absent
from the latest scan are marked retired but remain visible as history. The task
list parser requires a successful envelope with a `data.tasks` array: an
application error or malformed answer backs off instead of looking like an
empty list, while a valid empty list is a successful scan that retires missing
campaigns. The panel's Check tasks button shows its own progress indicator;
the shared account busy state only disables the button.

To drive one cycle by hand — outside the daily schedule, or to check what an
account would get:

```bash
# every task-enabled China account with personal welfare, claiming
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{}' \
  http://127.0.0.1:8788/admin/welfare

# just this one
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"uid":"demo-uid-0001"}' \
  http://127.0.0.1:8788/admin/welfare

# report progress, claim nothing
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"claim":false}' \
  http://127.0.0.1:8788/admin/welfare

# one routine of the cycle, not all six
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"routine":"checkin"}' \
  http://127.0.0.1:8788/admin/welfare

# the account task section's immediate growth scan
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' -d '{"routine":"growth"}' \
  http://127.0.0.1:8788/admin/welfare
```

```json
{"data":[{"uid":"demo-uid-0001","ok":true,
          "completed":["checkin"],"deferred":[],"failed":[],
          "earnedCredit":400,
          "logs":["开始为账号 演示账号 运行福利自动化...","签到成功，连签 5 天","…"]}],
 "routines":["checkin"]}
```

A manual claim run writes the same progress, so the scheduler does not repeat
it later that day. `claim: false` skips reward claims: check-in is not sent,
travel claims, blind-box opening and gift/tier/lottery actions are skipped, and
growth tasks stop before claiming. Progress reporting such as activity events,
travel departure and make-up-card use still runs; the routine `done`/`attempts`
progress is not written. A manual run still respects the night window for
`black_cat`.

The manual API still accepts the six-routine sequence — check-in, activity
report, growth tasks, cat travel, buddy boxes, streak butler — and `routine`
names the parts to run, as a comma-separated list (`box,butler`). It exists for
the case where one routine failed and the rest already ran: re-running the whole
cycle would re-spend the gap between every call for work that is done. The names
are `checkin`, `activity`, `growth`, `travel`, `box` and `butler`; an unknown one
is refused with that list rather than falling back to the whole cycle, because a
caller that typed `chekin` wants the check-in and silently running all six would
spend its welfare on the wrong thing. The panel's daily dialog sends only the
five daily routines; the account task section sends `routine=growth`, and the
daily scheduler uses the ledger's scan schedule for growth rather than the daily
`done` list.

One claiming cycle reports the streak, lights and claims the growth tasks, walks
the cat travel, opens the buddy boxes and asks the streak butler, then writes
`lastCheckin`, `lastActivityReport` and the internal `welfare` progress back to
the credential file so the next cycle can tell "already done" from "not yet".
Only personal China accounts with `tasksEnabled` are touched, and every routine
swallows its own errors: one failed task never stops the rest of the cycle. In the
`/admin/welfare` answer, `completed`, `deferred` and `failed` name the routines
that finished, wait for the night window, or need a retry respectively; `ok` is
false only when something failed.

The daily check-in exists only in the China region, and it runs against the
billing host rather than the conversation host. `WB_CN_BILLING_UPSTREAM` can
pin that host, so the routine can also be exercised against a local stub.
Before posting `daily-checkin`, it asks `checkin-activity-status`. It posts only
when `code` is zero, `data.active` is true and `data.today_checked_in` is
literally false. A missing field, a closed activity or an already-checked day
skips the POST instead of repeating the action.

## Read the log

Everything the gateway records — an accepted chat with its model, account prefix,
stream flag and time to admission; an operator action; a welfare cycle; a failed
refresh; a catalogue that could not be reached — is kept in a bounded ring and
served over HTTP, so a panel can show what happened while you were away without
shell access to the host.

```bash
# the lines you have not seen yet, oldest first
curl -s -H 'Authorization: Bearer <token>' \
  'http://127.0.0.1:8788/admin/logs?since=14&limit=20'
```

```json
{"seq":18,"lines":[{"seq":15,"at":1794276925006,"iso":"10:15:25.006",
                    "level":"INFO","target":"wb2api::api::admin",
                    "message":"an operator imported the account demo-uid-0001"}]}
```

`seq` is where to resume from: pass the last one you saw as `since` and you get
only what is new. The ring holds the last 500 lines, so a reader that was away
for an hour sees the most recent 500 and misses the middle — a panel that polls
every few seconds never notices.

The embedded control panel polls `GET /admin/logs?since=seq` from console load
(faster while its diagnostics drawer is open) and shows the tail with
level/text filters and pause/resume. A live tail, for a shell or for an activity
feed that does not want to poll:

```bash
curl -N -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/logs/stream
```

```
event: log
data: 10:15:44.102 INFO wb2api::welfare: [demo-uid-0001] 签到成功，连签 5 天
```

Both routes need the admin credential. `RUST_LOG` decides what lands in the ring
exactly as it decides what reaches the terminal: the default keeps `info` and
above, and raising it to `debug` adds the upstream failures that explain an
empty model list or a credit sweep that refreshed nothing. The gateway never
logs a credential — no log statement names an access or refresh token — so the
tail is safe to hand to a browser once the caller is authenticated.

## Watch the counters

A panel's first question is "is it working?", and the answer is a set of
since-start counters:

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/stats
```

```json
{"uptimeSecs":17,"requests":5,"failures":0,"inFlight":1,
 "routes":{"chat":{"requests":2,"failures":0,"avgMs":21},
           "admin":{"requests":2,"failures":0,"avgMs":1228}},
 "models":{"deepseek-v4-flash":{"requests":2,"promptTokens":18,"completionTokens":6,"creditsUsed":0.84}},
 "accounts":{"demo-uid-0001":{"requests":2,"failures":0,"promptTokens":18,"completionTokens":6,"creditsUsed":0.84}}}
```

`inFlight` is what is happening right now; the rest only grow. `routes` is per
family (`chat`, `messages`, `responses`, `models`, `admin`, `health`, `other`),
`models` is per model a client named, and `accounts` is per account that served
a request — the number to compare against the pool's capacity, because an
account serves at most two requests at a time. `avgMs` is whole milliseconds.
`creditsUsed` is the sum of the `credit` values the upstream returned in usage
blocks for that model or account; it is `null` when no report carried one. The
panel's runtime overview reads the top account rows by reported credits into its
**By account** list.

Four things are deliberately true of these numbers:

- **They are since-start and in memory.** A restart zeroes them, and nothing is
  written to disk, so a panel cannot ask what happened yesterday. Use
  `/admin/logs` for the longer memory.
- **A model row exists only when the upstream reported a usage figure.** A turn
  that produced nothing reports `0/0`, and a row of zeros would read as a
  failure rather than as an empty answer. The account row counts every request
  that reached an account, with or without a usage report.
- **A `5xx` is a failure and a `4xx` is not.** A refused request is a client
  error the gateway answered correctly; `failures` is for when the gateway
  itself broke.
- **Credit use is upstream-reported, not estimated.** A missing `credit` field
  stays `null` rather than becoming a zero, and a reported zero is a genuine
  free turn. The gateway never multiplies tokens by a model rate to fill the
  gap. Streaming credits are read from the raw upstream chunk, because the
  Messages and Responses client conversions do not carry every upstream usage
  field through.

Both tables are bounded at 256 keys. A client chooses the model id it sends, so
an unbounded per-model map would be a memory leak with a friendly name; past
the bound a new key is not admitted, and the request is still counted in the
totals.

## Point a client at the gateway

OpenAI-shaped clients:

```bash
export OPENAI_BASE_URL=http://127.0.0.1:8788/v1
export OPENAI_API_KEY=key-one
```

Claude-shaped clients:

```bash
export ANTHROPIC_BASE_URL=http://127.0.0.1:8788
export ANTHROPIC_AUTH_TOKEN=key-one     # or ANTHROPIC_API_KEY
```

The model ids are the upstream's own, so read them from `/v1/models` rather than
assuming a vendor's naming. The Anthropic SDK sends its key as `x-api-key`, which
the gateway accepts alongside the bearer form.

## Deploying the gateway

Three production deployment paths are supported: Podman Quadlet, Compose, and
the standalone release binary with a systemd user unit. Both container
definitions under `deploy/` pull the published GHCR image directly:
`ghcr.io/niyueee/wb2api:latest` (pin a `vX.Y.Z` tag for production). The image
contains only the static binary and embedded panel, so it needs no Bun, Node or
static directory at runtime.

See [Deployment](deploy.md) for copy-paste commands, persistent accounts
directory permissions (container UID 1000), registry login and package
visibility, health checks, and upgrade/backup notes. The default port is `8788`
and the control panel is served at `/`.

## Verify with a real account

Use an account you own, not a primary account.

1. Start the service and open an admin session, or start it with
   `WB_ADMIN_KEYS` set.
2. Call `POST /admin/login`, open the returned `authUrl` in a browser, approve
   it, and poll `GET /admin/login/{state}` until `status` is `completed`.
3. Read `/v1/models` and choose a model with `isFree: true`. Live validation
   uses only free models; paid models are not used for tests.
4. For API-only checks, start with `WB_WELFARE_ENABLED=false` and — unless you
   specifically want auto mode's background billing sweep — `WB_POOL_MODE=manual`.
   A manual `POST /admin/welfare` is a separate decision: check-in, travel and
   claims change the account.
5. Never put credentials, tokens or admin session keys in the repository,
   documentation or chat. Temporary keys live in the environment. Stop the
   service and remove them after the test.

## Troubleshooting

| Symptom | Cause | Fix |
|---------|-------|-----|
| `no accounts configured — sign in with POST /admin/login first` | the pool is empty | `POST /admin/login`, or import a credential |
| `no usable cn account (2 of 2 loaded): …: access token expired` | the access token lapsed | `POST /admin/accounts/{uid}/refresh`; a `401` means sign in again |
| `…: login expired — sign in again with POST /admin/login` | the upstream refused the credential on refresh (see `lastError` for its own reason, e.g. `code 12153`, `invalid_grant`) | the server re-checks a refused credential every six hours; force it with `POST /admin/accounts/{uid}/refresh`, or reconnect with `POST /admin/login` and that account's `uid` / the row's “Sign in again” action |
| `…: cooling down for 40s` | the last request through that account failed | wait; the reason is on the file |
| `every cn account is busy (2 in flight)` | more concurrency than accounts × 2 for longer than the fixed 20s slot wait | add accounts or reduce concurrency |
| `too many concurrent chat requests (limit N)` | the global chat cap is held by in-flight replies | retry, or raise `WB_MAX_CONCURRENT_CHAT` |
| `413` with `request body exceeds the N byte limit` | the JSON body is over the fixed 16 MiB cap | send less context or use a compact/streaming flow |
| `static API keys (ck_/pt_) are not supported` | an import or refresh used a static platform key | sign in with the device-code flow and use that credential |
| `restricted by upstream for Ns` on an account | the upstream returned `403 / 11140` for that credential | wait for the window; do not rotate the same request across accounts |
| `upstream account restriction in effect; dispatch is paused for Ns` | two accounts were restricted inside 15 minutes and the pool paused itself | wait out the hold; a restart clears the in-memory hold but not the per-account restriction |
| `empty upstream stream` or `empty_reasoning_only` | the upstream returned no usable output | retry the turn; check the model's reasoning level if it keeps spending the whole budget on thinking |
| `401` with `missing or invalid API key` | the client key is not a static key or a panel-managed key | use a key from `/admin/api-keys` (or `WB_API_KEYS`); if the panel has managed keys the API stays closed |
| `401` with `missing or invalid admin credential` | no session, and the key is not in `WB_ADMIN_KEYS` | sign in with `POST /admin/session`, or send the admin key |
| `429` with `too many login attempts` | five wrong passwords inside a minute | wait for the `Retry-After`, then try again |
| `402` with `insufficient_quota` | every attempted account reported insufficient credits | check `/admin/credits` and refresh snapshots; add a funded account or switch to `manual` only if you accept empty accounts |
| auto mode does not prefer the soonest-expiring account | snapshots are missing/stale, the pool is in `manual`, or all candidates are the same/empty | run `POST /admin/credits`, check `/admin/pool`'s `mode` and `fundingTier`; switching back to `auto` resumes the sweep |
| `503` busy while empty accounts appear free | auto mode does not spill to known-empty accounts while any funded candidate exists | wait for a funded slot, add capacity, or use `manual` mode |
| a `PATCH /admin/pool` mode switch is gone after restart | it was saved to an unwritable panel state, or the request was not a successful PATCH | check logs; `PATCH /admin/pool` saves `accounts/panel/settings.json` |
| an environment change to `WB_MODELS`/`WB_POOL_MODE`/`WB_WELFARE_ENABLED` has no effect | panel-saved state wins over environment/config seeds | change the value in the panel, or remove the block from `accounts/panel/settings.json` |
| the API stays closed after revoking the last managed key | revoking every managed key closes the API by design | create a new key, or add a static `WB_API_KEYS` key |
| `/admin/welfare` lists `"deferred":["growth"]` | only the night task remains and the 23:00–08:00 Beijing window is closed | discovery keeps scanning every 15 minutes and the night task runs at the next 23:00 opening; this is not a failure |
| a welfare routine has not succeeded before the day ends | retries reached the internal 23:30 Beijing cutoff | progress resets on the next Beijing day; a manual run can still try immediately |
| `401` with `the current password is wrong` when changing the password | the current-password field does not match | send the password that currently opens the session |
| `400` with `invalid JSON body` | the request body was not valid JSON | check the body; the error names the parse failure |
| the startup says a password was generated and you missed it | the one-time print scrolled past | delete `accounts/auth.json` and restart; a new one is minted |
| `/v1/models` lists ids you did not expect | the bundled snapshot is answering | the upstream fetch failed; check the network and that an account is `ready` |
| `/admin/accounts` is empty after an import | the import was refused | the answer says why; a credential with no uid is rejected |
| `check this machine's network` in a `503` | no route to the upstream host | fix the network; the account is not parked |
| `500 io error: Permission denied` in a container | the bind-mounted accounts directory is not writable | `--userns=keep-id`, or copy the directory in |
| a browser page gets no answer, and the console names `CORS` | the page's origin is not in `WB_CORS_ORIGINS` | add `scheme://host[:port]` and restart; an unlisted origin gets no policy header |
| the panel sees `401` on every `/admin/*` call after a while | the fixed 12-hour session expired | sign in again; use an admin key for automation that must outlive the session |
| `/admin/logs` stops at an older line | the ring kept only the last 500 lines | poll with `since=`, or watch `/admin/logs/stream` instead |
