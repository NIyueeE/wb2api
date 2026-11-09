# wb2api

> A Rust gateway that turns workbuddy.cn accounts into OpenAI- and
> Claude-compatible API endpoints, with automated daily welfare claiming.

[![CI](https://github.com/ardeyouxipianyi/wb2api/actions/workflows/ci.yml/badge.svg)](https://github.com/ardeyouxipianyi/wb2api/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE)

[English](README.md) | [简体中文](README.zh.md)

`wb2api` re-implements the core of the workbuddy.cn (China region) reverse proxy
in Rust: device-code account login, automated daily welfare claiming, and
OpenAI / Claude Messages compatible endpoints. It is a learning and personal-use
project; run it against an account you own, never a primary one.

## Status

The crate is being built up commit by commit. [CHANGELOG.md](CHANGELOG.md)
records what has landed so far under `## [Unreleased]`; the roadmap below is the
target scope. The dashboard, multi-key permissions, media generation, CodeArts
exit and update checker of the reference project are deliberately out of scope.

Target scope:

- **Account login** — device-code OAuth against the workbuddy.cn plugin
  endpoints, with refresh-token rotation and JSON credential files on disk.
- **Automated welfare** — daily check-in, activity reporting, growth tasks,
  cat travel, buddy boxes and the streak butler, driven by a background
  scheduler with operator-configurable hour windows.
- **API endpoints** — `GET /v1/models`, `POST /v1/chat/completions` and
  `POST /v1/messages` (plus `count_tokens`), streaming and non-streaming,
  backed by an account pool with failover.

## Features

- Latest stable toolchain: `rust-toolchain.toml` declares `channel = "stable"`,
  so rustup resolves the newest stable release on each machine. `clippy` and
  `rustfmt` are required components.
- Strict lints: `unsafe_code = "forbid"`; clippy `all` and `pedantic` are
  denied (see [Lint policy](docs/lint-policy.md)).
- Layered check gates: pre-commit runs the fast checks, pre-push runs the heavy
  checks, and CI adds the release build, macOS/Windows tests, an image smoke
  test and workflow/hook lint (see [Checks](docs/checks.md)).
- Reviewed, tag-driven releases: `just tag` runs a local release review.
  Pushing a `v*` tag publishes a draft release with five archives
  (Linux x86_64/arm64, macOS arm64/x86_64, Windows x86_64), SHA-256 files,
  a CycloneDX SBOM, build attestations and a GHCR image
  (see [Release](docs/release.md)).
- Rust 2024 edition.

## Quick start

```bash
git clone https://github.com/ardeyouxipianyi/wb2api.git
cd wb2api

# one-time setup per clone: activate hooks + install missing tools
just setup   # (or manually: git config core.hooksPath githooks)

cargo run -- serve

# run the full local check chain (pre-commit + pre-push) any time
just check

# optional: build and smoke-test the GHCR image locally
# (Linux; needs musl-tools and docker or podman)
just image
```

Log an account in from another terminal while `serve` is running:

```bash
cargo run -- login --realm cn     # prints an authorization URL, then polls
cargo run -- welfare              # run one welfare cycle by hand
```

## Documentation

| Document | Content |
|----------|---------|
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

Every setting has an environment variable; credentials are written to
`accounts/` at runtime and never committed. `docs/structure.md` lists the
source layout.

## Contributing

PRs are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Distributed under the MIT OR Apache-2.0 license. See [`LICENSE`](LICENSE) for details.

© 2026 wb2api contributors
