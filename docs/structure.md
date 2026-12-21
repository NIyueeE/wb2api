# Project structure

> English | [简体中文](structure.zh.md)

| Path | Purpose |
|------|---------|
| `src/main.rs` | the CLI: one command, `serve`, plus the bind options |
| `src/lib.rs` | crate root: module list, re-exports, extension-point notes |
| `src/config.rs` | small operator settings surface, environment-first optional `config.json`, internal constants |
| `src/error.rs` | the error type and its OpenAI / Anthropic mappings |
| `src/realm.rs` | the China upstream endpoints and their pinnable bases |
| `src/identity.rs` | the desktop / VSCode / CLI outbound header families |
| `src/account.rs` | the credential model, JWT claims, header sets |
| `src/store.rs` | one JSON file per account under `accounts/` |
| `src/storage.rs` | atomic owner-only writes for credential and password files |
| `src/pool.rs` | manual/auto selection, conversation affinity, cooldowns, restriction holds and in-flight slots |
| `src/http.rs` | the shared `reqwest` client and JSON helpers |
| `src/auth.rs` | device-code login and token rotation |
| `src/clock.rs` | fixed Beijing (UTC+8) wall-clock helpers, independent of the host timezone |
| `src/password.rs` | the admin password: PBKDF2 digest, verification, change |
| `src/panel.rs` | panel-managed settings and API keys in `accounts/panel/settings.json` |
| `src/credits.rs` | the credit snapshot: parsing, totals, live expiry, sweep lock and refresh |
| `src/session.rs` | the in-memory sessions and the login rate budget |
| `src/catalog.rs` | the model catalogue and its bundled fallback |
| `src/upstream/mod.rs` | the `ChatChannel` trait: the test and replacement channel seam |
| `src/upstream/body.rs` | outbound body building, tool-schema normalisation, tool-call repair and reasoning history |
| `src/upstream/sanitize.rs` | client-fingerprint cleaning for messages, tool descriptions and tool arguments |
| `src/upstream/open.rs` | the `WorkBuddy` channel with retries, failover, refresh and restriction handling |
| `src/upstream/sse.rs` | frame reading and the non-streaming fold |
| `src/api/mod.rs` | router, shared state, client-facing error mapping |
| `src/api/openai.rs` | `GET /v1/models`, `POST /v1/chat/completions` |
| `src/api/claude.rs` | `POST /v1/messages`, `POST /v1/messages/count_tokens` |
| `src/api/admin.rs` | the `/admin/*` routes: login, accounts, settings, API keys, pool, refresh, welfare |
| `src/api/responses.rs` | the `OpenAI` Responses routes and their translation |
| `src/api/credits.rs` | the credit routes |
| `src/api/logs.rs` | the log routes: the tail and the live stream |
| `src/api/stats.rs` | the counter middleware and the stats route |
| `src/api/models.rs` | the operator's catalogue view: provenance, rates, limits and capabilities |
| `src/api/cors.rs` | the browser origin policy |
| `src/observe.rs` | the log ring and the `tracing` layer that feeds it |
| `src/stats.rs` | the since-start request, token, credit and account counters |
| `src/throttle.rs` | the per-account, per-model cooldowns and their windows |
| `src/api/throttles.rs` | the throttle routes: read and lift |
| `src/api/models_config.rs` | the advertised-model list: read, set, clear |
| `src/web.rs` | the embedded panel routes (`/`, `/theme-init.js`, `/assets/*`) and their cache/security headers |
| `src/api/translate.rs` | Anthropic ⇄ Chat Completions |
| `src/api/stream.rs` | the two client-facing SSE converters |
| `src/api/session.rs` | session-key extraction and the stable opening used for account affinity |
| `src/welfare/mod.rs` | the cycle runner, routine outcomes and post-earning credit refresh |
| `src/welfare/tasks.rs` | the task catalogue and its calls |
| `src/welfare/events.rs` | the event payloads that light a task |
| `src/welfare/routines.rs` | check-in, activity, travel, box, butler |
| `src/welfare/business.rs` | terminal classification of claim-style upstream business refusals |
| `src/welfare/schedule.rs` | Beijing-day welfare progress, retry backoff, night-window opening and the daily cutoffs |
| `src/welfare/ledger.rs` | the persistent per-account growth-task ledger and scanner state |
| `src/scheduler.rs` | the due-state background loop, dynamic token refresh and auto credit sweep |
| `tests/cli.rs` | binary smoke tests |
| `tests/api.rs` | router tests over a stub upstream channel, including the embedded panel and welfare summary |
| `build.rs` | runs `bun run build` when `web/` inputs change; fails clearly when Bun or frontend dependencies are missing |
| `web/` | control-panel source (Vite, React, TypeScript, Tailwind); `bun.lock` pins dependencies, `public/theme-init.js` sets theme/language before first paint |
| `web/biome.json` | strict frontend lint/format configuration (Biome) run by `just web-check` and `just fmt` |
| `.bun-version` | the Bun version installed by `just setup`, shared CI setup and release builds |
| `Cargo.toml` | manifest: strict `[lints]`, tuned release profile, package metadata |
| `Cargo.lock` | committed (binary template convention) |
| `rust-toolchain.toml` | `channel = "stable"` + clippy/rustfmt components |
| `justfile` | `just setup` (hooks + Cargo tools + pinned Bun + frontend deps) / `fmt` / `test` / `check` (local hooks) / `verify` (CI/release deterministic gates incl. `web-check`) / `web-install` / `web-check` / `web-build` / `web-dev` / `build-release` / `image` (static musl + GHCR smoke test) / `deps` / `freshness` / `docs-gate-selfcheck` / `tag-check` / `tag` |
| `deny.toml` | cargo-deny policy: licenses / bans / advisories / sources |
| `githooks/pre-commit` | fast gates: fmt, secrets, machete, docs, clippy; a docs-only change takes the two-gate path |
| `githooks/pre-push` | heavy gates: audit, deny, test; a docs-only push takes the docs gate; a `v*` tag push runs the release review first |
| `githooks/pre-tag` | light release review: tag↔version, `Cargo.lock`, changelog shape, clean tree / absent tag, advisory checklist |
| `githooks/docs-only` | change-set classifier: all docs paths → the two-gate path; CI calls the same script |
| `githooks/check-docs` | docs ↔ code alignment gate: commands in both directions, lints, recipes, mirrors, CI/release wiring |
| `githooks/check-secrets` | secret scan on staged changes, or on a commit range in CI |
| `.github/actions/rust-setup/action.yml` | composite setup: Rust toolchain, cache, cargo tools, optional `just`, pinned Bun and frontend dependencies |
| `.github/actions/rust-gates/action.yml` | composite gates: `just verify` / `build-release` / `deps` / `image` |
| `.github/targets.json` | release and test-build target matrix: Linux x86_64/arm64, macOS arm64/x86_64, Windows x86_64 |
| `.github/workflows/ci.yml` | CI: classify; diff secret scan; shared Rust gates; macOS/Windows tests; actionlint/shellcheck/check-docs self-test; always-present `full check chain` gate |
| `.github/workflows/release.yml` | tag push (`v*`) → preflight → draft release + five archives/checksums + SBOM + attestations where supported + GHCR image → protected publish |
| `.github/workflows/test-build.yml` | manual per-commit test builds from the shared target config |
| `.github/workflows/security.yml` | weekly/manual `cargo audit` + `cargo deny`; advisory `cargo outdated` |
| `.github/dependabot.yml` | weekly grouped actions + cargo dependency updates |
| `AGENTS.md` | rules for AI coding agents (and humans) |
| `CONTRIBUTING.md` | how to contribute |
| `SECURITY.md` | vulnerability reporting policy |
| `LICENSE` | MIT |
| `Containerfile` | scratch image; the `BIN` build arg comes from `just image` |
| `.dockerignore` | image build context: only the binary and `Containerfile` |
| `deploy/wb2api.container` | system-level Podman Quadlet; pulls `ghcr.io/niyueee/wb2api:latest` from GHCR |
| `deploy/compose.yaml` | Compose service; pulls `ghcr.io/niyueee/wb2api:latest` from GHCR and mounts `./accounts` |
| `deploy/wb2api.service` | user systemd unit for the standalone release binary |
| `tests/check-docs.sh` | self-test: a broken docs mirror must fail |
| `.editorconfig` | cross-editor formatting basics |
| `.agents/skills/` | project-level skill root: each `<name>/SKILL.md` (or `<name>.md`) is discovered for sessions in this repo; `.gitkeep` keeps the empty directory tracked |
| `docs/` | modular documentation (this directory) |
| `accounts/` | runtime credentials, admin password digest, panel settings and optional `config.json`, git-ignored |

See also: [Architecture](architecture.md) · [Checks](checks.md) · [Lint policy](lint-policy.md) · [Release](release.md)
