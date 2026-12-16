# Architecture

> English | [简体中文](architecture.zh.md)

This page describes how `wb2api` is put together: what each module owns, how a
request travels through them, and where a new behaviour plugs in.

## The shape of a request

```
client ──HTTP──▶ api::router ──▶ upstream::ChatChannel ──▶ workbuddy.cn
                  │                     │
                  │                     └─ pool (account selection)
                  │                     └─ identity (outbound headers)
                  │                     └─ sse (frame parsing)
                  │
                  └─ api::translate (Anthropic ⇄ Chat Completions)
                  └─ api::stream (client-facing SSE frames)

operator ──HTTP──▶ api::admin ──▶ the same pool (login, accounts, refresh, welfare)
```

The two halves share one [`pool`]. That is what makes the admin half hot: a
credential added, disabled or removed through a route is the credential the
dispatcher and the scheduler read next, because there is only one pool and it
lives in memory for the life of the process.

A request never reaches a concrete upstream: [`api`](../src/api/mod.rs) holds an
`Arc<dyn ChatChannel>` and calls [`upstream::ChatChannel::chat`]. The
`WorkBuddy` implementation leases an account from the pool, builds the outbound
headers, sends the body, and hands back a stream of SSE lines. The API layer
then either folds that stream into one JSON object or converts it frame by frame
into what the client asked for.

## Module responsibilities

| Module | Owns |
|--------|------|
| `config` | settings, resolved from the environment with an optional `config.json` |
| `error` | the error type and its OpenAI / Anthropic body mappings |
| `realm` | the China upstream endpoints and their pinnable bases |
| `identity` | the desktop / VSCode / CLI outbound header families |
| `account` | the credential model, JWT claim reading, header sets |
| `store` | one JSON file per account under `accounts/` |
| `storage` | atomic owner-only writes for credential and password files |
| `pool` | priority-band selection, cooldowns and in-flight slots |
| `http` | the shared `reqwest` client and JSON helpers |
| `auth` | device-code login and token rotation |
| `credits` | the credit balance, its packages and their expiry |
| `password` | the operator password: digest, verification, change |
| `session` | the sessions a password login mints, and the login budget |
| `catalog` | the model catalogue behind `GET /v1/models`, cached with a TTL |
| `upstream` | the chat channel: body building, failover, SSE folding |
| `api` | the router, the shared state, the client-facing error mapping |
| `api::admin` | the operator routes: login, accounts, refresh, welfare |
| `api::responses` | the `OpenAI` Responses routes and their translation |
| `api::credits` | the credit routes: the pool balance and one account's packages |
| `api::credits` | also `GET /v1/balance-summary`, the aggregate under the API key |
| `api::logs` | the log routes: a bounded tail and a live stream of it |
| `api::stats` | the counter middleware and the stats route |
| `api::models` | the operator's catalogue view: provenance and rates |
| `api::models_config` | the advertised-model list the public route reads |
| `api::throttles` | the live model cooldowns and quota windows, and the way to lift them |
| `api::cors` | the browser origin policy, applied to every route |
| `observe` | the ring the log is kept in, fed by a `tracing` layer |
| `stats` | the since-start request, token and account counters |
| `throttle` | the per-account, per-model cooldowns a rate limit creates |
| `welfare` | the daily cycle and its routines |
| `scheduler` | the background loop that drives `welfare` |

## The log as a resource

The gateway logs to the terminal and to a bounded ring at the same time, from one
[`tracing`] subscriber: [`observe::RingLayer`] copies every event that passes the
`RUST_LOG` filter into the ring, and [`api::logs`] serves it. There is no second
code path that "also records" something, so what an operator reads over HTTP is
exactly what the process printed — no more, no less.

Two shapes are served, because a panel and a shell want different things.
`GET /admin/logs?since=N` answers with the lines a reader has not seen, numbered
so the next call resumes; `GET /admin/logs/stream` holds the connection open and
pushes each line as it is written. The ring keeps 500 lines and the live channel
16 readers, both bounded so a slow client cannot grow the process: a tail that
falls behind loses the lines it missed rather than slowing the request path.

The gateway never logs a credential. No log statement names an access or
refresh token, which is what makes the tail safe to hand to a browser once the
caller is authenticated.

The browser policy is a separate concern and a separate module.
[`api::cors`] wraps every route with the configured origin list, answers the
preflight itself (the routes declare no `OPTIONS` handler, so a preflight that
reached them would be a `405` and the browser would never send the real
request), and stamps `Access-Control-Allow-Origin` plus `Vary: Origin` on the
answers it allows. With no origin configured the layer only forwards, which is
why a same-origin deployment behaves exactly as it did before the policy existed.

## The counters

[`api::stats`] is one middleware rather than a `record` call in every handler:
a handler knows its own work but not the shape of the whole surface, and a
panel that has to be told about a new route by a new call is a panel that goes
stale. The middleware classifies the path, times the handler and counts the
status, which covers every route that exists and every route added later.

Tokens are the exception, and the reason is worth knowing. The upstream reports
them on a trailing frame, so only the pump that reads the stream ever sees them;
[`api::stats::note_frame`] is the single line each of the three pumps calls, and
it looks for a usage object rather than knowing where each family puts one —
`prompt_tokens` / `completion_tokens` for the `OpenAI` family, `input_tokens` /
`output_tokens` for Anthropic, nested under `response` for the Responses one.
Teaching each pump its own spelling would have been three chances to get it
wrong.

Every table is bounded at 256 keys. A client chooses the model id it sends, so
an unbounded per-model map is a memory leak with a friendly name; past the bound
a new key is not admitted and the request is still counted in the totals.

## The catalogue is shared, and that is what makes its cache real

[`catalog::ModelCatalog`] lives in [`api::AppState`] rather than being built per
request. A catalogue constructed for each answer starts with an empty cache, so
its TTL could only ever apply inside one request's lifetime and every
`/v1/models` would spend an upstream call — which is both a waste and a
fingerprint, since a client that polls the model list would look like a scanner.
The shared instance is what `WB_MODELS_CACHE_TTL_SECS` actually governs.

Two reads sit on top of it. [`api::openai::models`] takes the cached answer,
which is the right trade for a client that asks once at startup.
[`api::models`] ignores the age, because an operator looking at a rate column is
asking "did it just change" and a five-minute-old number is the wrong answer to
that. Both go through the same instance, so a forced refresh leaves the fresh
answer where the public route will find it.

The rates themselves are the upstream's own figure and nothing else. A model the
catalogue says nothing about is reported as unpriced, never as free: an unknown
rate is not a zero rate, and calling it free would understate what a request on
that model costs. The bundled snapshot carries no rates at all, so a gateway
answering from it reports every model as unpriced — the honest answer, rather
than a table of invented numbers.

## A rate limit is about a model, not an account

The upstream refuses one model on one account while every other model on that
same account keeps working. So a `429` is recorded as exactly that — a per-account,
per-model cooldown in [`throttle`] — and *not* as an account failure, which is what
a generic failure cooldown would make it. Parking the whole account takes a healthy
credential out of the rotation for models that were never limited, and it does so
only after a request has already been spent to discover the limit.

The registry is consulted before an account is leased, which is the part that
makes the difference. [`pool::AccountPool::lease_where`] takes a predicate, so the
channel steps over an account that is already cooling this model rather than
trying it and rotating afterwards. When every account of the realm is cooling the
same model, the channel answers a `429` with a `Retry-After` immediately: four
requests that each come back refused would only tell the client what it could have
been told for free.

The window is the upstream's own `Retry-After` when it sends one and 60 seconds
when it does not, clamped to an hour so a header that is really a date cannot park
a model for a day. A success through the same account and model lifts it at once,
because that is the upstream saying the limit is gone. Nothing is persisted: a
window is minutes long, so a restart losing it costs one wasted request at worst,
and writing a file on every rate limit would spend a disk write on information
that expires on its own.

The registry is shared between the channel that writes it and
[`api::throttles`] that reads it, so a panel shows what dispatch is acting on
rather than a copy of it — and an operator can lift a window without a restart.

## The quota window the upstream reports for free

Every answer carries a `quota` block naming the share of the window's allowance
already spent and the instant it comes back. The reference ignores it; this
gateway reads it, because it is the one rate-limit signal that costs nothing:
it rides along on a response that was happening anyway.
[`throttle::Quotas`] records it per account and model, and dispatch reads it
before it leases anything.

Only a window the upstream has declared **full** is acted on. A high one is not:
the upstream has not said the model is unavailable, and refusing a request it
would have served would be this gateway inventing a limit. A model the upstream
has never described a window for is absent rather than zero — an unknown share is
not an empty one.

The window is recorded under the model the request carried, not the one the
`quota` block names: the upstream names the *family* (`hy4` for `hy4free`), and
dispatch keys on what the client asked for. Recording it under the family's name
would leave a second spelling of the same model with no window at all.

The rate-limit *body* is the other half. A `429` names the instant the allowance
comes back — in two phrasings, English and Chinese — and
[`throttle::rate_limit_reset`] reads it, applying the body's own UTC offset
rather than the host's. Matching only the English phrasing left every Chinese
answer cooling for a fixed minute, which is what made a model limit read as an
account-level one.

## The advertised-model list

[`catalog::advertised`] narrows what `/v1/models` lists, and
[`api::models_config`] is where an operator sets it. It is a *display* filter and
is documented as one everywhere it appears: a model that is not advertised still
answers a request that names it, so hiding one from a picker cannot break a client
that already knows its id. A filter that quietly refused requests would be an
access control nobody configured.

Two details are deliberate. An entry may be a prefix ending in `*`, because
naming every member of a family to show the family is noise. And a list that
matches nothing advertises nothing, so a typo shows an empty picker rather than
silently showing everything — the failure mode has to be the visible one.

## Extension points

Four seams carry most future work:

1. **A test or replacement chat channel.** Implement
   [`upstream::ChatChannel`] and hand it to [`api::AppState::new`]. No route
   changes: the API layer never names a concrete channel. `FailingChannel` in
   the same module is a worked example of the smallest possible implementation.

2. **A new China client identity.** [`identity::Product`] is a closed enum
   backed by the endpoint, UA and version tables. Another official WorkBuddy
   client is one table row plus one match arm. The region stays China.

3. **A new growth task.** Add a row to [`welfare::tasks::TASK_SPECS`] and, if it
   needs a new event shape, one arm in [`welfare::events::build_events`]. The
   runner picks the rest up on its next cycle.

4. **A new operator action.** [`api::admin`] is a plain router module: add a
   route, take the admin key, and mutate the pool. There is no command layer to
   keep in step, because the service is meant to stay up and every action it
   offers is a request.

## Configuration

Every setting has a `WB_`-prefixed environment variable and a default, so a bare
`wb2api serve` works with no configuration file at all.

| Variable | Default | Meaning |
|----------|---------|---------|
| `WB_HOST` | `127.0.0.1` | the interface the server binds |
| `WB_PORT` | `8788` | the port the server binds |
| `WB_ACCOUNTS_DIR` | `accounts` | where credential files live |
| `WB_API_KEYS` | *(empty)* | comma-separated bearer tokens for the LLM routes; empty means open |
| `WB_ADMIN_KEYS` | *(empty)* | comma-separated bearer tokens for `/admin/*`; a separate set, no fallback |
| `WB_CORS_ORIGINS` | *(empty)* | comma-separated origins a browser page may call from; empty means same-origin only |
| `WB_MODELS` | *(empty)* | comma-separated models `/v1/models` advertises; empty means all of them |
| `WB_CN_CHAT_UPSTREAM` | `https://copilot.tencent.com` | the China conversation host |
| `WB_MAX_CONCURRENT_CHAT` | `8` | how many chats may be in flight |
| `WB_ACCOUNT_SLOT_WAIT_SECS` | `20` | how long a request waits for a free account slot |
| `WB_WELFARE_ENABLED` | `true` | whether the background loop runs |
| `WB_WELFARE_GAP_SECS` | `1.0` | the pause between two upstream welfare calls |
| `WB_MODELS_CACHE_TTL_SECS` | `300` | how long a fetched catalogue stays fresh |
| `WB_ADMIN_SESSION_TTL_SECS` | `43200` | how long a password session lives |
| `WB_CN_BILLING_UPSTREAM` | `https://www.codebuddy.cn` | the China billing host |
| `WB_CHECKIN_HOURS` | `0,8` | local hours the check-in may run |
| `WB_TRAVEL_HOURS` | `1,9` | local hours the travel routine may run |
| `WB_KEEPALIVE_HOURS` | `2` | local hours the token refresh may run |
| `WB_CAT_HOURS` | `1` | local hours the night-owl task may run |

`RUST_LOG` controls the tracing filter and defaults to `wb2api=info,warn`.

An optional `config.json` inside the accounts directory is read first and the
environment wins on top, which keeps secrets in the environment and preferences
in the file. Unknown keys are ignored so an older file keeps working. The file
is read once at startup; a change needs a restart. `--accounts-dir` and
`WB_ACCOUNTS_DIR` select both the credential store and its `config.json`. The
advertised-model route changes only the running process; its startup value comes
from `config.json` or `WB_MODELS`.

## Credential files

One JSON file per account, named `<uid>.json`, with the camelCase shape the
official desktop client writes:

```json
{
  "uid": "1234567890",
  "nickname": "example",
  "realm": "cn",
  "product": "workbuddy",
  "domain": "copilot.tencent.com",
  "accessToken": "…",
  "refreshToken": "…",
  "expiresAt": 1794320274,
  "source": "oauth",
  "enabled": true
}
```

`realm` is `cn`; every other value is normalised to it. `product` is
`workbuddy`, `vscode` or `cli`. A file that cannot be parsed is skipped with a
warning rather than stopping the gateway, and the directory itself is
git-ignored. `expiresAt` is stored in Unix seconds; the login and refresh
answers deliver milliseconds, which are converted on the way in.

Account and password files are written through a temporary file in the same
directory and renamed into place. On Unix the new file is created with mode
`0600`. The files hold tokens in plaintext; directory permissions and the host
are the protection, not encryption.

## Failure policy

| Situation | Reported as |
|-----------|-------------|
| No account can serve the region | `503` / Anthropic `overloaded_error`, naming the reason per account |
| Upstream answers non-success | the upstream's own status, with the body trimmed to 600 characters |
| Upstream answers a request error such as 400, 404, 413 or 422 | returned to the client; the account is not parked or rotated |
| A `401` | the token is refreshed once and the same account retried, before rotating away |
| The host has no network path | `503` with a "check this machine's network" message, and the account is **not** parked |
| Every account is busy | `503` after waiting `WB_ACCOUNT_SLOT_WAIT_SECS` |
| The stream carries an error, breaks, or ends without `[DONE]` and a finish reason | the client gets a terminal error frame; a non-streaming request answers `502` |

A failed account is parked for 60 seconds and its reason recorded, so the next
request skips it and the CLI's `accounts` listing says why.

## What is deliberately absent

The dashboard, multi-key permissions, media generation, usage ledger and update
checker of the reference implementation are not implemented. Other providers and
the international region are out of scope: this project serves China WorkBuddy
accounts.

The reference implementation's *operator* surface is deliberately different,
though. It ships one-shot commands (`login`, `accounts`, `refresh`, `welfare`)
that have to be run against a process which is already holding the accounts in
memory. This gateway keeps the service up and exposes the same actions as
[`api::admin`] routes, so an account added through `POST /admin/accounts` is in
the rotation on the next request — no restart, and no second process that would
need its own view of the pool.
