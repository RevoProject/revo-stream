//! Crash-safe file replacement shared by everything that persists user state.

use std::io::Write;
use std::path::{Path, PathBuf};

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Replaces `path` with `contents`: the data is written and synced to a
/// temporary sibling first, so a crash leaves either the old or the new file.
/// A symlinked target is replaced at its destination and existing permissions
/// are kept.
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    replace(path.as_ref(), contents.as_ref(), false)
}

/// [`write`] whose result only the current user can read, from the first byte.
pub fn write_private(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    replace(path.as_ref(), contents.as_ref(), true)
}

fn replace(requested: &Path, contents: &[u8], private: bool) -> std::io::Result<()> {
    let path = std::fs::canonicalize(requested).unwrap_or_else(|_| requested.to_path_buf());
    let temp = sibling(&path, &format!(".{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        }
        let mut file = options.open(&temp)?;
        if !private {
            if let Ok(meta) = std::fs::metadata(&path) {
                file.set_permissions(meta.permissions())?;
            }
        }
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// [`write`] that skips the disk when the file already holds `contents`.
/// Returns whether the file changed.
pub fn write_if_changed(path: &Path, contents: &[u8]) -> std::io::Result<bool> {
    if std::fs::read(path).is_ok_and(|current| current == contents) {
        return Ok(false);
    }
    write(path, contents)?;
    Ok(true)
}

/// Copies `path` to a timestamped sibling (`<name>.<label>-<unix-ms>`) and
/// returns the copy. Used before replacing a file that could not be fully read.
pub fn preserve(path: &Path, label: &str) -> std::io::Result<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let contents = std::fs::read(path)?;
    let prefix = sibling(path, &format!(".{label}-"));
    // Restarting with the same problem must not pile up identical copies.
    let existing = path.parent().map(std::fs::read_dir).transpose()?;
    for entry in existing.into_iter().flatten().flatten() {
        let same_family = entry
            .path()
            .to_string_lossy()
            .starts_with(prefix.to_string_lossy().as_ref());
        if same_family && std::fs::read(entry.path()).is_ok_and(|other| other == contents) {
            return Ok(entry.path());
        }
    }
    let copy = sibling(path, &format!(".{label}-{stamp}"));
    std::fs::copy(path, &copy)?;
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_is_complete_and_leaves_no_temporary_files() {
        let dir = std::env::temp_dir().join(format!("revo-atomic-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("state.json");
        write(&file, "first, longer").unwrap();
        write(&file, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "second");
        assert!(!write_if_changed(&file, b"second").unwrap());
        assert!(write_if_changed(&file, b"third").unwrap());
        let copy = preserve(&file, "corrupt").unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "third");
        assert_eq!(preserve(&file, "corrupt").unwrap(), copy);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
