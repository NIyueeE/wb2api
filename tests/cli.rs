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

#[test]
fn accounts_lists_a_seeded_credential() -> Result<(), Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("wb2api-cli-accounts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("seed.json"),
        r#"{"uid":"seed-1","nickname":"seeded","realm":"cn","access_token":"tok"}"#,
    )?;

    let output = Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME"))))
        .arg("--accounts-dir")
        .arg(&dir)
        .arg("accounts")
        .output()?;

    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("seeded"), "{stdout}");
    assert!(stdout.contains("cn"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn refresh_with_no_accounts_reports_nothing_to_do() -> Result<(), Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("wb2api-cli-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;

    let output = Command::new(env!(concat!("CARGO_BIN_EXE_", env!("CARGO_PKG_NAME"))))
        .arg("--accounts-dir")
        .arg(&dir)
        .arg("refresh")
        .output()?;

    assert!(output.status.success(), "binary exited with failure");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing to refresh"), "{stdout}");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
