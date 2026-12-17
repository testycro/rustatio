//! Archiving of torrent files: moving them to a folder instead of deleting them.

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Canonicalizes `path` even when it (or part of it) does not exist yet, by canonicalizing the
/// deepest existing ancestor and re-appending the missing components.
fn canonicalize_lenient(path: &Path) -> Result<PathBuf, String> {
    let mut missing: Vec<&OsStr> = Vec::new();
    let mut current = path;

    loop {
        if let Ok(canonical) = current.canonicalize() {
            let mut result = canonical;
            for part in missing.iter().rev() {
                result.push(part);
            }
            return Ok(result);
        }

        match (current.file_name(), current.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                current = parent;
            }
            _ => return Err(format!("Invalid folder: {}", path.display())),
        }
    }
}

/// Whether `dir` is `parent` itself or lives somewhere below it.
pub fn is_inside(dir: &Path, parent: &Path) -> Result<bool, String> {
    let dir = canonicalize_lenient(dir)?;
    let parent = canonicalize_lenient(parent)?;
    Ok(dir.starts_with(parent))
}

/// Validates the archive folder given by the user (absolute path, no `..`).
pub fn validate_archive_dir(archive_dir: &Path) -> Result<(), String> {
    if archive_dir.as_os_str().is_empty() {
        return Err("Archive folder is empty".to_string());
    }
    if !archive_dir.is_absolute() {
        return Err("Archive folder must be an absolute path".to_string());
    }
    if archive_dir.components().any(|component| matches!(component, Component::ParentDir)) {
        return Err("Archive folder must not contain '..'".to_string());
    }
    if archive_dir.exists() && !archive_dir.is_dir() {
        return Err("Archive folder is not a directory".to_string());
    }
    Ok(())
}

/// Picks a destination name in `dir` that does not exist yet: `name.torrent`, then
/// `name (1).torrent`, `name (2).torrent`, ...
fn unique_destination(dir: &Path, file_name: &OsStr) -> PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }

    let name = Path::new(file_name);
    let stem = name.file_stem().unwrap_or(file_name).to_string_lossy().into_owned();
    let extension = name.extension().map(|ext| ext.to_string_lossy().into_owned());

    let mut counter: u32 = 1;
    loop {
        let candidate = extension.as_ref().map_or_else(
            || format!("{stem} ({counter})"),
            |ext| format!("{stem} ({counter}).{ext}"),
        );
        let path = dir.join(candidate);
        if !path.exists() {
            return path;
        }
        counter += 1;
    }
}

/// Moves `file` into `archive_dir` (created when missing) and returns the new path.
///
/// An existing file is never overwritten: the archived file gets a numeric suffix instead. When
/// the folders are on different devices the file is copied then removed.
pub fn archive_torrent_file(file: &Path, archive_dir: &Path) -> Result<PathBuf, String> {
    validate_archive_dir(archive_dir)?;

    if !file.is_file() {
        return Err(format!("Torrent file not found: {}", file.display()));
    }
    let file_name = file.file_name().ok_or_else(|| "Invalid torrent file name".to_string())?;

    fs::create_dir_all(archive_dir)
        .map_err(|e| format!("Failed to create archive folder {}: {e}", archive_dir.display()))?;

    let destination = unique_destination(archive_dir, file_name);

    if fs::rename(file, &destination).is_ok() {
        return Ok(destination);
    }

    fs::copy(file, &destination)
        .map_err(|e| format!("Failed to copy torrent to {}: {e}", destination.display()))?;
    if let Err(e) = fs::remove_file(file) {
        // Do not leave two copies behind when the original cannot be removed
        let _ = fs::remove_file(&destination);
        return Err(format!("Failed to remove original torrent file: {e}"));
    }

    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn moves_the_file_and_creates_the_archive_folder() -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let source = temp.path().join("one.torrent");
        fs::write(&source, b"data")?;
        let archive = temp.path().join("deep").join("archive");

        let moved = archive_torrent_file(&source, &archive)?;

        assert_eq!(moved, archive.join("one.torrent"));
        assert!(!source.exists());
        assert_eq!(fs::read(&moved)?, b"data");
        Ok(())
    }

    #[test]
    fn never_overwrites_an_archived_file() -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let archive = temp.path().join("archive");
        fs::create_dir_all(&archive)?;
        fs::write(archive.join("one.torrent"), b"old")?;
        fs::write(archive.join("one (1).torrent"), b"older")?;
        let source = temp.path().join("one.torrent");
        fs::write(&source, b"new")?;

        let moved = archive_torrent_file(&source, &archive)?;

        assert_eq!(moved, archive.join("one (2).torrent"));
        assert_eq!(fs::read(archive.join("one.torrent"))?, b"old");
        assert_eq!(fs::read(&moved)?, b"new");
        Ok(())
    }

    #[test]
    fn rejects_invalid_archive_folders() -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let source = temp.path().join("one.torrent");
        fs::write(&source, b"data")?;
        let not_a_dir = temp.path().join("file.txt");
        fs::write(&not_a_dir, b"x")?;

        assert!(archive_torrent_file(&source, Path::new("")).is_err());
        assert!(archive_torrent_file(&source, Path::new("relative/archive")).is_err());
        assert!(archive_torrent_file(&source, &temp.path().join("a").join("..").join("b")).is_err());
        assert!(archive_torrent_file(&source, &not_a_dir).is_err());
        // Nothing was moved by the failed attempts
        assert!(source.exists());
        Ok(())
    }

    #[test]
    fn fails_when_the_torrent_file_is_missing() -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let result =
            archive_torrent_file(&temp.path().join("gone.torrent"), &temp.path().join("a"));
        assert!(result.is_err());
        Ok(())
    }

    #[test]
    fn is_inside_handles_folders_that_do_not_exist_yet() -> Result<(), Box<dyn std::error::Error>> {
        let temp = TempDir::new()?;
        let watch = temp.path().join("watch");
        fs::create_dir_all(&watch)?;

        assert!(is_inside(&watch.join("archive"), &watch)?);
        assert!(is_inside(&watch, &watch)?);
        assert!(!is_inside(&temp.path().join("archive"), &watch)?);
        // A sibling that merely shares the prefix is not inside
        assert!(!is_inside(&temp.path().join("watch-archive"), &watch)?);
        Ok(())
    }
}
