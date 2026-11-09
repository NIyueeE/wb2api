//! Smoke test for the `wb2api` binary.
//!
//! The binary has exactly one subcommand — `serve` — because everything an
//! operator can do is a route on the running service. These tests pin that
//! shape down: `serve` is offered, and the one-shot commands that used to live
//! here are refused rather than silently ignored.

use std::error::Error;
use std::process::Command;

/// The binary under test.
fn wb2api() -> Command {
    Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME"))))
}

#[test]
fn binary_prints_help_and_exits_successfully() -> Result<(), Box<dyn Error>> {
    let output = wb2api().arg("--help").output()?;

    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_NAME")),
        "help output does not name the binary:\n{stdout}"
    );
    Ok(())
}

/// The subcommand names the help text lists.
fn subcommands(help: &str) -> Vec<String> {
    let Some(section) = help.split("Commands:").nth(1) else {
        return Vec::new();
    };
    let body = section.split("\nOptions:").next().unwrap_or(section);
    body.lines()
        .filter_map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with(' ') || trimmed.is_empty() {
                return None;
            }
            trimmed
                .split_whitespace()
                .next()
                .map(str::to_owned)
                .filter(|name| name != "help")
        })
        .collect()
}

#[test]
fn serve_is_the_only_subcommand() -> Result<(), Box<dyn Error>> {
    let output = wb2api().arg("--help").output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);

    let commands = subcommands(&stdout);
    assert_eq!(
        commands,
        vec!["serve".to_owned()],
        "the binary must offer serve and nothing else:\n{stdout}"
    );
    Ok(())
}

#[test]
fn serve_documents_the_bind_controls() -> Result<(), Box<dyn Error>> {
    let output = wb2api().arg("serve").arg("--help").output()?;
    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(stdout.contains("--host"), "no --host flag:\n{stdout}");
    assert!(stdout.contains("--port"), "no --port flag:\n{stdout}");
    assert!(
        stdout.contains("WB_HOST") && stdout.contains("WB_PORT"),
        "the bind controls are not environment-driven:\n{stdout}"
    );
    Ok(())
}

#[test]
fn a_retired_one_shot_command_is_refused() -> Result<(), Box<dyn Error>> {
    for retired in ["login", "accounts", "refresh", "welfare"] {
        let output = wb2api()
            .arg("--accounts-dir")
            .arg("/nonexistent-wb2api-cli-test")
            .arg(retired)
            .output()?;

        assert!(
            !output.status.success(),
            "{retired} was accepted, but the binary has one command"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("unrecognized subcommand"),
            "{retired} failed for the wrong reason:\n{stderr}"
        );
    }
    Ok(())
}

#[test]
fn no_subcommand_is_refused_rather_than_guessed() -> Result<(), Box<dyn Error>> {
    let output = wb2api().output()?;

    assert!(
        !output.status.success(),
        "the binary started serving without being asked to"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("serve"),
        "the refusal does not point at the one command:\n{stderr}"
    );
    Ok(())
}
