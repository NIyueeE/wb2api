//! Smoke test for the `wb2api` binary: the CLI must start and answer `--help`.

use std::error::Error;
use std::process::Command;

#[test]
fn binary_prints_help_and_exits_successfully() -> Result<(), Box<dyn Error>> {
    let output = Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME"))))
        .arg("--help")
        .output()?;

    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_NAME")),
        "help output does not name the binary:\n{stdout}"
    );
    Ok(())
}

#[test]
fn binary_reports_the_resolved_configuration() -> Result<(), Box<dyn Error>> {
    let output = Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME"))))
        .arg("--accounts-dir")
        .arg("/nonexistent-wb2api-cli-test")
        .output()?;

    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("resolved configuration"), "{stdout}");
    assert!(stdout.contains("accounts"), "{stdout}");
    Ok(())
}
