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
wb2api: no API key configured — the gateway is open; set WB_API_KEYS to close it
wb2api: no admin key configured — /admin/* needs a session; set WB_ADMIN_KEYS to allow keys
```

`--host` and `--port` (or `WB_HOST` / `WB_PORT`) decide where it listens; the
default is the loopback interface, which is what a single-machine deployment
wants and what a public bind must override deliberately.

Two key sets guard the two halves of the surface, and they are deliberately
separate:

| Variable | Guards |
|----------|--------|
| `WB_API_KEYS` | the LLM routes (`/v1/*`) |
| `WB_ADMIN_KEYS` | the operator routes (`/admin/*`), for automation that cannot log in |

```bash
WB_API_KEYS=key-one WB_ADMIN_KEYS=admin-key wb2api serve
```

An API key never opens an admin route, and an admin key never opens a chat: the
two halves have different blast radii — one spends a conversation, the other
imports and retires accounts. With neither set the LLM routes are open (fine on
a loopback bind, never on a public one) and the admin routes are closed, which
is what the next section is about.

`Ctrl-C` shuts down cleanly: the HTTP server drains, the welfare loop is
cancelled, and the process prints `wb2api: stopped`.

## Let a browser page call the gateway

A control panel is a separate origin from the gateway almost by definition — a
dev server, a static host, sometimes a `file://` page — and a browser refuses to
let such a page read a cross-origin answer unless the gateway says it may. The
list of pages that may is configured:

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

Exchange it for a session token:

```bash
curl -s -X POST localhost:8788/admin/session \
  -H 'Content-Type: application/json' -d '{"password":"…"}'
```

```json
{"token":"f2cd407ca5a94115…","expiresInSecs":43200,"mustChange":true}
```

The token goes in the `Authorization` header of every later admin call, and
only there. A session in a query string leaks through browser history, the
`Referer` header and every proxy access log in the path, so no route accepts
one.

Three properties are worth knowing before a dashboard is built on this:

- **Twelve hours, not seven days.** A dashboard session is not a refresh token;
  the shorter the window, the less a leaked token is worth.
  `WB_ADMIN_SESSION_TTL_SECS` moves it.
- **Nothing survives a restart.** Sessions are process-local by design, so
  restarting the gateway logs every browser out. The password does survive —
  only the tokens die.
- **At most sixteen at once.** A forgotten dashboard cannot lock an operator
  out of their own gateway; the session closest to expiry is evicted instead.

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
other and the gateway keeps serving chats while one is being checked.

## Sign an account in

```bash
curl -s -X POST http://127.0.0.1:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn","platform":"CLI"}'
```

```json
{"state":"st-…","authUrl":"https://copilot.tencent.com/authorize?state=st-…",
 "realm":"cn","platform":"CLI"}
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
dispatcher reads, so the next request can use it. Two consecutive chats after
this import alternate between the two accounts:

```
POST /v2/chat/completions  X-User-Id: demo-uid-0001
POST /v2/chat/completions  X-User-Id: demo-uid-0002
```

A credential with no `uid` and no readable access token is refused rather than
stored as an empty account.

## Read and change the pool

```bash
curl -s -H 'Authorization: Bearer <token>' http://127.0.0.1:8788/admin/accounts
```

```json
{"data":[{"uid":"demo-uid-0001","nickname":"演示账号","realm":"cn",
          "product":"workbuddy","enabled":true,"tasksEnabled":true,
          "ready":true,"state":"ready","expiresAt":4102444800}]}
```

The listing never carries a token: it has to be safe to log and to hand to a
browser. `state` is the account's own explanation of why it cannot serve —
`ready`, `disabled`, `access token expired`, `login expired — sign in again
with POST /admin/login`, or `cooling down for Ns`.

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

A disabled account drops out of the rotation on the next request, which is the
observable difference:

```
POST /v2/chat/completions  X-User-Id: demo-uid-0002   ← before
POST /v2/chat/completions  X-User-Id: demo-uid-0001   ← after
POST /v2/chat/completions  X-User-Id: demo-uid-0001
```

Retire one for good:

```bash
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  http://127.0.0.1:8788/admin/accounts/demo-uid-0002      # 204, file deleted
```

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

The upstream rotates the refresh token on every success, so the returned pair is
written back to the file. A refresh that comes back `401` answers
`"ok":false` with `"tokenExpired":true` and marks the credential dead: only a
fresh login recovers it.

## List the available models

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models
```

`/v1/models` (and the unversioned `/models`) answers even when no account can
serve the region, but it prefers one: it asks the upstream's `/v3/config` with a
usable credential, reshapes the answer into `OpenAI` model entries, and caches it
for `WB_MODELS_CACHE_TTL_SECS` (300 by default).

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
  "context_length": 128000,
  "max_output_tokens": 8192
}
```

### What each model costs

The catalogue publishes a credit multiplier per model, as a string like
`x0.34 credits` or `x0.11`. It rides along on every `/v1/models` entry:

```bash
curl -s -H 'Authorization: Bearer key-one' http://127.0.0.1:8788/v1/models \
  | grep -A2 deepseek-v4-flash
```

```json
{"id":"deepseek-v4-flash","credits":"x0.11","creditMultiplier":0.11,"isFree":false}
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
{"realm":"cn","source":"remote","fetchedAt":1794278917000,
 "models":[{"id":"glm-5.3","credits":"x0.34 credits","creditMultiplier":0.34,
            "isFree":false}],
 "counts":{"models":27,"priced":19,"free":0}}
```

`source` says where the answer came from — `remote` when the upstream answered,
`bundled` when it did not and the cold-start snapshot is serving instead. The
bundled snapshot carries no rates, so a gateway answering from it reports every
model as unpriced; that is the honest answer, not a gap to fill with guesses.
`counts` totals the three cases so a panel can show "19 of 27 models priced"
without walking the list.

A rate change takes effect for `/v1/models` within `WB_MODELS_CACHE_TTL_SECS`;
`/admin/models` fetches immediately and, because the catalogue is shared, leaves
the fresh answer in the cache the public route reads.

### Choose which models are advertised

`/v1/models` lists whatever the catalogue holds. To advertise a shorter list —
because a client's picker is easier to read with six entries than with
twenty-seven — set one:

```bash
curl -s -X POST -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"models":["glm-5.3","deepseek-v4-flash","hy3"]}' \
  http://127.0.0.1:8788/admin/models-config
```

```json
{"models":["glm-5.3","deepseek-v4-flash","hy3"],"advertising":"listed",
 "shown":3,"total":27}
```

An entry is an exact model id or a prefix ending in `*`, so `glm-5*` covers the
family without naming every member. `GET` reads the list back, `DELETE` clears it
and advertises everything again. This route changes the running process only;
a restart reloads `advertised_models` from `config.json` or `WB_MODELS`. The
environment value wins at startup.

Two things are worth knowing. A list that matches nothing advertises **nothing**,
so a typo shows an empty picker rather than silently showing everything. And this
is a *display* filter: a model that is not advertised still answers a request
that names it, so hiding one from a picker cannot break a client that already
knows its id.

`/v1/models` has no standard for capabilities, so the flags are emitted under
every spelling the common clients read (`capabilities`, `abilities`,
`supports_*`, `input_modalities`, …).

When the upstream cannot be reached — a cold start with no network, or no account
that can serve the region — the gateway answers from a bundled snapshot of the
live catalogue (17 ids, taken on 2026-11-10) instead of an empty list, so a
client never concludes "this instance has no models" and gives up. The snapshot
carries the rates and token limits the live fetch returned, so a cold start can
price its models as well as name them — and the one model the catalogue
published no rate for is reported as unknown, never as free. A live fetch always wins;
the snapshot is a floor, not a ceiling.

`GET /admin/config` reports the settings this process resolved, with the keys as
counts rather than values:

```json
{"bind":"127.0.0.1:8788","accountsDir":"./accounts","apiKeys":1,"adminKeys":1,
 "maxConcurrentChat":8,"modelsCacheTtlSecs":300,
 "welfare":{"enabled":true,"gapSecs":1.0,"checkinHours":[0,8],"travelHours":[1,9],
            "keepaliveHours":[2],"catHours":[1]}}
```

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
either base URL works. The key goes in `Authorization: Bearer <key>`; the
Anthropic routes also accept `x-api-key` with an `anthropic-version` header.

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
event: response.completed
```

Two behaviours are worth knowing before building on it:

- **The gateway stores no response state.** A turn carrying
  `previous_response_id` is answered `400` with that reason rather than being
  served with the context quietly missing — the one exception is
  `/v1/responses/compact`, which asks for a handoff summary instead of a
  continuation and therefore has nothing to replay.
- **Namespace tools are flattened.** A client that declares
  `{"type":"namespace","name":"db","tools":[…]}` has those calls sent upstream as
  `db__query`, because the upstream only understands flat functions; the call is
  renamed back to `query` on the way out, and the response echoes the tool list
  the client actually sent.

A request that cannot be served is answered in the vocabulary of the route it
came in from, so a client's own error parser keeps working. With no usable
account:

```json
{"error":{"code":null,
          "message":"no usable account: no usable cn account (3 of 3 loaded): demo-uid: disabled; …",
          "type":"server_error"}}
```

## How the queue picks an account

Dispatch is per request and deliberately simple: filter to the accounts that can
serve the region, group them by priority, and round-robin inside the highest
group that still has a free slot, skipping anything cooling down or already in
flight. One account may hold two requests at a time
(`MAX_IN_FLIGHT_PER_ACCOUNT`); when every candidate is busy the request waits up
to `WB_ACCOUNT_SLOT_WAIT_SECS` before failing, because a busy pool is a
transient state rather than a configuration error.

Priority is the knob that decides which of those accounts is preferred:

```bash
curl -s -X PATCH localhost:8788/admin/accounts/demo-uid-0001 \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"priority":50}'
```

A higher number wins, and a lower group is only reached when every account above
it is at its in-flight limit — so raising one account to 50 takes the whole
rotation until it is busy, at which point the rest take the overflow. That is
deliberate: a plain sort would still hand a third of the traffic to the lowest
account while the preferred ones sat idle. The value is clamped to ±100 and
defaults to 0, and it lands in the credential file like everything else:

```
demo-uid-0001 priority 100 ready
demo-uid-0002 priority 50  ready
demo-uid-0003 priority 0   ready
```

A request that fails moves to the next account, so one throttled credential
never fails a whole turn — up to `MAX_ATTEMPTS` (4) tries. A `401` refreshes the
token once and retries the same account before rotating away. A failed account
is parked for 60 seconds and the reason recorded on the file, which is what
`/admin/accounts` then shows. A host with no network path is treated as this
machine's problem, not the account's, so it does not park anything.

### A rate limit is about a model, not an account

A `429` is the one failure that is *not* recorded as an account failure. The
upstream refuses one model on one account while every other model on that same
account keeps working, so parking the whole account would take a healthy
credential out of the rotation for models that were never limited — and it would
do so only after a request had already been spent to discover the limit.

Instead a `429` records a **model cooldown**: that account, that model, until the
window lapses. The window is the upstream's own `Retry-After` when it sends one
and 60 seconds when it does not, clamped to an hour so a header that is really a
date cannot park a model for a day. A success through the same account and model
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
{"data":[{"uid":"demo-uid-0001","model":"glm-5.3","secondsLeft":119}],"count":1}
```

The route reads the same registry the dispatcher consults, so it shows the
windows dispatch is acting on. A window installed from a header the upstream
later changed its mind about can be lifted without a restart:

```bash
curl -s -X DELETE -H 'Authorization: Bearer <token>' \
  localhost:8788/admin/throttles                        # {"lifted":2}
```

The cost of lifting is one wasted request per model the next time each is
called, which is cheaper than a restart and far cheaper than a model that stays
parked for an hour.

The state is deliberately not persisted: a window is minutes long, so a restart
losing it costs one wasted request at worst, and writing a file on every rate
limit would spend a disk write on information that expires on its own.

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

Requests carry a session key: the `x-session-id` / `x-conversation-id` headers,
the payload's `session_id` / `conversation_id`, or — when the client sends
nothing — one derived from the conversation's opening messages. That key becomes
the upstream conversation id, so a multi-turn conversation that stays on one
account keeps its prompt cache warm. The account itself is still chosen per
request, round-robin inside its priority band.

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
account served it, so no per-account rows travel on that route. Refresh it the
same way, with `POST /admin/credits`.

To take or renew the snapshots:

```bash
curl -s -X POST -H 'Authorization: Bearer <token>' localhost:8788/admin/credits
```

```json
{"busy": false, "refreshed": 1, "failed": 0, "balance": 320.5}
```

The sweep walks the pool with the same pause the welfare loop uses. One already
in flight is reported as `busy: true` and answered immediately with the current
snapshots, rather than queuing a second sweep behind it.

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

Three things about expiry are worth knowing before showing this to anyone:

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

`?refresh=1` on the detail route fetches first; without it the answer is the
stored snapshot. A refresh that fails keeps the last snapshot and says so —
`ok: false` with the reason and the previous numbers — rather than replacing a
usable balance with zeros.

## Run the welfare cycle

The background loop runs inside `serve`, wakes once a minute and gives each
account **one** welfare cycle per local day. A matching hour window opens that
cycle: `WB_CHECKIN_HOURS` (0 and 8), `WB_TRAVEL_HOURS` (1 and 9) and
`WB_CAT_HOURS` (1); `WB_KEEPALIVE_HOURS` (2) refreshes a token that needs it
without repeating the routines. The same cycle covers all six routines, so the
first matching window does the day's work and the rest of the window — and any
later window that day — is skipped. The date the cycle last ran is remembered in
memory; a restart in the same window can repeat it once. Each account is
staggered by two seconds and the calls are spaced by `WB_WELFARE_GAP_SECS`, the
upstream's anti-bot floor. `WB_WELFARE_ENABLED=false` turns the loop off without
touching the API.

To drive one cycle by hand — before the window opens, or to check what an
account would get:

```bash
# every task-enabled China account, claiming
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
```

```json
{"data":[{"uid":"demo-uid-0001","ok":true,"earnedCredit":400,
          "logs":["开始为账号 演示账号 运行福利自动化...","签到成功，连签 5 天","…"]}],
 "routines":["checkin"]}
```

The cycle is a fixed sequence — check-in, activity report, growth tasks, cat
travel, buddy boxes, streak butler — and `routine` names the parts to run, as a
comma-separated list (`box,butler`). It exists for the case where one routine
failed and the rest already ran: re-running the whole cycle would re-spend the
gap between every call for work that is done. The names are `checkin`,
`activity`, `growth`, `travel`, `box` and `butler`; an unknown one is refused
with that list rather than falling back to the whole cycle, because a caller
that typed `chekin` wants the check-in and silently running all six would spend
its welfare on the wrong thing.

One cycle reports the streak, lights and claims the growth tasks, walks the cat
travel, opens the buddy boxes and asks the streak butler, then writes
`lastCheckin` and `lastActivityReport` back to the credential file so the next
cycle can tell "already done" from "not yet". Only China accounts with
`tasksEnabled` are touched, and every routine swallows its own errors: one failed
task never stops the rest of the cycle.

The daily check-in exists only in the China region, and it runs against the
billing host rather than the conversation host. `WB_CN_BILLING_UPSTREAM` can
pin that host, so the routine can also be exercised against a local stub.
Before posting `daily-checkin`, it asks `checkin-activity-status`. It posts only
when `code` is zero, `data.active` is true and `data.today_checked_in` is
literally false. A missing field, a closed activity or an already-checked day
skips the POST instead of repeating the action.

## Read the log

Everything the gateway records — an operator action, a welfare cycle, a failed
refresh, a catalogue that could not be reached — is kept in a bounded ring and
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

A live tail, for a shell or for an activity feed that does not want to poll:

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
 "models":{"deepseek-v4-flash":{"requests":2,"promptTokens":18,"completionTokens":6}},
 "accounts":{"demo-uid-0001":{"requests":2,"failures":0,"promptTokens":18}}}
```

`inFlight` is what is happening right now; the rest only grow. `routes` is per
family (`chat`, `messages`, `responses`, `models`, `admin`, `health`, `other`),
`models` is per model a client named, and `accounts` is per account that served
a request — the number to compare against the pool's capacity, because an
account serves at most two requests at a time. `avgMs` is whole milliseconds.

Three things are deliberately true of these numbers:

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
assuming a vendor's naming.

## Running it in a container

```bash
podman run -d --rm -p 8788:8788 \
  -e WB_HOST=0.0.0.0 \
  -e WB_API_KEYS=key-one \
  -v ./accounts:/accounts:Z localhost/wb2api:dev serve --accounts-dir /accounts

The admin password is minted on the first start inside the container, so read it
from the logs — `podman logs <container>` — before you need it. Mounting the
accounts directory keeps it across restarts; a fresh container with no volume
mints a new one.
```

Two details matter. `WB_HOST=0.0.0.0` is required for a published port to reach
the process, because the default binds the container's own loopback. And a
rootless engine maps the container's uid onto a subuid by default, which leaves
a bind-mounted `accounts/` unwritable — the symptom is a `500` with
`io error: Permission denied (os error 13)` after a chat that otherwise
succeeded. Add `--userns=keep-id` to run as the host user, or copy the directory
in instead of mounting it.

## Verify with a real account

Use an account you own, not a primary account.

1. Start the service and open an admin session, or start it with
   `WB_ADMIN_KEYS` set.
2. Call `POST /admin/login`, open the returned `authUrl` in a browser, approve
   it, and poll `GET /admin/login/{state}` until `status` is `completed`.
3. Read `/v1/models` and choose a model with `isFree: true`. Live validation
   uses only free models; paid models are not used for tests.
4. For API-only checks, start with `WB_WELFARE_ENABLED=false`. A manual
   `POST /admin/welfare` is a separate decision: check-in, travel and claims
   change the account.
5. Never put credentials, tokens or admin session keys in the repository,
   documentation or chat. Temporary keys live in the environment. Stop the
   service and remove them after the test.

## Troubleshooting

| Symptom | Cause | Fix |
|---------|-------|-----|
| `no accounts configured — sign in with POST /admin/login first` | the pool is empty | `POST /admin/login`, or import a credential |
| `no usable cn account (2 of 2 loaded): …: access token expired` | the access token lapsed | `POST /admin/accounts/{uid}/refresh`; a `401` means sign in again |
| `…: login expired — sign in again with POST /admin/login` | the upstream killed the credential | `POST /admin/login` again |
| `…: cooling down for 40s` | the last request through that account failed | wait; the reason is on the file |
| `every cn account is busy (2 in flight)` | more concurrency than accounts × 2 | add accounts, or raise `WB_ACCOUNT_SLOT_WAIT_SECS` |
| `401` with `missing or invalid API key` | the client key is not in `WB_API_KEYS` | check the key, or unset `WB_API_KEYS` for an open gateway |
| `401` with `missing or invalid admin credential` | no session, and the key is not in `WB_ADMIN_KEYS` | sign in with `POST /admin/session`, or send the admin key |
| `429` with `too many login attempts` | five wrong passwords inside a minute | wait for the `Retry-After`, then try again |
| the startup says a password was generated and you missed it | the one-time print scrolled past | delete `accounts/auth.json` and restart; a new one is minted |
| `/v1/models` lists ids you did not expect | the bundled snapshot is answering | the upstream fetch failed; check the network and that an account is `ready` |
| `/admin/accounts` is empty after an import | the import was refused | the answer says why; a credential with no uid is rejected |
| `check this machine's network` in a `503` | no route to the upstream host | fix the network; the account is not parked |
| `500 io error: Permission denied` in a container | the bind-mounted accounts directory is not writable | `--userns=keep-id`, or copy the directory in |
| a browser page gets no answer, and the console names `CORS` | the page's origin is not in `WB_CORS_ORIGINS` | add `scheme://host[:port]` and restart; an unlisted origin gets no policy header |
| the panel sees `401` on every `/admin/*` call after a while | the session expired (12h by default) | sign in again; raise `WB_ADMIN_SESSION_TTL_SECS` for a longer one |
| `/admin/logs` stops at an older line | the ring kept only the last 500 lines | poll with `since=`, or watch `/admin/logs/stream` instead |
