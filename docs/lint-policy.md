# Lint policy

> English | [简体中文](lint-policy.zh.md)

Declared in the `[lints]` table of `Cargo.toml`:

| Lint | Level |
|------|-------|
| `unsafe_code` | forbid |
| `missing_docs` | warn |
| clippy `all` | deny |
| clippy `pedantic` | deny |
| clippy `unwrap_used` / `expect_used` / `dbg_macro` | deny |
| clippy `todo` | warn |

The pre-commit hook also passes `-D warnings`, so every warning above,
including `missing_docs` and `todo`, becomes a hard error at commit time.

## Frontend linting

The console under `web/` is typechecked with `tsc --noEmit` and linted and
formatted by Biome 2.6, configured in `web/biome.json` (a dev dependency
installed by `bun install`). `just web-check` — and therefore pre-commit and CI
through `just verify` — runs `biome ci --error-on-warnings .`; any Biome warning
is a hard failure, matching clippy's `-D warnings`.

The profile starts from Biome's `recommended` preset, sets the React and
type-aware domains to `all`, promotes the whole accessibility group to errors
(test stays `recommended`), and turns on the strict rules that mirror the
backend policy: unused declarations, imports and parameters; undeclared
variables; no `any`; no non-null assertions; no `var`; no shadowing; no
`console`, `debugger` or `alert`; strict equality; exhaustive hook dependencies
and hooks at top level; unique element IDs; leaked renders; unchecked array
sorts; `useAwait` and other selected correctness, suspicious, style and
complexity rules. The type-aware nursery rules `noFloatingPromises` and
`noMisusedPromises` are enabled explicitly. The complete list is in
`web/biome.json`.

Three rules are off by decision:

- `performance/noJsxPropsBind`: inline JSX handlers are idiomatic here and the
  React Compiler is not used.
- `style/useComponentExportOnlyModules`: a dev-refresh preference, not
  correctness; component modules export helpers and types.
- `security/noSecrets`: the repository secret scan is authoritative and this
  rule false-positives on test fixtures.

TypeScript 7 ships its compiler as a native binary without the JavaScript
compiler API that `typescript-eslint` requires, so the frontend uses Biome's
own TypeScript parser instead. Formatting is enforced too: two-space indents,
100-column lines, double quotes, semicolons and trailing commas; `just fmt`
runs `cargo fmt` and Biome's `check --write` fix pass.

## Waivers

Fix the code first. A waiver is a last resort and applies only in code.

- Never "make errors disappear" by editing `[lints]`, `web/biome.json`, the
  hooks, or CI.
- Relax at statement or single-function scope, with a one-line reason comment.
  Prefer `#[expect(clippy::lint_name)]`; it starts warning once the lint stops
  firing, which prevents stale allowances. Fall back to
  `#[allow(clippy::lint_name)]`.
- Never use module-level `#![allow(...)]` or crate-level relaxation. For the
  frontend, fix the code first; a genuinely unavoidable waiver is a narrow
  `// biome-ignore lint/<group>/<rule>: <reason>` comment on the offending
  line. Do not lower `--error-on-warnings` or disable a rule globally to hide
  a failure.
- A waiver is legitimate only for genuinely unavoidable usage, or for upstream
  false positives such as macros, generated code, or dependency audit noise.
  The reduced-motion `!important` declarations in `src/styles.css` carry this
  kind of narrow, reasoned inline waiver because they must override component
  animations.

The same discipline applies to every other gate (machete, audit, deny,
docs-sync, and anything added later). Full rules: [AGENTS.md](../AGENTS.md).
