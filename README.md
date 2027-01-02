# wb2api

> A Rust gateway that turns workbuddy.cn accounts into OpenAI- and
> Claude-compatible API endpoints, with automated daily welfare claiming.

[![CI](https://github.com/NIyueeE/wb2api/actions/workflows/ci.yml/badge.svg)](https://github.com/NIyueeE/wb2api/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[English](README.md) | [简体中文](README.zh.md)

`wb2api` re-implements the core of the workbuddy.cn (China region) reverse proxy
in Rust: device-code account login, automated daily welfare claiming, and
OpenAI / Claude Messages compatible endpoints. Use an account you own, not a
primary account.

## Disclaimer

This is an unofficial, independently developed project. It is not affiliated
with, sponsored by, or endorsed by Tencent, WorkBuddy, or their affiliates;
third-party names and marks are used only to identify the services involved.

The software is provided "as is" and "as available" under the MIT License,
without warranties of any kind, express or implied. You use it at your own
risk and are responsible for complying with the upstream terms of service,
applicable laws, and the rules of any account you use. Automating requests,
welfare claims or other actions may violate upstream terms and may lead to
rate limits, account restrictions, data loss or service interruption. Do not
use accounts you do not own or are not authorized to use, and do not use the
project to abuse, overload or unlawfully access any service.

To the maximum extent permitted by law, the project contributors are not
liable for any loss, account restriction, data loss, claim or damage arising
from use of or inability to use the software. Nothing in this disclaimer
excludes or limits liability that cannot be excluded or limited by applicable
law. This disclaimer is not legal advice; assess the risks with qualified
counsel before deploying or redistributing the project.

## Scope

The gateway serves China WorkBuddy accounts only. Its bilingual browser control
panel is embedded in the single binary and served at `/`; the design, build and
operator guide is [docs/panel.md](docs/panel.md). Scoped multi-key permissions,
media generation, a usage ledger, an update checker, other providers and the
international region stay out of scope.

What the crate does:

- **Account login**: device-code OAuth against the workbuddy.cn plugin
  endpoints, with refresh-token rotation and JSON credential files on disk.
  Started and polled over HTTP (`POST /admin/login`,
  `GET /admin/login/{state}`), because the service stays up. Access tokens are
  renewed proactively a day before expiry (even when welfare is disabled); a
  credential the upstream refuses is marked `login expired` with the upstream's
  reason and re-validated every six hours, so a stale refusal recovers on its
  own, while a dead login can be reconnected from the console or by starting a
  login with its `uid`. Static `ck_` / `pt_` API keys are not supported.
- **Automated welfare**: daily check-in, activity reporting, growth tasks,
  cat travel, buddy boxes and the streak butler, driven by a Beijing-time due
  scheduler with persisted per-account progress, backoff retries and an
  explicit night-window rule instead of fixed hour slots. Growth tasks use
  zero-credit event reports, live task metadata and a live free model rather
  than possibly billed fixed ids; a persistent per-account activity-task ledger
  and 15-minute scanner keep one-time tasks visible and claimable, with a
  per-account Activity tasks section in the panel; plus a one-shot
  `POST /admin/welfare` for running a cycle by hand. Tasks the operator
  completes by hand are claimed automatically on the next scan.
- **API endpoints**: `GET /v1/models`, `POST /v1/chat/completions`,
  `POST /v1/messages` (plus `count_tokens`) and `POST /v1/responses`, streaming
  and non-streaming, backed by an account pool with failover, priority and
  per-conversation affinity. Outbound requests are normalised for the
  upstream's stricter rules: client fingerprints, tool schemas, tool-call
  pairing, reasoning history, and Responses compaction, custom tools and
  namespaces.
- **Pool modes**: `auto` (default) orders new conversations by the soonest
  expiring credits and refreshes stale credit snapshots in the background;
  `manual` follows the operator's per-account priority. Both keep conversation
  stickiness so the upstream prompt cache stays warm; `GET`/`PATCH /admin/pool`
  inspect or switch the persisted mode and clear stale bindings.
- **Control panel**: a single-screen bilingual console embedded in the binary
  at `/`. It signs in with the admin password, changes the bootstrap password,
  adds accounts by device-code login or import, reconnects an expired account
  in place, manages the pool live, creates
  and revokes API keys, edits pool mode, welfare automation and advertised
  models (showing the current catalogue's input types, thinking-effort levels,
  context/output limits and capabilities, and marking saved selections the
  catalogue no longer lists as expired), runs
  welfare by hand, shows a since-start runtime overview (including per-account
  upstream-reported credit use) and exposes a live log tail with route stats,
  model cooldowns, quota windows and read-only deployment info. Sign-in can
  optionally remember the session in the current browser.
  Chinese/English and light/dark (system-following by default) are built in.
- **Operator routes**: `/admin/*` is the primary configuration entry and needs
  no config file for a first start. It manages the pool live (import, list,
  enable/disable, retire, refresh), creates and revokes API keys, and persists
  panel preferences for models, pool mode and welfare; the password is minted
  and printed once on first start. Account edits and operator state are
  preserved across token refreshes and re-login.
- **Observable**: the credit balance and its packages, each model's credit
  multiplier, per-account upstream-reported chat credit use, the gateway's own
  log and its since-start counters, all readable over HTTP (`/admin/credits`,
  `/admin/models`, `/admin/logs`, `/admin/stats` and a live
  `/admin/logs/stream`), with an origin policy so a browser panel hosted on
  another origin can call the gateway (`WB_CORS_ORIGINS`). Accepted
  chats log their model, account prefix and elapsed time.

## Project constraints

- All six feature groups serve this China WorkBuddy reverse proxy, with its
  embedded control panel as the primary configuration entry. Other providers,
  the international service, scoped multi-key permissions, media generation, a
  usage ledger and an update checker stay out of scope.
- Live validation uses a model that `/v1/models` marks `isFree`. Paid models
  are not used for tests.
- A real-account check uses the device-code flow on an account you own.
  Static `ck_` / `pt_` API keys are rejected with an explicit error; only OAuth
  credentials are supported. Credentials, tokens and admin sessions stay out
  of the repository, documentation and chat.
- Configuration is operator environment variables and an optional `config.json`,
  plus panel-managed state (`accounts/panel/settings.json`); runtime state is
  JSON under `accounts/`. There is no database.
- The license is MIT. Releases are `v*` tags; the manifest is `0.1.5`, the
  current release is `v0.1.5` (2026-12-31), and `v0.1.0` is the first release.
  The repository, release assets and GHCR image are public.

## Features

- Latest stable toolchain: `rust-toolchain.toml` declares `channel = "stable"`,
  so rustup resolves the newest stable release on each machine. `clippy` and
  `rustfmt` are required components.
- Strict lints: `unsafe_code = "forbid"`; clippy `all` and `pedantic` are
  denied. The embedded console is typechecked under strict TypeScript and
  linted/formatted by Biome with React, a11y and type-aware rules and warnings
  denied (see [Lint policy](docs/lint-policy.md)).
- Layered check gates: pre-commit runs the fast checks, pre-push runs the heavy
  checks, and CI adds the release build, macOS/Windows tests, an image smoke
  test and workflow/hook lint (see [Checks](docs/checks.md)).
- Reviewed, tag-driven releases: `just tag` runs a local release review.
  Pushing a `v*` tag publishes a draft release with five archives
  (Linux x86_64/arm64, macOS arm64/x86_64, Windows x86_64), SHA-256 files,
  a CycloneDX SBOM, build attestations where supported and a GHCR image
  (see [Release](docs/release.md)).
- Rust 2024 edition.
- Frontend toolchain: Bun is pinned in `.bun-version` and installed by
  `just setup`; Vite builds the console at compile time so the release binary
  needs no JavaScript runtime or static directory.

## Quick start

```bash
git clone https://github.com/NIyueeE/wb2api.git
cd wb2api

# one-time setup per clone: activate hooks + install Rust tools and pinned Bun
just setup   # (or manually: git config core.hooksPath githooks)

cargo run -- serve
# open the control panel at http://127.0.0.1:8788/

# run the full local check chain (pre-commit + pre-push) any time
just check

# optional: build and smoke-test the container image locally
# (Linux; needs musl-tools and docker or podman)
just image
```

For production, [Deployment](docs/deploy.md) covers Podman Quadlet, Compose and
standalone-binary deployments; both container manifests pull the published GHCR
image directly.

`serve` is the only command. The gateway is a long-running service, so signing
an account in, listing the pool, refreshing a token and running a welfare cycle
are HTTP routes on it, not one-shot commands.
`--host` and `--port` (or `WB_HOST` / `WB_PORT`) set the bind, which defaults to
the loopback interface.

```bash
# the first start mints an admin password and prints it once; exchange it for a
# session token
curl -s -X POST localhost:8788/admin/session \
  -H 'Content-Type: application/json' -d '{"password":"…"}'

# sign an account in: the answer carries the URL a human has to open
curl -s -X POST localhost:8788/admin/login \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d '{"realm":"cn"}'

# then poll the state it returned, and the account is in the rotation
curl -s -H 'Authorization: Bearer <token>' localhost:8788/admin/login/<state>

# or import a credential exported from the desktop client, with no restart
curl -s -X POST localhost:8788/admin/accounts \
  -H 'Authorization: Bearer <token>' -H 'Content-Type: application/json' \
  -d @credential.json
```

[Usage](docs/usage.md) walks the whole operator path: the initial password and
the sessions it mints, the admin routes, the static and panel-managed API keys
and admin keys that guard the two halves of the surface, how `/v1/models` picks
between the upstream's per-agent model lists, a worked example per route family,
and what the account queue does when a credential fails. [Control panel](docs/panel.md)
describes the embedded console, its API usage, build pipeline and development
workflow.

## Documentation

| Document | Content |
|----------|---------|
| [docs/architecture.md](docs/architecture.md) | module layout, request flow, extension points, configuration |
| [docs/usage.md](docs/usage.md) | the operator path: accounts, models, endpoints, troubleshooting |
| [docs/deploy.md](docs/deploy.md) | deployment: Podman Quadlet, Compose, standalone binary |
| [docs/panel.md](docs/panel.md) | embedded control panel: screens, API contract, build and development |
| [docs/using-this-template.md](docs/using-this-template.md) | where this project came from, and how to derive further |
| [docs/checks.md](docs/checks.md) | the gates, docs-only path, layered hooks, CI |
| [docs/lint-policy.md](docs/lint-policy.md) | every lint and its level, waiver rules |
| [docs/release.md](docs/release.md) | tag review, then archives, checksums and GHCR image |
| [docs/structure.md](docs/structure.md) | what every file in this repo is for |
| [HANDOFF.md](HANDOFF.md) | agent handoff: current state, decisions, open threads |
| [CONTRIBUTING.md](CONTRIBUTING.md) | how to contribute |
| [SECURITY.md](SECURITY.md) | reporting vulnerabilities |
| [AGENTS.md](AGENTS.md) | rules for AI coding agents (and humans) |

Every page under `docs/` has a `*.zh.md` 简体中文 counterpart; the README pair
is mirrored too. Repository meta files (`AGENTS.md`, `HANDOFF.md`,
`CONTRIBUTING.md`, `SECURITY.md`, `CHANGELOG.md`) are English-only.

## Configuration

Every setting has a `WB_`-prefixed environment variable and a default, so a bare
`serve` works with no configuration file. Credentials are written to `accounts/`
at runtime and never committed. The full table is in
[Architecture](docs/architecture.md).

## Contributing

PRs are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Distributed under the MIT license. See [`LICENSE`](LICENSE) for details.

© 2026 wb2api contributors
