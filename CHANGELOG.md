# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **An initial admin password.** A fresh install has no keys, so the first start
  mints a random password, prints it once, and stores only a PBKDF2-HMAC-SHA256
  digest in `accounts/auth.json` — 600,000 iterations, a per-password salt, the
  OWASP figure for this KDF. There is no default password: the reference
  implementation's `admin` is a well-known credential on a port-mapped service,
  which is not a control. `mustChange` is reported until an operator replaces it,
  and a non-loopback bind repeats the warning on every start while it is true.
- `POST /admin/session` exchanges that password for a session token;
  `GET`/`DELETE /admin/session` check and revoke one. Tokens live in the
  `Authorization` header only — a session in a query string leaks through browser
  history, `Referer` and every proxy access log — for twelve hours, at most
  sixteen at a time, and never across a restart.
- `POST /admin/password` replaces the password, requiring the current one even
  for a caller holding an admin key, and revoking every session afterwards so a
  token issued before the change cannot outlive it.
- A global login budget: five wrong passwords per rolling minute, cleared by a
  success, answered with `429` and a `Retry-After`. Keying it on the peer address
  would mean trusting a socket — or, behind a proxy, a header an attacker
  controls; a global budget cannot be walked around by rotating source
  addresses. The derivation runs on a blocking thread so 600,000 iterations
  never occupy an async worker.
- `WB_ADMIN_SESSION_TTL_SECS` moves the session lifetime (default 12 hours).

### Changed

- **`WB_ADMIN_KEYS` no longer falls back to `WB_API_KEYS`.** The two halves of
  the surface have different blast radii — one spends a conversation, the other
  imports and retires accounts — so a chat key never opens `/admin/*` and an
  admin key never opens `/v1/*`. With neither set the LLM routes stay open as
  before and the admin routes are closed, which is the point of the initial
  password.
- `config.json` now also accepts `models_cache_ttl_secs`, which the environment
  supported but the file did not.

### Fixed

- The accounts listing and the admin routes are unchanged in shape, but the
  admin surface is no longer reachable without a credential on a fresh install.


- `/admin/*`: the operator surface, as routes rather than commands. `POST
  /admin/login` starts a device-code login and returns the URL a human has to
  open; `GET /admin/login/{state}` reports `pending` / `completed` / `expired` /
  `failed` and stores the account on completion; `DELETE /admin/login/{state}`
  abandons one. `GET/POST /admin/accounts` lists and imports credentials,
  `PATCH/DELETE /admin/accounts/{uid}` enables, disables and retires them,
  `POST /admin/accounts/{uid}/refresh` and `POST /admin/accounts/refresh`
  rotate tokens, and `POST /admin/welfare` runs one cycle with an optional
  `uid` and `claim`. `GET /admin/config` reports the resolved settings with the
  keys as counts. Every mutation goes through the live `AccountPool`, so an
  imported account is in the rotation on the next request and a disabled one is
  out of it — no restart.
- `WB_ADMIN_KEYS`: a separate key set for the admin routes, falling back to
  `WB_API_KEYS` when unset so a single-secret deployment has one value to
  rotate. Once both are set they no longer substitute for each other: a chat
  key cannot manage accounts and an admin key cannot spend a chat.
- The login window is now enforced inside `AuthFlow::poll` (ten minutes), so a
  caller polling a dead state is told `expired` rather than waiting forever.
- `welfare::run_account`: the one place that runs a cycle and persists what it
  learned, shared by the scheduler and the admin route.
- `docs/usage.md`: the operator path, rewritten around the admin routes, plus a
  container section covering the `WB_HOST` bind and the rootless uid mapping.

### Changed

- **The binary has one subcommand, `serve`.** The `login`, `accounts`,
  `refresh` and `welfare` commands are gone: each of them had to be run against
  a process that was already holding the accounts in memory, which is exactly
  the state a one-shot command cannot see. `serve` keeps its `--host` / `--port`
  options, which default to the loopback interface.
- `AppState` carries the shared `AuthFlow` and `WelfareRunner` alongside the
  pool, the channel and the settings, so the admin routes and the background
  loop work over one account view.
- `AccountPool::remove` drops an account and its in-flight count together, so a
  lease held across a removal releases into a pool that no longer tracks it.

### Fixed

- `GET /admin/accounts` answers from the account summary, never from the
  credential itself: a listing has to be safe to log and to hand to a browser.
- The admin routes answer `401` on a bad key instead of a `200` carrying an
  error body.


- Project skeleton derived from
  [`rust-agents-template`](https://github.com/NIyueeE/rust-agents-template):
  strict `[lints]`, layered git hooks, bilingual docs and CI/CD. The `deny.toml`
  license allowlist gained `CDLA-Permissive-2.0` for the `webpki-roots` crate
  that `reqwest`'s `rustls-tls` feature pulls in, and the image smoke test now
  greps the binary name instead of the template's greeting.
- The domain layer: `realm` (the two upstream regions and their endpoints, with
  an operator-pinnable China conversation base), `identity` (the desktop /
  `VSCode` / `CLI` outbound header families, including the conversation-id
  derivation and trace headers), `account` (the credential model, JWT claim
  reading without verification, and the chat / billing header sets), `store`
  (one JSON file per account), `pool` (weighted round-robin selection with
  per-account cooldowns and in-flight slots), `http` (the shared client and
  JSON helpers), `config` (environment-first settings with an optional
  `config.json`) and `error` (the mappings onto OpenAI and Anthropic error
  bodies).
- `auth`: the device-code login flow (`wb2api login`) and access-token refresh
  (`wb2api refresh`), plus the `accounts` listing that shows each credential's
  live state. The flow is headless by design — the URL is printed and polled,
  with no local redirect server.
- `upstream`: the chat channel behind a `ChatChannel` trait, so a second vendor
  is a new implementation rather than a change to every route. The `WorkBuddy`
  side builds the outbound body (role normalisation, fingerprint neutralisation,
  empty-part guard, forced `stream` with usage), leases an account from the pool,
  retries across accounts, and refreshes once on a 401 before rotating away.
  `SseLineStream` splits the upstream byte stream into frames and `ChunkFolder`
  folds them into one non-streaming completion, including the CJK-aware token
  estimate the upstream omits.
- `api`: the HTTP router with `GET /v1/models`, `POST /v1/chat/completions` and
  `POST /v1/messages` plus `count_tokens`, streaming and non-streaming. The
  Anthropic translation table covers system prompts, tool use and tool results,
  images, documents, `tool_choice`, thinking budgets and the usage arithmetic
  that subtracts the cached prefix. `catalog` fetches `/v3/config`, caches it
  per region for five minutes, and falls back to a bundled snapshot so a cold
  start never advertises an empty model list. `wb2api serve` runs the router
  with graceful shutdown.
- `welfare`: the daily cycle — check-in, activity report, growth tasks, cat
  travel, buddy blind boxes and the streak butler — driven by a declarative task
  catalogue and an event builder that rotates expert and team ids so progress
  advances. Each routine swallows its own errors so one dead endpoint cannot
  abort a cycle, and a desktop-only task is skipped honestly with its deep link
  instead of being forged. `scheduler` runs the loop on configurable hour
  windows, staggering accounts so a burst from one host never looks automated.
- `docs/architecture.md`: the module layout, the request flow, the three
  extension points, the full configuration table and the failure policy.
- `docs/usage.md`: the operator's path through the gateway — the three ways an
  account enters the rotation and the flags that keep one out of it, the fact
  that the pool is loaded once at startup, how `/v1/models` picks between the
  upstream's per-agent model lists and when the bundled snapshot answers, a
  worked example per route family, the queue's round-robin / failover / cooldown
  rules, the welfare windows and the one-shot `wb2api welfare` run, and a
  troubleshooting table keyed on the errors the gateway actually emits.

### Changed

- `Account::note_failure` takes a `Duration` rather than a second count.
