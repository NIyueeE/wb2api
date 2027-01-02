# HANDOFF.md — working state for agents

Agent-facing handoff notes. AGENTS.md owns the **rules**; this file owns the
**state**: where the project stands, which decisions were made and why, and
what is still open. Update this file (in the same commit) whenever you change
something the next session needs to know.

## Quick orientation

- What this repo is: `wb2api` — a Rust gateway that turns workbuddy.cn (China
  region) accounts into OpenAI- and Claude-compatible API endpoints, plus the
  automated daily welfare cycle. Derived from
  [`rust-agents-template`](https://github.com/NIyueeE/rust-agents-template); see
  `docs/using-this-template.md` for what the derivation changed.
- Read order: AGENTS.md (rules) → this file (state) → docs/ (topic pages).
- Local loop: `just setup` (once) → `just check` (local hooks) → commit/push.
  CI/release use the context-free `just verify`, `just build-release` and
  `just deps`.
- Tests: `just test` (cargo-nextest when installed, otherwise `cargo test`);
  `just web-check` runs strict TypeScript + `bun test` for the console.

## Working agreements

These were settled during the 2026-12-16 hardening and live-validation work;
the scope was later extended for the planned control panel:

- The product is a minimal China WorkBuddy reverse proxy. The six feature
  groups serve it; the embedded bilingual control panel at `/` is the primary
  configuration entry. Other providers, the international service, scoped
  multi-key permissions, media generation, a usage ledger and an update checker
  are out of scope.
- The frontend lives under `web/` (Bun pinned by `.bun-version`, Vite, React,
  TypeScript strict, Tailwind) and is built by `build.rs` into the Rust binary.
  It stays a single page at `/` with no router, sidebar or client-side history;
  low-frequency flows are dialogs and a bottom diagnostics sheet. Theme
  (`system`/`light`/`dark`, system by default) and language (`zh`/`en`, browser
  default) are browser-local preferences, never server state. Logs are a
  read-only `since=seq` tail; SSE stays for shells. Do not add a UI component
  library, query library, Playwright suite or multi-page routing without a fresh
  decision.
- Live validation uses a model marked `isFree` in `/v1/models`. Paid models are
  never used for tests. A real-account check uses the device-code flow on an
  account the operator owns.
- Credentials, tokens and admin session keys never appear in the repository,
  documentation or chat. Temporary test keys live in the environment and are
  removed when the test ends.
- For API-only validation start with `WB_WELFARE_ENABLED=false` and, unless the
  auto-mode billing sweep is what is under test, `WB_POOL_MODE=manual`. A manual
  `/admin/welfare` run is a separate decision because it can claim rewards.
- The license is MIT. Releases are `v*` tags; the manifest and current release
  are `0.1.6` (`v0.1.6`, 2027-01-02); `v0.1.5`, `v0.1.4`, `v0.1.3`, `v0.1.2`, `v0.1.1` and `v0.1.0` were earlier public
  releases. The repository, release assets and GHCR image are public.
- Configuration is environment variables plus an optional `config.json`, read
  once at startup. Runtime state is JSON under `accounts/`; there is no
  database. One process owns an accounts directory, and that directory must be
  writable: the refresh token is single-use and rotates on every refresh, so a
  second process (or a desktop client still refreshing the same login) can
  revoke the session, and a persistent write failure after a rotation strands
  the credential.
- The two reference projects under `reference/` are local and git-ignored.
  Borrow WorkBuddy protocol and reliability ideas only; their review is
  recorded below.
- Static upstream API keys (`ck_` / `pt_`) are not supported. `POST
  /admin/accounts` rejects them and a dropped credential is not dispatchable;
  only device-code or exported OAuth credentials are served.

## Current state (2027-01-02)

- **v0.1.6 is the current release (2027-01-02).** The 2027-01-02 pass covered
  the model manager's current-catalogue view, thinking-effort metadata and
  snapshot refresh; live quota/cooldown countdowns; login-expiry hardening; and
  the four-way pre-release audit described below. Tests at this point: **607
  unit + 120 router + 5 CLI + 75 Bun**; `just verify` and `just check` passed.
  Version is `0.1.6` in `Cargo.toml`, `Cargo.lock` and `web/package.json`;
  `CHANGELOG.md` has the dated section.
- **Pre-release audit and hardening (v0.1.6).** Four read-only
  subagents reviewed auth/scheduling, HTTP/streaming, the console and
  config/catalogue against the current tree; verified findings were fixed.
  Streaming pumps now cancel on client disconnect and release the chat permit
  and account lease; a no-op account update no longer serialises and fsyncs
  under the pool store lock; non-streaming upstream calls share one pooled HTTP
  client; pre-dispatch renewal runs up to four accounts at once and only backs
  off after a failure; mixed quota/rate-limit prechecks return `429` with the
  shortest `Retry-After`; startup binds before minting a password, an unreadable
  `auth.json` refuses startup, corrupt panel state fails closed and is
  preserved, and panel writes serialise persist plus apply; `/admin/models`
  reads rows and provenance from one cached snapshot; welfare retries clamp
  into the 00:05–23:30 window and the scheduler skips welfare/auto-credit
  passes during a restriction hold; partial credit lists are marked `partial`
  and a plain credit-detail GET never calls upstream; the reasoning-effort
  dispatch table matches the 25-model snapshot with a consistency test;
  tool-call deltas without an index no longer truncate, absurd indices are
  bounded, and argument/reasoning accumulation is linear; console fixes cover
  login-poll retry, pinned model lists, unified welfare eligibility, stale-bar
  accounting, credit coverage, never-refreshed detail, cached Intl formatters,
  open-only menu listeners and event-driven settings/key polling.
- **The model manager surfaces input modalities and thinking-effort controls
  (v0.1.6).** A live `/v3/config` read on 2027-01-02 showed all 25
  advertised CLI models accepting images (`supportsImages: true`) and carrying
  a per-model `reasoning` object: 21 publish `supportedEfforts` (11×
  `low/high/max`, 1× `low/high/xhigh`, 5× `low/medium/high/xhigh/max`, 1×
  `high/xhigh`, 3× `high` only) and 4 publish a pinned `effort`
  (`fast-model`/`balanced-model`/`deep-model` at `medium`, `mimo-v2.6-pro` at
  `high`). The catalogue now exposes `input_modalities`, `reasoning_efforts`,
  `reasoning_default_effort`, `reasoning_fixed_effort` and
  `reasoning_can_disable` (the reference's field names); `/v1/models` and
  `/admin/models` carry them, and the console lists the input types plus the
  thinking-level count/list (with default and whether thinking can be disabled)
  on the first metadata line. The bundled snapshot was refreshed from the same
  2027-01-02 live fetch to the 25 models it listed (all priced, one free), so
  it now carries the same controls for every row it contains.
- **The model manager reflects the current catalogue and marks stale selections
  (v0.1.6).** The advertised-models dialog expands `prefix*` rules and
  resolves the saved list against the catalogue: entries that match nothing
  appear in a separate expired section (labelled “no longer offered” against a
  live fetch, “not found” against a last-known or bundled fallback) with their
  own checkboxes, so unchecking and saving removes them; “selected N of M”
  counts only catalogue models. `/admin/models` reports `stale` (the latest
  refresh failed) and `snapshotDate`; a bundled answer dates `fetchedAt` to the
  snapshot day instead of now. The 2026-11-10 17-row snapshot, which still
  listed retired ids such as `auto`, `hy3` and `glm-5.2`, was replaced. The
  dialog never auto-prunes a saved stale selection; it stays until unchecked,
  and `/v1/models` keeps intersecting any saved list with the current
  catalogue, so it can never advertise a model the catalogue does not hold.
- **Login expiry was investigated against the live upstream and the renewal /
  revalidation path hardened (v0.1.6).** Live probes: a valid refresh
  succeeds with the current request headers; the access token lives 28 days and
  the refresh token is a sliding 30-day Keycloak `Offline` token (new `iat/exp`
  = refresh time + 30 days); a dead refresh token is refused as HTTP 401 JSON
  (`code 12153`, `invalid_grant`); a dead access token is refused as APISIX HTML
  401 with `WWW-Authenticate: Bearer realm="copilot", error="invalid_token"`.
  A continuously running process therefore renews around day 27 and keeps a
  healthy login alive; the old “登录过期” was most plausibly a missed historical
  renewal (v0.1.4 refreshed only inside the welfare-enabled cycle with a
  five-minute margin and had no pre-dispatch renewal), after which the flag was
  sticky and its reason was overwritten. Changes: 24-hour renewal margin;
  six-hour re-check of a refused credential (first check at startup) so a stale
  or false refusal recovers without a login, logged when accepted again;
  credentials with no known expiry renewed on that bounded interval; refusal
  reasons (upstream `code`/`msg` or the `WWW-Authenticate` challenge) kept in
  `lastError` and no longer overwritten by later failures, `Error::summary` or
  the chat 401 handler; token-less `200` refused only when auth-shaped
  (401/12153/`invalid_grant`/…), numeric-string codes parsed; rotated
  credentials persisted with retries and an explicit error when they cannot be;
  “Refresh all tokens” and the console's refresh actions cover refused and
  unknown-expiry accounts; `GET /admin/accounts` exposes `hasRefreshToken` and
  the expanded detail warns when it is missing.
- **Console waits tick live and hidden state bugs were fixed.** Quota resets,
  model and account cooldowns, welfare retry due state, the pool restriction
  hold and diagnostics throttles/quotas count down every second from a shared
  clock (`web/src/hooks/useNow.ts`, `web/src/lib/quota.ts`); `重置于 HH:MM`
  became a sentence naming the wait plus the Beijing time, with due and unknown
  states. Quota windows with a missing or past reset are dropped and a later
  report clears a stale full row; quota parsing accepts numeric/string reset and
  percent fields. Failed polls after first data show a stale notice, and quotas
  and pending logins join the stale bar. Manual welfare skips login-expired,
  restricted or cooling accounts (explicit `uid` answers `400`) instead of
  spending requests on refusals, and the row action is disabled for them;
  manual credit sweeps share the eligibility rule with the snapshot refresh.
  The runtime overview shows the top four models/accounts plus a summed “N
  more not shown” note and explains that account tallies only cover attributed
  requests. Tests at this point: **607 unit + 120 router + 5 CLI + 75 Bun**;
  `githooks/check-docs`, `bun run check`, the full Rust test suite, `cargo
  clippy` and the dependency audits passed.

- **v0.1.5 was the previous release (2026-12-31).** Login-expiry hardening and
  the re-login entry. Token renewal is its own minute pass outside the welfare switch,
  opens an hour before expiry, and also refreshes an expired-but-refreshable
  token before dispatch. A refresh the upstream refuses marks the account
  `login expired` with the reason in `lastError`; a chat `401` whose refresh
  proves the credential dead records `login expired — sign in again` instead of
  the raw HTML page and answers a named `401` when no other account can serve.
  `POST /admin/login` takes an optional `uid`; a completed poll is only accepted
  for that account (`mismatch: true` otherwise, nothing stored), and the console
  shows a “Sign in again” action for `login expired` / `token expired` accounts
  and in every overflow menu. Failure, success and restriction writebacks plus
  credit-error labels are guarded by the access token the attempt carried; an
  import starts from a clean local failure state. Tests at this point: **562
  unit + 117 router + 5 CLI + 44 Bun**; `just verify` and `just check` passed.
  Version is `0.1.5` in `Cargo.toml`, `Cargo.lock` and `web/package.json`;
  `CHANGELOG.md` has the dated section.

- **v0.1.4 was the previous release (2026-12-21).** The state-visibility pass:
  `GET /admin/accounts` carries live account-wide deadlines, per-model cooldowns
  and full upstream quota windows, so dispatch limits no longer stay hidden in
  the diagnostics sheet; the console shows model-cooling and quota-exhausted
  chips with the affected models and remaining/reset times in the expanded
  detail. The token-refresh writeback compares against the instant the refresh
  began, so a failure recorded during the refresh keeps its cooldown and reason
  instead of being overwritten by the pre-refresh snapshot. The console now
  polls `/admin/pool` for the pool-wide restriction hold and offers the clear
  action, polls pending logins with the same five-second cadence, and refreshes
  account rows immediately after lifting model cooldowns. This follows the
  reference's per-account `modelCooldowns`/`cooldownFor` view, without porting
  its routing or provider features. Tests at this point: **550 unit + 115
  router + 5 CLI + 42 Bun**; `just verify` and `just check` passed. Version is
  `0.1.4` in `Cargo.toml`, `Cargo.lock` and `web/package.json`; `CHANGELOG.md`
  has the dated section.
- **v0.1.3 was the previous release (2026-12-21).** The post-v0.1.2 hardening
  pass: the streak butler now classifies WorkBuddy's HTTP 400 business envelopes
  ("already claimed", "campaign expired/not open", "no chances left") as
  terminal completed work instead of routine failures, which removes the
  permanent `4/5` retry state reported after a successful gift/compensation
  attempt. Growth-task claims (including the web-host fallback) share the same
  `src/welfare/business.rs` classifier. The session affinity key now includes
  the first assistant reply so conversations with the same opening line stop
  evicting each other; the key changes once when that reply arrives and is
  stable afterwards. Empty or missing system prompts are repaired before
  egress, the obsolete numeric fingerprint rewrite was removed, and panel
  responses now carry `X-Robots-Tag: noindex, nofollow` plus the matching HTML
  meta tag. The local reference clones were brought to root v2.0.8 and
  hawklithm `0aa126b`; see the 2026-12-21 reference review below. Tests at this
  point: **548 unit + 112 router + 5 CLI + 42 Bun**; `just verify` passed.
  Version is `0.1.3` in `Cargo.toml`, `Cargo.lock` and `web/package.json`;
  `CHANGELOG.md` has the dated section.
- **v0.1.2 was the previous release (2026-12-18).** The audit pass fixed welfare
  routines treating upstream business errors as success (check-in's strict
  `active`/`today_checked_in` pair, travel/box/butler envelopes and retried
  butler transport failures), manual `/admin/welfare` refusing non-personal or
  `tasksEnabled: false` explicit uids and refreshing near-expiry tokens first,
  and bulk token refresh staggering by the upstream gap. Streaming protocol
  fixes cover usage-block selection by token total with prompt/completion
  fallback, Responses `finish_reason` without a delta, buffered tool-call
  names/arguments and ids, unwrapped custom-tool input deltas, truncated-tool
  incomplete status, compaction `response.output_item.added`, and per-account
  failure counters. Credit/account hardening covers partial snapshots always
  ranking unknown, millisecond/bounded (30-day) quota reset stamps, on-demand
  credit detail sharing the sweep lock, lenient scalar coercion on credential
  load, case-insensitive reserved state-file names, newer-mtime duplicate
  selection, bounded pending logins and `http(s)` authorization URLs. The
  console no longer clears a newer session on a late 401 from an old token,
  recovers its log tail when the gateway restarts at seq 0, detects language
  from the browser when storage is disabled, disables welfare actions for
  ineligible accounts, and only renders `http(s)` authorization links. SIGTERM
  now triggers the same graceful shutdown as Ctrl+C. Version is `0.1.2` in
  `Cargo.toml`, `Cargo.lock` and `web/package.json`; `CHANGELOG.md` has the
  dated section.
- **v0.1.1 is released (2026-12-17).** The console now keeps
  activity tasks inside each account's expanded detail (collapsed-row summary;
  claimed/expired/retired history collapsed) and adds a since-start runtime
  overview card below service settings. The theme control is a styled menu, the
  API chip reads “API protected” once a key exists, the decorative settings
  header icon is gone, and the task-check spinner no longer sticks. The
  advertised-models dialog shows context/output limits and capabilities from the
  existing catalogue, and sign-in has an opt-in remember-this-browser option
  that mirrors the token into `localStorage` without changing the 12-hour
  server session. The runtime overview also ranks accounts by the
  upstream-reported credits used; missing credit reports stay null rather than
  being estimated.
  Token-refresh failures and a busy credit sweep are surfaced in the console.
  The v0.1.1 documentation pass re-read the current-state prose, examples,
  version references, session-storage wording, task placement and stats/credit
  fields across both languages. The backend audit fixed manual-task auto-claim,
  `claim:false` across the welfare routines, stale credential/token writeback
  races,
  reserved/unsafe account filenames, non-ASCII uid panics, password-change/login
  ordering, scheduler retry of dead credentials, quota registry sharing and
  streaming recording, expired throttle/quota eviction, `stream_options` usage
  forcing, Responses `response.incomplete`, log `seq` paging, CORS header
  coverage, session-key bounds, credit-summary partial/error handling with
  previous-detailed preservation, partial-snapshot retry, and the shortest
  429 `Retry-After` across attempts. Version is `0.1.1` in `Cargo.toml`,
  `Cargo.lock` and `web/package.json`; `CHANGELOG.md` has the dated section. The
  tag and GitHub Release are public.
- **Growth tasks now track the live campaign list (2026-12-17).** A read-only
  live probe of the single account's `/v2/activity/growth/tasks` returned four
  desktop tasks and no new codes: `RichMeow_Chat` (“桌面端对话1次”, claimed,
  50 credits, `valid_end` 2026-12-17T23:59+08:00), `wb_finder_follow`
  (claimed, 50, WeChat WorkBuddy mini-program follow 24h), `Buddy_APP_Click`
  (accepted 0/1, 50, desktop 5.12.3+ open 「发现应用」) and `first_buddy`
  (claimed, 300). All are `task_type: single` in the live answer; the old
  catalogue's other 24 tasks were not returned. `GrowthTask` now parses
  `valid_start`, `valid_end` (`DateTime<FixedOffset>`) and `locked`; expired or
  locked tasks are skipped as done, not-yet-started tasks retry, claimed tasks
  short-circuit before manual-only logs, and unknown codes log their upstream
  title. `TASK_SPECS` keeps the historical event/action knowledge for returning
  campaigns but only live-returned tasks run; names/rewards/deep links for the
  four active tasks were refreshed. Usage has a new “Growth tasks: automated and
  manual” section with the live snapshot and the manual-only categories.
- **Growth tasks now have a persistent ledger, a 15-minute scanner and a
  per-account task section (2026-12-17).** The daily scheduler keeps five daily
  routines (check-in, activity, travel, box, butler); growth tasks are scanned
  independently at startup and every 15 minutes inside the attempt window, with
  its own scan state and backoff. `welfare.taskLedger` stores each account's
  task history across Beijing days (title, description, reward, progress,
  status, disposition, validity, presence, first/last seen, claimed time) and
  the scan state; claimed one-time tasks remain as history. `GET /admin/accounts`
  exposes it as top-level `tasks`; the account task section (originally the
  0.1.0 Activity tasks card, now inside the account detail) shows per-account
  pending/manual/claimed/expired/retired tasks and has a Check tasks button
  (`POST /admin/welfare {"routine":"growth"}`). The daily welfare dialog and
  `今日福利 N/5` count now cover only the five daily routines; the API still
  accepts all six routine names for manual calls.
- **Activity task audit fixes (2026-12-17).** Claimed tasks are terminal in the
  ledger and panel: `TaskLedger::observe` preserves `claimed` status/progress
  and `claimedAt` against a stale pre-claim answer, and the UI also treats
  `claimedAt` as terminal. `Expired`/`retired` now outrank `manual`/`unknown`/
  `locked` so retired work leaves active counts. Growth no longer enters daily
  `done`/`attempts` (`record_progress` filters to `Routine::DAILY`), so
  `/admin/accounts` exposes only the five daily routines there. Growth-client
  parsing now requires `code: 0` and a `data.tasks` array; application errors
  and malformed answers back off, while a valid empty list is a successful
  scan that retires absent campaigns. Deferred night work keeps the 15-minute
  discovery cadence (waking at 23:00 when sooner), and all persisted scan
  times are clamped to the 00:05–23:30 attempt window. `record_task_scan` uses
  per-routine failure notes instead of the last `!` log line. Manual
  `/admin/welfare` takes `RUN_LOCK` before reading targets and `run_account`
  only mirrors the task ledger when growth ran, preventing a queued run from
  overwriting a claim/scan; every-account runs filter `has_personal_welfare`.
  `GET /admin/accounts` adds `personalWelfare`; the account task section shows
  only personal, task-enabled accounts and has a separate check spinner.
  Docs examples now show daily attempts and the `tasks` block.
- **v0.1.0 is the first public release (2026-12-17).** The release state is
  dated in `CHANGELOG.md`; the repository, GitHub Release assets, SBOM,
  attestations and GHCR image are public. GitHub does not offer artifact
  attestations for user-owned private repositories, so the release workflow
  skips only that step there and still publishes the five archives, checksums,
  SBOM and GHCR image.
- **Welfare task event reports are zero-credit and metadata-driven (2026-12-17).**
  Generic growth chat/expert/automation/desktop-chain events now use an
  explicitly free model (`hy4flash-free`, name `Hy4 flash`, verified from the
  live `/v3/config`) resolved once per welfare cycle with a bundled free
  fallback, rather than hard-coded `deepseek-v4-flash` or `fast-model`; the
  explicit-model campaigns (`Model_chat_GLM5.2`, `black_cat`) still only name
  their required model in report metadata. No welfare branch calls a model
  endpoint; canvas/expert reports keep `cost: 0`. `GrowthTask` now carries the
  live instruction, and expert ids are extracted from `jump_url` (including
  nested percent-encoded `deeplink`) or description before the fallback table;
  unknown `expert_use_*` tasks run as expert events without a catalogue row.
  Library, playbook, skill, theme and template values prefer task metadata
  over the legacy constants. The fallback catalogue and event-list table stay
  last-resort compatibility only.
- **Deployment is documented and packaged for three paths (2026-12-17).**
  `deploy/wb2api.container` is a system-level Podman Quadlet and
  `deploy/compose.yaml` a Compose service; both pull
  `ghcr.io/niyueee/wb2api:latest` directly from GHCR with no build step.
  `deploy/wb2api.service` is a user systemd unit for the standalone release
  binary. `docs/deploy.md` / `docs/deploy.zh.md` cover registry access and
  package visibility, the UID 1000 accounts-directory rules, port 8788 and
  `WB_HOST=0.0.0.0` for containers, first-start password, health checks,
  release archive/checksum names, updates and backups. `docs/usage.md` points
  to it instead of the old local-image `podman run` example; README, release,
  structure, template-derivation docs and CHANGELOG are synced, and the
  docs gate asserts the manifests pull GHCR. README/Cargo metadata URLs were
  corrected to the canonical `NIyueeE/wb2api` repository.
- **Account priority is now a draggable block order (2026-12-17).** The
  numeric per-account priority editor is gone. Accounts are sorted by priority
  (highest first, ties stable) and each row has a drag handle; dropping a row
  above/below another (or focusing the handle and pressing ↑/↓) moves the block
  and rewrites descending integer priorities via `prioritiesForOrder` (top
  +100, bottom −100, distinct for up to 201 accounts; a single account stays
  neutral). `ConsoleScreen` applies optimistic priority overrides and PATCHes
  only changed accounts sequentially, then refreshes accounts and unlocks when
  the fresh payload arrives; failures roll back to server state and toast.
  Drag/drop listeners are native on the account list (outside JSX static
  elements), a live region announces the moved position, and handles expose
  `aria-label`/`aria-describedby`/`aria-disabled`. Backend priority semantics
  and API shape are unchanged. The empty/one-account state has no handle; the
  helper lives in `web/src/lib/priority.ts` with unit tests.
- **Frontend lint and formatting now mirror the backend strictness
  (2026-12-17).** `web/biome.json` configures Biome 2.6 (`@biomejs/biome` dev
  dependency) for the console: `recommended` plus explicit strict rules, React
  and type-aware domains at `all`, the full a11y group at `error`, test rules
  recommended, and the type-aware nursery promise rules. `just web-check` now
  runs `tsc --noEmit`, `biome ci --error-on-warnings .` and `bun test`;
  `just fmt` runs `cargo fmt` plus Biome's `check --write`. The lint effort
  fixed real issues rather than only reformatting: semantic fieldsets (language
  toggle and model list), native checkbox rows in the model picker, `useId`
  element IDs, hook order and stable model callbacks, the modal backdrop out of
  static JSX, no autofocus, and CSS ordering plus removal/waived `!important`.
  See the lint decision below and [Lint policy](docs/lint-policy.md).
- **The embedded bilingual control panel is implemented (2026-12-17).** `web/`
  is a Bun + Vite + React + TypeScript + Tailwind console built by `build.rs`
  and embedded with `include_dir!`; `/` serves the single page, `/assets/*` the
  content-hashed assets, and `/theme-init.js` the pre-paint theme/language
  bootstrap. The static routes are merged after the API stats, CORS and auth
  layers, so they are public, same-origin and not counted as API traffic; the
  page's `/admin/*` calls still need the admin session. The console covers
  sign-in, forced bootstrap password change, later password change, sign-out and
  session-expiry return; accounts (device-code login with pending recovery,
  import, toggles, priority, token refresh, removal, credit packages, welfare
  progress and manual welfare); one-time-revealed API keys and revocation;
  pool/welfare/model settings; and a bottom **Activity & diagnostics** drawer
  with a pauseable live log tail, route statistics, model cooldowns, quotas and
  read-only deployment info, under the since-start runtime overview. Theme/UI
  language are client-side (`localStorage`); the session token is memory +
  `sessionStorage`, or memory + `localStorage` when the sign-in form's
  remember-browser option is selected. The cat mark is an original yellow
  adaptation of the official cat silhouette; the favicon matches.
  `GET /admin/accounts` rows now carry the read-only `welfare` summary. The
  build requires the pinned Bun and `web/node_modules` in `just setup`/CI; the
  runtime binary needs neither. See [docs/panel.md](docs/panel.md) for the full
  contract and boundaries.
- **Welfare automation is now a Beijing-time due state machine with persisted
  progress.** The scheduler wakes every minute and once at startup; it allows
  attempts from 00:05 to 23:30 Beijing, runs only routines not yet done for the
  current Beijing day whose backoff has elapsed, and retries failures at
  5m/15m/30m/1h then every 2h until the cutoff. Progress (`day`, `done`,
  per-routine `attempts`) lives in an internal `welfare` block on each account
  file and survives restarts, token refresh and re-login; a new day resets it
  without replaying a missed one. `black_cat` keeps the upstream 23:00–08:00
  window: growth runs ordinary tasks by day, reports `deferred` when only that
  night task remains, and reports `failed` when work is unfinished; the
  `/admin/welfare` answer now lists `completed`, `deferred` and `failed`, and
  claiming manual runs write the same progress (`claim: false` does not). Tokens
  are refreshed at the one-hour expiry margin (independently of the welfare
  switch) with a 15-minute retry instead of a 02:00 keepalive hour. Credit
  stamps, account day checks, log display and
  throttle times all use the fixed UTC+8 `clock`; no schedule setting was added.
  **Tests: 476 unit + 103 router + 5 CLI.** The old hour-window machinery is
  removed; `SchedulerSettings` no longer exists.
- **The admin API is ready to serve as the panel-first configuration entry.**
  A bare start can sign in, change the bootstrap password, add/import accounts,
  mint/list/revoke managed API keys (`GET/POST /admin/api-keys`,
  `DELETE /admin/api-keys/{id}`), and read or update models/pool mode/welfare
  (`GET/PATCH /admin/settings`). Panel-managed state lives in
  `accounts/panel/settings.json` (mode `0600`, atomic) and includes managed keys
  plus saved `models`, `pool_mode` and `welfare_enabled`; saved values survive
  restarts and win over env/config seeds, while deployment settings stay
  env/config. Managed keys are additive with static keys and masked in
  listings; revoking the last one closes the API instead of reopening it.
  `GET /admin/login` lists pending device logins, `GET /admin/session` reports
  `mustChange`, `/admin/config` reports version and `apiKeys` state, and admin
  errors use proper `400/401/404/429/500/502` statuses. Tests at the end of
  that pass: 465 unit + 103 router + 5 CLI. The embedded control panel now
  consumes this contract (see the first bullet); [docs/panel.md](docs/panel.md)
  records the implemented design and remaining deployment-only boundaries.
- **The exposed configuration was trimmed to operator policy.** The only
  operator environment variables are `WB_HOST`, `WB_PORT`, `WB_ACCOUNTS_DIR`,
  `WB_API_KEYS`, `WB_ADMIN_KEYS`, `WB_CORS_ORIGINS`, `WB_MODELS`,
  `WB_MAX_CONCURRENT_CHAT`, `WB_POOL_MODE` and `WB_WELFARE_ENABLED`; the
  optional `config.json` uses the matching lower-case keys (`models`, with
  `advertised_models` as an alias). `WB_CN_CHAT_UPSTREAM` and
  `WB_CN_BILLING_UPSTREAM` remain env-only test seams. Internal pacing, slot
  waits, the 16 MiB body cap, catalogue TTL, admin session lifetime, auto
  credit-check interval and the welfare schedule policy are internal constants
  with no env/config key and no `/admin/config` field. `/admin/config` now
  reports only the operator settings plus account/key counts.
  `/admin/pool` also reports the restriction-wave hold and accepts
  `clearRestrictionHold` to lift it. Tests at the end of that pass: 461 unit +
  98 router + 5 CLI.
- **The pool-mode pass added manual and auto selection with credit-aware
  routing.** `auto` is now the default: new conversations drain soonest-expiring
  spendable credits first, then unknown, permanent and known-empty accounts;
  priority only breaks ties inside an urgency band, and known-empty accounts are
  not used while a non-empty candidate exists. `manual` orders by operator
  priority. Both modes let a conversation's warm account win while it is
  eligible and has a free slot; mode switches and `clearAffinity` clear bindings.
  `GET/PATCH /admin/pool` shows the effective order and switches mode or clears
  bindings (now persisted in the panel state; see the bullet above), and
  reports/clears the restriction-wave hold. Auto mode checks each account's
  snapshot
  against the fixed 12-hour interval, picks up newly added accounts on the next
  tick and retries failed refreshes sooner; expiry is recomputed live from
  `expireTime`. `402` now parks for 60s, rotates and refreshes the snapshot,
  returning `insufficient_quota` only after all attempts.
  Tests at the end of that pass: 461 unit + 97 router + 5 CLI.
- **The reference-review pass on 2026-12-17 hardened the WorkBuddy protocol and
  its operator surface.** Outbound chat bodies clean known client fingerprints,
  normalise tool schemas, pair tool calls and results, fill empty text parts,
  backfill/mirror reasoning history and map unsupported reasoning efforts.
  Conversations kept a two-hour, three-account affinity while respecting
  priority bands at that point; the pool-mode pass above changed the binding to
  win over priority/expiry and added the modes. A `403 / 11140` parks a credential for two hours in its file,
  does not rotate the request, and pauses the pool for 30 minutes after two
  distinct accounts in 15 minutes. The API accepts `x-api-key`/`api-key`/
  `x-auth-token` and case-insensitive bearer credentials, authenticates before
  body parsing, enforces the internal 16 MiB body cap and the global
  `WB_MAX_CONCURRENT_CHAT` semaphore, and answers family-shaped `400`/`413`.
  Responses now emits real output items in `response.completed`, supports custom
  tools, namespaces, images, replayed items and a compactable `compaction`
  item. Welfare serialises cycles, fixes activity-task expert ids, catalogues
  the PC activity tasks and refreshes credits after earning; its schedule is now
  the Beijing-time due state machine described above rather than fixed windows.
  Credits, the catalogue and account storage reject numeric-string zeroes,
  protect known-paid rates, refresh single-flight, preserve operator state, and
  keep one file per uid; admin answers are `no-store`, a wrong current password
  is `401`, PBKDF2 runs off the async worker, and a proxy HTML 401 no longer
  marks a healthy credential dead. Static API keys are explicitly rejected.
  Tests at the end of that pass: 448 unit + 94 router + 5 CLI.
- **The 2026-12-16 hardening pass tightened the WorkBuddy core.** Outbound chat
  attempts now merge the account's browser/CLI header set with the identity
  headers, the 120-second limit covers response headers instead of the whole
  stream, stream errors and a missing `[DONE]` reach the client as protocol
  errors, cumulative reasoning snapshots become deltas, `tool_choice` objects
  flatten to the upstream's string field, the scheduler runs one welfare cycle
  per account per day, millisecond `expiresAt` values normalize to seconds, and
  an account whose own quota window is full is skipped before leasing. The
  clippy regression introduced after the previous verification record is fixed.
- **The project is China-only.** International region branches, endpoints and
  tests are removed; a credential's `realm` is normalised to `cn`. All six
  feature groups target workbuddy.cn, not a multi-region or multi-provider hub.
- **The project license is MIT only.** The manifest, `LICENSE`, both READMEs,
  the release archive list and the structure docs say MIT. The separate
  `LICENSE-MIT` and `LICENSE-APACHE` files were removed; dependency licenses are
  unaffected.
- **The follow-up consistency pass** fixed the `--accounts-dir` configuration
  lookup, stopped request-level 4xx responses from parking healthy accounts,
  surfaced HTTP 200 business failures, validated credit envelopes and kept the
  tokens a credit refresh rotates, added the check-in status precheck, and made
  account/password writes atomic with mode `0600`.
- **A real-account validation pass found and fixed two welfare issues.** The
  activity and growth report events now carry JSON numbers, booleans, arrays
  and the schedule object instead of stringified fields; the newer
  `wb_finder_follow` and `Buddy_APP_Click` task codes are catalogued; unknown
  task codes are logged. Tests at that point: 366 unit + 85 router + 5 CLI.
- **The core feature groups are implemented and verified.** Account login
  (`POST /admin/login` + `GET /admin/login/{state}`, device-code OAuth with
  refresh-token rotation), the welfare cycle (`POST /admin/welfare`, run by hand
  or by `scheduler`), and the API endpoints (`GET /v1/models`,
  `POST /v1/chat/completions`, `POST /v1/messages`,
  `POST /v1/messages/count_tokens`, `POST /v1/responses`; streaming and
  non-streaming). Operator routes, observability and the admin security surface
  sit on top. The binary has one command, `serve`, whose only arguments are the
  bind options.
- **The chain is proven end to end.** `wb2api serve` was driven against a local
  stub upstream: `/v1/models` returned the catalogue parsed from the stub's
  `/v3/config`, a non-streaming chat folded the upstream SSE into one
  `chat.completion`, the streaming form emitted one id per reply with a trailing
  choices-less usage frame before `[DONE]`, and the Messages form followed the
  fixed `message_start … message_stop` sequence. The welfare cycle lit and
  claimed growth tasks, claimed the travel reward, opened the buddy box, and
  skipped a desktop-only task with its deep link.
- **The upstream protocol was reverse-engineered from
  `ardeyouxipianyi/workbuddy2api-hub`** (cloned into `reference/`, git-ignored).
  Header families, endpoint paths, event payloads, task catalogue and id pools
  come from that project's `wb_identity.py`, `wb_accounts.py`, `wb_tasks.py` and
  `wb_proxy.py`. The later hardening pass cross-checked the China protocol
  against `hawklithm/workbuddy2api` (also under the git-ignored `reference/`).
  Where a reference carried per-issue patches, this implementation keeps the
  underlying rule and drops the patch.
- **Project-specific template deviations are listed in
  `docs/using-this-template.md`.** That page is the source for the manifest,
  license, image-smoke-test and directory changes made after deriving this
  repository.
- **Dependencies are added only when their consumer lands**, so
  `cargo machete` stays honest. `flate2` arrived with the gzip body the CLI and
  VSCode identities send; `tokio-util` with the scheduler's cancellation token;
  `regex` with prompt/tool fingerprint cleaning in `upstream::sanitize`.

## Decisions worth knowing

- **The priority UI is order-based; integer priorities are derived, not typed.**
  Dragging a block above/below another (or ↑/↓ on the focused handle) computes
  the new top-to-bottom list and maps it to descending integers across the full
  backend range (+100 to −100, distinct up to 201 accounts) instead of exposing
  a numeric field. This keeps every manual-mode band strict, uses the existing
  per-account `PATCH /admin/accounts/{uid} {priority}` contract and preserves
  auto-mode tie-break meaning within an expiry band. Reordering is optimistic
  with a fresh-read barrier rather than fire-and-forget; the old numeric input
  cannot come back without revisiting this decision and the helper tests.
- **Frontend lint is Biome, not `typescript-eslint`.** TypeScript 7 is the
  native compiler and no longer exposes the JavaScript compiler API that
  `typescript-eslint` needs, so Biome 2.6 parses TypeScript itself and also
  formats it (`web/biome.json`). The profile is Biome `recommended` plus
  explicit strict rules (unused/undeclared, `any`, non-null assertions, `var`,
  shadowing, `console`/debugger/alert, loose equality, hook dependencies and
  top-level hooks, unique element IDs, leaked renders, array sort comparators,
  `useAwait`, CSS specificity/`!important`), React and type-aware domains at
  `all`, the full a11y group at `error`, test rules recommended, and the
  type-aware nursery rules `noFloatingPromises` / `noMisusedPromises`. Warnings
  fail (`biome ci --error-on-warnings .`). Three rules are off by decision:
  `performance/noJsxPropsBind` (inline JSX handlers are idiomatic; no React
  Compiler), `style/useComponentExportOnlyModules` (dev-refresh preference, not
  correctness) and `security/noSecrets` (repository secret scan is authoritative
  and the rule false-positives on test fixtures). Waivers follow the backend
  discipline: a narrow `biome-ignore` comment with a reason on the offending
  line only; the reduced-motion `!important` declarations currently carry three
  such comments. `just web-check` includes the gate and `just fmt` includes the
  Biome fix pass; docs/checks and the docs gate assert the wiring.
- **`ChatChannel` is the channel seam.** The API layer holds
  `Arc<dyn ChatChannel>` and never names a concrete exit. `WorkBuddy` is the
  only production implementation; tests inject stub channels. The trait method
  returns a boxed future rather than `async fn`, because the request lives
  inside an axum handler and needs `Send`.
- **One pool shared by the API layer and the channel.** `api::AppState::new`
  builds its own; `with_pool` takes an existing one. `serve` uses `with_pool` —
  two pools over the same directory would each keep their own selection state and
  their own view of a runtime-added account.
- **The on-disk credential shape is camelCase**, matching what the official
  desktop client and the reference implementation write, so an exported
  credential drops straight into `accounts/`.
- **The China hosts are overridable.** `WB_CN_CHAT_UPSTREAM` moves the
  conversation host and `WB_CN_BILLING_UPSTREAM` moves the billing host, which
  lets a local stub cover both conversation and welfare traffic.
- **A `401` refreshes once before rotating away.** An expired access token is not
  a dead credential, so the same account is retried after a refresh. A refresh
  the upstream refuses as a credential (a JSON `401`, or an error envelope with no token in the
  answer) marks the account `token_expired` and records the reason; only a
  re-login or import replaces it, and a proxy's HTML `401` is transient and
  never marks the credential dead. Renewal is proactive (a one-hour window,
  checked every minute, even with welfare off) and the request path also renews
  an expired-but-refreshable token before selection. Failure, success and
  restriction writebacks are keyed by the access token the attempt carried, so
  a late failure from a replaced credential cannot park a re-login.
- **A re-login is bound to the account it replaces.** `POST /admin/login` takes
  an optional `uid`: the browser flow proves an account, so a completed poll is
  only accepted for that uid and anything else answers `mismatch: true` without
  storing. The console offers the action on `login expired` / `token expired`
  rows and in every overflow menu; re-login keeps the operator's switches,
  priority, restriction window and welfare progress while replacing the
  credential and clearing local failure state. The gateway never opens a login
  flow on its own — a dead credential needs a human.
- **A connect failure is the host's network, not the account's.** It is reported
  as `503` with a "check this machine" message and does **not** park the
  account — the two conditions call for opposite investigations.
- **Event ids rotate.** The upstream de-duplicates on `(eventCode, id)`, so
  expert and team events cycle through a pool and every conversation id carries a
  random suffix. Two events in the same millisecond must not collide.
- **The check-in classifier checks the failure hint first.** "已签到" is a
  substring of "签到失败，已签到天数不足 7 天", so the reverse order reads a
  refusal as a success.
- **Every welfare routine swallows its own errors**, so one dead endpoint cannot
  abort a cycle. A desktop-only task is skipped honestly with its deep link
  rather than forged.
- **The pool is loaded once, at startup.** `AccountStore::open` runs when `serve`
  boots and nothing re-reads the directory afterwards, so a credential written
  while the gateway is running is not in the rotation until the next start. This
  was verified by hand: a third file dropped into `accounts/` left the rotation on
  the original two until the process restarted. The alternative — a watcher, or a
  re-read per request — would need a consistency story for the in-flight map and
  the round-robin cursor, which is not worth it for a pool an operator adds to a
  handful of times. `docs/usage.md` states it plainly so nobody hunts for a bug.
  *(Superseded in part: the admin routes now mutate the live pool directly, so an
  account added through `POST /admin/accounts` is in the rotation on the next
  request. The startup-only load still applies to files dropped into the
  directory behind the gateway's back.)*
- **There are no one-shot subcommands, by design.** The reference implementation
  ships `login` / `accounts` / `refresh` / `welfare` as commands, which have to
  be run against a process that already holds the accounts in memory. This
  gateway keeps the service up and exposes the same actions as `/admin/*` routes
  that mutate the live pool. `serve` is the only command and its only arguments
  are the bind options. `AuthFlow::run_to_completion` went with the CLI: the
  polling loop belongs to the caller now, and the ten-minute window is enforced
  inside `AuthFlow::poll`.
- **The admin routes take their own key set, with no fallback.** `WB_API_KEYS`
  guards the LLM routes and `WB_ADMIN_KEYS` the operator routes, and neither
  substitutes for the other: a chat key cannot import an account and an admin
  key cannot spend a chat. An earlier build let the API key open `/admin/*` when
  no admin key was set; that fallback is gone, because the two halves have
  different blast radii. A listing never carries a token — `GET /admin/accounts`
  answers from the summary shape rather than the credential, which is what makes
  it safe to log.
- **A fresh install is not open on the admin surface.** The first start mints a
  random password, prints it once, and stores only a PBKDF2-HMAC-SHA256 digest
  (600,000 iterations, per-password salt). The reference implementation ships
  `admin` instead, which on a port-mapped service is not a control. The password
  is the only credential until `WB_ADMIN_KEYS` is set, `mustChange` is reported
  until it is replaced, and a non-loopback bind repeats the warning on every
  start while it is true.
- **Sessions are process-local, header-only, twelve hours.** In-memory so a
  restart logs every browser out and a stolen token dies with the process;
  header-only because a URL is logged by browsers, by `Referer` and by every
  proxy; twelve hours rather than the reference's seven days because a dashboard
  session is not a refresh token. At most sixteen live, the soonest to expire
  evicted first, so a forgotten dashboard cannot lock an operator out.
- **The login budget is global, not per address.** Keying it on the peer address
  means trusting a socket, or — behind a reverse proxy — a header an attacker
  controls. Five wrong passwords per rolling minute across all clients, cleared
  by a success, answered with `429` + `Retry-After` rather than a sleep, which
  would block a runtime worker. The PBKDF2 derivation runs on `spawn_blocking`
  for the same reason.
- **Selection has manual and auto modes, and stickiness beats both.** Manual uses
  `Account::priority` (clamped to ±100, default 0) as priority-band round-robin,
  not a plain sort: the highest band with a free slot serves and a lower band is
  reached only when every account above it is at its in-flight limit. Auto
  (`PoolMode::Auto`, now the default) ranks spendable credits by the live
  `expireTime` deadline (soonest first), then unknown snapshots, permanent
  credits and known-empty; priority only breaks ties inside the same band, and
  known-empty accounts are filtered out while any non-empty candidate exists. In
  both modes a conversation's recent accounts are tried before either ordering,
  so a warm bound account keeps its prompt cache even when another account has
  higher priority or sooner expiry. A mode switch or `clearAffinity` drops the
  bindings so the new order applies immediately. Verified live: default
  `/admin/pool` reported `auto`, a live snapshot sweep changed the account's
  `fundingTier` from `empty` to `expiring` with an absolute `expiresAt`, and
  `PATCH`/`clearAffinity` toggled correctly.
- **Only operator policy is configuration; the rest is product behaviour.** A
  personal gateway should not make its owner tune anti-bot pacing, cache TTLs,
  slot waits, session lifetime, credit-check cadence or the welfare schedule
  policy. Those are fixed internal constants or module policy (test-only seams
  remain fields on `Settings` where useful) and are absent from
  `config.json`, `WB_*` variables and `/admin/config`. The operator keeps the
  choices that actually depend on their deployment: bind address, credentials,
  CORS origins, advertised models, the run-wide chat cap, pool mode, and
  whether welfare runs. This also keeps the upstream-facing pacing out of
  accidental misconfiguration; the reference's many knobs were deliberately not
  copied. `config.json` now uses canonical lower-case keys, with
  `advertised_models` retained only as a compatibility alias for `models`.
- **Welfare runs on due state, not a clock table.** The old 00/08, 01/09 and
  02 hours were retry/stagger conveniences, not upstream rules; missing one
  window lost the day. The only real clock constraints are the upstream's
  Beijing-day reset and the 23:00–08:00 night window for `black_cat`. The
  scheduler therefore computes per-account due state against fixed UTC+8
  (never host-local, which a scratch image would make UTC): 00:05 reset guard,
  23:30 cutoff, 5m/15m/30m/1h/2h backoff, and a night-window deferral that is
  not counted as failure. Progress is persisted on the account because a
  restart must resume, not repeat or forget; upstream state remains the final
  truth because routines check themselves and are idempotent. A token near
  expiry is refreshed by its own minute pass (independent of the welfare
  switch) with its own retry instead of a fixed keepalive hour. Schedule policy
  stays internal: no `WB_*`, config or
  panel field. This also fixed host-timezone drift in credit stamps, logs and
  throttle reset display by routing them through the same Beijing clock.
- **Panel state is the primary configuration store; env/config seed it.** The
  panel-first workflow uses `accounts/panel/settings.json` for managed API keys
  and panel-managed preferences (`models`, `pool_mode`, `welfare_enabled`).
  Environment and optional `config.json` seed a fresh deployment; a saved panel
  value wins over those seeds for those three fields and survives restarts.
  Deployment settings (bind, accounts dir, admin keys, CORS origins, global chat
  cap, test seams) stay env/config-only. Internal constants remain the fixed
  values documented in §Configuration. This is why `PATCH /admin/settings` and
  the existing model/pool routes persist through one store.
- **Managed API keys are additive and safe by default.** `WB_API_KEYS` /
  `config.json` keys are deployment credentials (count only, never listed or
  revoked in the panel); panel-created keys live in the panel file and return
  their full value only on creation, with listings masked and revocation by
  stable id. With no static key and no panel-managed key scope the API is open
  (the zero-config first start); once a managed key exists, or the panel has
  taken over key management, a key is required, and revoking the last managed
  key stays closed rather than silently reopening the API. Admin
  `WB_ADMIN_KEYS` remain env/config-only automation keys; the panel uses a
  password session and `GET /admin/session` reports `mustChange`.
- **A first-class admin API uses proper HTTP statuses.** Unknown accounts/keys
  return 404, invalid settings/routine/mode 400, persistence 500, upstream
  login failure 502, restriction holds 429 with `Retry-After`; command results
  such as per-account refresh or a running credit sweep report `ok: false` or
  `busy: true` in a 200 body only when the command itself succeeded. The
  panel's design contract and open UI questions (hosting, open-API toggle,
  admin-key management, key lifecycle) are in [docs/panel.md](docs/panel.md)
  (Chinese mirror [docs/panel.zh.md](docs/panel.zh.md)).
- **The credit snapshot lives on the credential; auto mode keeps it fresh.**
  `GET /admin/credits` folds the snapshots already stored; `POST` sweeps the pool
  with the welfare gap and reports `busy` rather than queueing a second sweep.
  Auto mode also runs the sweep from the scheduler for missing/stale snapshots
  against a fixed 12-hour per-account interval, sharing one sweep lock with
  `POST /admin/credits` and spacing accounts by the fixed one-second pace.
  Ranking recomputes package deadlines live from `expireTime`, so a snapshot
  that crossed a deadline between sweeps is not treated as spendable. A failed
  refresh keeps the last snapshot and says so — replacing a usable balance with
  zeros is what a naive implementation does; `402` rotates, parks the account for
  60 seconds and refreshes its snapshot in the background. Two upstream facts
  drive the shape: expiry is `DeductionEndTime`, not `CycleEndTime` (eight years
  apart on a free package), and an enterprise account's credit is on a different
  endpoint entirely, where the personal one answers `0/0`.
- **The Responses API is a translation, and a stateless one.** `responses_to_chat`
  covers every input item type and flattens namespace tools (`db__query`) because
  the upstream only understands flat functions; `chat_to_responses` renames them
  back and echoes the client's own tool list instead of a hardcoded empty one —
  the reference used to hardcode `tools: []`, which told a client the opposite of
  what it had requested. `previous_response_id` is refused with the reason rather
  than served with the context missing; `/responses/compact` is the exception,
  because a compaction turn asks for a handoff summary and has nothing to replay.
  Not ported, deliberately: the reference's own web-tool proxying and its
  DeepSeek-specific DSML text tool-call fallback, neither of which the chat path
  does either — porting them only here would make the two families disagree.
- **There are no lint waivers in this repository, and that is deliberate.**
  Grepping `#[allow]`, `#[expect]`, `#![allow]` and `cfg_attr` over `src/` and
  `tests/` finds nothing, and `[lints]` in `Cargo.toml` is byte-identical to the
  template's. Every clippy finding in this project's history was fixed in code
  rather than suppressed; the awkward-looking `assert_eq!(x.len(), 0, "…")` and
  `map_or` rewrites are that discipline showing. An audit of the exemption
  mechanisms that *do* exist found two, both fixed: `deny.toml` allowed unused
  license allowances (two were already dead), and the image smoke test asserted
  the binary's name, which any binary printing its own name would pass. The
  docs-only gate path is the one shortcut left, and it is sound: it skips only
  fmt / machete / clippy, keeps the secret scan and the docs gate, and refuses
  to claim the shortcut on an empty change set.
- **The log is one log, and the HTTP view is not a second source.**
  `observe::RingLayer` sits in the same `tracing` registry as the terminal
  formatter and copies every event that passes the `RUST_LOG` filter, so
  `/admin/logs` can never disagree with what the process printed. Feeding the
  ring from call sites instead would have meant two places deciding what counts
  as an event, and a `debug!` raised for the terminal would silently not reach
  the panel. The trade-off is that a welfare cycle, an operator action or a
  credit sweep is only visible if it is logged — so those were moved to the
  place where they happen (`welfare::run_account`, the admin handlers) rather
  than left to the scheduler, which was the only caller that logged them.
- **The rate column is the catalogue's figure, and the gateway invents none of
  it.** `credits` arrives as a string from `/v3/config` and is published verbatim
  plus a parsed number. A model the catalogue says nothing about gets no `isFree`
  key, because an unknown rate is not a zero rate and reporting it as free would
  understate what a request on it costs. The bundled cold-start snapshot carries
  the rates the live fetch returned, and a model whose entry published none
  still reports none, so a gateway answering from it prices only what the
  catalogue published rather than guessing. What the field does *not* say is
  what a request cost: that is the usage row's own number, and the gateway
  keeps no ledger of them.
- **CORS is a configured allowlist, and the default is "off".** A gateway with
  no panel configured answers cross-origin requests exactly as it did before the
  policy existed, so adding the layer cannot widen a deployment's surface on its
  own. `*` is supported but echoes the caller's own origin rather than the
  literal star, because some clients reject a wildcard. There is no
  `Allow-Credentials` and no cookie session: the token is in the
  `Authorization` header, which is what lets the policy stay this small.

- **A rate limit is about a model on an account, and the gateway now treats it
  that way.** A `429` records a per-account, per-model cooldown rather than
  parking the account: the upstream refuses `glm-5.3` for two minutes while
  `deepseek-v4-flash` keeps working on the same credential, and a generic failure
  cooldown took the whole account out of the rotation for models that were never
  limited — after a request had already been spent to find that out. The window is
  the upstream's `Retry-After` when it sends one, 60s otherwise, clamped to an
  hour so a header that is really a date cannot park a model for a day. The
  registry is consulted *before* an account is leased (`AccountPool::lease_where`
  takes a predicate), so a cooling account is skipped rather than tried, and when
  every account of the region is cooling the same model the answer is a `429`
  with a `Retry-After` immediately. Verified live against a stub that rate-limits
  one model: the first call spends two upstream calls and answers `429` +
  `Retry-After: 120`; the second spends **zero** and answers `429` +
  `Retry-After: 119`; a model that is not limited still answers `200` on the same
  accounts, and `/admin/accounts` shows both as `ready` with no `lastError` —
  which is the part the old behaviour got wrong. Not ported from the reference:
  its per-account *product* switching on a 429 (WB → VSC → CLI), which is a
  different answer to the same problem and would need its own setting.
- **The advertised-model list is a display filter, and it is the only filter in
  the gateway.** It decides what `/v1/models` lists, never what a request may
  call: a model that is not advertised still answers a request that names it, so
  hiding one from a picker cannot break a client that already knows its id. A
  filter that refused requests would be an access control nobody configured. A
  list that matches nothing advertises nothing — a typo shows an empty picker
  rather than silently showing everything, because the failure mode has to be
  the visible one. Prefix entries (`glm-5*`) exist because naming every member of
  a family to show the family is noise.

- **The fingerprint cleaning is scoped, not wholesale, and that is deliberate.**
  The billing-attribution header is removed line by line — whole line, then
  embedded `key: value`, then its `cc_*` parameters — and only a text that still
  describes the client it came from ("You are Claude Code") is replaced outright.
  The reference does the same, and the reason is that a client's own system prompt
  is the part it wants the model to read: throwing it away with the header worked,
  but it worked by deleting the request's meaning. A `cc_` left after cleaning is
  a parameter that never had an `=` — the client's own text — which is why `cc_`
  detects a header but does not, on its own, condemn a message.
- **`GET /v1/balance-summary` is the aggregate under the API key, and it is the
  only API-key route that is not a chat.** The reference guards it with the API
  key rather than its panel password, and the reasoning holds: a client that shows
  its user a balance is not an operator, and it should not need the credential
  that imports and retires accounts. No per-account rows travel on it — a caller
  holding a chat key has no business learning which account served it.

- **The China catalogue publishes its credit multipliers, verified live.** A real
  sign-in returned 17 models, 16 of them carrying a `credits` string (`x0.00` for
  the free ones, `x1.62` for kimi-k3-1) and only `auto` without one. The rate column
  is therefore real data rather than a mostly-empty field, and the "unknown is not
  free" rule earns its keep on exactly one model. The bundled snapshot was the
  17 models that live fetch returned on 2026-11-10, including their rates and
  token limits; it was refreshed on 2027-01-02 to the 25 models that day's
  `/v3/config` listed (all priced, one free). It remains a cold-start floor; a
  live fetch always wins.
- **A live sign-in exercised the whole non-conversation surface.** Device-code
  login, the catalogue, token rotation, the credit sweep and its package detail,
  the API-key balance, the throttle registry and the model-list endpoints all ran
  against the real upstream. That pass had no chat and no welfare cycle: the
  operator's account had already done its daily work, and a conversation was not
  worth the risk at that point. The package detail came back with nine exhausted
  packages (0/0 each), the `daysLeft` arithmetic landing 16 to 30 days out and
  the 2035 package reading `null` through the 730-day sentinel, so the field was
  working on real data rather than a fixture.

- **The rate-limit picture uses three signals, and the cheapest one was
  previously unread.** A `429` records a per-account, per-model cooldown; the body's
  own reset instant — English *or* Chinese phrasing, in the body's UTC offset —
  replaces the fixed minute; and the `quota` block every answer carries names the
  share spent and the instant it comes back, at zero extra cost. The older
  reference ignored the third. Verified live: two models called minutes apart
  reported reset instants hours apart, and the epoch parsed out of a Chinese
  `429` body matched the `reset_at` the upstream had already sent in a usage
  block. Only a window the upstream declared **full** is acted on; a high window
  is not the upstream saying no, and acting on it would have this gateway invent
  a limit.
- **The 4-request burst on a free model produced no 429**, so the live
  refusal path is still verified only against the stub. The registry stayed
  empty because nothing was limited, so there is no silent pass to hide. Getting
  a real 429 on purpose would mean hammering a paid model until the upstream
  refuses, which is not worth doing to an account somebody owns.

## Reference review (2027-01-02)

The login-expiry review re-read the local reference clones at their current
heads (root `7ffba72`; hawklithm `0aa126b` plus `research/loomy-tdid`'s
`7f4a951` and `fix/issue-35-global-flash-effort`'s `95fc60c`). **Absorbed:**
the reference's daily keepalive re-checks a credential the upstream refused
(`wb_scheduler.py` calls `refresh()` without filtering `token_expired`, and
`refresh()` clears the flag), the `WWW-Authenticate` `invalid_token` challenge
that separates a dead token from a proxy HTML page (`_auth_failure_text` /
`auth_challenge`), and the `hasRefreshToken` summary field. **Not ported:** the
reference's 48-hour keepalive lead (our minute loop with a 24-hour margin keeps
a day of slack without depending on a daily run), `note_success` clearing
`token_expired` (we keep the flag until a refresh proves the credential alive; a
chat success only proves the access token), active quota-window probing and
persistent window files, and the SQLite re-login table. Live probes confirmed
the refresh request shape works unchanged; the reference's extra refresh headers
(`X-CodeBuddy-Request`, `Accept-Language`, `X-Enterprise-Id`) were not added
because the probes showed no difference and enterprise accounts remain
unverified. The same pass absorbed the reference's reasoning-metadata shape:
`reasoning_efforts`, `reasoning_default_effort`, `reasoning_can_disable`, the
pinned `reasoning_fixed_effort`, and the field-level merge that treats a live
bare `effort` as the default when the bundled row knows the model is selectable
(`merge_reasoning`); input modalities stay `["text"]` plus `image` from
`supportsImages`/`disabledMultimodal`.

## Reference review (2026-12-31)

The local clones were fetched again; nothing under `reference/` enters the
repository. The hub clone (`reference/`, `ardeyouxipianyi/workbuddy2api-hub`)
still does not resolve on GitHub and remains at `7ffba72` (v2.0.8). The
`reference/hawklithm` clone's `origin/main` is unchanged at `0aa126b`, but two
newer lines were fetched: `origin/research/loomy-tdid` at `ecf6e47` (2026-12-24,
including `7f4a951` from 12-22: “Fix WorkBuddy token renewal and pause routing
for revoked credentials”) and `origin/fix/issue-35-global-flash-effort` at
`95fc60c` (2026-12-29, account-scoped Global Flash effort resolution and
catalog-refresh robustness). No newer release tag than `2.0.9` exists.

**Absorbed (in our own Rust shape):** the idea that a revoked credential is a
distinct state from a transient failure. The reference's `refresh_rejected`
coalesces concurrent `401` refreshes, compares the rejected `Authorization`
with the stored token, marks an account login-required only on an explicit
refusal, excludes those accounts from routing and cooldown status, ignores late
rejections of a credential a re-login already replaced, clears the state on a
successful re-login, and exposes a per-account “sign in again” action whose
completion must match the selected account. We already had single-flight
refresh and the observed-token writeback guard; this pass adds the independent
renewal pass and one-hour window, the pre-dispatch refresh, the token-guarded
failure/restriction/credit writebacks, a compact `lastError` for HTML pages, and
the targeted re-login flow (`uid` on `POST /admin/login`, uid verification at
poll time, `mismatch: true`, and the console action).

**Not ported:** the SQLite `workbuddy_relogin` table keyed by credential-file
mtime/revision (our per-account JSON plus token equality is the natural
revision), provider routing/cooldown status for Loomy/Trae/Qoder/CodeArts,
provider fallback ladders and `409` responses, browser popup/sandbox login
infrastructure, and the diagnostics redaction framework (our logs are
centralized and never emit auth headers). `95fc60c` is effort/catalog work for
models this gateway does not route; the `research/loomy-tdid` Loomy/TDID/Harness
changes are outside the China-only single-provider scope.

## Reference review (2026-12-21)

The local clones were brought to their newest reachable states without adding
anything to the repository (both remain git-ignored). `reference/` (the
`ardeyouxipianyi/workbuddy2api-hub` clone) was fast-forwarded from `f8736b3`
(v2.0.6) to `7ffba72` (v2.0.8) using the already-fetched `origin/main` ref,
because the GitHub repository no longer resolves; `reference/hawklithm` was
unshallowed, fetched and fast-forwarded to `0aa126b` (including `335e2e9`).

**Absorbed:** panel `X-Robots-Tag: noindex, nofollow` and the HTML robots meta
tag; the first-assistant session key that separates conversations with the same
opening line from the second turn on; removal of the obsolete numeric
fingerprint rewrite (v2.0.7 stopped treating ordinary numbers as fingerprints);
and hawklithm's repair of empty system messages. Both billing-header spellings
were already covered by the existing sanitizer.

**Not ported:** the Loomy / DuMate / CodeArts / Trae providers, media pools,
Go/uTLS bridge, account grouping, dashboard layout changes and other
multi-provider features; they remain outside this China-only single-provider
gateway's scope.

## Reference review (2026-12-17)

Both local clones — `ardeyouxipianyi/workbuddy2api-hub` v2.0.6 and
`hawklithm/workbuddy2api` — were re-read end to end. Their reliability rules
were absorbed; their patch copies were not.

**Absorbed:** role/tool-schema/tool-pairing normalisation; empty-text filling;
DeepSeek reasoning backfill and non-DeepSeek reasoning mirroring; static
reasoning-effort maps; fingerprint cleaning for messages, tool descriptions and
arguments; `prompt_cache_key`-free conversation affinity; account-restriction
`403 / 11140` handling and pool hold; HTML-vs-JSON refresh 401 classification;
serialised refresh with stale-token reuse; x-api-key/bearer spellings and
auth-before-body; request-body limit and global concurrency; Responses custom
tools, namespaces, image replay, compaction items and terminal `output`; SSE
keepalive and idle read timeout; catalogue TTL/single-flight/known-paid guard;
welfare scheduling with per-day progress, retry backoff and the night-only task
window (later redesigned from fixed hour windows to a Beijing due state machine);
activity-task fixed
expert ids; credit numeric-string parsing and post-welfare snapshot refresh; and
the missing PC growth tasks. Live checks on 2026-12-17 covered `/v1/models`,
non-streaming and streaming Chat Completions, Messages, Responses streaming,
forced custom tools, namespaced tools and compaction using only
`hy4flash-free`.

**Deliberately not ported (and why):**

- **DSML / printed tool-call recovery.** The upstream already returns structured
  tool calls; rewriting assistant text risks corrupting legitimate output.
- **Web-tool execution and local tool emulation.** Out of scope and a security
  surface; the gateway is a protocol proxy.
- **Prompt-rewrite modes and the degrade gate.** Silently rewriting a caller's
  prompt makes behaviour hard to explain; the default system prompt stays.
- **`prompt_cache_key` injection and SQLite session routing.** Conversation
  affinity gives the prompt-cache benefit without a database or a default key
  the caller did not send.
- **Persistent rate-limit/quota windows and active window probes.** Cooldowns
  and quota windows are short-lived process state; probing spends requests to
  discover refusals after a restart. Account restrictions are persisted because
  they last hours.
- **Amount-weighted balance routing, the `6004` quota ladder and account-scope
  429 ladders.** `402` is handled account-scoped (park 60s, rotate, refresh the
  snapshot) and auto mode orders by earliest expiry, but no live evidence
  justified the reference's amount-weighted choice or global cap ladder.
- **Reference-specific catalogue curation** (virtual aliases, hiding non-chat or
  free siblings, `models.dev` enrichment, static vendor/tag tables). The live
  catalogue is the truth; capability fields, bundled-row fallback and the
  known-paid rate guard are ported.
- **Mini-program task chain.** No live account exposed those tasks; removing the
  dead flag is more honest than pretending it is wired.
- **Static upstream API keys.** Rejected explicitly; device-code/OAuth
  credentials are the supported identity.
- **Dashboard, multi-key permissions, media generation, usage ledger, update
  checker, other providers and the international region.** Out of scope by the
  project agreement.

Residual differences are listed under Open threads rather than hidden.

## Open threads

- **The bundled snapshot is a point-in-time copy and will age again.** It was
  refreshed to the 25 models the 2027-01-02 live `/v3/config` listed, so the
  offline fallback matches that day's catalogue; there is no automatic snapshot
  regeneration, so a later retirement or addition will only show in the live
  fetch until someone refreshes the table again.
- **A persistent write failure after a token rotation can still strand a
  credential.** `refresh_for` retries the persist three times and logs an
  explicit error when it still fails, but the upstream has already consumed the
  old refresh token; until a re-login/import replaces the credential the next
  refresh attempt presents the consumed token. Keep `accounts/` writable (see
  Working agreements) and watch for the “could not be saved” error log. A
  recovery sidecar or an in-memory rotated-pair cache is the next step if this
  is observed in practice.
- **One process per accounts directory is a rule, not enforced.** A second
  gateway process (old container during a deploy, host binary beside a
  container, or another tool refreshing the same login) can race the single-use
  refresh token; Keycloak reuse detection may then revoke the whole session.
  There is no advisory lock file yet. Check running processes/containers before
  diagnosing a sudden `login expired`.
- **A failed 401 refresh is not coalesced.** A successful refresh is single-flight
  through the per-uid lock and concurrent waiters observe the rotated token; a
  failed refresh releases the lock, so a waiter retries while still holding its
  account lease. With an unreachable auth host one rejected account can hold
  both in-flight slots for two auth timeouts. Add a short failure backoff if it
  is observed.
- **The scheduler runs token renewal, welfare and credits sequentially.** A slow
  auth host can delay the welfare/credit tick behind token renewal; the stagger
  is deliberate anti-bot pacing. Splitting the loops or bounding the pass is the
  next step if a large pool stalls.
- **The 402 background credit refresh bypasses the sweep lock.** It is
  best-effort and can overlap a manual or scheduled sweep on the same account.
  Route it through the sweep lock or a per-uid guard if duplicate billing calls
  show up.
- **A package's detail state is its fetch-time snapshot.** Ranking recomputes
  expiry from the deadline and now respects an `isExpired` flag with no
  parsable deadline, but the open detail view still shows the stored
  `state`/`daysLeft` until the next refresh. Recompute on the client only if
  live data shows an objection to a stale label.
- **`token_expired` is cleared by a successful refresh, never by a chat
  success.** This is deliberate: a chat success proves the access token, not the
  refresh token, and the six-hour re-check plus manual refresh cover recovery.
  Do not relax it without revisiting how a revoked-but-still-valid access token
  would be surfaced.
- **Refresh headers do not mirror the reference exactly.** Our refresh request
  omits `X-CodeBuddy-Request`, `Accept-Language` and (enterprise)
  `X-Enterprise-Id`, and sends the three-part desktop UA instead of the billing
  UA. Live probes with the current headers succeeded and the extra headers made
  no difference for bogus tokens; enterprise accounts are unverified. Revisit
  only with an enterprise failing case.
- **An unknown refusal shape on a token-less `200` is treated as transient.**
  Only auth-shaped codes/messages (401, 12153, `invalid_grant`, `invalid_token`,
  an expired/revoked refresh token) mark the credential dead. The live refusal
  is a JSON `401`; if a new token-less refusal appears, the account stays
  available until the access token lapses and the pre-dispatch path
  retries — add the new code/message when observed.
- **Rate-limit, quota and affinity state is process-local.** Cooldowns, quota
  windows and conversation bindings are deliberately not persisted; a restart
  can spend one extra request on a cooled model and cold-starts a conversation's
  cache. Account restrictions are the exception and live in the credential file.
  Revisit only with evidence that the extra request matters.
- **Broad `5xx` breaker policy and amount-weighted credit routing remain
  simple.** `402` is now handled as account-scoped (park 60s, rotate, background
  snapshot refresh; `insufficient_quota` only if every attempt fails); auto mode
  picks earliest expiry rather than weighting balances by amount. `5xx` failures
  use the 60-second account park, without the reference's exponential ladder or
  active probes. No live evidence of a misclassification has been observed; do
  not invent a policy without one.
- **No usage ledger.** The counters in [`api::stats`] are since-start and in
  memory, which answers "is it working?" but not "what did yesterday cost"; the
  reference's `usage.jsonl` is not ported. The log ring records accepted chats
  with model/account prefix/timing, not per-request cost — a per-request
  accounting would need its own bounded store and is the next obvious panel
  feature.
- **The control panel is v1 and single-page by design.** Explicit open-API
  switching, admin-key management, key rename/expiry/scopes, static-key
  listing, CORS/global-cap editing and password recovery remain out of the
  panel and are documented in [docs/panel.md](docs/panel.md); password recovery
  stays filesystem-level. Frontend checks are `tsc --noEmit` + `bun test` for
  pure logic plus manual browser verification; there is no Playwright suite.
  Logs live in the process ring only (no persistence, export or server-side
  search), and the SSE log endpoint is kept for shells while the panel polls
  `since=seq`.
- **Log-tail restart recovery has a silent gap.** If the gateway restarts and
  writes at least `since` lines before the next poll, `result.seq` is not less
  than the old `since`, so the client appends to its old buffer instead of
  resetting. Expose a boot/instance id in `/admin/logs` and reset on change.
- **A few console views still do per-second work.** `AccountsCard` re-renders on
  the one-second clock (formatters are cached now) and the diagnostics log list
  re-runs its filter while open; isolate ticking cells or memoize the list if a
  large account/log set is observed.
- **No parent-directory fsync after the atomic rename.** `write_atomic` fsyncs
  the temp file and renames it but not the containing directory, so power loss
  can drop the rename. Add a Unix parent-directory sync if durability is
  tightened further.
- **No `/v1/completions` route.** The chat, Messages and Responses routes exist;
  the legacy completions endpoint does not.
- **Mini-program growth tasks are not implemented.** The live account exposed
  no mini-program task set, so the dead `miniprogram` flag was removed and the
  PC activity tasks that the reference documents are catalogued instead. Add the
  chain only if a live account actually reports those tasks.
- **v0.1.1 follow-up decisions.** “Remember this browser” is localStorage
  session persistence, not a trusted-device system: it does not extend the
  fixed 12-hour session and does not survive a gateway restart or password
  change. Login verification now runs its PBKDF2 check outside the
  password-change lock and rechecks the record plus issues the session under
  it; a deterministic concurrent login/change test is still absent. Partial
  credit answers never replace a detailed snapshot, are retried sooner, and are
  still marked partial in the stored shape (the admin detail response does not
  expose a separate partial flag). The runtime overview's credit use is
  since-start and upstream-reported (`usage.credit`) only; a missing report
  stays `null`, and it is not a persisted ledger or a token-times-multiplier
  estimate. No blocking audit findings remain for v0.1.1.

## Verification commands

```bash
just fmt            # auto-fix
just check          # pre-commit + pre-push locally
just verify         # the deterministic CI/release subset (incl. just web-check)
just web-check      # strict TypeScript + Bun tests for the console
just web-dev        # Vite dev server; proxy target is WB_DEV_PROXY or :8788
just deps           # machete + audit + deny
just image          # static musl + scratch GHCR image (Linux, needs musl-tools)
```

Verification records below are chronological snapshots of the tree at their
date. Names and UI arrangements in older records describe the state then; the
Current state section above is authoritative for the current tree.

## Verification record (2027-01-02 v0.1.6 preparation)

- **Independent review.** Four read-only subagents audited auth/scheduling,
  HTTP/streaming, the console and config/catalogue; findings were re-checked
  against the code and implemented. Remaining items are listed under Open
  threads. The subagents hit an account quota during their own final
  compilation; Lead integrated and re-ran the full suite.
- **Gates.** `cargo test` passed: **607 unit + 120 router + 5 CLI**. `bun run
  check` passed: **75 Bun tests** plus strict TypeScript and Biome. `cargo fmt
  --all -- --check`, `cargo machete`, `githooks/check-docs`,
  `githooks/check-secrets HEAD`, `cargo audit -n` (one allowed `chrono`
  unmaintained warning), `cargo deny check` (advisories/bans/licenses/sources
  ok) and `cargo clippy --all-targets --all-features -- -D warnings` passed. No
  live upstream account, welfare run or model call was made in this audit pass.
- **Release prep.** Version `0.1.6` is in `Cargo.toml`, `Cargo.lock` and
  `web/package.json`; `CHANGELOG.md` has exactly one dated
  `## [0.1.6] - 2027-01-02` section with an empty `[Unreleased]`. README,
  release/deploy/usage/panel docs carry `0.1.6` and the current-release date.
- **Release outcome.** The tag `v0.1.6` was pushed after the explicit human
  request. GitHub release run `53289737525` completed successfully and
  published the five archives, checksums, SBOM, attestations and GHCR image;
  the release is marked Latest. The `main` CI run `53289723880` also passed.
- **Startup safety smoke.** A 0.1.6 debug binary started against an occupied
  port exited with `cannot bind … Address already in use` and left the
  temporary accounts directory empty — no `auth.json` was minted. With a
  malformed `auth.json` it exited with `malformed password record` and left the
  file byte-identical.

## Verification record (2027-01-02 model manager catalogue alignment)

- **Snapshot refreshed from the live catalogue.** A rebuilt gateway over a
  temporary accounts copy fetched `/admin/models` with `source: remote`,
  `stale: false`, `snapshotDate: 2027-01-02` and 25 models (`priced: 25`,
  `free: 1`); those rows became the bundled snapshot. The offline gateway
  (empty account store) then reported `source: bundled`, `stale: true`,
  `fetchedAt: 1798848000000` (2027-01-02 00:00 UTC) and the same 25 models, so
  the fallback is the current list rather than the 2026-11-10 17-row table.
- **Live dialog check (English; Chinese strings checked in the DOM).** With the
  saved list `["glm-5*","fast-model","hy3"]` the dialog showed “6 of 25
  selected”, “Pattern rules: glm-5*” and “Models no longer offered (1)” with
  `hy3`'s checkbox checked; unchecking `hy3` and saving left the stored list
  `["glm-5*","fast-model"]` (the rule survived) and `/v1/models` advertised
  the six matching models. Against the offline gateway the dialog showed
  “Catalogue: bundled snapshot · snapshot date 2027-01-02”, the fallback
  warning and “Selected models not in this catalogue (1)” with `hy3` marked
  “Not found”. The Chinese locale carried the same strings in the DOM; the
  headless screenshot rendered CJK glyphs as missing-font boxes, not a page
  fault. No credentials were printed; temporary account copies were deleted.
- **Gates.** `cargo test` passed: **580 unit + 120 router + 5 CLI**. `bun run
  check` passed: **66 Bun tests** plus strict TypeScript and Biome. `cargo fmt
  --all -- --check`, `cargo machete`, `githooks/check-docs`,
  `githooks/check-secrets HEAD`, `cargo audit -n` (one allowed `chrono`
  unmaintained warning), `cargo deny check` (advisories/bans/licenses/sources
  ok) and `cargo clippy --all-targets --all-features -- -D warnings` passed.

## Verification record (2027-01-02 model manager metadata)

- **Live catalogue shape.** A live `/v3/config` read with the stored account
  returned 81 metadata rows; the `cli` agent advertises 25. All 25 have
  `supportsImages: true`; reasoning controls split into 21 with
  `supportedEfforts` (11× `low/high/max`, 1× `low/high/xhigh`, 5×
  `low/medium/high/xhigh/max`, 1× `high/xhigh`, 3× `high` only) and 4 pinned
  `effort` (`fast-model`/`balanced-model`/`deep-model` at `medium`,
  `mimo-v2.6-pro` at `high`).
- **Live API smoke.** A rebuilt gateway over a temporary accounts copy served
  `/admin/models` with `source: remote` and 25 models; sample entries carried
  `input_modalities: ["text","image"]`, `reasoning_efforts` (or
  `reasoning_fixed_effort`), `reasoning_default_effort` and
  `reasoning_can_disable`, and `/v1/models` exposed the same fields (for example
  `deepseek-v4.1-flash`: three efforts `low/high/max`, default `high`, can
  disable; `fast-model`: `reasoning_fixed_effort: "medium"`; `hy4std`:
  `["high"]`). The smoke only read the catalogue and printed no credentials.
- **Gates.** `cargo test` passed: **579 unit + 119 router + 5 CLI**. `bun run
  check` passed: **61 Bun tests** plus strict TypeScript and Biome. `cargo fmt
  --all -- --check`, `cargo machete`, `githooks/check-docs`, `githooks/check-secrets
  HEAD`, `cargo audit -n` (one allowed `chrono` unmaintained warning), `cargo
  deny check` and `cargo clippy --all-targets --all-features -- -D warnings`
  passed. Not run: a live browser visual check (the dialog's pure summary
  helpers are covered by Bun tests; the API fields were verified live).

## Verification record (2027-01-02 login expiry and live console waits)

- **Live upstream probes (no credentials in output).** A valid refresh through
  `POST /admin/accounts/{uid}/refresh` on a temporary copy of the stored account
  succeeded (HTTP 200, `ok:true`, `ready:true`); token claims showed the access
  token at +28 days and the rotated refresh token sliding to +30 days. A bogus
  refresh token on the refresh endpoint returned HTTP 401 JSON `code 12153`
  (`invalid_grant` / token format error); a bogus access token on
  `/v2/chat/completions` returned the APISIX HTML 401 with
  `WWW-Authenticate: Bearer realm="copilot", error="invalid_token"`. The
  current refresh request shape works unchanged; adding the reference's extra
  refresh headers made no difference to those probes.
- **Live recovery smoke test.** A temporary accounts directory held a copy of
  the real account flagged `tokenExpired: true` plus a synthetic account with a
  bogus refresh token. Starting the rebuilt gateway with
  `WB_WELFARE_ENABLED=false` revalidated both at startup: the flagged copy was
  accepted again (log `the previously refused credential … was accepted again`,
  state `ready`, `lastError` cleared, `hasRefreshToken: true`) while the bogus
  one stayed `login expired` with
  `login expired — refresh refused (HTTP 401): code 12153: … token format error`.
  The rotated copy was written back to the local credential file.
- **Gates.** `cargo test` passed: **575 unit + 119 router + 5 CLI**. `bun run
  check` / `just web-check` passed: **58 Bun tests** plus strict TypeScript and
  Biome. `cargo fmt --all -- --check`, `cargo machete`, `githooks/check-docs`,
  `githooks/check-secrets HEAD`, `cargo audit -n` (one allowed `chrono`
  unmaintained warning), `cargo deny check` (advisories/bans/licenses/sources
  ok) and `cargo clippy --all-targets --all-features -- -D warnings` passed.
  Not run: the complete `just check` wrapper (the same gates were run
  individually), a network `cargo audit` refresh (the advisory DB fetch stalled
  under load; the local DB was used), and a live browser visual check.
- **No release action.** Version remains `0.1.5`; all changes are under
  `[Unreleased]`. No tag was created.

## Verification record (2026-12-31 v0.1.5 preparation)

- **Gates.** `just verify` and `just check` passed (deterministic subset plus
  the complete local chain): **562 unit + 117 router + 5 CLI + 44 Bun** tests,
  strict clippy, strict TypeScript and Biome, docs alignment, cargo audit and
  cargo deny. No live upstream account, welfare run or model call was made in
  this pass. Version is `0.1.5`.
- **Login-expiry hardening.** The scheduler's token pass is independent of the
  welfare switch and opens an hour before expiry; a chat request renews an
  expired-but-refreshable token before selection; a refused credential records
  `login expired — sign in again` and yields a named `401` when no other
  account can serve; failure/success/restriction writebacks and credit errors
  are guarded by the observed access token; imports clear local failure state.
  `POST /admin/login` accepts an optional `uid` and poll returns
  `mismatch: true` for a different account; the console adds the row-level and
  overflow “Sign in again” action with a targeted device-code dialog, plus the
  new bilingual strings. Covered by unit tests for the renew window, the dead
  credential, the login match rule, the pre-dispatch predicate, the error
  summary, two router tests (unknown re-login uid, dead-credential import) and
  two Bun state tests.
- **Reference review.** `reference/hawklithm` fetched beyond `main` to
  `origin/research/loomy-tdid` (`ecf6e47`) and
  `origin/fix/issue-35-global-flash-effort` (`95fc60c`); the hub clone still
  does not resolve. The absorbed and rejected parts are recorded in the
  2026-12-31 reference review above.
- **Independent review.** A subagent reviewer first audited the login-expiry
  design against the reference, then the working diff. Its findings were
  addressed: retry failures carry the refreshed token so the guard keeps the
  writeback; a success no longer clears a credential proven dead; pre-dispatch
  refresh is throttled per account and skips parked/restricted accounts;
  proactive refresh requires a refresh token; a token-less `200` needs an error
  code to count as a refusal; only an applied restriction contributes to the
  pool-wide wave hold; and targeted re-login replacement is atomic with the
  existence check.
- **Release prep.** Version `0.1.5` is in `Cargo.toml`, `Cargo.lock` and
  `web/package.json`; `CHANGELOG.md` has exactly one dated
  `## [0.1.5] - 2026-12-31` section with an empty `[Unreleased]`. README,
  release/deploy/usage/panel docs carry `0.1.5` and the current-release date.
- **Release outcome.** The tag `v0.1.5` was pushed after the explicit human
  request. GitHub release run `52896959985` completed successfully and
  published the five archives, checksums, SBOM, attestations and GHCR image.
  The `main` CI run `52896953048` also passed.

## Verification record (2026-12-21 v0.1.4 preparation)

- **Gates.** `just verify` and `just check` passed the deterministic and
  complete local chains: **550 unit + 115 router + 5 CLI + 42 Bun** tests,
  strict clippy, strict TypeScript and Biome, docs alignment, cargo audit and
  cargo deny. `just build-release` built the optimized binary and
  `./target/release/wb2api --version` printed `wb2api 0.1.4`; `just image`
  built and smoke-tested the static musl image as `wb2api 0.1.4`.
- **Hidden-state audit.** The account listing now carries full upstream quota
  windows as `modelQuotas`; the console shows model-cooling and quota-exhausted
  chips and lists affected models and reset windows. It also polls
  `GET /admin/pool` for the restriction hold, offers the clear action, polls
  pending logins with the five-second resources, and refreshes account rows
  immediately after lifting model cooldowns. Router tests cover account-level
  cooldowns, model cooldowns and full quota windows. No live upstream account,
  welfare run or model call was made in this pass.
- **Release prep.** Version `0.1.4` is in `Cargo.toml`, `Cargo.lock` and
  `web/package.json`; `CHANGELOG.md` has exactly one dated
  `## [0.1.4] - 2026-12-21` section with an empty `[Unreleased]`. README,
  release/deploy/usage/panel docs carry `0.1.4` and the current-release date.
- **Release outcome.** The tag `v0.1.4` was pushed after the explicit human
  request. GitHub release run `50794633806` completed successfully and
  published the five archives, checksums, SBOM, attestations and GHCR image.
  The `main` CI run `50794623201` also passed.

## Verification record (2026-12-21 v0.1.3 preparation)

- **Gates.** `just check` passed the complete pre-commit + pre-push chain:
  **548 unit + 112 router + 5 CLI** Rust tests, **42 Bun** tests, strict
  clippy, strict TypeScript and Biome, docs alignment, cargo audit and cargo
  deny. `just verify` and `just web-check` also passed on the same code.
- **Claim-state fix.** New unit tests cover the two reported 400 envelopes
  (gift already claimed and compensation closed), an unclassified refusal,
  a successful claim, growth-task 200 refusals, and a terminal growth-task 400
  classification; the shared classifier lives in `src/welfare/business.rs`.
  Unrecognised refusals still fail and back off. No live account, welfare run
  or model call was made in this pass.
- **Protocol changes.** Tests assert that a plain numeric identifier is no
  longer rewritten, that an empty or whitespace-only system prompt is replaced
  with the default, that the embedded panel sends `X-Robots-Tag` and that the
  shell carries the robots meta tag. Session-key tests cover separation by the
  first assistant reply and one-time key change.
- **Reference review.** Root reference fast-forwarded to v2.0.8 from its cached
  `origin/main` (the remote no longer resolves); hawklithm fetched/unshallowed
  to `0aa126b`. No reference tree is part of the repository.
- **Release prep.** Version `0.1.3` is in `Cargo.toml`, `Cargo.lock` and
  `web/package.json`; `CHANGELOG.md` has exactly one dated
  `## [0.1.3] - 2026-12-21` section with an empty `[Unreleased]`. README,
  release/deploy/usage/panel docs carry `0.1.3` and the current-release date.
  `just build-release` built the optimized binary and
  `./target/release/wb2api --version` printed `wb2api 0.1.3`; `just image`
  built and smoke-tested the static musl image as `wb2api 0.1.3`.
- **Release outcome.** The tag `v0.1.3` was pushed after the explicit human
  request. GitHub release run `50713100102` completed successfully and
  published the five archives, checksums, SBOM, attestations and GHCR image.

## Verification record (2026-12-18 v0.1.2 preparation)

- **Gates.** `just check` passed the pre-commit and pre-push chain (fmt,
  secret scan, docs alignment, machete, strict clippy, `just web-check`, cargo
  audit with only the allowed `chrono` notice, cargo deny and tests). Tests:
  **537 unit + 112 router + 5 CLI + 42 Bun**. `just verify` passed on the same
  tree, `just build-release` built the optimized release binary, and
  `just image` built and smoke-tested the static musl scratch image as
  **`wb2api 0.1.2`**.
- **Audit pass.** Reviewed the backend protocol/streaming, accounts, pool,
  credits, welfare, scheduler, auth/admin security, web embedding and the
  whole console. Fixed welfare routines marking business errors as success,
  manual welfare eligibility/token refresh, quota reset normalization,
  partial-snapshot ranking, credential loading/duplicate selection, stream
  tool/usage/finish-reason handling, account failure counters, request pacing,
  session/log recovery and authorization-link safety; source-level checks
  found no live-network test needed. No real upstream account or model call
  was made in this pass.
- **Docs audit.** Updated bilingual architecture/usage prose for manual welfare
  eligibility/token refresh and credential coercion, the release/deploy/panel/
  usage examples to `0.1.2`, README/CHANGELOG/HANDOFF current-release state and
  the dated changelog section; `[Unreleased]` is empty.
- **Release outcome.** Version `0.1.2` is in `Cargo.toml`, `Cargo.lock` and
  `web/package.json`; `CHANGELOG.md` has exactly one dated `0.1.2` section.
  The release tag is `v0.1.2` on this state, pushed after the explicit human
  request; the tag review runs before the release workflow publishes the five
  archives, checksums, SBOM, attestations and GHCR image.

## Verification record (2026-12-17 v0.1.1 preparation)

- **Gates.** `just verify` and `just check` passed on the prepared tree:
  **531 unit + 111 router + 5 CLI** Rust tests, **41 Bun** tests, strict clippy,
  Biome/TypeScript, docs alignment, machete, cargo audit (only the allowed
  `chrono` unmaintained warning) and cargo deny. `just build-release` built the
  optimized release profile; `just image` built and smoke-tested the static
  musl scratch image as **`wb2api 0.1.1`**.
- **Browser smoke.** A temporary local gateway on `127.0.0.1:18989` with two
  seeded accounts and a stub upstream that reported `usage.credit` produced
  `creditsUsed` on both model and account rows in `/admin/stats`; the runtime
  overview showed `By model` and the new `By account` rows (Demo Main
  `4 calls · 5.00 credits`, Demo Backup `4 calls · 4.00 credits`). The same
  console was driven earlier for the remember-browser checkbox
  (`localStorage` when checked, `sessionStorage` when not, both cleared on
  sign-out), account task expansion, model limits/capabilities and catalogue
  provenance, the `API protected` chip, and the diagnostics route table without
  duplicate stat tiles. No live upstream account was used.
- **Docs audit.** The bilingual docs, README pair, version examples and
  current-state prose in this file were re-read for this release: stale
  account-file naming, task-card placement, session-storage wording, claim
  semantics, stats/credit fields, model metadata, release versions and the
  historical/current distinction were corrected. The dated historical records
  retain their original wording.
- **Release outcome.** Version `0.1.1` is in `Cargo.toml`, `Cargo.lock` and
  `web/package.json`; `CHANGELOG.md` has the dated `0.1.1` section and an empty
  `[Unreleased]`; `/admin/config`/docs examples show `0.1.1`. After explicit
  human approval the tag was pushed at `cc6a0c9`; GitHub release run
  `50055231225` succeeded on attempt 3 (two macOS arm64 runner-assignment
  timeouts) and published the five archives, checksums, SBOM, attestations and
  GHCR image.

## Verification record (2026-11-09, historical)

Every gate in the chain was run on the final commit:

| Gate | Result |
|------|--------|
| `just fmt` | clean |
| `cargo clippy --all-targets --all-features -- -D warnings` | clean |
| `cargo test` | 5 suites green (190 unit + 16 router + 4 CLI) |
| `githooks/check-docs` | ok |
| `tests/check-docs.sh` (self-test) | passed |
| `cargo machete` | no unused dependencies |
| `cargo audit` / `cargo deny check` | advisories / bans / licenses / sources all ok |
| `just build-release` | release binary built, stripped |
| `just image` (podman) | static musl binary + scratch image, smoke test ok |
| `just check` (pre-commit + pre-push) | passed |
| `cargo test` after the auth change | 5 suites green (213 unit + 37 router + 5 CLI) |
| `just tag-check` | correctly reports **not releasable**: no dated `## [0.1.0]` section. Do not tag without an explicit human request (AGENTS.md §5). |

A second pass re-ran the operator path against a local stub upstream
(`/v2/plugin/auth/*`, `/v3/config`, `/v2/chat/completions`) to write
`docs/usage.md` from real output rather than from the code: the device-code login,
a credential dropped in by hand, `refresh` rotating both tokens, the round-robin
alternating between two accounts, a third file being ignored until restart,
`enabled: false` removing an account from dispatch, and the bundled catalogue
answering once no account was usable.

A third pass replaced the one-shot commands with the `/admin/*` routes and drove
the whole flow over HTTP against the same stub: `POST /admin/login` returned the
authorization URL, `GET /admin/login/{state}` reported `completed` and stored the
account, `POST /admin/accounts` imported a second one and the next two chats
alternated between them, `PATCH` took one out of the rotation, `DELETE` retired
it and removed its file, `POST /admin/accounts/{uid}/refresh` rotated the tokens
on disk, and `GET /admin/config` reported the resolved settings. The two key sets
were checked from both sides: the API key is refused on `/admin/*` and the admin
key is refused on `/v1/*` once `WB_ADMIN_KEYS` is set. Two bugs were caught by
the new router tests and fixed in the same change — the accounts listing
serialised the credential instead of the summary, and the admin `deny` answered
`200` instead of `401`.

A fourth pass added the initial authentication and drove it end to end: the first
start printed a random password once and wrote only its digest to
`accounts/auth.json`; `/admin/accounts` answered `401` with no credential, with
the API key, and with a wrong password; the printed password returned a
64-hex-character token with `mustChange: true`; that token opened `/admin/*`
and was refused on `/v1/*`; five wrong passwords produced a `429` with
`Retry-After`; changing the password returned `ok` and killed both the old token
and the old password; and after a restart no new password was printed and the
changed one still worked. `ring` is reused for the derivation — it is already in
the tree as rustls's crypto provider, so the dependency surface did not grow.

Container smoke test: `podman run --network host --userns=keep-id` over the stub
served a real chat. Without `--userns=keep-id` the rootless uid mapping leaves a
bind-mounted `accounts/` unwritable, which surfaces as a `500` with
`io error: Permission denied (os error 13)` after a chat that otherwise
succeeded; that is now documented rather than debugged from scratch.

A second pass re-ran the operator path against a local stub upstream
(`/v2/plugin/auth/*`, `/v3/config`, `/v2/chat/completions`) to write
`docs/usage.md` from real output rather than from the code: the device-code login,
a credential dropped in by hand, `refresh` rotating both tokens, the round-robin
alternating between two accounts, a third file being ignored until restart,
`enabled: false` removing an account from dispatch, and the bundled catalogue
answering once no account was usable. `docs/usage.md` and its mirror are the
record of it.

The original three features were each driven end to end against a local stub
upstream:

- **Login** — `wb2api login --realm cn` printed the authorization URL, polled the
  token endpoint, read the nickname, and wrote a camelCase credential file that
  `wb2api accounts` then listed as `ready`.
- **API** — `/v1/models` returned the ids parsed from the stub's `/v3/config`
  with its reasoning flags; a non-streaming chat folded the upstream SSE into one
  `chat.completion` with usage; the streaming form emitted one id per reply and a
  trailing choices-less usage frame before `[DONE]`; `/v1/messages` produced the
  thinking + text content blocks with the cached prefix subtracted from
  `input_tokens`, and its streaming form followed the fixed
  `message_start … message_stop` sequence; `count_tokens` estimated the input; a
  missing or wrong bearer key returned 401 in both error vocabularies.
- **Welfare** — one cycle reported the activity streak, lit and claimed
  `first_buddy` (+300) and `chat_5` (+100), skipped `Buddy_App` with its deep
  link, claimed the travel reward (+50) and opened the buddy box ×2. The
  check-in was the only routine this original pass could not exercise locally;
  the China billing host can now be pinned with `WB_CN_BILLING_UPSTREAM`.

## Verification record (2026-12-16)

- **The local checks are green on the current tree.** `just check` ran the
  pre-commit and pre-push chains: `cargo fmt`, secret scan, docs gate, `cargo
  machete`, strict clippy, `cargo audit`, `cargo deny check` and the test suite.
  Tests: **366 unit + 85 router + 5 CLI**, all passing.
- **The WorkBuddy hardening pass borrowed from
  `hawklithm/workbuddy2api`** (cloned under the git-ignored `reference/`):
  merged browser/CLI chat headers, response-header-only timeout, in-stream
  error and missing-`[DONE]` propagation, cumulative-reasoning normalization,
  string `tool_choice`, a one-cycle-per-day welfare scheduler, millisecond
  `expiresAt` normalization and the quota-window lease predicate.
- **The dependency gate is honest again.** `cargo audit` has no vulnerabilities;
  `cargo deny check` passes with the `chrono` unmaintained advisory waived in
  `deny.toml` (no fixed release exists). Updated `serde_json`/`serde`, `url`/
  `form_urlencoded` and `pin-project-lite`.
- **No new live upstream request was made in that hardening pass.** The live
  record below followed it; welfare remains verified only against stubs.

## Verification record (2026-12-16 live account)

- **A real China WorkBuddy account completed the device-code login** through
  `POST /admin/login` and `GET /admin/login/{state}`. The account was stored,
  showed `ready`, and joined the live pool. No account identity is recorded
  here.
- **`GET /v1/models` returned 24 models.** `hy4flash-free` reported
  `isFree: true`; the catalogue and its flags came from the real upstream.
- **`POST /admin/credits` refreshed the balance** with one account, one account
  with credit data, one refresh, zero failures and a balance of `0.0`.
- **All three API families answered against the real upstream** with
  `hy4flash-free`:
  - Chat Completions non-streaming returned `200` with a 16-token cap; the
    reasoning used the cap and the content was empty. A 512-token call returned
    `finish_reason: stop`, content `OK` and usage with `credit: 0`.
  - Chat Completions streaming returned `200`, 50 frames, a valid `[DONE]`, no
    error frame and `finish_reason: length` on the 96-token cap.
  - Messages returned `200`, `thinking` plus `text` blocks, text `OK` and
    `stop_reason: end_turn`.
  - Responses returned `200`, status `completed`, a `reasoning` item and a
    `message` item with output text `OK`.
- **A broader live pass exercised the operator and streaming surfaces.** A
  27-check run passed: health, the two key sets, CORS preflight, config, account
  list, token refresh, model catalogue and display filter, credits
  summary/refresh/detail, balance summary, `count_tokens`, streaming and
  non-streaming Chat, Messages and Responses, stats, logs, quotas and
  throttles. Account patch, credential import, Responses compact and the live
  log stream passed in follow-up calls. Every model call used `hy4flash-free`;
  no paid model was called.
- **The first live activity report was rejected** with HTTP 400 code 10001,
  "all 1 events rejected by format validation". The event builders now use the
  upstream's JSON types, and the retest succeeded with a 16-day streak. The live
  growth list also exposed `wb_finder_follow` and `Buddy_APP_Click`; both are
  catalogued, and a full welfare cycle now reports the expected skip lines for
  actions that cannot be automated. Check-in reported today's check-in as
  already done, travel as already finished, and the box as short of energy.
- **No paid model was used in either live pass.** `GET /admin/quotas` held one
  `hy4flash-free` window at 0 percent, not full; `GET /admin/throttles` was
  empty. Every usage report that was inspected carried `credit: 0`.
- **An isolated first-start instance verified the administrator door.** It
  printed a one-time password, exchanged it for a 64-hex session token with
  `mustChange: true`, revoked that token and the old password on a password
  change, accepted only the new password with `mustChange: false`, and answered
  the sixth wrong login with `429` and a `Retry-After`.
- The account and password files were mode `0600`. The gateway was stopped after
  the checks.

## Verification record (2026-12-17 reference-review pass)

- **The local check chain is green on the current tree.** `just check` ran
  `cargo fmt`, the secret scan, the docs gate, `cargo machete`, strict clippy,
  `cargo audit` (one allowed `chrono` advisory), `cargo deny check` and the full
  suite. Tests: **448 unit + 94 router + 5 CLI**, all passing.
- **Live validation used only `hy4flash-free`.** A temporary local API/admin key
  was supplied through the environment, `WB_WELFARE_ENABLED=false` kept the
  scheduler off, no `/admin/welfare` call was made, and the process was stopped
  after the checks. No paid model was called and no credential was printed.
- **The catalogue and authentication worked live.** `GET /v1/models` with
  `x-api-key` returned 24 models; `hy4flash-free` was the only `isFree` row and
  carried the new `supports_images` and `architecture` fields.
- **All three API families answered live.**
  - Chat Completions non-streaming (`reasoning_effort: low`, 512-token cap)
    returned `200`, `finish_reason: stop`, content `ok`, reasoning content, and
    usage with `credit: 0`.
  - Chat Completions streaming returned 30 SSE data frames plus `[DONE]`, with
    content `ok`, a `stop` finish and usage on the trailing frame.
  - Messages returned `200`, `stop_reason: end_turn`, a `thinking` block and a
    two-character `text` block `ok`.
  - Responses streaming returned 39 data events ending in `response.completed`;
    its `output` held the reasoning item and the message item, and
    `output_text` was `ok`.
- **The new Responses paths worked live, still on `hy4flash-free`.**
  - A forced custom tool returned a `custom_tool_call` named `echo` with
    `input: "ok"` (the custom choice was mapped to its downgraded function).
  - A forced namespaced tool returned a `function_call` named `query` with
    `namespace: "db"` and `arguments: {"sql": "select 1"}`; the response echoed
    the namespace tool list.
  - `/v1/responses/compact` returned one `compaction` item whose base64
    `encrypted_content` decoded to `{v: 1, summary: …}` (1078 summary chars).
- **Admin observability worked live.** `/admin/stats` and `/admin/logs` answered
  with the admin key, the response carried `Cache-Control: no-store`, and the
  log ring contained the accepted-chat line with family, model, eight-character
  account prefix, stream flag and elapsed time.
- **No live `413`, `400`, concurrency-limit or restriction request was sent.**
  Those paths are covered by deterministic router/unit tests; no real account
  was subjected to an artificial refusal or paid call.

## Verification record (2026-12-17 pool modes, pre-config-trim)

> This record was taken before the configuration-surface trim; the temporary
> refresh-interval knob and the internal fields in `/admin/config` it mentions
> no longer exist. The final config-surface record follows below.

- **The local check chain is green.** `just check` ran `cargo fmt`, the secret
  scan, docs alignment, `cargo machete`, strict clippy, `cargo audit`,
  `cargo deny check` and the full suite. Tests: **461 unit + 97 router + 5 CLI**,
  all passing.
- **The live gateway ran in default `auto` mode with a temporary local API and
  admin key, `WB_WELFARE_ENABLED=false` and the then-current refresh-interval
  knob set to 0.** The `/admin/config` answer reported `poolMode: "auto"` and
  the then-current `creditsRefreshSecs: 0`; `/admin/pool` reported `mode: "auto"`,
  `sessionBindings: 0` and the account's current `fundingTier`. A free-model
  (`hy4flash-free`) chat succeeded while the only account was known-empty
  (`content: ok`, `credit: 0`), and `/admin/pool` then showed one live binding.
  `PATCH /admin/pool` moved `auto → manual → auto` (`changed` true, then false
  on the no-op), `clearAffinity` reported `affinityCleared: 1`, and empty or
  unknown-mode bodies answered `400`. No paid model was called and no welfare
  routine was run.
- **The auto-mode snapshot sweep ran live.** Restarting with the then-current
  refresh-interval knob at 60 seconds and default `auto` made the scheduler run
  at startup; the log ring recorded `auto mode refreshed credits for 1/1
  account(s)`, `/admin/credits` showed a fresh `updatedAt` and a real non-zero
  expiring balance, and `/admin/pool` changed that account's `fundingTier` from
  `empty` to `expiring` with an absolute `expiresAt`. The process was stopped
  after the check.
- **No live `402` or two-account ranking was forced.** The 402 mapping/rotation
  classification, multi-account tier ordering, tie-breaks, sticky-versus-expiry
  and known-empty filter are covered by unit and router tests.

## Verification record (2026-12-17 config surface)

- **The local check chain is green on the final tree.** `just check` ran fmt,
  secret scan, docs alignment, machete, strict clippy, audit, deny and the full
  suite. Tests: **461 unit + 98 router + 5 CLI**, all passing.
- **The trimmed live surface was exercised with default `auto` mode,
  `WB_WELFARE_ENABLED=false`, temporary keys and no removed setting variables.**
  `GET /admin/config` returned exactly the operator contract: `bind`,
  `accountsDir`, `accounts`, `apiKeys`, `adminKeys`, `corsOrigins`,
  `maxConcurrentChat`, `poolMode`, `welfareEnabled`; internal fields
  (`maxPayloadBytes`, `accountSlotWaitSecs`, `modelsCacheTtlSecs`,
  `creditsRefreshSecs`, the welfare window block) were absent. `GET /admin/pool`
  showed `auto`, zero bindings, a null restriction hold, and the account's
  `expiring` tier; the router tests cover reporting and clearing the hold via
  `clearRestrictionHold`.
- **A free-model chat still worked in `auto` mode and created one binding.**
  The reply was `ok` with `credit: 0`; `PATCH /admin/pool` with
  `{"clearAffinity":true}` reported `affinityCleared: 1`. The account's snapshot
  was fresh, so no background billing sweep was logged during this check; the
  earlier pre-trim record above is the live proof of the sweep path, now fixed
  at a 12-hour interval and covered by deterministic tests.
- **No paid model and no welfare routine were used.** The gateway was stopped
  after the check.
- **A final manual-mode check (`WB_POOL_MODE=manual`, `WB_WELFARE_ENABLED=false`)
  confirmed `/admin/config` still reports only the operator fields, and
  `/admin/pool` reports `restrictionHoldSecs: null` and accepts
  `{"clearRestrictionHold":true}` (answering `restrictionHoldCleared: false`
  when no hold is active). No tag was created.

## Verification record (2026-12-17 panel-ready admin API)

- **The local check chain is green on the panel-ready tree.** Tests: **465
  unit + 103 router + 5 CLI**, all passing, with the same strict fmt/docs/
  machete/clippy/audit/deny chain.
- **A clean temporary accounts directory with no `config.json` verified the
  panel-first boot without an account or model call.** `/health` returned
  `version: "0.1.0"`; `/v1/models` was open (`200`, bundled snapshot) with the
  admin key supplied only for `/admin/*`; `/admin/config` reported
  `apiKeys: {open: true, static: 0, managed: 0}`, `poolMode: "auto"` and
  `welfareEnabled: true`; `/admin/settings` returned the defaults.
- **Managed key and settings flow worked live.** `POST /admin/api-keys`
  returned `201` with a `wb_` key, a masked preview and an id; `GET
  /admin/api-keys` returned one managed key with `open: false` and did not
  contain the full key; `/v1/models` answered `401` without a key and `200`
  with the key through `x-api-key`; `/admin/config` reflected managed 1/static
  0/open false. `PATCH /admin/settings {"models":["hy3","glm-5*"],
  "poolMode":"manual","welfareEnabled":false}` persisted and changed
  `/admin/config` and `/admin/pool` live; `GET /admin/login` returned zero
  pending logins; an invalid `since=abc` log query answered `400` in the admin
  JSON error shape.
- **Persistence and precedence survived a restart with conflicting env seeds.**
  Restarting the same directory with `WB_POOL_MODE=auto`,
  `WB_WELFARE_ENABLED=true` and `WB_MODELS=seed-model` still reported the saved
  models `["hy3","glm-5*"]`, `manual` mode and `welfareEnabled: false`; the
  managed key still authenticated (no-key `401`, persisted key `200`). The
  accounts directory contained only mode-`0600` `auth.json` and the mode-`0600`
  `panel/settings.json` (no `config.json`). The temporary directory and test
  key were removed and the server stopped. No model API calls and no welfare
  routines were used.
- **No frontend code was written.** The contract and discussion list are in
  [docs/panel.md](docs/panel.md) / [docs/panel.zh.md](docs/panel.zh.md).

## Verification record (2026-12-17 Beijing-time due welfare scheduler)

- **The local check chain is green on the due-scheduler tree.** Tests: **476
  unit + 103 router + 5 CLI**, all passing, with the same strict fmt/docs/
  machete/clippy/audit/deny chain.
- **The unit suite covers the new schedule contract without a network.**
  `clock` tests prove UTC 16:30 maps to Beijing 00:30 next day and upstream
  stamps round-trip through the fixed `+08:00` offset; `welfare::schedule`
  tests pin the 00:05/23:30 attempt window, 23:00–08:00 night window, next
  opening at 23:00 or the 00:05 guard, the 5m/15m/30m/1h/2h backoff progression,
  per-routine due/backoff/night-deferral state and day reset; scheduler tests
  cover a midday due account and token-refresh retry suppression; account/store
  tests prove the internal `welfare` block round-trips, defaults empty on old
  files and survives a re-login/upsert.
- **A live stub run proved the scheduler actually fires, persists and backs
  off under a UTC host timezone.** With `TZ=UTC`, a temporary account whose
  `WB_CN_CHAT_UPSTREAM` / `WB_CN_BILLING_UPSTREAM` pointed at a local stub
  returning 401, and `WB_POOL_MODE=manual`, startup logged the Beijing-time due
  schedule and ran the initial due pass. The account file recorded
  `welfare.day = 2026-12-17` (Beijing date) while the UTC log wall clock was
  still `2026-12-16T23:07`; the stub saw 10 requests; `butler` was stored in
  `done`; the other five routines stored `failures: 1` with `nextAt = lastAt +
  300`. Restarting the same directory inside that five-minute backoff made
  **zero** additional stub requests and left the progress unchanged.
- **No real account, model or welfare call was used in this validation.** The
  temporary account, stub and logs were removed; the servers were stopped. The
  official `black_cat` rule was checked separately (below); no 23:xx count was
  observed on a live account.
- **The official rule check confirmed the `black_cat` window and daily count.**
  The official [WorkBuddy night-plan page](https://cloud.tencent.com/act/pro/workbuddy)
  describes the discount window as 23:00–next day 08:00 for a new conversation
  on GLM-5.2; the official growth task card at
  [workbuddy.cn/profile/growth-center](https://www.workbuddy.cn/profile/growth-center)
  reads “夜间23点-次日8点，新建对话并成功使用「GLM-5.2」，每天1次，累计3天”.
  That supports keeping the 23:00–23:30 same-day fallback for a day whose
  night task was missed earlier. The task centre redirects to login without a
  session, and our live account's `/v2/activity/growth/tasks` currently returned
  four other tasks without `black_cat`, so no direct 23:xx count was observed;
  the public rule wording is the basis. If upstream ever rejects a 23:0x report,
  drop only the evening fallback and keep the 00:05–07:55 window.

## Verification record (2026-12-17 embedded control panel)

- **The full local chain is green on the panel tree.** `just setup` installed
  pinned Bun 1.4.4, ran `bun install --frozen-lockfile`, and left the four
  Cargo tools and hooks active. `just check` passed pre-commit + pre-push
  (fmt, secrets, machete, docs, `just web-check`, strict clippy, audit, deny,
  tests). Counts: **477 unit + 108 router + 5 CLI**, plus **19 frontend tests**
  (`tsc --noEmit` + `bun test`). `just verify`, `just deps`, `just build-release`
  (release profile, 7.8 MB binary), `githooks/check-docs`,
  `tests/check-docs.sh`, `actionlint`, and `shellcheck -x githooks/*
  tests/check-docs.sh` all passed.
- **Embedded serving is covered by router tests.** `/` returns HTML with
  `no-cache`, `nosniff`, `no-referrer` and a self-only CSP; the shell's first
  `/assets/index-*.js` returns 200 with immutable caching and a JavaScript MIME;
  `/theme-init.js` returns JavaScript; missing assets and unknown paths are 404;
  `/admin/accounts` stays 401; static panel traffic does not appear in
  `/admin/stats`. The welfare-summary tests cover both a populated `welfare`
  block (`day`, `done`, `attempts`) and the empty shape, without tokens.
- **The release binary is self-contained.** Copied `target/release/wb2api` into a
  fresh directory with no `web/`, started it under `env -i` with
  `PATH=/usr/bin:/bin` (no Bun) and a temporary accounts directory; `/health`
  came up, `/` returned 200 with CSP, the hashed `/assets/index-*.js` referenced
  by the shell returned 200 (`text/javascript`,
  `public, max-age=31536000, immutable`), `/admin/accounts` returned 401, and
  `/nope` returned 404. The server was stopped and the temp directory removed.
- **`just image` built and smoke-tested.** The static musl binary and scratch
  Podman image built; the image ran `--version` as `wb2api 0.1.0`. No tag,
  release or registry push was made.
- **Browser checks (Vite dev + debug gateway, then the embedded release server).**
  Using temporary accounts directories and a synthetic credential (no real
  operator account, model or welfare call):
  - first visit showed the sign-in card; the bootstrap password reached the
    forced password-change screen; changing it returned to sign-in with the
    "password updated" notice; the new password opened the console;
  - empty accounts/keys showed the onboarding CTAs and the open-API warning;
    creating a key showed the complete key once with Base URL and copy actions,
    and closing cleared the warning/state; importing a synthetic credential
    worked; tasks toggle, priority save and confirmed removal worked; the
    synthetic credential's on-demand credit read returned its expected 401 and
    was shown inline;
  - pool mode and welfare switches persisted; "Run welfare…" for all accounts
    opened the dialog and reported no eligible targets without sending a run;
  - the activity/diagnostics drawer contained the live log lines, stats,
    cooldown/quota empty states and deployment info (the drawer is driven by the
    same DOM; this headless screenshot tool composites fixed overlays oddly, so
    its visual check was limited to light/dark main screens and DOM inspection);
  - switching language updated headings/`<html lang>`, switching to dark set
    `data-theme=dark` and persisted it; revoking the session server-side caused
    the next poll to return to sign-in with the expiry notice;
  - the embedded release at `http://127.0.0.1:8788/` loaded the built shell and
    styles with no inline scripts (only `theme-init.js` and the hashed bundle),
    and completed sign-in → forced change → sign-in → empty console.
  CSS was adjusted so toasts sit above modal overlays and card menus are not
  clipped by `overflow: hidden`.
- **Docs and checks are in sync.** README pair, architecture, usage, checks,
  structure, release, template-derivation, panel contract pair, CONTRIBUTING,
  AGENTS, CHANGELOG and this file describe the embedded panel, the pinned Bun
  toolchain, `just web-check`, the `/` static routes and the `welfare` summary.
  The docs gate's new Bun/frontend wiring assertions pass.

## Verification record (2026-12-17 strict frontend lint)

- **Strict frontend gate is green.** `just web-check` passed
  `tsc --noEmit`, `biome ci --error-on-warnings .` (44 files, zero diagnostics)
  and all 19 Bun tests. The final Biome profile includes the configured React
  and type-aware domains (`all`), full a11y group (`error`), test domain
  (`recommended`), `a11y: error`, the explicit strict rule set and the
  type-aware nursery promise rules. `just fmt` ran cleanly (no residual format
  changes).
- **Lint fixes are functionally covered by the existing browser and unit
  checks.** The model dialog now uses native checkbox inputs inside labels and
  a fieldset; language prefs use a fieldset; every static element ID is
  generated with `useId` and `aria-labelledby` resolves (verified in the
  browser); the modal backdrop listener is native in an effect after moving it
  off a static JSX node and backdrop mousedown closes the dialog; the status
  bar action renders at 24px height / 8px horizontal padding / 11px type without
  `!important`; the reduced-motion rules carry three narrow reasoned
  `biome-ignore` comments. No `!important` remains elsewhere.
- **Embedded release smoke after the lint cleanup.** `just build-release`
  passed; the self-contained release binary was copied to a fresh directory and
  run under `env -i` with `PATH=/usr/bin:/bin` (no Bun) and a temporary accounts
  directory. `/` returned 200 with CSP, `/assets/index-D2hMEUWp.js` and
  `/assets/index-uMpywEzM.css` returned 200 with immutable cache headers,
  `/admin/accounts` returned 401 and `/nope` 404. `just image` also built and
  smoke-tested `wb2api:dev` as `wb2api 0.1.0`.
- **Browser smoke on the embedded build.** A temporary gateway on
  `127.0.0.1:8788` completed bootstrap sign-in → forced password change →
  sign-in → console; the account dialog showed `aria-labelledby` resolving to
  its heading, backdrop click closed it, the language toggle was a styled
  fieldset, and the status bar action computed to the intended 24px/0 8px/11px
  values. A screenshot of the empty console was reviewed. The temporary
  accounts directory and log (containing the generated password) were removed;
  no real account, model or welfare call was made.
- **Docs and checks are in sync.** `githooks/check-docs` (including the new
  Biome assertions), `tests/check-docs.sh`, `actionlint` and
  `shellcheck -x githooks/* tests/check-docs.sh` passed; `just verify` passed
  (477 unit + 108 router + 5 CLI tests). `just check` completed pre-commit; a
  full local `just check` pre-push attempt hit a transient GitHub fetch failure
  in `cargo audit` (standalone `cargo audit` passed, including the allowed
  unmaintained-`chrono` advisory), so CI is the authoritative full chain for
  this commit.

## Verification record (2026-12-17 draggable account priority)

- **The numeric priority input was replaced by draggable account blocks.** The
  account list is sorted highest priority first (ties stable) and each row has a
  drag handle when there are at least two accounts. Dropping above/below a row
  or pressing ↑/↓ on a focused handle computes the new order through
  `moveAccountByUid` / `moveAccountBySteps` and maps it with
  `prioritiesForOrder` (top +100, bottom −100; 201 distinct values verified by
  unit test). The helper tests in `web/src/lib/priority.test.ts` pass; the full
  frontend suite is now **24 tests** (all passing) alongside `tsc --noEmit` and
  `biome ci --error-on-warnings .` (46 files, zero diagnostics).
- **Browser verification of drag and keyboard reorder.** Against a temporary
  debug gateway with two synthetic imported accounts (`Alpha` then `Beta`,
  both priority 0) and the embedded console:
  - dispatching the real `dragstart` → `dragover` → `drop` → `dragend` DOM
    events from Beta's handle onto Alpha's upper half showed `is-dragging` on
    Beta and `drop-before` on Alpha, reordered the DOM to `[Beta, Alpha]`,
    persisted server priorities `{Beta: 100, Alpha: -100}`, re-enabled both
    handles after the fresh accounts read, and announced `Beta moved to
    position 1 of 2.`;
  - focusing Beta's handle and pressing `ArrowDown` moved it back below Alpha,
    persisted `{Alpha: 100, Beta: -100}`, kept focus on the moved handle and
    announced `Beta moved to position 2 of 2.`.
  The temporary accounts directory, gateway process and log were removed; no
  real account or upstream call was used. The browser harness has no native
  drag helper, so the drag sequence was dispatched as DOM events; the
  handlers, native list listeners and PATCH/refresh path are the real ones.
- **Gates and embedded build after the change.** `just fmt` (Rust + Biome),
  `just verify` passed: 477 unit + 108 router + 5 CLI, `just web-check`
  (typecheck + Biome + 24 Bun tests). `just build-release` passed;
  the self-contained release binary served `/assets/index-DC_G6z0L.js` and
  `/assets/index-eoPMXHCT.css` with 200/immutable headers and `/admin/accounts`
  401 under `env -i` with no Bun; `just image` built and smoke-tested
  `wb2api:dev` as `wb2api 0.1.0`. `githooks/check-docs`, its self-test,
  `actionlint` and `shellcheck` passed. No backend API contract changed.

## Verification record (2026-12-17 deployment docs and manifests)

- **Three deployment paths are documented and packaged.** Added
  `deploy/wb2api.container` (system Podman Quadlet), `deploy/compose.yaml`
  (Compose) and `deploy/wb2api.service` (user systemd unit for the standalone
  binary), with bilingual `docs/deploy.md` / `docs/deploy.zh.md`. Both
  container manifests pull `ghcr.io/niyueee/wb2api:latest` directly from GHCR
  and have no `build:` step; the image path matches the release workflow's
  lowercased `GITHUB_REPOSITORY`.
- **The deployment guide covers the operational details:** registry auth and
  package visibility, no artifacts before the first `v*` release, UID 1000
  accounts-directory permissions, ports and `WB_HOST=0.0.0.0`, first-start
  password and health check, release archive/checksum names, updates, backups,
  and rootless/Compose caveats. README, usage, release and structure docs link
  to it; README/Cargo repository URLs were corrected to `NIyueeE/wb2api`.
- **Manifest validation and gates.** `/usr/libexec/podman/quadlet -dryrun -user`
  parsed `deploy/wb2api.container` into `wb2api.service` and showed
  `Image=ghcr.io/niyueee/wb2api:latest`, `Exec=serve`,
  `PublishPort=127.0.0.1:8788:8788` and the accounts volume. Bun's YAML parser
  parsed `deploy/compose.yaml` as a valid service with the GHCR image and no
  build key. `systemd-analyze verify deploy/wb2api.service` was clean except
  for the absent local `~/.local/bin/wb2api` executable. `githooks/check-docs`
  (including the new deployment assertions), `just fmt` and `just verify`
  passed: 477 unit + 108 router + 5 CLI and 24 frontend tests. The image could
  not be pulled from GHCR while no release tag exists; the manifests are ready
  for the first published release.

## Verification record (2026-12-17 live growth task refresh)

- **Read-only live probe of the stored account's task list.** A temporary
  example called `GET /v2/activity/growth/tasks` with the account's normal chat
  headers and printed only task metadata (no credentials). The live answer
  contained four `task_type: single` tasks, all in the catalogue, and no new
  codes:
  - `RichMeow_Chat` — title “桌面端对话1次”, claimed, 1/1, 50 credits,
    `valid_end` 2026-12-17T23:59:00+08:00, `is_new`, reward_buddy;
  - `wb_finder_follow` — title “关注「腾讯 WorkBuddy」公众号与视频号”, claimed,
    1/1, 50 credits, description requires WorkBuddy mini-program + follow for
    24 hours;
  - `Buddy_APP_Click` — title “体验 WorkBuddy 「发现应用」”, accepted, 0/1, 50
    credits, description requires desktop 5.12.3+ and clicking 发现应用 in the
    desktop client;
  - `first_buddy` — title “领取一只 Buddy”, claimed, 1/1, 300 credits.
  The other 24 catalogue rows were not returned; no welfare run/claim or other
  mutation was sent. The temporary example was deleted and `examples/` removed.
- **Code changes verified by tests.** `GrowthTask` now parses `valid_start`,
  `valid_end` and `locked`; `is_current`/`expired`/`not_started` drive both
  task acceptance and progress, and a claimed task short-circuits before manual
  diagnostics. Unknown codes now log their title. The active names/rewards and
  manual instructions were refreshed; `TASK_SPECS` deliberately keeps older
  event/action mappings for campaigns that may return, but only tasks in the
  live list can run. New tests cover live metadata/validity parsing, missing
  defaults, locked tasks and acceptance filtering (`welfare::tasks` and
  `welfare::tests`); the full suite is **480 unit + 108 router + 5 CLI** and
  **24 frontend** tests. `just fmt` and `just verify` passed, and docs/usage
  now carries the live snapshot plus the automated/manual split.

## Verification record (2026-12-17 zero-credit growth reports and metadata hardening)

- **The free-model resolver was checked against the live catalogue.** A temporary
  example called `catalog::free_model_for` with the stored account and the
  normal read-only `/v3/config` request; it returned
  `ModelChoice { id: "hy4flash-free", name: "Hy4 flash" }` from 24 live models
  (the free `x0.00` entry). No model call, welfare run, claim or other mutation
  was sent; the example was deleted. The bundled snapshot's free entry remains
  the offline fallback.
- **Cost path.** Welfare completes growth tasks only through the growth report
  endpoint; nothing in the welfare module calls a chat/model endpoint. Generic
  chat, expert, automation and desktop-chain events now take the resolved free
  model (no fixed `deepseek-v4-flash`/`fast-model`); `Model_chat_GLM5.2` and
  `black_cat` still name their required model in event metadata only. Canvas
  and expert payloads retain `cost: 0`; unit tests assert the zero cost and
  model propagation. The model lookup is bounded at five seconds and adds no
  credit-consuming request; the runner spaces it by one gap from the first
  routine.
- **Fragile-field handling.** `GrowthTask` parses the live `task_desc`
  instruction, `valid_start`/`valid_end`/`locked`, and expert ids from
  `jump_url` (nested percent-encoded `deeplink`) or description before the
  fallback table; a new `expert_use_*` task is classified as an Expert event
  without a catalogue row. Generic events use live task titles/descriptions
  for logs and manual instructions; library, playbook, skill, theme and
  template values prefer live query metadata over constants. Unknown
  non-expert codes are logged and skipped.
- **Gates.** `just fmt`, `just verify` and `githooks/check-docs` passed:
  **492 unit + 108 router + 5 CLI** and **24 frontend** tests, strict clippy,
  docs alignment and docs self-test. New tests cover free-model selection and
  fallback, model propagation into each event family, zero-cost fields,
  metadata precedence, dynamic expert classification and slug/fixed fallbacks.

## Verification record (2026-12-17 activity-task ledger, scanner and panel card)

- **One-time growth tasks now have a persistent account ledger and independent
  scanning.** Daily welfare retains five routines; the scheduler also runs a
  growth-task scan when `welfare.taskLedger.scan.next_at` is due (startup and
  every 15 minutes inside 00:05–23:30, with failure backoff and the night-window
  deferral). The scanner observes the live task list into the ledger, marks
  claims and progress, and records the next check even for `claim:false` manual
  runs. The ledger survives Beijing-day resets and re-logins; claimed one-time
  records remain as history.
- **API and panel.** `GET /admin/accounts` exposes the ledger as top-level
  `tasks` (`entries` and `scan`); the new `TaskCenterCard` renders per-account
  pending/manual/claimed/expired/retired rows with reward, progress, deadline,
  live instruction, disposition and scan state. Its Check tasks button posts
  `{"routine":"growth","uid":...}`. The daily welfare dialog sends only the five
  daily routine names, while `/admin/welfare` still accepts all six for manual
  calls. The task center was previewed in a temporary local gateway seeded with
  one account's ledger (Work laptop: 3 claimed + 1 desktop-needed + 1 expired
  task; Travel tablet: empty ledger) and the preview screenshot was captured
  after a CJK webfont was injected; the preview servers and seed directory were
  temporary and are not part of the repository.
- **Gates.** `just check` and `just verify` passed: **499 unit + 108 router + 5
  CLI** and **27 frontend** tests, strict clippy, Biome, docs alignment and
  docs self-test. New tests cover the ledger (claim history, absent tasks,
  dispositions, scan due), the 15-minute scan/backoff, independent growth
  scheduling, and the API summary `tasks` shape; frontend tests cover task
  status/sort/count helpers and five-routine welfare counts.
