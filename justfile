# Task runner for the wb2api repo.
# `just` (no arguments) lists all recipes.

default:
    @just --list

# One-time setup per clone: activate git hooks + install missing check tools.
setup:
    #!/usr/bin/env bash
    set -euo pipefail
    cd "$(git rev-parse --show-toplevel)"
    git config core.hooksPath githooks
    echo "hooksPath -> githooks"
    for tool in cargo-machete cargo-audit cargo-outdated cargo-deny; do
        if command -v "$tool" >/dev/null 2>&1; then
            echo "ok:      $tool"
        else
            echo "install: $tool"
            cargo install "$tool" --locked
        fi
    done
    export PATH="$HOME/.local/bin:$PATH"
    bun_version="$(cat .bun-version)"
    if ! command -v bun >/dev/null 2>&1 || [ "$(bun --version 2>/dev/null || true)" != "$bun_version" ]; then
        if [ -x "$HOME/.bun/bin/bun" ] && [ "$("$HOME/.bun/bin/bun" --version 2>/dev/null || true)" = "$bun_version" ]; then
            # The official installer may have put the matching version in ~/.bun
            # while PATH here (a non-login hook shell) does not include it yet.
            mkdir -p "$HOME/.local/bin"
            ln -sf "$HOME/.bun/bin/bun" "$HOME/.local/bin/bun"
            if [ -e "$HOME/.bun/bin/bunx" ]; then
                ln -sf "$HOME/.bun/bin/bunx" "$HOME/.local/bin/bunx"
            fi
        else
            echo "install: bun $bun_version"
            export BUN_INSTALL="$HOME/.local"
            curl -fsSL https://bun.sh/install | bash -s "bun-v${bun_version}"
        fi
    fi
    if ! command -v bun >/dev/null 2>&1; then
        echo "bun is not on PATH after the install; add $HOME/.local/bin to PATH" >&2
        exit 1
    fi
    actual_bun="$(bun --version)"
    if [ "$actual_bun" != "$bun_version" ]; then
        echo "bun $actual_bun is first on PATH, but .bun-version requires $bun_version" >&2
        exit 1
    fi
    echo "ok:      bun $actual_bun"
    (cd web && bun install --frozen-lockfile)
    echo "setup complete"

# Auto-fix formatting across the workspace (Rust + frontend format/safe fixes).
fmt:
    cargo fmt --all
    cd web && bun run format

# Install/refresh the frontend dependencies with the pinned Bun version.
web-install:
    cd web && bun install --frozen-lockfile

# Typecheck, strictly lint/format-check and test the browser console.
web-check:
    cd web && bun run check

# Build the browser console once; Cargo also does this through build.rs.
web-build:
    cd web && bun run build

# Run the Vite dev server (API calls proxy to WB_DEV_PROXY or :8788).
web-dev:
    cd web && bun run dev

# Run tests (cargo-nextest when installed, otherwise cargo test).
test:
    #!/usr/bin/env bash
    set -euo pipefail
    cd "$(git rev-parse --show-toplevel)"
    if command -v cargo-nextest >/dev/null 2>&1; then
        cargo nextest run
    else
        cargo test
    fi

# Run only the release review (githooks/pre-tag) without creating a tag.
tag-check:
    githooks/pre-tag

# Release review + create the local annotated v* tag for Cargo.toml's version.
# Pushing the tag is the deliberate release act — the review fires again inside
# pre-push; see AGENTS.md §5 and docs/release.md.
tag:
    #!/usr/bin/env bash
    set -euo pipefail
    cd "$(git rev-parse --show-toplevel)"
    version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
    githooks/pre-tag --tag "v${version}"
    git tag -a "v${version}" -m "v${version}"
    echo "tagged v${version} — push it deliberately: git push origin v${version}"

# Deterministic gates for CI and release preflight: no Git context, no network audit.
verify:
    cargo fmt --all -- --check
    githooks/check-docs
    just web-check
    cargo clippy --all-targets --all-features -- -D warnings
    cargo test --locked

# Build the release profile (LTO/panic=abort/strip are exercised here).
build-release:
    cargo build --release --locked

# Build the static musl binary and the scratch GHCR image, then smoke-test it.
# Linux only: requires musl-gcc (musl-tools) and docker or podman.
# IMAGE overrides the image tag (default: <package>:dev); CONTAINER_ENGINE picks
# docker/podman; SOURCE_URL sets the OCI source label.
image:
    #!/usr/bin/env bash
    set -euo pipefail
    cd "$(git rev-parse --show-toplevel)"

    if ! command -v musl-gcc >/dev/null 2>&1; then
        echo "image: musl-gcc not found; install musl-tools (Linux)" >&2
        exit 1
    fi

    engine="${CONTAINER_ENGINE:-}"
    if [ -z "$engine" ]; then
        if command -v docker >/dev/null 2>&1; then
            engine=docker
        elif command -v podman >/dev/null 2>&1; then
            engine=podman
        else
            echo "image: neither docker nor podman found" >&2
            exit 1
        fi
    fi

    package="$(sed -n 's/^name = "\([^"]*\)"/\1/p' Cargo.toml | head -1)"
    image="${IMAGE:-${package}:dev}"

    rustup target add x86_64-unknown-linux-musl
    cargo build --release --locked --target x86_64-unknown-linux-musl
    mkdir -p bin/amd64
    cp "target/x86_64-unknown-linux-musl/release/${package}" bin/amd64/

    "$engine" build --build-arg TARGETARCH=amd64 \
        --build-arg "BIN=${package}" \
        --build-arg "SOURCE_URL=${SOURCE_URL:-}" \
        -f Containerfile -t "$image" .
    # Smoke-test the image: the binary must start and report the version the
    # manifest declares. Asserting the name alone would pass on any binary that
    # merely prints its own name, including a stale or wrong one.
    version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)"
    "$engine" run --rm "$image" --version | grep -q "${package} ${version}"
    echo "image ok: $image (${package} ${version})"

# Dependency policy: unused dependencies + advisories/licenses. `just setup` installs the tools.
deps:
    cargo machete
    cargo audit
    cargo deny check

# Advisory-only freshness check; not part of the blocking chain.
freshness:
    cargo outdated --root-deps-only

# Self-test the docs-alignment gate: a broken mirror must fail.
docs-gate-selfcheck:
    tests/check-docs.sh

# Run the full local check chain (pre-commit + pre-push hooks).
check:
    #!/usr/bin/env bash
    set -euo pipefail
    cd "$(git rev-parse --show-toplevel)"
    githooks/pre-commit
    githooks/pre-push
