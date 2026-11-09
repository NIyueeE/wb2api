# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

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
