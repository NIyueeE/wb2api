# Using this template

> English | [简体中文](using-this-template.zh.md)

`wb2api` was derived from
[`rust-agents-template`](https://github.com/NIyueeE/rust-agents-template), which
supplies the strict lints, layered git hooks, CI/CD and release pipeline this
repository runs on. This page records what the derivation changed, so a reader
can tell template machinery apart from project code, and the same recipe can be
applied again.

## What the derivation changed

| # | File | Change |
|---|------|--------|
| 1 | `Cargo.toml` | `name` → `wb2api`, new `description` / `repository`, `version` reset to `0.1.0`. `[lints]` and `[profile.release]` are the template's, untouched. |
| 2 | `deny.toml` | added `CDLA-Permissive-2.0` to the license allowlist: `reqwest`'s `rustls-tls` feature pulls in `webpki-roots`, which licenses the bundled Mozilla CA root store as data. Later, `unused-allowed-license` was moved from `allow` to `deny` and the two allowances nothing exercised (`BSD-2-Clause`, `CC0-1.0`) were removed: an unused allowance is a standing permission for a future dependency of that license to slip in. An advisories ignore records RUSTSEC-2026-0543: `chrono` is unmaintained and has no fixed release. |
| 3 | `justfile` | the `image` recipe smoke-tests the binary instead of the template's greeting. It first asserted the binary's name; that was weaker than the template's check, because any binary printing its own name would pass, so it now runs `--version` and pins the answer to the manifest version. |
| 4 | `githooks/check-docs` | the matching assertion follows the `justfile` change above, and still proves the recipe runs the binary. |
| 5 | `tests/cli.rs` | the smoke test asserts `--help` succeeds and names the binary. |
| 6 | `README.md` / `README.zh.md` | project title, badges, clone URL, scope and docs index. |
| 7 | `CHANGELOG.md` | history reset; the project starts under `## [Unreleased]`. |
| 8 | `LICENSE` | MIT license and copyright holder. |
| 9 | `.gitignore` | added `/accounts/` (runtime credentials) and `/reference/` (local clone of the upstream reference project). |
| 10 | `web/`, `.bun-version`, `build.rs` | project UI: an embedded Vite + React + TypeScript + Tailwind control panel built by Bun and embedded into the binary. `.bun-version` pins Bun; `web/biome.json` is its strict Biome lint/format profile; `web/dist` and `web/node_modules` stay untracked. |
| 11 | `deploy/` | deployment manifests: GHCR-pulling Podman Quadlet and Compose files, plus a user systemd unit for the standalone binary. |

Everything else is the template as shipped: `rust-toolchain.toml`, the
`deny.toml` policy beyond the changes listed above, `Containerfile`,
`.editorconfig`, `githooks/*` beyond the assertion above, `.github/**` (workflows,
composite actions, `targets.json`, `dependabot.yml`, beyond installing pinned
Bun in the shared Rust setup) and `tests/check-docs.sh`. A derived project that
keeps the console keeps `web/`, `.bun-version` and `build.rs` together and
leaves `web/dist` untracked.

## Deriving another project from this one

The same checklist applies. The binary name, release archive paths, test-build
artifact paths and the image build arg all come from `Cargo.toml`; the
`tests/cli.rs` env name uses `CARGO_PKG_NAME`. To find leftovers:

```bash
grep -rn "wb2api" . --exclude-dir={.git,target,accounts,reference}
```

Then:

```bash
just setup        # activate hooks + install tools
just check        # full chain — will catch anything you missed
git add -A && git commit -m "chore: rename project"   # pre-commit runs here
```

## Daily development

- commits run the fast gates; pushes run the heavy gates (see
  [Checks](checks.md))
- when a gate blocks the change, fix the code first. Waivers are code-level and
  need a reason ([Lint policy](lint-policy.md))
- to ship binaries, run `just tag` for the local review and tag, then push the
  `v*` tag ([Release](release.md))
- the GHCR image name follows the repository name automatically; make the
  package public in its package settings if the derived project should publish
  it publicly
