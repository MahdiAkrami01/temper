// SPDX-License-Identifier: AGPL-3.0-or-later

//! Safe `/etc` server-configuration backup snapshots. Secrets are hard
//! excluded, and every run honors `--dry-run` and is recorded in the audit
//! trail.

use crate::audit;
use crate::sys::Ctx;
use anyhow::Result;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const CONFIG_BACKUP_PATHS: &[&str] = &[
    "/etc/ssh/sshd_config",
    "/etc/ssh/sshd_config.d",
    "/etc/sysctl.d",
    "/etc/systemd/resolved.conf.d",
    "/etc/hosts",
    "/etc/fstab",
    "/etc/cron.d",
    "/etc/fail2ban/jail.local",
    "/etc/fail2ban/jail.d",
    "/etc/security/limits.d",
    "/etc/temper/config.toml",
    "/etc/temper/manifest.toml",
];

/// Hard secret exclusion: never archive credentials, private keys, shadow
/// databases, authorized_keys or proxy files.
pub fn is_safe_config_backup_entry(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if text.contains("/etc/shadow") || text.contains("/etc/gshadow") {
        return false;
    }
    if name.contains("99proxy") || name == "authorized_keys" {
        return false;
    }
    if name.starts_with("id_") {
        return false;
    }
    if name.ends_with(".key") || name.ends_with("_key") || name.ends_with(".pem") {
        return false;
    }
    !name.is_empty()
}

fn collect_files(path: &Path, out: &mut Vec<PathBuf>) {
    if !is_safe_config_backup_entry(path) {
        return;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        let Ok(rd) = fs::read_dir(path) else {
            return;
        };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for entry in entries {
            collect_files(&entry, out);
        }
        return;
    }
    // Resolve files and symlinks: a link named innocently can still point at
    // a secret, so the canonical target decides. Broken links, directories
    // and excluded targets are skipped.
    let Ok(canonical) = fs::canonicalize(path) else {
        return;
    };
    if canonical.is_file() && is_safe_config_backup_entry(&canonical) {
        out.push(path.to_path_buf());
    }
}

fn unique_dest(dest_dir: &Path, stamp: &str) -> PathBuf {
    let base = dest_dir.join(format!("temper-etc-{}.tar.gz", stamp));
    if !base.exists() {
        return base;
    }
    let with_pid = dest_dir.join(format!(
        "temper-etc-{}-{}.tar.gz",
        stamp,
        std::process::id()
    ));
    if !with_pid.exists() {
        return with_pid;
    }
    for n in 2..10_000 {
        let candidate = dest_dir.join(format!(
            "temper-etc-{}-{}-{}.tar.gz",
            stamp,
            std::process::id(),
            n
        ));
        if !candidate.exists() {
            return candidate;
        }
    }
    base
}

/// Create a timestamped `temper-etc-<stamp>.tar.gz` (mode `0600`) under
/// `dest_dir`. In dry-run it only reports how many files would be archived.
pub fn create_etc_backup(ctx: &mut Ctx, dest_dir: &Path) -> Result<(PathBuf, usize)> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut files: Vec<PathBuf> = Vec::new();
    for raw in CONFIG_BACKUP_PATHS {
        collect_files(Path::new(raw), &mut files);
    }
    files.sort();
    files.dedup();
    // Never let an unreadable root-only file abort the snapshot.
    files.retain(|path| fs::File::open(path).is_ok());
    let count = files.len();
    if ctx.dry_run {
        let dest = unique_dest(dest_dir, &stamp);
        let target = dest.to_string_lossy().to_string();
        ctx.log.info(&format!(
            "[dry-run] would archive {} file(s) from /etc into {}",
            count, target
        ));
        audit::append("config-backup", "etc", &target, true, "dry-run");
        return Ok((dest, count));
    }
    if let Err(e) = fs::create_dir_all(dest_dir) {
        audit::append(
            "config-backup",
            "etc",
            dest_dir.to_string_lossy().as_ref(),
            false,
            e.to_string(),
        );
        return Err(e.into());
    }
    let dest = unique_dest(dest_dir, &stamp);
    let target = dest.to_string_lossy().to_string();
    let tmp = dest_dir.join(format!(".temper-etc-{}-{}.tmp", std::process::id(), stamp));
    let result: Result<()> = (|| {
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        let encoder = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(encoder);
        builder.follow_symlinks(false);
        for path in &files {
            let Ok(relative) = path.strip_prefix("/") else {
                continue;
            };
            builder.append_path_with_name(path, relative)?;
        }
        let encoder = builder.into_inner()?;
        encoder.finish()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        fs::rename(&tmp, &dest)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        audit::append("config-backup", "etc", &target, false, e.to_string());
        return Err(e);
    }
    audit::append(
        "config-backup",
        "etc",
        &target,
        true,
        format!("{} files", count),
    );
    Ok((dest, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_entries_are_always_rejected() {
        for path in [
            "/etc/shadow",
            "/etc/shadow-",
            "/etc/gshadow",
            "/etc/gshadow-",
            "/etc/ssh/ssh_host_ed25519_key",
            "/etc/ssl/private/server.key",
            "/root/privkey.pem",
            "/etc/apt/apt.conf.d/99proxy",
            "/root/.ssh/authorized_keys",
            "/root/id_rsa",
            "/etc/ssh/id_ed25519.pub",
        ] {
            assert!(
                !is_safe_config_backup_entry(Path::new(path)),
                "{} must be excluded",
                path
            );
        }
        for path in [
            "/etc/ssh/sshd_config",
            "/etc/hosts",
            "/etc/fstab",
            "/etc/sysctl.d/99-temper-kernel.conf",
            "/etc/cron.d/temper-backup",
        ] {
            assert!(
                is_safe_config_backup_entry(Path::new(path)),
                "{} must be allowed",
                path
            );
        }
    }

    #[test]
    fn backup_writes_private_archive_and_honors_dry_run() {
        let dir = std::env::temp_dir().join(format!(
            "temper-etcbackup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut dry = Ctx::new(crate::config::Settings::default(), false, true, false);
        let (dry_path, dry_count) = create_etc_backup(&mut dry, &dir).unwrap();
        assert!(
            dry_count > 0,
            "expected at least /etc/hosts to be archivable"
        );
        assert!(!dry_path.exists(), "dry-run must not write the archive");

        let mut ctx = Ctx::new(crate::config::Settings::default(), false, false, false);
        let (path, count) = create_etc_backup(&mut ctx, &dir).unwrap();
        assert_eq!(count, dry_count);
        assert!(count > 0);
        assert!(path.exists());
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("temper-etc-"));
        assert!(path.extension().map(|e| e == "gz").unwrap_or(false));

        // A same-second repeat must never overwrite the earlier archive.
        let (second, _) = create_etc_backup(&mut ctx, &dir).unwrap();
        assert_ne!(path, second);
        assert!(second.exists());
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{:?}", leftovers);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn symlinks_to_secrets_are_never_collected() {
        let dir = std::env::temp_dir().join(format!(
            "temper-etcbackup-links-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("nested")).unwrap();
        fs::write(dir.join("safe.conf"), "safe\n").unwrap();
        fs::write(dir.join("nested/also-safe.conf"), "safe\n").unwrap();
        fs::write(dir.join("secret.key"), "secret\n").unwrap();
        fs::write(dir.join("id_rsa"), "secret\n").unwrap();
        std::os::unix::fs::symlink(dir.join("secret.key"), dir.join("innocent-link")).unwrap();
        std::os::unix::fs::symlink(dir.join("id_rsa"), dir.join("id-link")).unwrap();
        std::os::unix::fs::symlink("/etc/shadow", dir.join("shadow-link")).unwrap();
        std::os::unix::fs::symlink(dir.join("missing"), dir.join("broken-link")).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("dir-link")).unwrap();
        let mut out: Vec<PathBuf> = Vec::new();
        collect_files(&dir, &mut out);
        let names: Vec<String> = out
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(names.contains(&"safe.conf".to_string()), "{:?}", names);
        assert!(names.contains(&"also-safe.conf".to_string()), "{:?}", names);
        for bad in [
            "innocent-link",
            "id-link",
            "shadow-link",
            "broken-link",
            "dir-link",
        ] {
            assert!(
                !names.contains(&bad.to_string()),
                "{} leaked: {:?}",
                bad,
                names
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
