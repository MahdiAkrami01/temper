// SPDX-License-Identifier: AGPL-3.0-or-later

use std::fs;
use std::io;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

pub fn write_atomic(path: &Path, mode: u32, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(".temper.{}.tmp", std::process::id()));
    fs::write(&tmp, content)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        let _ = fs::remove_file(dst);
        let target = fs::read_link(src)?;
        symlink(target, dst)?;
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(src, dst)?;
    let _ = fs::set_permissions(dst, fs::Permissions::from_mode(meta.permissions().mode()));
    Ok(())
}

pub fn selinux_relabel(path: &Path) -> io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    if crate::sys::cmd::have("restorecon") {
        let _ = std::process::Command::new("restorecon")
            .arg("-F")
            .arg(path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    Ok(())
}

pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[allow(dead_code)]
pub fn files_identical(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

#[allow(dead_code)]
pub fn read_to_string_or(path: &str, default: &str) -> String {
    fs::read_to_string(path).unwrap_or_else(|_| default.to_string())
}

pub fn symlink_force(target: &Path, link: &Path) -> io::Result<()> {
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::symlink_metadata(link).is_ok() {
        let _ = fs::remove_file(link);
    }
    symlink(target, link)
}

#[allow(dead_code)]
pub fn ensure_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

#[allow(dead_code)]
pub fn path_exists_or_symlink(path: &Path) -> bool {
    path.exists() || fs::symlink_metadata(path).is_ok()
}

#[allow(dead_code)]
pub fn tmp_path(base: &Path, name: &str) -> PathBuf {
    base.join(name)
}

/// Snapshot regular file contents (or absence) so a risky change can be undone
/// if a later validation step fails.
pub fn snapshot_paths(paths: &[&str]) -> Vec<(String, Option<Vec<u8>>)> {
    paths
        .iter()
        .map(|p| {
            let content = match fs::symlink_metadata(p) {
                Ok(meta) if meta.file_type().is_file() => fs::read(p).ok(),
                _ => None,
            };
            (p.to_string(), content)
        })
        .collect()
}

/// Restore files captured by [`snapshot_paths`]: rewrite saved contents or
/// remove paths that did not exist.
pub fn restore_snapshot(snapshot: &[(String, Option<Vec<u8>>)]) -> io::Result<()> {
    for (path, content) in snapshot {
        let p = Path::new(path);
        match content {
            Some(bytes) => {
                if let Some(parent) = p.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(p, bytes)?;
            }
            None => {
                if fs::symlink_metadata(p).is_ok() {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_restores_files_and_absence() {
        let dir = std::env::temp_dir().join(format!("temper-files-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let kept = dir.join("kept.conf");
        let removed = dir.join("new.conf");
        fs::write(&kept, b"original").unwrap();
        let kept_s = kept.to_string_lossy().to_string();
        let removed_s = removed.to_string_lossy().to_string();
        let missing_s = dir.join("missing.conf").to_string_lossy().to_string();
        let snapshot = snapshot_paths(&[&kept_s, &removed_s, &missing_s]);
        fs::write(&kept, b"changed").unwrap();
        fs::write(&removed, b"created").unwrap();
        restore_snapshot(&snapshot).unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "original");
        assert!(!removed.exists());
        assert!(!Path::new(&missing_s).exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
