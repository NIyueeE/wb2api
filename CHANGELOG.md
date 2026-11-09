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
