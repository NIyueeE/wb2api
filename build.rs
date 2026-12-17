//! Builds the browser console before the crate is compiled.
//!
//! `web/` is a Bun + Vite project; its output (`web/dist`) is never committed.
//! This script runs `bun run build` whenever the frontend sources change and
//! fails loudly when the toolchain or dependencies are missing. The compiled
//! binary then embeds the output via `include_dir!`, so runtime needs neither
//! Bun nor Node nor a static directory.

use std::path::PathBuf;
use std::process::{Command, ExitCode};

/// Inputs that invalidate the embedded console.
const WATCHED: &[&str] = &[
    ".bun-version",
    "web/index.html",
    "web/package.json",
    "web/bun.lock",
    "web/tsconfig.json",
    "web/vite.config.ts",
    "web/public",
    "web/src",
];

fn main() -> ExitCode {
    for path in WATCHED {
        println!("cargo:rerun-if-changed={path}");
    }

    let Some(manifest) = std::env::var_os("CARGO_MANIFEST_DIR") else {
        eprintln!("wb2api build: CARGO_MANIFEST_DIR is not set");
        return ExitCode::FAILURE;
    };
    let web = PathBuf::from(manifest).join("web");

    if !web.join("node_modules").is_dir() {
        eprintln!(
            "wb2api build: frontend dependencies are missing; run `just setup` or `cd web && bun install --frozen-lockfile`"
        );
        return ExitCode::FAILURE;
    }

    let status = match Command::new("bun")
        .arg("run")
        .arg("build")
        .current_dir(&web)
        .status()
    {
        Ok(status) => status,
        Err(err) => {
            eprintln!(
                "wb2api build: cannot run Bun ({err}); install the version in .bun-version with `just setup`"
            );
            return ExitCode::FAILURE;
        }
    };
    if !status.success() {
        eprintln!("wb2api build: `bun run build` failed with {status}");
        return ExitCode::FAILURE;
    }

    if !web.join("dist").join("index.html").is_file() {
        eprintln!("wb2api build: `bun run build` left no web/dist/index.html");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
