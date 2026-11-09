//! Smoke test for the `wb2api` binary: it must start, name itself and exit 0.

use std::error::Error;
use std::process::Command;

#[test]
fn binary_names_itself_and_exits_successfully() -> Result<(), Box<dyn Error>> {
    let output = Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME")))).output()?;

    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(env!("CARGO_PKG_NAME")),
        "output does not name the binary:\n{stdout}"
    );
    Ok(())
}
