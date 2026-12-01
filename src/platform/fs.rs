//! Shared owner-only filesystem and security primitives (GTK-free).
//!
//! Centralizes private directory checks (`0700`), atomic private file writes
//! (`O_NOFOLLOW | O_CLOEXEC | 0600` temp file + rename), bounded non-blocking
//! reads, and constant-time byte comparisons so subsystems do not re-implement
//! subtle symlink/permission checks ad hoc.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Constant-time comparison for secrets, tokens, and MAC digests.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

fn current_uid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

/// Verifies that an existing directory is not a symlink, is owned by the
/// current effective UID, and has no group or world permission bits (`0o077`).
pub fn verify_private_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} must be a regular directory (not a symlink)", path.display()),
        ));
    }
    let uid = current_uid();
    if meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not owned by the current user", path.display()),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} has group/world permissions ({:o})", path.display(), meta.mode() & 0o777),
        ));
    }
    Ok(())
}

/// Ensures `path` exists as an owner-only (`0700`) real directory (never a symlink).
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} must be a regular directory (not a symlink)", path.display()),
            ));
        }
        if meta.uid() != current_uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not owned by the current user", path.display()),
            ));
        }
        if meta.mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        return verify_private_dir(path);
    }
    fs::create_dir_all(path)?;
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} must be a regular directory (not a symlink)", path.display()),
        ));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    verify_private_dir(path)
}

fn unique_temp_path(parent: &Path, file_name: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    parent.join(format!(
        ".{file_name}.sd-tmp-{}-{seq}-{nanos:x}",
        std::process::id()
    ))
}

/// Atomically writes `bytes` to `path` with mode `0600`, refusing symlinks on
/// both the target and its sibling temp file (`O_NOFOLLOW | O_CLOEXEC | create_new`).
/// Ensures the parent directory is an owner-only `0700` directory.
pub fn atomic_write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "target path has no parent directory")
    })?;
    ensure_private_dir(parent)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} must be a regular file (not a symlink)", path.display()),
            ));
        }
        if meta.uid() != current_uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not owned by the current user", path.display()),
            ));
        }
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let mut last_err = None;
    for _ in 0..8 {
        let tmp = unique_temp_path(parent, name);
        let opened = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp);
        let mut file = match opened {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
                continue;
            }
            Err(e) => return Err(e),
        };
        let write_res = file
            .write_all(bytes)
            .and_then(|()| file.flush())
            .and_then(|()| {
                // Enforce 0600 on the open fd in case a restrictive umask was bypassed or changed.
                file.set_permissions(fs::Permissions::from_mode(0o600))
            })
            .and_then(|()| fs::rename(&tmp, path));
        if let Err(e) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        return Ok(());
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("could not allocate temporary file")))
}

/// Reads at most `max_bytes` from a regular non-symlink file owned by the
/// current user (`O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`). When
/// `require_private_mode` is true, also rejects any group/world permission bits (`0o077`).
pub fn read_private_bounded(
    path: &Path,
    max_bytes: usize,
    require_private_mode: bool,
) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    if meta.uid() != current_uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not owned by the current user", path.display()),
        ));
    }
    if require_private_mode && (meta.mode() & 0o077 != 0) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} has group/world permissions ({:o})", path.display(), meta.mode() & 0o777),
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} exceeds maximum size of {max_bytes} bytes", path.display()),
        ));
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    file.take(max_bytes as u64 + 1).read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} exceeds maximum size of {max_bytes} bytes", path.display()),
        ));
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn temp_root(label: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sd-platform-fs-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn constant_time_eq_checks_length_and_bytes() {
        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secreT"));
        assert!(!constant_time_eq(b"secret", b"secret1"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn atomic_write_and_bounded_read_enforce_symlinks_perms_and_size() {
        let root = temp_root("write-read");
        let priv_dir = root.join("priv");
        let file = priv_dir.join("token.json");
        atomic_write_private(&file, b"hello").unwrap();
        assert_eq!(fs::symlink_metadata(&priv_dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::symlink_metadata(&file).unwrap().mode() & 0o777, 0o600);
        assert_eq!(read_private_bounded(&file, 16, true).unwrap(), b"hello");
        assert!(read_private_bounded(&file, 4, true).is_err());

        // Symlink targets are refused for both write and read.
        let link = priv_dir.join("link.json");
        symlink(&file, &link).unwrap();
        assert!(atomic_write_private(&link, b"nope").is_err());
        assert!(read_private_bounded(&link, 16, false).is_err());

        // Loose permissions fail when `require_private_mode` is true.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_private_bounded(&file, 16, true).is_err());
        assert_eq!(read_private_bounded(&file, 16, false).unwrap(), b"hello");

        // Symlinked directory is refused by ensure_private_dir.
        let link_dir = root.join("link_dir");
        symlink(&priv_dir, &link_dir).unwrap();
        assert!(ensure_private_dir(&link_dir).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
