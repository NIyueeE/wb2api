//! Small file helpers for the on-disk store.
//!
//! Account and password files contain live credentials. They are written
//! through a temporary file in the same directory and renamed into place, so a
//! crash cannot leave a half-written credential behind.

use std::io::Write as _;
use std::path::Path;

/// Writes a file atomically, with owner-only permissions on Unix.
///
/// The temporary name includes a random suffix and is created in the destination
/// directory, which keeps the final rename on one filesystem.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = path.file_name().map_or_else(
        || "file".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let temporary = parent.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }

    let written = (|| -> std::io::Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_writes_replace_the_file_and_leave_no_temporary_behind() {
        let dir = std::env::temp_dir().join(format!(
            "wb2api-storage-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let path = dir.join("account.json");
        write_atomic(&path, b"first").unwrap_or_else(|err| panic!("{err}"));
        write_atomic(&path, b"second").unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), "second");
        let files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|err| panic!("{err}"))
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files, vec!["account.json".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn the_new_file_is_private() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = std::env::temp_dir().join(format!(
            "wb2api-storage-mode-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let path = dir.join("auth.json");
        write_atomic(&path, b"secret").unwrap_or_else(|err| panic!("{err}"));
        let mode = std::fs::metadata(&path)
            .unwrap_or_else(|err| panic!("{err}"))
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
