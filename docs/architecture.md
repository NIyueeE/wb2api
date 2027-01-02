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
| `pool` | manual/auto ordering, conversation affinity, cooldowns, restriction holds and in-flight slots |
| `http` | the shared `reqwest` client and JSON helpers |
| `auth` | device-code login and token rotation |
| `credits` | the credit balance, live expiry, snapshot sweeps and their expiry |
| `password` | the operator password: digest, verification, change |
| `session` | the sessions a password login mints, and the login budget |
| `panel` | panel-managed preferences and API keys in `accounts/panel/settings.json` |
| `catalog` | the model catalogue behind `GET /v1/models`, cached with a TTL |
| `upstream` | the chat channel: body normalisation, failover, SSE folding |
| `upstream::sanitize` | client-fingerprint cleaning for messages, tool descriptions and tool arguments |
| `api` | the router, the shared state, the client-facing error mapping, the JSON body extractor |
| `api::admin` | the operator routes: login, accounts, pool mode, refresh, welfare |
| `api::responses` | the `OpenAI` Responses routes and their translation |
| `api::credits` | the credit routes: the pool balance and one account's packages |
| `api::credits` | also `GET /v1/balance-summary`, the aggregate under the API key |
| `api::logs` | the log routes: a bounded tail and a live stream of it |
| `api::stats` | the counter middleware and the stats route |
| `api::models` | the operator's catalogue view: provenance, rates, limits and capabilities |
| `api::models_config` | the advertised-model list the public route reads |
| `api::throttles` | the live model cooldowns and quota windows, and the way to lift them |
| `api::cors` | the browser origin policy, applied to every route |
| `web` | the embedded browser console: `/`, `/theme-init.js`, `/assets/*`, cache/security headers |
| `observe` | the ring the log is kept in, fed by a `tracing` layer |
| `stats` | the since-start request, token, credit and account counters |
| `throttle` | the per-account, per-model cooldowns a rate limit creates |
| `welfare` | the daily cycle, its routines and the due/retry state in `welfare::schedule` |
| `scheduler` | the background due loop (Beijing time), token refresh and the auto-mode credit sweep |

## What the upstream makes stricter

The upstream accepts a Chat Completions shape, but not every Chat Completions
shape. [`upstream::body`] is the single place the differences are handled:

- **System and roles.** `developer` becomes `system`; the first message must be
  a system turn, so a default one is prepended after cleaning.
- **Tools.** Flat and legacy declarations are wrapped, names are validated and
  deduplicated, parameters are repaired to an object schema, and `required`,
  type aliases and local `$ref` definitions are normalised. `tool_choice`
  objects become the string the upstream reads. Descriptions are cleaned too.
- **Tool history.** Adjacent call batches are merged, interleaved tool results
  are moved back beside their calls, orphan calls and results are dropped, and
  non-string arguments are serialised. A call whose arguments were cut off by
  `max_tokens` or a dropped stream is not handed to the client as complete.
- **Empty text.** The upstream rejects an empty `type: "text"` part with `11151`
  and replays history every turn, so one empty part can retire a conversation.
  Empty parts — including an array hidden inside a string tool result — are
  filled with a single space. A missing first system turn or an empty system
  prompt is replaced with the default prompt before the request leaves.
- **Reasoning history.** DeepSeek turns that run thinking get the
  `reasoning_content` and `reasoning` history the upstream insists on. Kimi,
  GLM, MiniMax, MiMo, Step and Space Bunny receive a `reasoning` mirror. Effort
  levels a model does not support are mapped to its default instead of being
  sent to be refused with `11150`. The effort-contract table mirrors the bundled
  catalogue and a consistency test keeps the two in sync, so a refreshed model
  list does not silently dispatch under an old contract.
- **Fingerprints.** The billing header, the known Claude Code / Codex / DSH
  self-descriptions and the OmO identity are removed or neutralised from
  instruction text, tool descriptions and tool arguments. Ordinary numbers
  and error codes are no longer rewritten; user and tool content otherwise
  stays as written.
- **Responses.** Custom tools are downgraded to a single-string `input`
  function and restored to `custom_tool_call` on the way back; namespace tools
  are flattened for the upstream and stamped with their `namespace` again on
  the response. A compaction turn answers with one `compaction` item whose
  `encrypted_content` the client can replay later.

## Selection modes

The pool has two modes, chosen with `WB_POOL_MODE` (or `pool_mode` in
`config.json`) and switchable live through `PATCH /admin/pool`:

- **`manual`** orders *new* conversations by [`Account::priority`] descending:
  the highest band with a free account wins, accounts inside a band round-robin,
  and a lower band is reached only when every account above it is at its
  in-flight limit.
- **`auto`** (default) orders new conversations by credit urgency. The tiers,
  in order, are: spendable credits with a known expiry (soonest absolute
  `expireTime` first); unknown (missing or legacy-empty snapshot, so the
  account is tried while the sweeper learns its balance); spendable credits
  with no parseable expiry (permanent grants); and known-empty. `priority` only
  breaks ties inside an expiry/urgency band; equal expiry and priority
  round-robin. Known-empty accounts are filtered out whenever any non-empty
  candidate exists, so a busy funded pool waits for a slot instead of spending
  a request on an empty balance; if every candidate is empty, normal selection
  and stickiness still apply.

Selection reads each package's absolute deadline against the current clock,
not the frozen `daysLeft`/`isExpired` fields written at fetch time. The auto
mode therefore remains correct when a package crosses its deadline between
refreshes. A snapshot assembled only from the summary totals because a package
list was unavailable is marked partial and is treated as unknown rather than
permanent; a summary without its `Packages` array is an error, not a zero
balance. A partial snapshot is retried instead of waiting the full refresh
interval, and it never replaces an existing detailed snapshot: the caller keeps
the detailed one until a later refresh succeeds.

Auto mode also keeps the snapshot it depends on fresh. The scheduler's minute
loop checks each enabled account that is not in a restriction window or a short
cooldown and has a usable token (an expired token is allowed when a refresh
token exists). An account with a missing snapshot or one older than the fixed
12-hour refresh interval is refreshed; a fresh snapshot is left alone, so a
newly added account is picked up on the next tick rather than waiting a full
interval. Failed attempts retry after at most 15 minutes, accounts are spaced by
the one-second upstream pace, and a shared sweep lock keeps the scheduler and
`POST /admin/credits` from racing. In manual mode the background sweep does
nothing; an operator refresh still works. A `402` response parks the failed
account for 60 seconds, rotates the request, and refreshes that account's
snapshot in the background.

`GET /admin/pool` returns the mode, the number of live bindings, the remaining
restriction hold and the ready accounts in the effective order (`fundingTier`,
`expiresAt`, `priority`). `PATCH /admin/pool` takes `{"mode":"manual|auto"}`,
`{"clearAffinity":true}` and/or `{"clearRestrictionHold":true}`. Changing the
mode clears bindings, resets the rotation cursor and saves the mode to the panel
state, so it survives a restart and wins over the environment/config seed from
then on. `GET /admin/config` reports the running mode plus the other
operator-facing settings. The console polls `GET /admin/pool` alongside its
other five-second resources, so an active restriction hold is visible and can be
lifted from the panel instead of appearing only as failed dispatch.

## Welfare scheduling

Welfare is driven by per-account due state, not by a table of fixed hours. The
scheduler wakes once a minute, and immediately on startup, and asks what is due
for the current **Beijing** day: a routine that has not succeeded today and
whose retry backoff has elapsed. A process started at 10:00 catches up at once;
one started before the upstream's 00:00 reset waits for the 00:05 guard instead
of racing it. A failed routine retries at 5 minutes, 15 minutes, 30 minutes, one
hour and then every two hours until the 23:30 cutoff; a new Beijing day resets
the state. Nothing from a missed day is replayed, because the upstream has
already reset it.

The state lives in an internal `welfare` block on the account file (the current
Beijing `day`, completed routine names, and per-routine retry attempts), so a
restart resumes rather than repeating successes or forgetting failures. The
upstream remains the final truth: every routine checks its own prior state or is
idempotent, so an already claimed reward is a success rather than a duplicate.
Claim-style endpoints report terminal business states (already claimed, expired
campaign, exhausted chances) as HTTP 400 envelopes; those are classified as
finished outcomes rather than failures, so the scheduler does not back off and
retry an answer that cannot change. Only an unrecognised refusal is retried.
The block is preserved across token refreshes and re-logins. It is internal
behaviour, not configuration: there is no environment variable, `config.json`
key or `/admin/settings` field for schedule times.

Growth tasks are outside the daily `done` list. Most are one-time or limited
campaigns, so their scanner has its own state and the account keeps a persistent
`taskLedger` inside `welfare`: seen tasks, current upstream state, validity,
presence in the latest list, first/last seen and claim time, plus the last/next
scan. The scanner runs at startup and every 15 minutes inside the attempt
window; a success schedules the next check, a failure backs off, and a
night-only deferral keeps the 15-minute discovery cadence while waking at the
next 23:00 opening when that comes sooner. Persisted next-scan times are clamped
to the attempt window. Claimed one-time tasks are terminal and remain as
history; a stale scan cannot regress their claimed status or progress. A new
Beijing day clears only the five daily routines; growth is not written into
their `done`/`attempts` state. The panel's account detail and
`GET /admin/accounts` read this ledger, and
`POST /admin/welfare {"routine":"growth"}` triggers the same scan immediately.

The one real upstream clock constraint is the night window (23:00–08:00 Beijing)
for `black_cat`. Growth runs for ordinary tasks during the day; when only a
night-only task remains outside that window, the routine is reported as deferred
while discovery continues every 15 minutes, and the night task is attempted at
the next 23:00 opening. A growth routine that leaves tasks unclaimed or
unfinished is reported as failed and retried like any other routine. Deferred
work is not a failure: `/admin/welfare` reports
`completed`, `deferred` and `failed` routine names separately. Growth campaigns
come from the live task list; a task that is locked or past its `valid_end` is
skipped as done, while one before `valid_start` is retried. Manual-only and
unknown codes are never progressed or guessed; a task the upstream reports as
completed is claimed on a later run instead (see
[Usage](usage.md#growth-tasks-automated-and-manual)).

Token renewal is not part of the welfare pass. The minute loop refreshes every
token that enters its 24-hour refresh margin, whether or not welfare is
enabled, with a 15-minute retry backoff after a failure and the two-second
account stagger. A token with no known expiry is renewed on a bounded six-hour
re-check instead of waiting for a `401`. The request path renews an
already-expired token before selection when its refresh token is still present.
A refresh the upstream refuses as a credential — a JSON `401`, a `401` whose
`WWW-Authenticate` challenge names `invalid_token`, or a token-less error
envelope whose code or message names an authentication failure — marks the
account `token_expired`, records the upstream reason in `lastError` and keeps
it out of dispatch and welfare until a successful refresh, a fresh login or an
import replaces it. A proxy's HTML `401` without such a challenge, a
busy/server-style envelope and a `200` answer with neither a token nor an error
code are transient and do not mark it dead. A refused credential that still has
a refresh token is re-checked every six hours (the first check is due right
after startup), so a stale refusal recovers without a manual login; an operator
refresh and `POST /admin/accounts/refresh` cover refused credentials too. The
pre-dispatch attempt is bounded to one per account per five minutes. Failure
writebacks are keyed to the access token the attempt carried, so a late failure
from a credential a re-login has already replaced cannot park the new one. A
rotated pair that cannot be persisted after a successful refresh is retried; a
persistent write failure is logged with the fact that the previous refresh
token is already consumed upstream. A manual `POST /admin/welfare` bypasses the
daily schedule and still respects the night window; it refreshes a near-expiry
token first, skips accounts the scheduler would skip (login expired, restricted
or cooling) instead of spending requests on them, and an explicit `uid` for an
account without personal welfare, with `tasksEnabled` off or otherwise unable
to run is refused with `400`. A claiming run writes the same progress, while
`claim: false` skips reward claims (check-in, travel claim, box opening, gift/
tier/lottery, growth claims) and does not mark routine progress done. Progress
reporting such as activity events, travel departure and make-up-card use still
runs.

All of this runs on a fixed Beijing (`UTC+8`) clock implemented in
[`clock`], never on the host or container timezone: a scratch image without
tzdata would otherwise silently shift every day boundary and the night window.
Credit expiry stamps, log display and throttle reset times use the same clock.

## Conversation affinity

The upstream's prompt cache is scoped to an account, so sending two turns of one
conversation to two accounts rebuilds the prefix both times.
[`pool::AccountPool::lease_for_session`] remembers the accounts a conversation
has used recently: a binding lives two hours, keeps the last three accounts and
is capped at 5,000 conversations. The front entry is preferred whenever it is
eligible and has a free slot, in **both** modes and regardless of its priority
or expiry; if it is unavailable, the next remembered account is tried before any
cold choice. Only then does the mode ordering pick a new account and make it the
front entry. Failures demote the account rather than forgetting the conversation,
so a warm fallback is tried before a cold one. Auto mode's known-empty filter
still applies: a warm binding to an empty account yields to a funded candidate.

That makes `priority` (manual) and credit expiry (auto) decide traffic for new
conversations and overflow, while an existing conversation keeps the account
whose context is already cached. A mode switch and `clearAffinity` clear the
bindings when an operator wants the new order to apply immediately.

The session key comes from `x-conversation-id`, `x-session-id` and their
payload/metadata spellings, or `prompt_cache_key`; when absent it is derived
from the first system message, the first user message and the first assistant
reply. A first turn has no reply yet, so its key can change once when the reply
arrives; from then on every later user and assistant turn keeps it identical.
Including that reply is what stops two conversations opened with the same line
from sharing one affinity slot and evicting each other's account every turn.
Nothing is persisted; a restart forgets the bindings, which costs one cold
prefix per active conversation and keeps the design database-free.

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

Credits ride in the same upstream usage object when the upstream includes
`credit`. Because the Messages and Responses stream conversions shape usage for
their client protocol and do not carry arbitrary fields through, the streaming
pumps gather it from the raw upstream chunk with [`stats::CreditTracker`] and
record the final value once; folded answers use [`stats::note_response_usage`].
Only an explicit credit report is counted: `null` means none was reported, and
zero is a reported free turn. The sum is kept on both the model and account
rows.

Every table is bounded at 256 keys. A client chooses the model id it sends, so
an unbounded per-model map is a memory leak with a friendly name; past the bound
a new key is not admitted and the request is still counted in the totals.

## The catalogue is shared, and that is what makes its cache real

[`catalog::ModelCatalog`] lives in [`api::AppState`] rather than being built per
request. A catalogue constructed for each answer starts with an empty cache, so
its TTL could only ever apply inside one request's lifetime and every
`/v1/models` would spend an upstream call — which is both a waste and a
fingerprint, since a client that polls the model list would look like a scanner.
The shared instance is what the fixed five-minute cache TTL actually governs.

Two reads sit on top of it. [`api::openai::models`] takes the cached answer,
which is the right trade for a client that asks once at startup.
[`api::models`] ignores the age, because an operator looking at a rate column is
asking "did it just change" and a five-minute-old number is the wrong answer to
that. Both go through the same instance, so a forced refresh leaves the fresh
answer where the public route will find it.

A refresh is single-flight: a burst of cold `/v1/models` calls spends one
`/v3/config` request. A failed refresh keeps the last remote list instead of
replacing it with the bundled snapshot; the snapshot is the fallback only when
no remote list has ever been fetched. The cache also records whether the latest
refresh failed, so `/admin/models` can report `stale` beside the source and
`fetchedAt`; a bundled answer dates `fetchedAt` to the snapshot day and reports
`snapshotDate` rather than pretending it was fetched just now.

The rates themselves are the upstream's own figure. A live `x0.00` does not
downgrade a model the bundled snapshot knows is paid: the known paid rate is
kept and the discrepancy is logged, because a placeholder zero would advertise a
paid model as free and understate a request's cost. Missing live capability or
limit fields fall back to the bundled row for the same model. A model neither
source describes is reported as unpriced, never as free.

## A rate limit is about a model, not an account

The upstream refuses one model on one account while every other model on that
same account keeps working. So a `429` is recorded as exactly that — a per-account,
per-model cooldown in [`throttle`] — and *not* as an account failure, which is what
a generic failure cooldown would make it. Parking the whole account takes a healthy
credential out of the rotation for models that were never limited, and it does so
only after a request has already been spent to discover the limit.

The registry is consulted before an account is leased, which is the part that
makes the difference. [`pool::AccountPool::lease_for_session`] takes a predicate, so
the channel steps over an account that is already cooling this model rather than
trying it and rotating afterwards. When every account of the realm is cooling the
same model, the channel answers a `429` with a `Retry-After` immediately: four
requests that each come back refused would only tell the client what it could have
been told for free.

The window is the upstream's own `Retry-After` when it sends one and 60 seconds
when it does not, clamped to six hours so a malformed header cannot park a model
for a day. A success through the same account and model lifts it at once,
because that is the upstream saying the limit is gone. Nothing is persisted:
cooldowns and quota windows are process-local, so a restart can spend one more
request on a model that was still cooling. Long-lived account restrictions are
the exception and live in the credential file.

The registry is shared between the channel that writes it and
[`api::throttles`] that reads it, so a panel shows what dispatch is acting on
rather than a copy of it — and an operator can lift a window without a restart.
Each `GET /admin/accounts` row also carries that account's live
`modelCooldowns` (plus the account-wide `cooldownUntil` and `restrictedUntil`
deadlines), so the console can show a model-scoped limit next to the account
without turning the account itself unavailable for every other model.
It carries the full quota windows as `modelQuotas` for the same reason.

## The quota window the upstream reports for free

Every answer carries a `quota` block naming the share of the window's allowance
already spent and the instant it comes back. The reference ignores it; this
gateway reads it, because it is the one rate-limit signal that costs nothing:
it rides along on a response that was happening anyway.
[`throttle::Quotas`] records it per account and model, and dispatch reads it
before it leases anything. The account listing carries the full windows as
`modelQuotas`, so a model dispatch is already skipping is visible on the account
row rather than only in the diagnostics sheet.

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

3. **A new growth task.** An `expert_use_*` task whose live deep link or
   instruction carries an `expertId` needs no catalogue row: the runner derives
   an expert event from that metadata. For other shapes add a row to
   [`welfare::tasks::TASK_SPECS`] and, if needed, one arm in
   [`welfare::events::build_events_with`]. Prefer a resource id from the task
   metadata over a constant, and name a zero-credit model — the runner resolves
   a live free model, and no welfare branch calls a model endpoint.

4. **A new operator action.** [`api::admin`] is a plain router module: add a
   route, take the admin key, and mutate the pool. There is no command layer to
   keep in step, because the service is meant to stay up and every action it
   offers is a request.

## Configuration

The operator surface is deliberately small. A bare `wb2api serve` works with no
configuration file at all: the environment wins over an optional `config.json`
inside the accounts directory, and unknown keys are ignored so an older file
keeps working. Environment/config values are read once at startup; the three
panel-managed preferences can also be changed live in the panel (see below).

### Operator settings

| Variable | Default | Meaning |
|----------|---------|---------|
| `WB_HOST` | `127.0.0.1` | the interface the server binds |
| `WB_PORT` | `8788` | the port the server binds |
| `WB_ACCOUNTS_DIR` | `accounts` | where credential files live |
| `WB_API_KEYS` | *(empty)* | comma-separated bearer tokens for the LLM routes; empty means open |
| `WB_ADMIN_KEYS` | *(empty)* | comma-separated bearer tokens for `/admin/*`; a separate set, no fallback |
| `WB_CORS_ORIGINS` | *(empty)* | comma-separated origins a browser page may call from; empty means same-origin only |
| `WB_MODELS` | *(empty)* | seed for the advertised model list; empty means all of them |
| `WB_MAX_CONCURRENT_CHAT` | `8` | how many chats may be in flight; `0` disables the global cap |
| `WB_POOL_MODE` | `auto` | seed for `manual` priority or `auto` expiring-credit ordering |
| `WB_WELFARE_ENABLED` | `true` | seed for whether the daily welfare routines run (auto credit sweep follows `WB_POOL_MODE`) |

The corresponding `config.json` keys are `host`, `port`, `api_keys`,
`admin_keys`, `cors_origins`, `models`, `max_concurrent_chat`, `pool_mode` and
`welfare_enabled`; `advertised_models` remains an alias for `models`.
`--accounts-dir` and `WB_ACCOUNTS_DIR` select both the credential store and its
`config.json`. Environment/config values seed the panel-managed fields;
`/admin/settings`, `/admin/models-config` and `PATCH /admin/pool` save the
panel-saved value and apply it live.

### Panel-managed state and precedence

The control panel is the primary configuration entry. Its state lives in
`accounts/panel/settings.json` (mode `0600`, written atomically) and holds the
managed API keys plus optional saved values for `models`, `pool_mode` and
`welfare_enabled`. A first start needs no file at all: the panel creates this
state when the operator changes one of those fields or mints a key.

Resolution order for the three panel-managed preferences is:

1. built-in defaults;
2. `config.json`;
3. `WB_*` environment variables (the bootstrap seed);
4. saved panel state, if the panel has set that field.

So the environment/config still seed a fresh deployment, but a value saved in
the panel survives restarts and wins over those seeds. Deployment settings —
bind address, accounts directory, admin keys, CORS origins, the global chat cap
and the test seams — remain environment/config only; they are not panel fields.

Managed API keys are additive with the static keys from `WB_API_KEYS` /
`config.json`'s `api_keys`: all of them authenticate API routes, and the static
keys are listed only as a count because they belong to the deployment, not the
panel. A managed key's complete value appears only in its creation response;
listings show an id, label, preview and creation time, and revocation is by id.
With no static keys and no panel-managed key scope the API is open (the
zero-configuration first start); once any key exists, or the panel has taken
over key management, the API requires a key. Revoking the last managed key
closes the API rather than silently reopening it. An unreadable or malformed
settings file is reported and left untouched, and the store fails closed for API
authentication rather than looking like an open first start; the next successful
save preserves the old file as `settings.json.corrupt`. The three write routes
serialize their persistence with the in-memory apply under one lock, so two
administrators cannot leave the process serving a value the file rejects.
Startup binds the listener before it mints a first-start password, and an
unreadable or malformed `auth.json` stops startup instead of being replaced.

`/admin/settings` is the panel's combined read/write view of models, pool mode
and welfare automation; `/admin/pool` keeps the mode plus effective order,
bindings and the restriction-wave hold; `/admin/models-config` keeps the model
list plus its catalogue preview. All write paths persist to the same panel
state and update the running process (a pool-mode change clears bindings and
the welfare switch is shared with the scheduler). `/admin/api-keys` owns key
creation, masked listing and revocation. Admin authentication stays the password
session; `WB_ADMIN_KEYS` remains an env/config automation key set and is not
panel-editable.

### Internal constants, not settings

Numbers that an operator should not have to reason about are fixed in code. Some
remain fields on the settings struct only so tests can exercise limits without a
network or a giant body; the welfare schedule policy lives as constants in its
own module. None has a `WB_*` variable, a `config.json` key or an
`/admin/config` field:

- two in-flight requests per account, a 20-second wait for a free account slot,
  and a one-second pacing gap between upstream calls;
- a 16 MiB JSON body cap, a five-minute catalogue cache TTL, and a 12-hour
  admin-session lifetime;
- a 12-hour auto-mode credit snapshot check (failed checks retry after at most
  15 minutes), disabled in manual mode;
- the welfare schedule policy: Beijing time, the 00:05 reset guard, the 23:30
  daily cutoff, the 5m/15m/30m/1h/2h retry backoff, the 23:00–08:00 night window
  for night-only growth tasks, the 24-hour token-renewal margin, the 15-minute
  token-refresh retry and the six-hour re-check of a refused credential; daily
  progress is stored on the account file, not in configuration.

The reference project exposed most of these as knobs; this gateway treats them
as product behaviour so the operator only decides where it listens, who may call
it, which models are shown, how accounts are ordered, and whether automation
runs.

### Test seams

`WB_CN_CHAT_UPSTREAM` and `WB_CN_BILLING_UPSTREAM` (env-only, normally unset)
point the China conversation and billing hosts at a local stub or loopback
mirror for validation. `RUST_LOG` controls the tracing filter and defaults to
`wb2api=info,warn`.

The API key goes in `Authorization: Bearer <key>` (the scheme is matched
case-insensitively and quotes are unwrapped) or in `x-api-key`, `api-key` or
`x-auth-token`; all four are accepted on `/v1/*`, `/models`, `/chat/*` and
`/responses/*`. Admin routes only read `Authorization` and their answers carry
`Cache-Control: no-store`. Authentication runs before the body is parsed, so an
unauthenticated request with a malformed or oversized body answers `401` rather
than a body error.

A JSON body is read up to the internal 16 MiB cap; a larger one answers `413` in
the route family's error shape, and malformed JSON answers `400` in that same
shape. `WB_MAX_CONCURRENT_CHAT` is a global semaphore over chat, Messages and
Responses traffic: a request that arrives while every slot is held answers
`503` immediately, and a streaming reply keeps its slot until its last frame or
a client disconnect; the pump watches the client receiver and cancels the
upstream read as soon as it is dropped, rather than waiting for the idle read
timeout.

## Credential files

One JSON file per account with the camelCase shape the official desktop client
writes. Ordinary ASCII uids keep the `<uid>.json` name; reserved stems
(`auth`, `config`), uids needing sanitisation and over-long uids use a
deterministic `acct-<hash>.json` name so they can neither overwrite another
state file nor collide with another account:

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
  "enabled": true,
  "tasksEnabled": true,
  "priority": 0,
  "restrictedUntil": 0
}
```

`realm` is `cn`; every other value is normalised to it. `product` is
`workbuddy`, `vscode` or `cli`. A file that cannot be parsed is skipped with a
warning rather than stopping the gateway, and the directory itself is
git-ignored; a wrong-typed scalar field is coerced when possible instead of
discarding the whole credential, and duplicate files for one uid keep the newer
file by mtime. `expiresAt` is stored in Unix seconds; the login and refresh
answers deliver milliseconds, which are converted on the way in. An update that
changes no field is not written back, so a healthy success does not fsync the
account file.

`enabled` controls API dispatch; `tasksEnabled` controls the welfare cycle, and
an old file without it follows `enabled`. Only China accounts with the personal
(non-enterprise, non-static-key) welfare system are eligible; the admin listing
reports that as `personalWelfare`. The optional internal `welfare` block records
the current Beijing day, the five daily routines' completed state and retry
attempts plus the persistent `taskLedger` of growth-task history and scanner
state; a file without it starts with empty progress and the upstream state fills
the gap. `priority` is clamped to ±100 and is
the primary order in manual mode; in auto mode it only breaks ties within the
same credit urgency, and in both modes an existing conversation keeps its warm
binding while usable.
`restrictedUntil` records an upstream `403 / 11140` restriction as Unix seconds:
it survives restarts, refreshes and re-logins, and only a real success or its
expiry clears it. A refresh writes back only the credential fields it changed,
so an operator edit made while the refresh was in flight is not overwritten.
`tokenExpired` records that the upstream refused the credential on refresh; the
account stays out of dispatch and welfare, and a successful refresh (including
the automatic six-hour re-check), a fresh login or an import clears it.
A failure recorded while the refresh was in flight also keeps its cooldown and
reason; only a cooldown that already existed when the refresh began is replaced
by the refreshed snapshot.
Re-login or re-import of an existing uid keeps the operator's switches,
priority, restriction window, credit snapshot, welfare timestamps and the
internal daily `welfare` progress block. A
credential loaded from a differently named file is updated in place instead of
creating a second file for the same uid.

Static `ck_` / `pt_` API keys are rejected on import and never serve traffic;
use a device-code credential or an exported OAuth credential.

Account and password files are written through a temporary file in the same
directory and renamed into place. On Unix the new file is created with mode
`0600`. The files hold tokens in plaintext; directory permissions and the host
are the protection, not encryption.

## Failure policy

| Situation | What happens |
|-----------|--------------|
| No account can serve the region | `503` / Anthropic `overloaded_error`, naming the reason per account |
| Upstream answers a request error (`400`, `404`, `405`, `413`, `415`, `422`) | returned to the client; the account is not parked or rotated |
| Upstream answers `402` | that account is parked for 60 seconds, its credit snapshot is refreshed in the background, and the request rotates; if every attempt is `402`, the client gets `402` with OpenAI `insufficient_quota` (Anthropic `rate_limit_error`) |
| `403` without the account-restriction code | returned as a request error; the account is not parked or rotated |
| `403` with `code: 11140` (account restricted) | the account is parked for two hours in its credential file; the request is answered `403` and **not** rotated to another account. Two distinct accounts restricted within 15 minutes pause the whole pool for 30 minutes (`429` + `Retry-After`) |
| `401` | the token is refreshed once under a per-account lock and the same account is retried; the retry's own status is classified normally. A refresh that proves the credential dead removes the account from rotation and, when no other account can serve, answers `401` naming the account |
| `429` | a per-account, per-model cooldown from `Retry-After` or the body's reset instant (clamped to six hours), never an account failure |
| Other `5xx` or a transport failure | the account is parked for 60 seconds and the request rotates |
| The host has no network path | `503` with a "check this machine's network" message; the account is **not** parked and no further accounts are tried |
| Every account is busy | `503` after asynchronously waiting the internal 20 seconds for a slot |
| Every chat slot is held | `503` immediately from the global `WB_MAX_CONCURRENT_CHAT` limit |
| Request body over the internal 16 MiB cap | `413` in the route family's JSON error shape |
| Malformed JSON | `400` in the route family's JSON error shape |
| The stream carries an error, breaks, or ends without `[DONE]` and a finish reason | a terminal error frame; a non-streaming request answers `502`. An empty stream is an error; a Responses turn with reasoning but no output fails with `empty_reasoning_only` |
| A tool call's arguments were cut off by `max_tokens` or a dropped stream | the call is dropped from the folded or Responses output instead of being closed as complete |

A failed account is parked for 60 seconds and its reason recorded, so the next
request skips it and the admin listing says why. A rate limit is not an account
failure; permissions, account restrictions and token expiry are. The two
long-lived facts — an upstream account restriction and the operator's own
switches — live in the credential file; short cooldowns, refusal windows and
in-flight slots are process-local.

## Embedded control panel

The browser console lives in `web/` (Vite + React + TypeScript + Tailwind); its
screens, API usage and operating notes are in [Control panel](panel.md).
`build.rs` runs `bun run build` when the panel sources change, and [`web`] embeds
the output with `include_dir!`, so the release binary carries the UI without a
static directory or JavaScript runtime. `web::router` is merged into the API
router after the stats, CORS and admin-auth layers: `/`, `/theme-init.js` and
`/assets/*` need no admin session, do not count as API traffic and are not
subject to CORS; every `/admin/*` call the page makes still passes the normal
admin gate. Unknown paths remain 404 because there is no client-side router.
Static responses set cache, nosniff, referrer and (for HTML) a self-only CSP.

The panel uses the existing admin contract: `/admin/accounts` rows carry a
read-only `welfare` summary of the internal progress block (the full shape is in
[Control panel](panel.md)); the UI polls `since=seq` on `/admin/logs` and keeps
`/admin/logs/stream` for shells. `just web-check` runs TypeScript and Bun tests
for the pure logic; browser verification is manual.

## What is deliberately absent

Scoped multi-key permissions, media generation, a usage ledger and an update
checker of the reference implementation are not implemented. The control panel
is deliberately a single page with no client-side router; admin-key management,
key lifecycle, CORS/global-cap editing and password recovery remain deployment
or filesystem concerns. Other providers and the international region are out of
scope: this project serves China WorkBuddy accounts.

The reference implementation's *operator* surface is deliberately different,
though. It ships one-shot commands (`login`, `accounts`, `refresh`, `welfare`)
that have to be run against a process which is already holding the accounts in
memory. This gateway keeps the service up and exposes the same actions as
[`api::admin`] routes, so an account added through `POST /admin/accounts` is in
the rotation on the next request — no restart, and no second process that would
need its own view of the pool.

The reference projects were also a source of reliability lessons rather than a
feature checklist. Ported: upstream body and tool repairs, reasoning history,
empty-text handling, conversation affinity, the `403 / 11140` restriction rule,
idle stream timeout and SSE keepalive, request-body limits, `x-api-key`
authentication, credential/refresh serialisation, catalogue single-flight and
the known-paid-rate guard, plus manual/auto credit-aware ordering, live expiry
checks, auto-mode snapshot sweeps and `402` rotation. Deliberately not ported:
DSML or printed-tool-call recovery, web-tool execution, prompt-rewrite modes,
`prompt_cache_key` injection, SQLite session routing, persistent rate-limit/quota
windows, amount-weighted balance routing beyond earliest-expiry ordering, the
6004 quota ladder and account-scope 429 ladder, catalogue curation rules tied to
the reference's own model ids, the mini-program growth-task chain, media and
extra providers, and static upstream API keys. `HANDOFF.md` records why each was
left out.
