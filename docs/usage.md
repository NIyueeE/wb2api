# Usage

> English | [简体中文](usage.zh.md)

This page is the operator's path through `wb2api`: put a credential in, start
the gateway, ask it what it can serve, and call it. Every command on it was run
end to end while the gateway was being verified — the login, the catalogue and
the API calls against a local stub upstream — and the configuration reference
lives in [Architecture](architecture.md).

## Build

```bash
cargo build --release      # or: just build-release
./target/release/wb2api --help
```

No configuration file is required: every setting has a `WB_`-prefixed
environment variable and a default, so a bare `serve` works. Running the binary
with no subcommand prints the configuration it resolved, which is the fastest
way to see what a deployment will actually do:

```
$ wb2api --accounts-dir ./accounts
wb2api 0.1.0 — resolved configuration
  bind            127.0.0.1:8788
  accounts dir    ./accounts
  config file     ./accounts/config.json
  api keys        0
  max concurrent  8
  welfare         on
  welfare gap     1.00s
  checkin hours   [0, 8]
  accounts        2
```

## Add an account to the pool

Three ways in, all of them ending as one `<uid>.json` file under the accounts
directory:

**1. Sign in through the device-code flow** (the normal way):

```bash
wb2api login --realm cn
```

The command asks the upstream for a `state`, prints the authorization URL, and
polls every two seconds until the browser approves it. The window is ten
minutes; an unapproved login simply expires and has to be started again. On
success it reads the nickname, writes `<uid>.json`, and exits:

```
Open this URL to authorise: https://copilot.tencent.com/authorize?state=st-…
wb2api: signed in as 演示账号 (demo-uid-0001) in the cn region
```

`--platform` is the string the upstream records; the stored identity is always
the desktop one (`"product": "workbuddy"`). What decides the outbound identity
is the credential's own `product` field, so a file edited to `cli` or `vscode`
is dispatched as that client — headers, chat host and body compression included.

**2. Drop a credential file in.** The on-disk shape is camelCase, the same one
the official desktop client writes, so a credential exported from either can be
copied straight in:

```json
{
  "uid": "demo-uid-0002",
  "nickname": "二号账号",
  "realm": "cn",
  "product": "workbuddy",
  "domain": "copilot.tencent.com",
  "accessToken": "…",
  "refreshToken": "…",
  "expiresAt": 4102444800,
  "enabled": true,
  "tasksEnabled": true,
  "source": "import"
}
```

`realm` is `cn` or `intl`; `product` is `workbuddy`, `vscode` or `cli`. A file
that cannot be parsed is skipped with a warning rather than stopping the
gateway, so one bad credential never takes the pool down.

**3. Copy the directory** from another machine — it is plain JSON, and
`accounts/` is git-ignored by design.

Check what the pool now holds, and whether each account can actually serve:

```bash
wb2api accounts
```

```
演示账号                         cn     workbuddy  ready
二号账号                         cn     workbuddy  disabled
```

The last column is the account's own explanation: `ready`, `disabled`,
`access token expired`, `login expired — run wb2api login again`, or
`cooling down for Ns`. Two flags on the file control it without deleting
anything: `enabled` keeps the account out of API dispatch, `tasksEnabled` keeps
it out of the welfare cycle. To retire an account for good, delete its file.

**The pool is loaded once, at startup.** A credential written while `serve` is
already running is not picked up until the next start — the rotation keeps using
the set it booted with. Add accounts first, then start; or restart after
adding. This is deliberate: a restart is the only moment the pool can take a
consistent snapshot of the directory.

Rotate a token by hand when one account is close to expiry:

```bash
wb2api refresh demo-uid-0001     # one account, by uid
wb2api refresh                   # every account that needs it
```

The upstream rotates the refresh token on every success, so the returned pair is
written back to the file. A refresh that comes back `401` marks the credential
dead, and only a fresh `login` recovers it.

## Start the gateway

```bash
wb2api serve                       # 127.0.0.1:8788
wb2api serve --host 0.0.0.0 --port 9000
```

```
wb2api: serving 2 account(s) from ./accounts on 127.0.0.1:8788
wb2api: no API key configured — the gateway is open; set WB_API_KEYS to close it
```

With `WB_API_KEYS` unset the gateway accepts every request, which is what a
first run wants and what a public bind must not have. Set it before exposing
the port:

```bash
WB_API_KEYS=key-one,key-two wb2api serve
```

`Ctrl-C` shuts down cleanly: the HTTP server drains, the welfare loop is
cancelled, and the process prints `wb2api: stopped`.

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

`/v1/models` has no standard for capabilities, so the flags are emitted under
every spelling the common clients read (`capabilities`, `abilities`,
`supports_*`, `input_modalities`, …).

When the upstream cannot be reached — a cold start with no network, or no
account that can serve the region — the gateway answers from a bundled snapshot
of the China desktop catalogue (27 ids) instead of an empty list, so a client
never concludes "this instance has no models" and gives up. A live fetch always
wins; the snapshot is a floor, not a ceiling.

## Call the endpoints

| Route | Family |
|-------|--------|
| `GET /health` | liveness, no credentials |
| `GET /v1/models` | `OpenAI` |
| `POST /v1/chat/completions` | `OpenAI` |
| `POST /v1/messages` | Anthropic Messages |
| `POST /v1/messages/count_tokens` | Anthropic Messages |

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
serve the region, then take the next one in round-robin order, skipping anything
cooling down or already in flight. One account may hold two requests at a time
(`MAX_IN_FLIGHT_PER_ACCOUNT`); when every candidate is busy the request waits up
to `WB_ACCOUNT_SLOT_WAIT_SECS` before failing, because a busy pool is a
transient state rather than a configuration error.

A request that fails moves to the next account, so one throttled credential
never fails a whole turn — up to `MAX_ATTEMPTS` (4) tries. A `401` refreshes the
token once and retries the same account before rotating away. A failed account
is parked for 60 seconds and the reason recorded on the file, which is what
`wb2api accounts` then shows. A host with no network path is treated as this
machine's problem, not the account's, so it does not park anything.

Requests carry a session key: the `x-session-id` / `x-conversation-id` headers,
the payload's `session_id` / `conversation_id`, or — when the client sends
nothing — one derived from the conversation's opening messages. That key becomes
the upstream conversation id, so a multi-turn conversation that stays on one
account keeps its prompt cache warm. The account itself is still chosen
round-robin per request.

## Run the welfare cycle

The background loop runs inside `serve` and works in hour windows, so a bare
`serve` claims the day's rewards on its own: the check-in and activity report at
`WB_CHECKIN_HOURS` (0 and 8), the travel and buddy-box routines at
`WB_TRAVEL_HOURS` (1 and 9), the token refresh at `WB_KEEPALIVE_HOURS` (2), and
the night-owl task at `WB_CAT_HOURS` (1). Each account is staggered by two
seconds and the calls are spaced by `WB_WELFARE_GAP_SECS`, the upstream's
anti-bot floor. `WB_WELFARE_ENABLED=false` turns the loop off without touching
the API.

To drive one cycle by hand — before the window opens, or to check what an
account would get:

```bash
wb2api welfare                          # every task-enabled China account
wb2api welfare --uid demo-uid-0001      # just this one
wb2api welfare --no-claim               # report progress, claim nothing
```

One cycle reports the streak, lights and claims the growth tasks, walks the cat
travel, opens the buddy boxes and asks the streak butler, then writes
`lastCheckin` and `lastActivityReport` back to the credential file so the next
cycle can tell "already done" from "not yet". Only China accounts with
`tasksEnabled` are touched, and every routine swallows its own errors: one
failed task never stops the rest of the cycle.

The daily check-in exists only in the China region, and it runs against the
billing host rather than the conversation host, which is why it is the one
routine that cannot be pointed at a stub.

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

## Troubleshooting

| Symptom | Cause | Fix |
|---------|-------|-----|
| `no accounts configured — run wb2api login --realm cn first` | the directory is empty | sign in, or drop a credential file in |
| `no usable cn account (2 of 2 loaded): …: access token expired` | the access token lapsed | `wb2api refresh`; a `401` means sign in again |
| `…: login expired — run wb2api login again` | the upstream killed the credential | `wb2api login --realm cn` |
| `…: cooling down for 40s` | the last request through that account failed | wait; the reason is on the file |
| `every cn account is busy (2 in flight)` | more concurrency than accounts × 2 | add accounts, or raise `WB_ACCOUNT_SLOT_WAIT_SECS` |
| `401 token expired: missing or invalid API key` | the client key is not in `WB_API_KEYS` | check the key, or unset `WB_API_KEYS` for an open gateway |
| `/v1/models` lists ids you did not expect | the bundled snapshot is answering | the upstream fetch failed; check the network and that an account is `ready` |
| a new credential is not being used | the pool was loaded before it existed | restart `serve` |
| `check this machine's network` in a `503` | no route to the upstream host | fix the network; the account is not parked |
