# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.6] - 2027-01-02

### Added

- **Quota and cooldown waits tick live in the console.** The account row, its
  expanded detail and the diagnostics sheet now count down the remaining time
  until a model quota window resets (and how long a model or account cooldown
  has left) every second between the slower polls. The ambiguous
  `重置于 HH:MM` is replaced by a sentence that names the wait and keeps the
  Beijing reset time as secondary information; a passed reset reads “resets
  now” and an unknown reset instant is named instead of showing a clock.
- **A credential the upstream refused is re-validated automatically.** The
  minute loop re-checks a `login expired` credential that still has a refresh
  token every six hours (immediately after startup), and logs when it is
  accepted again. A stale or false refusal from an older build, or one recorded
  while the upstream was misbehaving, therefore recovers without a manual
  login; a genuinely dead refresh token is refused again and stays parked.
  “Refresh all tokens” also includes refused credentials and tokens with no
  known expiry, while the per-account refresh action already attempted them.
- **The model manager shows what a model accepts and how many thinking levels
  it has.** Catalogue entries now always carry `input_modalities` (`text`, plus
  `image` when the upstream `supportsImages` is on and `disabledMultimodal` is
  not) and the reasoning controls from `/v3/config`:
  `reasoning_efforts` (the selectable levels), `reasoning_default_effort`,
  `reasoning_fixed_effort` (a pinned single level when no list is published)
  and `reasoning_can_disable`. The advertised-models dialog shows the input
  types and the thinking-level count/list (with default and whether thinking
  can be disabled) on its first metadata line, with limits and tool/reasoning
  flags on the second. The bundled snapshot carries the same controls for every
  row it lists, from the same live fetch.

### Fixed

- **The first-start password cannot be lost to a startup failure, and auth
  state fails safely.** The listener is bound before a password is minted, so a
  port conflict no longer leaves a stored bootstrap password nobody saw. An
  existing `auth.json` that cannot be read or parsed stops startup with an
  error instead of being silently replaced; an out-of-range PBKDF2 iteration
  count is refused rather than stalling logins. A malformed or unreadable
  `panel/settings.json` now fails closed for API authentication (instead of
  looking like an open first start), and the next successful save preserves
  the bad file as `settings.json.corrupt`. The three panel write routes
  serialize persistence with their in-memory apply, so concurrent administrators
  can no longer leave the process serving a value the file rejects. A stored
  `config.json` list is trimmed and empty entries dropped like `WB_MODELS`.
- **Streaming releases its slot and account when the client disconnects.** All
  three stream converters watch for a dropped client receiver and stop reading
  the upstream immediately, so the global chat permit, the account lease and the
  upstream response are no longer held until the 300-second idle read timeout.
  A tool-call delta without `index` now continues the latest/last-named slot
  instead of inventing a nameless slot that truncates arguments, an absurd
  upstream index cannot grow the slot table without bound, tool arguments and
  cumulative reasoning append in place instead of rebuilding quadratic strings,
  and a failed chat response reads only a bounded prefix of its error body.
- **Reasoning-effort dispatch matches the current catalogue.** The hard-coded
  effort map covered the old 17-model table: `minimax-*` choices were silently
  downgraded to fixed medium, the `fast-model`/`balanced-model`/`deep-model`
  aliases were unmapped, and `glm-5.3` still claimed thinking could be disabled.
  The table now covers all 25 bundled models and is checked against the bundled
  snapshot by a test, so dispatch and catalogue cannot drift apart silently.
- **Welfare and credit scheduling no longer lose state or over-spend.** A
  failed routine whose retry would cross the 23:30 cutoff is scheduled for the
  next 00:05 guard, and deferrals near the 08:00 window close move to the next
  23:00 opening, so a persisted retry time is always one the scheduler can act
  on. The scheduled welfare cycle and auto credit sweep honor the pool-wide
  restriction hold, and a failed routine that reports an unknown/missing state
  or blind-box count now retries instead of marking the day done. A partial
  package-list answer is stored as `partial` rather than a complete snapshot, a
  package flagged expired with no parsable deadline is no longer spendable, the
  manual credit sweep no longer sleeps for skipped accounts, and a plain
  `GET /admin/credits/{uid}` never spends a billing request (a never-refreshed
  account answers `credits: null` with `neverRefreshed: true`).
- **Dispatch prechecks and refresh races were tightened.** Pre-dispatch renewal
  runs up to four accounts at once and backs off only after a failure; a
  concurrent waiter now observes the rotated token instead of failing with a
  spurious `503`. Mixed quota-full and rate-limited accounts are evaluated per
  account and answered with `429` plus the shortest `Retry-After` rather than a
  `503`. A restriction whose persistence fails no longer arms the pool-wide
  hold, and a hard upstream failure during login polling is reported instead of
  sitting `pending` for ten minutes. Welfare progress uses one captured instant
  for both its day and retry timestamps.
- **The console keeps login polling alive and shows the effective state.** A
  transient poll failure during device-code login now retries with backoff and
  a warning instead of stranding a pending flow; hard 4xx answers still stop.
  Saving a pinned model list that happens to cover the whole catalogue keeps it
  pinned instead of silently advertising everything, and "no current model
  selected" is explained instead of being a dead end. The settings summary
  calls its count configured entries/rules, not advertised models. Manual
  welfare and task checks share one eligibility rule, the bulk dialog counts
  only accounts the backend will actually run, and the stale bar retries
  quotas/pending/logs and reflects quota errors only while the drawer polls.
  The deployment section refreshes after settings changes, the credit total
  shows its account coverage, and the detail view names a never-refreshed
  snapshot. Intl formatters are cached, account menus attach document listeners
  only while open, and settings/API-key polling is event-driven rather than
  every five seconds.
- **Chat and account paths do less work per request.** Non-streaming upstream
  calls share one pooled HTTP client instead of building a TLS client per
  refresh, catalogue fetch or 401 retry. An account update that changes nothing
  skips serialisation and the fsync entirely, removing a write from every
  healthy chat response. Handlers hand the owned payload to the channel instead
  of deep-copying it, the Messages translator no longer clones the whole request
  to read two fields or converts tools twice, the derived session hash streams
  into the hasher, and per-account cooldown/quota rows are filtered directly
  instead of rebuilding and sorting the whole registry for every account.
- **The advertised-models dialog now reflects the current catalogue instead of
  hiding stale selections.** A saved model the current catalogue no longer
  lists appears in a separate expired section (labelled "no longer offered"
  against a live fetch, "not found" against a last-known or bundled fallback)
  with its own checkbox, so unchecking and saving removes it while at least one
  current model stays selected; only catalogue models count toward "selected N
  of M", and a listed set that covers every current model stays listed rather
  than silently becoming "advertise all". Prefix rules (`glm-5*`) expand for
  display and are kept while their matches are unchanged. `GET /admin/models`
  now reports `stale` and `snapshotDate`: a failed refresh no longer looks like
  a fresh answer, and a bundled fallback shows its snapshot date instead of
  being dated now. The bundled snapshot was refreshed from the 2027-01-02 live
  `/v3/config` — 25 current models, replacing the 2026-11-10 rows that included
  ids the catalogue had retired.
- **Token renewal no longer hinges on one brief window.** The proactive renewal
  margin opens a day before access-token expiry instead of an hour, so a
  process that is down or failing to renew when the old window opened still has
  time to recover before the 30-day refresh token lapses. Credentials without a
  known expiry (an opaque token or a missing `expiresAt`) are renewed on the
  same bounded interval instead of waiting for a `401`.
- **A refused refresh explains itself and keeps its reason.** The last error now
  carries the upstream's own `code`/`msg` (for example `code 12153`,
  `invalid_grant`) or the gateway's `WWW-Authenticate` challenge. The
  `invalid_token` verdict is read from that header for both the shared HTTP
  client and chat traffic, survives `Error::summary`, and is no longer replaced
  by a generic HTML-page label or by a later failure on the same dead
  credential. A refresh failure that cannot be persisted after a successful
  rotation is retried and, if still unsaved, logged with its consequence.
- **A transient token-less refresh answer no longer kills a live login.** A
  `200` answer without a token marks the credential dead only when its code or
  message names an authentication failure (401, 12153, `invalid_grant`,
  `invalid_token`, an expired or revoked refresh token); a busy/server-style
  envelope stays transient. Numeric-string codes are parsed as well.
- **An imported credential without a refresh token is called out.**
  `GET /admin/accounts` now reports `hasRefreshToken`, and the expanded account
  detail warns that such an account cannot renew itself when its access token
  expires. See [Usage](docs/usage.md#sign-an-account-in) for the import rule.
- **Manual welfare and credit sweeps no longer spend requests on parked
  accounts.** A manual `POST /admin/welfare` skips accounts the scheduler would
  skip (login expired, restricted or cooling) and answers an explicit `uid`
  that cannot run with `400` plus the reason; the row action is disabled for
  those accounts. A manual `POST /admin/credits` sweep shares the snapshot
  refresh's eligibility rule instead of visiting disabled, refused, restricted
  or cooling credentials just because their token happens to be expired.
- **Quota windows with a missing or past reset no longer stick.** A reported
  reset instant of zero or one already in the past is dropped, and a later
  report for the same account and model clears a stale full window, so dispatch
  and the “quota exhausted” chip stop disagreeing. Numeric (as well as
  numeric-string) reset and percent fields are accepted, and the quota block is
  recorded even on a frame without token counts.
- **A failed poll is visible once data has loaded.** The diagnostics sections
  show a stale-data notice next to the last known values instead of hiding the
  error, and quotas and pending logins now join the top stale bar. The pool
  restriction-hold bar counts its remaining seconds down every second from the
  last poll instead of freezing between five-second refreshes.
- **The runtime overview no longer drops rows silently.** The top four models
  and accounts are listed and everything beyond them is summed in an “N more
  not shown” note; the account heading explains that only requests attributed
  to an account are counted, which is why that tally can be smaller than the
  chat total.

## [0.1.5] - 2026-12-31

### Added

- **Reconnect an expired account in place.** The console now shows a “Sign in
  again” action on an account whose credential is dead (and in the overflow
  menu for every account). `POST /admin/login` accepts an optional `uid`; that
  login is bound to the account, and a browser approval for a different account
  answers `{"status":"failed","mismatch":true}` without storing anything.
  Successful re-login replaces the credential while keeping the operator's
  switches, priority, restriction window and welfare progress.

### Fixed

- **Token renewal no longer depends on the welfare switch.** The scheduler
  refreshes every token inside its renew window every minute even when
  `WB_WELFARE_ENABLED=false`, and the window opens an hour before expiry instead
  of five minutes, so a revoked refresh token is discovered while the access
  token still works. A request also renews an already-expired token before
  account selection when its refresh token is still present, throttled to one
  attempt per account every five minutes.
- **A refused credential is reported clearly and leaves service cleanly.** A
  refresh that the upstream refuses marks the account `login expired` with the
  reason in `lastError` and keeps it out of dispatch and welfare; a chat `401`
  whose refresh proves the credential dead now records `login expired — sign in
  again` instead of the upstream's raw HTML page, and answers a `401` naming the
  account when no other account can serve. Proxy HTML `401` pages remain
  transient failures and never mark a credential dead, as does a `200` refresh
  answer with neither a token nor an error code; a late success cannot revive a
  credential a refresh proved dead.
- **A late failure from an old credential cannot park a re-login.** Failure,
  success and restriction writebacks and credit-error labels now apply only
  when the stored access token is still the one the attempt carried. Re-imported
  credentials also start from a clean local failure state (`tokenExpired` and
  old cooldowns are not trusted from the exported copy).

## [0.1.4] - 2026-12-21

### Fixed

- **Model cooldowns are visible where the account is shown.** A `429` is
  model-scoped and deliberately leaves the account `ready` for every other
  model, but the account row previously showed nothing while the limit lived
  only in the diagnostics sheet. `GET /admin/accounts` now carries each
  account's live `modelCooldowns` plus the account-wide `cooldownUntil` and
  `restrictedUntil` deadlines with their remaining seconds; the console shows a
  model-cooling chip in the row, the affected models in the expanded detail,
  and the remaining time on an account-wide cooldown.
- **A token refresh can no longer erase a cooldown recorded while it ran.** The
  refresh writeback now compares against the instant the refresh began, so a
  failure parked by another request during the refresh keeps its cooldown and
  reason instead of being overwritten by the pre-refresh snapshot.
- **Full quota windows are visible as model-level limits too.** An upstream
  `quota` block that reports a window full makes dispatch skip that model just
  like a rate-limit cooldown, but it was only shown in the diagnostics sheet.
  `GET /admin/accounts` now carries the full windows as `modelQuotas`; the
  account row shows a quota-exhausted chip and the expanded detail lists the
  affected models with their reset times.
- **The pool-wide restriction hold is visible and can be lifted in the
  console.** The console previously never read `GET /admin/pool`, so a
  restriction wave could pause all dispatch for 30 minutes with no indication
  in the UI. It now polls the pool state with the other five-second resources,
  shows the remaining hold as a warning bar, and offers the same
  `clearRestrictionHold` action as the API. Pending logins are polled on the
  same cadence, and lifting model cooldowns refreshes the account rows
  immediately instead of waiting for the next poll.

## [0.1.3] - 2026-12-21

### Fixed

- **Terminal claim refusals no longer keep the welfare scheduler retrying.**
  "Already claimed", "campaign expired/not open" and "no chances left" arrive
  from WorkBuddy as HTTP 400 business envelopes. The streak butler now
  recognises them (gift pack, compensation, tier redemption and lottery) as
  completed work instead of a failed routine, so the panel no longer shows a
  stale `4/5` with a retry time for an action that cannot succeed again. The
  same classification applies to growth-task claims, including the web-host
  fallback: an already-claimed task becomes terminal history instead of a
  backoff loop. Unrecognised refusals remain failures.
- **Empty system prompts are repaired before they leave.** A missing first
  system turn or an empty/whitespace system content is replaced with the
  default prompt, matching the existing empty text-part guard and preventing a
  replayable `400` for the rest of the conversation.
- **Ordinary numeric text is no longer rewritten as a fingerprint.** The
  retired five-digit marker rule turned normal log/code text into the upstream
  error code; removed with its marker. Known billing headers (both spellings)
  and client self-descriptions are still cleaned.
- **Conversations with the same opening line keep separate accounts.** The
  derived affinity key now includes the first assistant reply, so two sessions
  that open identically stop overwriting each other's account binding from the
  second turn on. The key changes once when that reply first appears and is
  stable thereafter.

### Security

- **The embedded operator panel is not indexable.** Panel responses carry
  `X-Robots-Tag: noindex, nofollow` and the HTML shell carries the matching
  robots meta tag.

## [0.1.2] - 2026-12-18

### Fixed

- **Welfare routines no longer treat upstream business errors as success.**
  Check-in status now requires the documented boolean pair (`active` and
  `today_checked_in`) before posting, and the travel, buddy-box and streak
  butler routines validate response envelopes instead of reporting a skipped
  day or an empty success. Transport/server failures in the butler's makeup,
  gift, tier and lottery calls are recorded as routine failures and retried.
  `POST /admin/welfare` refuses an explicit uid whose account has no personal
  welfare system or has `tasksEnabled` off, and refreshes a near-expiry token
  before running the manual cycle. Bulk token refresh now staggers accounts by
  the upstream call gap.
- **Streaming protocol fixes for Messages and Responses.** Usage blocks are
  compared by token total (falling back to prompt + completion) rather than
  letting a later block overwrite a larger one, and a `finish_reason` carried
  without a delta now marks a Responses stream incomplete. Tool calls whose
  name or arguments arrive across chunks keep their name, call id and buffered
  arguments; custom tool input deltas carry the unwrapped freeform input;
  truncated tool calls mark the streamed response incomplete; compaction SSE
  includes `response.output_item.added`. Per-account failures are now counted
  when a non-streaming chat answer fails after the account was leased.
- **Account and credit state hardening.** Partial credit snapshots are always
  treated as unknown for auto-mode ranking instead of looking known-empty.
  Quota reset stamps accept millisecond values and are bounded to 30 days so a
  malformed stamp cannot park a model indefinitely. On-demand credit detail
  refreshes share the sweep lock. Credential loading coerces wrong-typed
  scalar fields instead of discarding the whole file, skips reserved
  `config.json`/`auth.json` names case-insensitively, and keeps the newer file
  when duplicate uids exist. Pending login states expire and are capped;
  device-code authorization URLs must be `http(s)`.
- **Console session, log and action safety.** A late 401 from an old session
  no longer clears a newer token. The log tail recovers when the gateway
  restarts and its sequence counter resets. Language detection falls back to
  the browser language when storage is disabled, and the account welfare
  actions are disabled for accounts without personal task welfare. Untrusted
  authorization URLs are never rendered as clickable links.
- **Graceful shutdown on SIGTERM** in addition to Ctrl+C, so service managers
  and container runtimes can stop the gateway cleanly.

## [0.1.1] - 2026-12-17

### Added

- **Account-scoped activity tasks in the control panel.** The growing
  all-account task card is gone. Each task-enabled personal China account's
  persistent growth-task ledger now lives in that account's expanded detail,
  while collapsed rows carry a compact summary (not checked, none pending, or
  pending/attention counts). Claimed, expired and retired tasks are grouped into
  a collapsed history, and the Check tasks button keeps its own progress
  indicator. Page height is now bounded by one expanded account instead of
  growing with every account.
- **Runtime overview card** below service settings: since-start chat
  request/failure counts, input/output token totals, in-flight requests, uptime
  and the busiest models by token count, refreshed by the existing five-second
  stats poll. The duplicate summary tiles in diagnostics were removed; its route
  table and deployment information remain.
- **Per-account credit use in the runtime overview.** `/admin/stats` now exposes
  upstream-reported `creditsUsed` on its model and account rows, and the
  overview adds a **By account** ranking of accounts by credits and request
  count. A missing credit report stays `null` rather than becoming a zero-cost
  estimate; streaming credits are read from the raw upstream chunk because the
  Messages and Responses conversions do not carry every upstream usage field
  through.
- **Model limits in the advertised-models dialog.** Each row now shows the
  catalogue's context/output token limits and vision, tool-call and reasoning
  capabilities below the name, alongside the existing rate data. The dialog
  labels the catalogue source and fetch time; missing fields are omitted rather
  than guessed.
- **Remember this browser.** The sign-in form has an opt-in checkbox that keeps
  the session token in `localStorage` instead of `sessionStorage`. It keeps the
  fixed 12-hour lifetime and is still invalidated by sign-out, password change
  or a gateway restart; sign-out clears both stores. The default remains
  tab-scoped.

### Changed

- **Completed tasks are now claimed automatically.** Real-world manual,
  desktop-only and unknown tasks are still never accepted or progressed by
  fabricated events, but once upstream reports them completed a later scan
  claims the reward, and the console shows that completed manual task as
  claimable/claimed.
- **`claim: false` now suppresses reward claims across the whole welfare plan.**
  Check-in, travel claim, blind-box opening, gift/tier/lottery actions and
  growth claims are skipped, while progress reporting such as activity events,
  travel departure and make-up-card use still runs. The panel hint and both
  language docs describe this precisely.
- **Console polish.** The native theme `<select>` is a styled system/light/dark
  menu, the API chip reads “API open” versus “API protected” with a matching
  tooltip, and the decorative Service settings header icon was removed.
- **Console refresh actions report their real outcome.** A one-account token
  refresh with `ok:false` now shows its error, a pool token sweep reports how
  many accounts failed, and a pool credit refresh that is already running shows
  the informational `busy` notice instead of silently refreshing stale data.
- **Account files are collision-safe.** Ordinary ASCII uids keep `<uid>.json`;
  reserved stems (`auth`, `config`), uids requiring sanitisation and over-long
  uids use a deterministic `acct-<hash>.json`. Re-login preserves the file a
  credential was loaded from, and removal deletes the file before dropping the
  account from memory.
- **Quota windows now reach the dispatcher from streaming traffic too.**
  Streaming Messages/Responses chunks record their quota block under the
  requested model, and the dispatcher and admin route share one quota registry
  (the shared registry was previously not wired into the API state).
- **Log pagination cannot skip lines.** `/admin/logs` returns the sequence of
  the last line in the page under the same lock; a truncated page resumes after
  what it actually returned instead of the current tail.

### Fixed

- **Credential refresh races no longer overwrite rotated tokens.** Credit
  refresh, welfare snapshots and token refreshes only write back values an
  await may not have invalidated: a stale pre-await copy can no longer replace a
  newer login/refresh, and a refresh writes only while the observed access token
  is still the stored one. The scheduler no longer retries permanently dead
  credentials every 15 minutes.
- **Admin and account state transitions are ordered.** Login verification runs
  outside the password-change lock, then rechecks the record and issues the
  session under it, so an old-password login cannot mint a session after
  revocation while concurrent logins no longer serialize their PBKDF2 work; a
  delayed success cannot clear a newer cooldown or restriction window; and the
  account store no longer drops an account from memory when its file cannot be
  removed.
- **Credits snapshots are honest.** A summary without its `Packages` array is
  an error rather than a zero balance, and a summary-only snapshot created
  because package lists were unavailable is marked partial, ranked as unknown
  rather than permanent, retried, and never allowed to replace an existing
  detailed snapshot.
- **Protocol and request handling:** streaming Responses now emit
  `response.incomplete` for length stops, a client `stream_options` block can
  no longer turn off mandatory usage reporting, `count_tokens` no longer counts
  tool calls twice, and sanitisation preserves user/tool whitespace when a
  marker substring merely appears in the text.
- **Resource and security hardening:** throttle and quota maps drop expired
  rows and respect a bound, client session keys are length-bounded, account
  prefixes are taken by character (a non-ASCII uid no longer panics), CORS
  preflights advertise every credential/session header the gateway accepts, and
  429 `Retry-After` reports the shortest window observed across attempts after
  clamping it to the installed window.
- **Console:** the per-account task-check spinner now starts when checking and
  is no longer left running by an enable/disable toggle.

## [0.1.0] - 2026-12-17

### Added

- **Three deployment paths: Podman Quadlet, Compose and standalone binary.**
  `deploy/wb2api.container` and `deploy/compose.yaml` pull the published image
  directly from GHCR (`ghcr.io/niyueee/wb2api:latest`; no local build), and
  `deploy/wb2api.service` runs the release binary as a user systemd service.
  New `docs/deploy.md` / `docs/deploy.zh.md` cover registry visibility/login,
  the UID 1000 accounts-directory permissions, ports and first-start password,
  health checks, upgrades and backups, with copy-paste commands and release
  archive/checksum names. Usage, release, structure, template-derivation and
  README pages link to it. Documentation and metadata URLs now use the
  canonical `NIyueeE/wb2api` repository.
- **Embedded bilingual control panel at `/`.** A single-screen console built
  with Bun, Vite, React, TypeScript and Tailwind is compiled into the binary
  and served by the gateway on the same origin. It signs in with the admin
  password, forces a bootstrap password change, adds accounts by device-code
  login or credential import (including pending-login recovery), manages
  accounts and credit packages live, creates one-time-revealed API keys,
  edits pool mode / welfare automation / advertised models, runs welfare by
  hand, and provides a bottom **Activity & diagnostics** drawer with a
  pauseable live log tail, runtime stats, model cooldowns, quota windows and
  read-only deployment info. Chinese/English and system/light/dark themes are
  built in, with a three-state theme control and system-follow; preferences
  stay in browser storage. Logs are polled with `since=seq`; the SSE endpoint
  remains for shells. The original yellow cat mark and favicon are adapted
  from the official cat silhouette in the project's palette. The build runs
  `bun run build` from `build.rs` and embeds `web/dist`; `web/dist` and
  `node_modules` are never committed, and the compiled binary needs no
  JavaScript runtime or static directory.
- **Read-only welfare progress on `GET /admin/accounts`.** Each row now carries
  `welfare: {day, done, attempts}` from the persisted Beijing-day progress
  block, so the panel can show today's completed routines and retry backoffs
  without exposing credentials.
- **Frontend/Bun build wiring.** Bun is pinned in `.bun-version`; `just setup`,
  the shared CI/release/test-build setup action and `just verify`/pre-commit
  install it, run `bun install --frozen-lockfile` and gate on `just web-check`.

### Changed

- **Release workflow handles public and private repositories.** GitHub does not
  offer artifact attestations for user-owned private repositories, so the
  release workflow skips only that step there; archives, checksums, SBOM and
  the GHCR image still publish. This repository is public: its source, GitHub
  Release assets, SBOM, attestations and GHCR image are public, and the GHCR
  image can be pulled without credentials.
- **Growth tasks now follow the live campaign list and its validity window.**
  `GET /v2/activity/growth/tasks` is authoritative for which tasks exist;
  upstream titles, targets and rewards override the static fallbacks, and
  `valid_start`, `valid_end` and `locked` are parsed. Locked or expired tasks
  are skipped as done, not-yet-started tasks retry, and unknown codes are
  logged with their title and skipped. The catalogue is refreshed for the
  current campaigns (`RichMeow_Chat` is now “桌面端对话1次” at 50 credits;
  `Buddy_APP_Click` title/deep-link text and `wb_finder_follow`'s 24-hour
  WeChat-mini-program requirement updated); older codes remain only as
  compatibility event builders for campaigns that return. Usage now states the
  current live task snapshot and the desktop-only, real-world-action and
  unknown/retired categories that cannot be automated.
- **Growth task reports now use a free model and live resource metadata.**
  Welfare still completes growth progress with event reports and never calls a
  chat/model endpoint; canvas and expert reports keep `cost: 0`. Generic chat,
  expert, automation and desktop-chain reports now name an explicitly free
  model from the live catalogue resolved once per cycle (bundled free fallback)
  instead of hard-coded `deepseek-v4-flash`/`fast-model` fields;
  `Model_chat_GLM5.2` and `black_cat` still name their required model in the
  event, but no model is invoked. Expert ids are read from the task's deep
  link or description (`deeplink` supported) before the legacy fallback table,
  so new `expert_use_*` tasks can run without a catalogue row; library,
  playbook, skill, theme and template values likewise prefer live metadata
  over the fallback constants. Usage and architecture document the rules, and
  unit tests cover free-model selection, model propagation, dynamic expert
  classification, metadata precedence and zero-cost reports.
- **Growth tasks now have a persistent activity-task ledger and a 15-minute
  scanner.** The five daily routines keep their Beijing-day `done` state, but
  growth tasks are no longer gated by it: a separate scanner runs at startup and
  every 15 minutes inside 00:05–23:30, backs off on failure, keeps the 15-minute
  discovery cadence while a night task is deferred, and keeps one-time campaigns
  discoverable. Each account's
  internal `welfare.taskLedger` records every task seen (title, instruction,
  reward, progress, status, disposition, deep link, validity, presence, first/last
  seen, claimed time) plus the scan state; claimed one-time tasks stay as history
  and are never reset by a new Beijing day. `GET /admin/accounts` exposes the
  ledger as top-level `tasks`; the panel gains an Activity tasks card with
  pending/manual/claimed/expired/retired states and a Check tasks button (which
  sends `routine=growth`), while the daily welfare dialog and count use only the
  five daily routines. The manual API still accepts all six routine names.
- **Activity task history and discovery were hardened.** A claimed task is now
  terminal in both the ledger and the panel: a stale scan reporting the
  pre-claim status cannot regress its status, progress or claim timestamp, and
  expiry/retirement win over manual or locked presentation so retired work
  leaves the active counts. The task-list parser requires `code: 0` plus a
  `data.tasks` array; an application error or malformed answer backs off
  instead of looking empty, while a valid empty list is a successful scan that
  retires missing campaigns. A night-only deferral keeps scanning every 15
  minutes for new daytime campaigns and wakes at 23:00 when that is sooner;
  persisted next-scan times are clamped to the 00:05–23:30 attempt window.
  Growth results no longer enter the daily `done`/`attempts` block. Manual
  welfare reads its targets under the welfare lock (so a queued run cannot
  overwrite a scanner claim) and every-account runs skip accounts without
  personal welfare, mirrored by a new `personalWelfare` flag on
  `GET /admin/accounts`. The Activity tasks card filters to personal,
  task-enabled accounts, keeps its check spinner separate from other account
  work, and docs examples now show the five daily routines and the `tasks`
  ledger.
- **Account priority is now a drag-and-drop block order in the control panel.**
  The per-account numeric priority input is gone. The accounts list is sorted
  highest-priority-first and every row has a drag handle; dropping a block above
  or below another (or focusing the handle and pressing ↑/↓) rewrites descending
  integer priorities (+100 at the top to −100 at the bottom, distinct for up to
  201 accounts) through the existing per-account `PATCH`. Reordering is
  optimistic, locked until the writes and the fresh accounts read finish, rolls
  back on failure, and announces the moved position through a live region. The
  backend priority contract is unchanged.
- **Frontend lint and formatting now match the backend's strictness.** Biome
  2.6 is the console's linter and formatter (`web/biome.json`, dev dependency):
  `recommended` plus React, test and type-aware domains, strict
  correctness/suspicious/style/complexity rules (no unused code, `any`,
  non-null assertions, `var`, shadowing, `console`, loose equality or insecure
  context; hook dependency and top-level checks; unique element IDs; a11y;
  exhaustive array sorts), the type-aware nursery rules `noFloatingPromises`
  and `noMisusedPromises`, and warnings treated as errors via
  `biome ci --error-on-warnings .`. `just web-check` now runs `tsc --noEmit`,
  Biome and `bun test`; `just fmt` also formats the console. A11y and semantic
  issues found in the panel were fixed: fieldsets for grouped controls, native
  checkbox rows in the model picker, generated element IDs, backdrop handling
  with no static interactive element, no autofocus, and CSS specificity/order
  cleanups (`!important` only in reduced-motion rules, with narrow reasoned
  suppressions). `performance/noJsxPropsBind`,
  `style/useComponentExportOnlyModules` and `security/noSecrets` are off by
  documented decision.

- **Welfare automation is now a Beijing-time due scheduler, not a fixed hour
  table.** The scheduler wakes once a minute (and immediately on startup) and
  runs whatever is still due for the current Beijing day: attempts from 00:05
  to 23:30, failures retried after 5m/15m/30m/1h and then every 2h until the
  cutoff, and a new day resets progress without replaying a missed one. Progress
  (`day`, completed routines, per-routine retry attempts) is persisted in an
  internal `welfare` block on each account file and survives restarts, token
  refresh and re-login. `black_cat` keeps the upstream 23:00–08:00 night window;
  growth runs ordinary tasks by day and is reported as `deferred` when only
  that night task remains, while unfinished tasks are `failed` and retried.
  `POST /admin/welfare` now reports `completed`, `deferred` and `failed` names;
  a claiming run writes the same progress, `claim: false` does not. Tokens are
  refreshed when they enter the five-minute expiry margin (15-minute retry)
  instead of at a 02:00 keepalive hour. All date/time decisions, credit stamps,
  log display and throttle reset times use a fixed Beijing (UTC+8) clock, so a
  scratch container without tzdata no longer drifts by eight hours. The old
  configurable hour-window machinery is gone; the policy is internal and adds
  no environment/config/panel field.
- **The admin API is ready for a panel-first installation.** A fresh start
  needs no config file: the panel can sign in, change the bootstrap password,
  add/import accounts, create/list/revoke managed API keys, and read or update
  `models`, `poolMode` and `welfareEnabled` through `GET/PATCH /admin/settings`
  (persisted in `accounts/panel/settings.json`, mode `0600`, atomic; saved
  values win over env/config seeds, while deployment settings stay env/config).
  New routes are `/admin/settings`, `/admin/api-keys` (GET/POST),
  `/admin/api-keys/{id}` (DELETE) and `/admin/login` (pending device logins);
  `GET /admin/session` reports `mustChange`; `/admin/config` reports the version
  and `apiKeys: {open, static, managed}`. Managed keys are additive with static
  keys, appear masked after creation, and revoking the last one closes the API
  instead of silently reopening it. Existing pool/model routes persist through
  the same state, welfare can be toggled live, admin errors now use proper
  `400/404/429/500/502` statuses, and the pending-login list plus version in
  `/health` are available. (The frontend that consumes this contract is the
  embedded control panel listed above.)
- **The exposed configuration is now only operator policy.** The operator-facing
  environment variables are `WB_HOST`, `WB_PORT`, `WB_ACCOUNTS_DIR`,
  `WB_API_KEYS`, `WB_ADMIN_KEYS`, `WB_CORS_ORIGINS`, `WB_MODELS`,
  `WB_MAX_CONCURRENT_CHAT`, `WB_POOL_MODE` and `WB_WELFARE_ENABLED`; the
  optional `config.json` uses the matching lower-case keys (`models` as the
  canonical spelling, `advertised_models` kept as an alias), and
  `GET /admin/config` reports only those settings plus counts. Internal pacing,
  slot waiting, the 16 MiB body cap, catalogue TTL, admin session lifetime,
  credit-refresh interval and welfare scheduling policy are internal constants:
  they have no environment variable or config key and no longer appear as
  reported knobs. The two upstream-host overrides remain env-only test seams.
- **The account pool now has `manual` and `auto` modes, with `auto` as the
  default.** Manual orders new conversations by operator priority; auto drains
  the soonest-expiring spendable credits first, using priority only as a
  tie-breaker. Both keep conversation stickiness: a warm account wins while it is
  eligible and has a free slot, even over a higher-priority or sooner-expiring
  alternative. Switching modes (or clearing bindings) starts the new order
  immediately; known-empty accounts are not used in auto while a funded
  candidate exists. `GET/PATCH /admin/pool` inspects the effective order and
  switches mode (saved to panel state and applied at runtime), clears bindings
  or lifts the 30-minute restriction-wave hold; it also reports that hold
  alongside the effective order.
- **Auto mode keeps credit data fresh and handles `402` as account-scoped.**
  A fixed 12-hour per-account check picks up a newly added account on the next
  tick and retries failures sooner (at most 15 minutes); a `402` response parks
  the account for 60 seconds, rotates the request and refreshes its snapshot in
  the background. Selection recomputes package deadlines live
  from `expireTime`; if every attempt ends in `402`, the client receives a `402`
  with OpenAI type/code `insufficient_quota`.
- **Outbound chat bodies now follow the upstream's stricter protocol.**
  `developer` becomes `system`; tool schemas are wrapped, validated, deduplicated
  and repaired; tool-call batches and their results are paired and repacked;
  empty text parts are filled instead of producing `11151`; DeepSeek reasoning
  history is backfilled and mirrored for the other model families; unsupported
  reasoning efforts map to the model's default; and known client fingerprints
  (billing headers, intro sentences, the `11128` marker) are cleaned from
  instruction text, tool descriptions and tool arguments without touching user
  or tool data.
- **Conversations remember the accounts that served them.** The pool prefers the
  account that recently served the same conversation (two-hour binding, last
  three accounts, 5,000 conversations), while still respecting priority bands;
  failures demote an account instead of discarding the whole history. Session
  keys come from headers, payload/metadata fields, `prompt_cache_key`, or a
  stable derivation from the first system and first user messages.
- **The API surface enforces size and concurrency in every route family.**
  `x-api-key`, `api-key`, `x-auth-token` and case-insensitive/quoted bearer
  credentials are accepted (admin routes keep `Authorization`); authentication
  runs before JSON parsing; malformed JSON answers `400` and an oversized body
  `413` in the route family's own error shape; `WB_MAX_CONCURRENT_CHAT` is now a
  real global semaphore; the JSON body cap is a fixed 16 MiB.
- **Long-lived account state is preserved and restrictions are remembered.** A
  `403 / 11140` restriction parks the credential for two hours in its file,
  answers without rotating the request, and pauses the pool for 30 minutes once
  two distinct accounts are hit in 15 minutes; other `403` responses are request
  errors. Re-login/re-import keeps operator switches, priority, restriction
  state, credits and welfare timestamps; refresh writes only the credential
  fields it changed and is serialised per account.
- **Credits, catalogues and welfare are more defensive.** Numeric strings parse
  in credit answers; a cycle that earns credits refreshes that account's
  snapshot; a credit sweep clears its busy flag through a drop guard and tries
  expired tokens; the API balance summary counts only enabled accounts; the
  catalogue uses a fixed five-minute TTL, refreshes single-flight, keeps
  the last remote list on a failed refresh, falls back to bundled metadata for
  missing fields, and refuses to downgrade a known-paid model on a live `x0.00`.
- **The welfare scheduler runs the routines each window owns.** Check-in hours
  run check-in, activity and growth; travel hours run travel, box and butler;
  the cat window runs growth; keepalive refreshes any account that needs it.
  Successful routines are remembered per account per day while failures remain
  eligible for the next window; manual and scheduled cycles share a lock and
  stagger accounts, and enterprise/static-key accounts skip personal welfare.
- **The growth-task catalogue now covers the PC activity tasks.** The
  `WorkBuddy_Valorant`, `workstation_expert`, `expert_use_*` and
  `Sequential_Tasks_7` codes are known, and activities that require a specific
  expert send that expert's fixed id instead of a rotating placeholder. The
  unused mini-program flag is removed; a live task code that is still unknown is
  logged and skipped rather than guessed.
- **Static `ck_` / `pt_` API keys are refused explicitly.** Imports answer a
  `400` naming the limitation and such a credential is never dispatchable;
  device-code and exported OAuth credentials are the only supported identities.
- **The project agreements now live in the repository.** The READMEs record the
  China-only scope, free-model validation rule, credential handling, storage
  model and MIT/tag rules. Usage adds a real-account checklist, architecture
  records read-once configuration and the process-local model list, and
  `HANDOFF.md` carries the working agreements and live verification record.
- **The project license is now MIT.** `Cargo.toml`, `LICENSE`, the READMEs, the
  release archive list and the structure docs now name MIT as the only project
  license. The separate `LICENSE-MIT` and `LICENSE-APACHE` files were removed.
- **The gateway is China-only.** International region branches, endpoints,
  catalogue fallback and their tests were removed, and an account `realm` from
  an imported credential is normalised to `cn`. The six feature groups target
  workbuddy.cn; no other region or provider is part of the product.
- **The scheduler gives each account the routines its matching window owns.**
  The loop wakes every minute, so an hour window used to repeat every routine
  sixty times; a success is now remembered for the local day and skipped by
  later windows, while a failure stays eligible for the next window. The
  check-in routine also skips an account whose credential already records
  today's check-in, and a restart in the same window can repeat a success once.
- **Chat attempts carry the complete browser/CLI header set.** The identity
  builder and the account's chat headers are merged without duplicates, so
  `Content-Type`, `Accept`, origin and the browser markers are present on every
  outbound conversation. The per-turn request id is minted once and reused
  across retries. The 120-second timeout now bounds only waiting for response
  headers; the client's 600-second body timeout still bounds a long stream.
- **The upstream's cumulative reasoning snapshots are converted to deltas.**
  WorkBuddy sends the whole reasoning prefix it has produced so far; each
  choice's unseen suffix is now released, so clients no longer receive the trace
  twice. The older `reasoning` field spelling is accepted too.
- **The upstream's string-only `tool_choice` field is respected.** Named
  function/tool choice objects are flattened to the name string instead of
  sending a nested object the Go decoder rejects. An unnamed function falls back
  to `required`.

### Fixed

- **A proxy's HTML 401 no longer marks an account's token dead.** A refresh
  failure is treated as an expired credential only when the upstream answers a
  JSON 401 envelope; a gateway page containing "401" leaves the credential alive
  for the next refresh. Anthropic pass-through errors now use the type matching
  their status (`invalid_request_error`, `permission_error`, `not_found_error`,
  `rate_limit_error` and so on) instead of a blanket `api_error`, and admin
  responses carry `Cache-Control: no-store`.
- **A forced custom-tool choice now forces its downgraded function.** A
  Responses `tool_choice` of type `custom` is rewritten to the flat function
  name instead of being dropped by the upstream body normaliser.
- **Responses output and streaming now carry the real items.** Non-streaming
  output includes reasoning, tool calls, custom calls (`custom_tool_call`) and
  namespaces restored on the way out; `response.completed` carries the full
  output list; a compaction turn returns one opaque `compaction` item that can
  be replayed; custom-tool and namespace deltas are named for what they are; a
  reasoning-only turn fails instead of looking empty, and truncated tool
  arguments are dropped rather than closed as complete.
- **An empty or broken stream is an error everywhere.** Chat folds, Claude
  Messages and Responses now report an empty upstream stream, and Responses
  reasoning-only output as `empty_reasoning_only`; streaming replies send SSE
  keepalives and wait for an idle read rather than a fixed total body timeout.
- **Credit parsing and refreshing no longer lose or invent numbers.** Numeric
  strings no longer parse as zero; an enterprise credit lookup is marked paid;
  a stored empty snapshot is not silently refetched on `GET`; and a failed
  balance sweep cannot leave `busy: true` behind.
- **Changing the admin password distinguishes a wrong current password from an
  unchanged one.** A wrong current password is `401` with its own message, and
  the 600,000-round derivation runs on a blocking worker under an async change
  lock instead of holding the password mutex on the runtime.
- **The advertised-model list really enforces its 200-entry bound.** The
  validation no longer tests a list that was already truncated before the check.
- **Account files keep one path and one truthful snapshot.** A credential loaded
  from a differently named file is updated in place, duplicate/empty uid files
  are skipped, a failed write rolls memory back, and a credit/refresh cycle keeps
  the operator's switches and timestamps.
- **Activity and growth report events now match the upstream JSON schema.**
  Counts and flags are JSON numbers and booleans rather than strings, list
  fields are arrays, and the automation schedule is an object. Desktop-chain
  events carry the full field set and omit `reportDelay`. A live activity
  report failed with HTTP 400 code 10001 before this change and succeeded after
  it. The live growth task list's newer `wb_finder_follow` and
  `Buddy_APP_Click` codes are catalogued; an unknown task now logs a skip
  instead of disappearing.
- **The accounts directory selected by `--accounts-dir` now loads its
  `config.json`.** Configuration was previously read from the environment or
  default directory before the command-line directory replaced it.
- **A request-level 4xx no longer parks healthy accounts.** A 400, 404, 413 or
  422 is returned to the caller instead of being retried across four accounts
  and cooling each one for a minute. Authentication, permission, timeout and
  rate-limit statuses keep the failover path.
- **HTTP 200 business failures are reported as errors.** A stream event with a
  non-zero top-level `code` is no longer treated as an empty successful reply.
  The credit summary and package calls also reject failed envelopes, and a
  credit refresh now stores any token it rotated. A failed enterprise lookup
  cannot overwrite a real balance with an empty personal fallback.
- **The check-in routine checks the activity status before posting.** It only
  posts when `code` is zero, `active` is true and `today_checked_in` is strictly
  false. Unknown or closed activity and an already-checked day skip the POST.
- **Account and password files are written atomically.** The new file is created
  as mode `0600` on Unix and renamed into place; a login that returns no account
  id is refused instead of writing an empty account.
- **Stream failures are reported instead of completed.** An in-stream error
  event, a broken transport read, or an upstream that ends without `[DONE]` and
  a finish reason now produces the protocol's error frame; a non-streaming
  request answers `502`. Previously the client saw a successful empty finish.
- **A removed header-only system turn no longer leaves the request without a
  system message.** The default system prompt is restored after cleaning instead
  of being prepended before a message that cleaning then drops.
- **Token expiry handles both units.** An `expiresAt` in milliseconds is
  normalised to Unix seconds when a credential is read, written or refreshed, so
  an expiry from the login answer cannot read as the far future. A failed refresh
  that conclusively expired the credential persists that state.
- **A full quota window now skips the account before leasing it.** The channel
  already answered `429` when every candidate was full; with a mixed pool it
  could still lease an account whose own window was full and spend a request
  finding out.
- **The dependency policy runs clean again.** `serde_json` and `serde` were
  updated to releases with fixes for the new RustSec advisories, `url` and
  `form_urlencoded` to the patched release, and the yanked `pin-project-lite`
  to its current release. `chrono`'s unmaintained notice (RUSTSEC-2026-0543) is
  waived in `deny.toml` with a removal condition: it has no fixed release, and
  replacing a date-formatting dependency is a separate change.

### Added

- Project skeleton derived from
  [`rust-agents-template`](https://github.com/NIyueeE/rust-agents-template):
  strict `[lints]`, layered git hooks, bilingual docs and CI/CD.
- The domain layer: `realm` (the China upstream endpoints, with
  operator-pinnable conversation and billing bases), `identity` (the desktop /
  `VSCode` / `CLI` outbound header families, including the conversation-id
  derivation and trace headers), `account` (the credential model, JWT claim
  reading without verification, and the chat / billing header sets), `store`
  (one JSON file per account), `pool` (weighted round-robin selection with
  per-account cooldowns and in-flight slots), `http` (the shared client and
  JSON helpers), `config` (environment-first settings with an optional
  `config.json`) and `error` (the mappings onto OpenAI and Anthropic error
  bodies).
- `auth`: the device-code login flow and access-token refresh, headless by
  design — the URL is handed to the caller and the state is polled, with no
  local redirect server.
- `upstream`: the chat channel behind a `ChatChannel` trait, so a test or
  replacement channel does not require changes to every route. The `WorkBuddy`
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
- Sessions live for 12 hours (fixed, not a setting).
- `welfare::run_account`: the one place that runs a cycle and persists what it
  learned, shared by the scheduler and the admin route.
- `docs/architecture.md`: the module layout, the request flow, the extension
  points, the full configuration table and the failure policy.
- `POST /v1/responses` (plus `/responses` and the two `compact` spellings): the
  `OpenAI` Responses API, translated down to Chat Completions because the
  upstream speaks nothing else. The request translation covers every input item
  type (`message`, `function_call`, `function_call_output`, `reasoning`,
  `custom_tool_call`, `additional_tools`), `instructions`, `text.format`,
  `reasoning.effort`, the sampling parameters and `tool_choice`. Namespace tools
  are expanded into flat functions on the way out — the upstream only understands
  those — and renamed back on the way in, with the response echoing the tool list
  the client actually sent rather than a hardcoded empty one. The streaming form
  emits the item lifecycle with a monotonic `sequence_number`: one reasoning item,
  one message item and one per tool call, each announced before its first delta
  and closed after its last. A turn carrying `previous_response_id` is refused
  with the reason, because the gateway stores no response state and answering it
  would silently drop the context the client believes is being replayed; the
  `compact` route is the one exception, since a compaction turn asks for a
  handoff summary rather than a continuation.
- `GET /admin/credits`, `POST /admin/credits` and `GET /admin/credits/{uid}`:
  the credit balance and what it is made of. The summary reads the snapshot
  already on the credential and sends nothing upstream — a balance widget may
  poll it often, and each refresh would spend a billing request per account —
  so an account that has never been refreshed stays unknown rather than being
  reported as a zero balance. The detail route lists every package with its
  face value, remainder, spend, grant reason and expiry, and names the one that
  lapses soonest. Expiry is the deduction deadline rather than the billing
  cycle's end: the upstream reports both, and for a free package they can be
  eight years apart, so reading the cycle end would report every free account as
  expiring at the end of the month. A horizon beyond 730 days reads as "no
  expiry worth planning around" instead of a countdown nobody will see finish.
  Enterprise accounts are asked on the enterprise usage endpoint instead of the
  personal one, because the personal endpoint answers `0/0` for them and that
  reads as an empty balance rather than the wrong endpoint.
- `WB_CN_BILLING_UPSTREAM` pins the China billing host, mirroring the
  conversation override, so a credit snapshot and a chat request describe the
  same upstream.
- `PATCH /admin/accounts/{uid}` accepts `priority`, clamped to ±100 and stored on
  the credential. Selection is now priority-band round-robin: the highest band
  with a free slot serves, and a lower band is reached only when every account
  above it is at its in-flight limit. A plain sort would still hand a third of
  the traffic to the lowest account while the preferred ones sat idle, which is
  the whole point of the field.
- `docs/usage.md`: the operator's path through the gateway — the initial
  password and the sessions it mints, the admin routes, the two key sets that
  guard the two halves of the surface, how `/v1/models` picks between the
  upstream's per-agent model lists and when the bundled snapshot answers, a
  worked example per route family, the queue's round-robin / failover / cooldown
  rules, the welfare windows, and a troubleshooting table keyed on the errors the
  gateway actually emits.
- `GET /admin/models` and the credit multiplier on every `/v1/models` entry.
  The catalogue publishes a rate per model as a string — `x0.34 credits`,
  `x0.11` — and it now rides along on the public entries as `credits` (the
  upstream's own words), `creditMultiplier` (that string as a number) and
  `isFree` (true only for an explicit `x0.00`). A model the catalogue says
  nothing about has no `isFree` key at all: an unknown rate is not a zero rate,
  and calling it free would understate what a request on it costs. The bundled
  cold-start snapshot carries no rates, so a gateway answering from it reports
  every model as unpriced rather than filling the gap with invented numbers.
  `GET /admin/models` answers the operator's version of the same question —
  "did it just change" — by ignoring the cache's age and reporting where the
  answer came from (`remote` or `bundled`), when it was fetched, and how many
  models are priced. This is the catalogue's figure, not a measurement: it says
  what the upstream charges per model, not what a given request cost.
- **The model catalogue is shared, so its cache is real.** It used to be built
  per request, which meant every `/v1/models` spent an upstream call: a
  catalogue constructed for one answer starts with an empty cache, so its TTL
  could only ever apply inside that request's lifetime. That is both a waste and
  a fingerprint — a client polling the model list looks like a scanner. The
  catalogue now lives in `AppState`; a fixed five-minute TTL governs it for
  real, and the forced refresh `/admin/models` performs leaves the fresh answer
  in the cache the public route reads.
- `GET /admin/stats`: the since-start counters, so a panel can answer "is it
  working?" without reading a log. Requests and failures per route family
  (`chat`, `messages`, `responses`, `models`, `admin`, `health`, `other`), tokens
  per model, and requests per account — the number to compare against the pool's
  capacity, since an account serves at most two requests at a time. Counting
  lives in one middleware rather than in each handler: a handler knows its own
  work but not the shape of the whole surface, and a panel that has to be told
  about a new route by a new `record` call is a panel that goes stale. Tokens
  are the exception, because the upstream reports them on a trailing frame that
  only the pump ever sees; `note_frame` is the one line each pump calls, and it
  looks for a usage object rather than knowing where each family puts one
  (`prompt_tokens` / `completion_tokens`, `input_tokens` / `output_tokens`, or
  nested under `response`). Nothing is persisted and nothing is sent upstream: a
  restart zeroes the counters, which is the honest shape of a since-start
  counter, and the longer memory stays in the log. Both tables are bounded at
  256 keys, because a client chooses the model id it sends and an unbounded
  per-model map would be a memory leak with a friendly name.
- `POST /admin/welfare` accepts `routine`, a comma-separated list of the parts of
  a cycle to run: `checkin`, `activity`, `growth`, `travel`, `box`, `butler`.
  The cycle is one fixed sequence, and a caller sometimes wants one step of it —
  to re-run the check-in alone after a partial failure instead of paying the
  inter-call gap for work that is already done. An unknown name is refused with
  the list of valid ones rather than falling back to the whole cycle: a caller
  that typed `chekin` wants the check-in, and silently running all six routines
  would spend its welfare on the wrong thing. The runner is now a dispatch over
  [`welfare::Routine`], so the sequence is data the caller names rather than a
  body of code only the scheduler can walk.
- `observe`: the gateway's own log as an HTTP resource. A `tracing` layer copies
  every event that passes the `RUST_LOG` filter into a bounded ring, so
  `GET /admin/logs?since=N` answers with the lines a reader has not seen —
  numbered, so the next call resumes where the last one stopped — and
  `GET /admin/logs/stream` holds the connection open and pushes each line as it
  is written. There is no second code path that "also records" something: one
  subscriber feeds the terminal and the ring, so what an operator reads is
  exactly what the process printed. The ring keeps 500 lines and the live
  channel 16 readers, both bounded so a slow client cannot grow the process — a
  tail that falls behind loses the lines it missed rather than slowing the
  request path. The gateway never logs a credential, which is what makes the
  tail safe to hand to a browser once the caller is authenticated.
- `api::cors` and `WB_CORS_ORIGINS`: the browser origin policy, because a
  control panel is a separate origin from the gateway almost by definition. An
  entry is compared on the whole `scheme://host[:port]`, lowercased, with a
  trailing slash ignored; `*` covers any origin. The layer answers the preflight
  itself — the routes declare no `OPTIONS` handler, so a preflight that reached
  them would be a `405` and the browser would never send the real request — and
  stamps `Access-Control-Allow-Origin` plus `Vary: Origin` on the answers it
  allows. With nothing configured it only forwards, so a same-origin deployment
  behaves exactly as before and a fresh install is not quietly turned into a
  cross-origin API. The session token travels in the `Authorization` header
  rather than a cookie, so allowing an origin lets a page send a token it
  already holds — the same power a `curl` from that machine has — and there is
  deliberately no `Allow-Credentials`.

- **A rate limit is now about a model, not an account, and it is answered
  proactively.** The upstream refuses one model on one account while every other
  model on that same account keeps working, so parking the whole account — which
  is what a generic failure cooldown does — took a healthy credential out of the
  rotation for models that were never limited, and did so only after a request
  had already been spent to discover the limit. A `429` now records a
  per-account, per-model cooldown in `throttle`, scoped to exactly what it was
  about: the account keeps serving every other model, and this one is not retried
  until the window lapses. The window is the upstream's own `Retry-After` when it
  sends one and 60 seconds when it does not, clamped to an hour so a header that
  is really a date cannot park a model for a day. A success through the same
  account and model lifts it immediately, because that is the upstream saying the
  limit is gone.
- The dispatcher consults the registry *before* it leases an account, which is
  the part that makes the difference. `AccountPool::lease_where` takes a
  predicate, so an account already cooling this model is skipped rather than
  tried, and the request goes to an account that can serve it. When every account
  of the region is cooling the same model, nothing can serve it and the answer is
  a `429` with a `Retry-After` straight away — four requests that each come back
  refused would only tell the client what it could have been told for free.
- `GET /admin/throttles` and `DELETE /admin/throttles`: the live model cooldowns,
  and the way to lift them without a restart. The registry is shared between the
  channel that writes it and the route that reads it, so a panel shows what
  dispatch is acting on rather than a copy of it. Nothing is persisted: a window
  is minutes long, so a restart losing it costs one wasted request at worst.
- `GET`, `POST` and `DELETE /admin/models-config`: the list of models `/v1/models`
  advertises. An entry is an exact model id or a prefix ending in `*`, so `glm-5*`
  covers the family without naming every member; `WB_MODELS` sets it from the
  environment and `config.json`'s `models` (alias `advertised_models`) keeps it
  across a restart.
  It is a *display* filter, and it is documented as one everywhere it appears: a
  model that is not advertised still answers a request that names it, so hiding
  one from a picker cannot break a client that already knows its id. A list that
  matches nothing advertises nothing, so a typo shows an empty picker rather than
  silently showing everything — the failure mode has to be the visible one.

### Added

- **The quota window the upstream reports for free, and the reset instant a
  rate-limit body names.** Every answer carries a `quota` block naming the share
  of the window's allowance already spent and the instant it comes back — the one
  rate-limit signal that costs nothing, because it rides along on a response that
  was happening anyway. Neither the reference nor this gateway read it.
  `GET /admin/quotas` serves it per account and model, and dispatch reads it
  before it leases an account: a window the upstream has declared **full** is
  treated as the refusal it is, so the model is not tried until it resets and the
  client gets a `429` with a `Retry-After` naming that instant. A window that is
  merely high is not acted on — the upstream has not said the model is
  unavailable, and refusing a request it would have served would be this gateway
  inventing a limit. A `429` body naming its reset time is now read too, in both
  the English and the Chinese phrasing, applying the body's own UTC offset rather
  than the host's: matching only the English one left every Chinese answer
  cooling for a fixed minute, which is what made a model limit read as an
  account-level one.
- The window is recorded under the model the request carried, not the one the
  `quota` block names. The upstream names the *family* — `hy4` for `hy4free` —
  and dispatch keys on what the client asked for; recording it under the family
  would leave a second spelling of the same model with no window at all.

### Changed

- **The bundled catalogue snapshot is a live one.** It had drifted: it listed five
  models the upstream no longer returns and missed ten it does, so a cold start
  advertised ids a client would only get errors for. It now carries the 17 models a
  real `/v3/config` fetch returned on 2026-11-10, with their credit rates and token
  limits, so a cold start can price its models as well as name them. A live fetch
  still always wins, so this changes nothing but the fallback — and the date it was
  taken is the date it should be refreshed from, because the upstream adds and
  retires models without notice.

### Changed

- **The binary has one subcommand, `serve`.** The `login`, `accounts`,
  `refresh` and `welfare` commands are gone: each of them had to be run against
  a process that was already holding the accounts in memory, which is exactly
  the state a one-shot command cannot see. `serve` keeps its `--host` / `--port`
  options, which default to the loopback interface.
- `AppState` carries the shared `AuthFlow`, `WelfareRunner`, admin password and
  session store alongside the pool, the channel and the settings, so the admin
  routes and the background loop work over one account view.
- `AccountPool::remove` drops an account and its in-flight count together, so a
  lease held across a removal releases into a pool that no longer tracks it.
- **`WB_ADMIN_KEYS` is its own set, with no fallback to `WB_API_KEYS`.** The two
  halves of the surface have different blast radii — one spends a conversation,
  the other imports and retires accounts — so a chat key never opens `/admin/*`
  and an admin key never opens `/v1/*`. With neither set the LLM routes stay
  open as before and the admin routes are closed, which is the point of the
  initial password.
- `config.json` now also accepts `models_cache_ttl_secs`, which the environment
  supported but the file did not.
- **The license allowlist says what the graph uses, and nothing more.**
  `unused-allowed-license` moved from `allow` to `deny`, and the two allowances
  nothing exercised (`BSD-2-Clause`, `CC0-1.0`) were removed. An unused allowance
  is a standing permission for a future dependency of that license to slip in
  unnoticed; the check now fails the day one accumulates.
- The image smoke test asserts the binary reports the version the manifest
  declares, instead of grepping the binary's name. Any binary printing its own
  name — including a stale or wrong one — passed the old check. The matching
  `check-docs` assertion still proves the recipe runs the binary.
- `Account::note_failure` takes a `Duration` rather than a second count.
- **A welfare cycle is logged where it runs, not where it was triggered from.**
  `welfare::run_account` logs the outcome itself, so a cycle the operator
  triggers by hand leaves the same record as one the scheduler triggers. Before,
  only the scheduled path logged, and a manual run was invisible in the log the
  admin routes serve. The operator's own actions — a session opened, an account
  imported, updated, retired or refreshed, a credit sweep — are logged too,
  because a record nobody wrote to is not a record of anything.

### Added

- `GET /v1/balance-summary`: the pool's credit aggregate under the *API* key, so a
  client that shows its user a balance does not need the credential that imports
  and retires accounts. The aggregate only — no per-account rows — because a
  caller holding a chat key has no business learning which account served it.
  Reads the snapshots already stored and sends nothing upstream, exactly like the
  admin route it mirrors.

### Fixed

- **The enterprise usage endpoint was chosen by product identity instead of by
  credential kind.** The reference sends the `/v2`-prefixed path only for a static
  platform key (`ck_` / `pt_`), because the bare path answers a 401 HTML page from
  the gateway in front of the billing service on those; the OAuth path is the one
  already running in production. We keyed it on `Product::Cli`, which would have
  sent every CLI identity — OAuth ones included — down a route nobody has
  exercised. The predicate is now the credential's prefix, shared with the
  identity headers that apply the same test.
- **The check-in state machine diverged from the reference in two places.** A bare
  `10001` was read as a success, and `今天已签到` on `code = 0` was read as
  "already"; the reference reads `10001` as "already" only together with the
  wording, and treats a `code = 0` answer as an ordinary success. The failure hint
  is now consulted only on `code = 0`, and the pending hint first of all, which is
  the reference's order and the reason for each step is in the doc comment. Both
  states write `last_checkin`, so persistence is unchanged — only what the operator
  is told differs.

### Fixed

- `GET /admin/accounts` answers from the account summary, never from the
  credential itself: a listing has to be safe to log and to hand to a browser.
- The admin routes answer `401` on a bad credential instead of a `200` carrying
  an error body.
- **The billing-attribution header leaked through in two of its spellings.** The
  upstream treats `x-anthropic-billing-header` as a reserved word and answers
  `400 / 11128` for any occurrence of it, and Claude Code injects it as the first
  system text block — in the full spelling *and* the abbreviated
  `x-anthropic-billing-hdr`, with trailing parameters (`cch=…`) that do not start
  with `cc_`. Only the full spelling was registered, so the abbreviated one went
  out verbatim. The header is now removed as a whole line, then as an embedded
  `key: value`, then its `cc_*` parameters, and a surviving bare key is reduced to
  a harmless string; a system message that was nothing but the header is dropped
  rather than sent empty, which is a `400 / 11151` of its own. This is the
  reference's v2.0.8 fix (#853 / #854), ported with its regression cases.
- **A system prompt that carried a header lost the rest of its text.** The
  fingerprint check replaced the whole message with a generic prompt, so a
  client's own system prompt was thrown away along with the header. Cleaning is
  now scoped to the offending line and its parameters, and only a text that
  still describes the client it came from is replaced outright.
- **A gzipped chat body went out without its `Content-Encoding` header.** The
  header was pushed onto the list *after* the loop that applied the list to the
  request, so a CLI or VSCode identity sent bytes the upstream was never told
  were compressed. The reference's note that the header has to match the bytes
  actually sent is the whole point, and an upstream that reads the body as plain
  JSON gets garbage. The header is now pushed before the headers are applied.
