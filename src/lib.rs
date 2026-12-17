//! `wb2api` — a workbuddy.cn gateway in Rust.
//!
//! The crate turns workbuddy.cn (China region) accounts into `OpenAI`- and
//! Claude-compatible API endpoints, and automates the daily welfare cycle for
//! those accounts. It is a learning and personal-use project.
//!
//! # Layout
//!
//! | Module | Responsibility |
//! |--------|----------------|
//! | [`clock`] | fixed Beijing wall-clock helpers (UTC+8) |
//! | [`config`] | runtime settings, resolved from the environment |
//! | [`credits`] | the credit balance, its packages and their expiry |
//! | [`error`] | the error type and its client-facing mappings |
//! | [`realm`] | the China upstream endpoints and their pinnable bases |
//! | [`identity`] | outbound client identities (desktop / `VSCode` / `CLI`) |
//! | [`account`] | the credential model, JWT claims, outbound headers |
//! | [`store`] | the on-disk account store |
//! | [`pool`] | account selection, cooldowns and in-flight slots |
//! | [`http`] | the shared HTTP client and JSON helpers |
//! | [`observe`] | the gateway's own log, kept in a ring and served over HTTP |
//! | [`stats`] | the since-start request, token and account counters |
//! | [`throttle`] | the per-account, per-model cooldowns a rate limit creates |
//! | [`auth`] | device-code OAuth login and token refresh |
//! | [`password`] | the operator password: digest, verification, change |
//! | [`panel`] | panel-managed settings and API keys |
//! | [`session`] | the admin sessions a password login mints |
//! | [`catalog`] | the upstream model catalogue and `/v1/models` entries |
//! | [`upstream`] | the chat channel: body building, failover, SSE folding |
//! | [`api`] | the HTTP router: `OpenAI` / Claude endpoints plus `/admin` |
//! | [`web`] | the browser control panel embedded at `/` and its static routes |
//! | [`welfare`] | the daily welfare cycle, routines, task ledger and Beijing-day due state |
//! | [`scheduler`] | the background due loop, token refresh and auto credit sweep |
//!
//! # Extension points
//!
//! - [`upstream::ChatChannel`] is the seam a test or replacement upstream
//!   channel implements; the API layer never names a concrete channel.
//! - [`identity::Product`] is a closed enum backed by a data table, so another
//!   China `WorkBuddy` client identity is one table row plus one match arm. The
//!   region itself is intentionally fixed to China.
//! - [`welfare::tasks`] keeps a declarative task catalogue; a new growth task is
//!   a row, and [`welfare::events`] maps its kind onto an event payload.
//! - [`api::admin`] is where an operator's actions live. They are routes rather
//!   than commands because the service is meant to stay up: every one of them
//!   mutates the live [`pool`], so a change is visible to the next request
//!   without a restart.

pub mod account;
pub mod api;
pub mod auth;
pub mod catalog;
pub mod clock;
pub mod config;
pub mod credits;
pub mod error;
pub mod http;
pub mod identity;
pub mod observe;
pub mod panel;
pub mod password;
pub mod pool;
pub mod realm;
pub mod scheduler;
pub mod session;
pub mod stats;
mod storage;
pub mod store;
pub mod throttle;
pub mod upstream;
pub mod web;
pub mod welfare;

pub use account::Account;
pub use config::Settings;
pub use error::{Error, Result};
pub use realm::Realm;
pub use store::AccountStore;
