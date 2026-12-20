// SPDX-License-Identifier: AGPL-3.0-or-later

//! File manager backend for `SYSTEM > Files`: directory listing, text file
//! read/write, protected path guards, chmod/chown, delete/rename/move and
//! tar.gz archive/extract with a zip-slip guard. All mutations honor
//! `--dry-run` and are recorded in the audit trail.

use crate::audit;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path};

pub const MAX_TEXT_FILE: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub mode: u32,
    pub owner: String,
    pub group: String,
    pub size: u64,
    pub modified: String,
}

const PROTECTED_PATHS: &[&str] = &[
    "/", "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/proc", "/sys", "/dev",
    "/var", "/root", "/home",
];

/// Lexically normalize a path: collapse duplicate slashes and `.`/`..`.
pub fn normalize_path(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return "/".into();
    }
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    if absolute || path.starts_with('/') {
        format!("/{}", joined)
    } else if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

pub fn join_cwd(cwd: &str, raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with('/') {
        normalize_path(raw)
    } else {
        normalize_path(&format!("{}/{}", cwd.trim_end_matches('/'), raw))
    }
}

/// System directories that must never be deleted, renamed or moved.
pub fn is_protected_path(path: &str) -> bool {
    if path.trim().is_empty() || path.chars().any(|c| c.is_control()) {
        return true;
    }
    let normalized = normalize_path(path);
    PROTECTED_PATHS.iter().any(|p| *p == normalized)
}

fn load_id_maps() -> (HashMap<u32, String>, HashMap<u32, String>) {
    let mut users = HashMap::new();
    if let Ok(text) = fs::read_to_string("/etc/passwd") {
        for line in text.lines() {
            let cols: Vec<&str> = line.split(':').collect();
            if cols.len() >= 4 {
                if let Ok(uid) = cols[2].parse::<u32>() {
                    users.insert(uid, cols[0].to_string());
                }
            }
        }
    }
    let mut groups = HashMap::new();
    if let Ok(text) = fs::read_to_string("/etc/group") {
        for line in text.lines() {
            let cols: Vec<&str> = line.split(':').collect();
            if cols.len() >= 3 {
                if let Ok(gid) = cols[2].parse::<u32>() {
                    groups.insert(gid, cols[0].to_string());
                }
            }
        }
    }
    (users, groups)
}

fn format_modified(meta: &fs::Metadata) -> String {
    meta.modified()
        .ok()
        .map(|time| {
            let dt: chrono::DateTime<chrono::Local> = time.into();
            dt.format("%Y-%m-%d %H:%M").to_string()
        })
        .unwrap_or_default()
}

/// List one directory (dirs first, then case-insensitive name). Hidden entries
/// are skipped unless `show_hidden` is true.
pub fn list_dir(path: &str, show_hidden: bool) -> Result<Vec<FileEntry>, String> {
    let dir = if path.trim().is_empty() {
        "/"
    } else {
        path.trim()
    };
    let rd = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {}", dir, e))?;
    let (users, groups) = load_id_maps();
    let mut out: Vec<FileEntry> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let entry_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        let is_symlink = meta.file_type().is_symlink();
        let is_dir = meta.is_dir()
            || (is_symlink
                && fs::metadata(&entry_path)
                    .map(|m| m.is_dir())
                    .unwrap_or(false));
        let uid = meta.uid();
        let gid = meta.gid();
        out.push(FileEntry {
            name,
            path: entry_path.to_string_lossy().to_string(),
            is_dir,
            is_symlink,
            mode: meta.permissions().mode() & 0o7777,
            owner: users.get(&uid).cloned().unwrap_or_else(|| uid.to_string()),
            group: groups.get(&gid).cloned().unwrap_or_else(|| gid.to_string()),
            size: if is_dir { 0 } else { meta.len() },
            modified: format_modified(&meta),
        });
    }
    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

/// Read a UTF-8 text file, refusing anything over 256 KiB or containing NUL.
pub fn read_text_file(path: &str) -> Result<String, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("no file selected".into());
    }
    let meta = fs::metadata(path).map_err(|e| format!("cannot open {}: {}", path, e))?;
    if meta.len() > MAX_TEXT_FILE {
        return Err(format!(
            "refusing to open {}: file is larger than 256 KiB",
            path
        ));
    }
    let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {}", path, e))?;
    if bytes.contains(&0) {
        return Err(format!(
            "refusing to open {}: binary file contains NUL bytes",
            path
        ));
    }
    String::from_utf8(bytes).map_err(|_| format!("refusing to open {}: not valid UTF-8", path))
}

fn audit_files(action: &str, target: &str, result: &Result<(), String>, dry_run: bool) {
    let detail = match result {
        Ok(()) => {
            if dry_run {
                "dry-run".to_string()
            } else {
                "ok".to_string()
            }
        }
        Err(e) => e.clone(),
    };
    audit::append("files", action, target, result.is_ok(), detail);
}

/// Write a text file atomically, preserving existing permissions. Paths under
/// `/etc` go through `ctx.write_config_file` (backed up + manifest tracked).
pub fn write_text_file(ctx: &mut Ctx, path: &str, content: &str) -> Result<String> {
    let path = path.trim();
    if path.is_empty() || path.chars().any(|c| c.is_control()) {
        return Err(anyhow!("invalid file path"));
    }
    let normalized = normalize_path(path);
    if normalized == "/" || is_protected_path(&normalized) {
        let err = anyhow!("refusing to overwrite protected path '{}'", path);
        audit_files("write-text", path, &Err(err.to_string()), ctx.dry_run);
        return Err(err);
    }
    let existing_mode = fs::metadata(&normalized)
        .map(|m| m.permissions().mode() & 0o7777)
        .ok();
    let mode = existing_mode.unwrap_or(0o644);
    if normalized == "/etc" || normalized.starts_with("/etc/") {
        ctx.write_config_file(&normalized, mode, content);
        audit_files("write-text", &normalized, &Ok(()), ctx.dry_run);
        return Ok(if ctx.dry_run {
            format!("[dry-run] would write {}", normalized)
        } else {
            format!("Saved {}", normalized)
        });
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would write {} (mode {:04o})",
            normalized, mode
        ));
        audit_files("write-text", &normalized, &Ok(()), true);
        return Ok(format!("[dry-run] would write {}", normalized));
    }
    let target = Path::new(&normalized);
    let parent = target
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", normalized))?;
    if !parent.is_dir() {
        audit_files(
            "write-text",
            &normalized,
            &Err(format!("{} is not a directory", parent.display())),
            false,
        );
        return Err(anyhow!("{} is not a directory", parent.display()));
    }
    let tmp = parent.join(format!(
        ".{}.temper.{}.tmp",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        std::process::id()
    ));
    let result = (|| -> Result<(), String> {
        fs::write(&tmp, content.as_bytes()).map_err(|e| e.to_string())?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
        fs::rename(&tmp, target).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    audit_files("write-text", &normalized, &result, false);
    result.map_err(|e| anyhow!(e))?;
    Ok(format!("Saved {}", normalized))
}

fn validate_abs_path(path: &str) -> Result<String, String> {
    let path = path.trim();
    if path.is_empty() || path.chars().any(|c| c.is_control()) {
        return Err("invalid path".into());
    }
    let normalized = normalize_path(path);
    if normalized == "/" {
        return Err("refusing to operate on '/'".into());
    }
    Ok(normalized)
}

pub fn create_file(ctx: &mut Ctx, path: &str) -> Result<String> {
    let normalized = validate_abs_path(path).map_err(|e| anyhow!(e))?;
    if is_protected_path(&normalized) {
        return Err(anyhow!(
            "refusing to create protected path '{}'",
            normalized
        ));
    }
    let target = Path::new(&normalized);
    if target.exists() {
        let err = format!("{} already exists", normalized);
        audit_files("create-file", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let parent = target
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", normalized))?;
    if !parent.is_dir() {
        return Err(anyhow!("{} is not a directory", parent.display()));
    }
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would create file {}", normalized));
        audit_files("create-file", &normalized, &Ok(()), true);
        return Ok(format!("[dry-run] would create file {}", normalized));
    }
    let result = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .map_err(|e| e.to_string());
    if result.is_ok() {
        let _ = fs::set_permissions(target, fs::Permissions::from_mode(0o644));
    }
    let res = result.map(|_| ());
    audit_files("create-file", &normalized, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Created file {}", normalized))
}

pub fn create_dir(ctx: &mut Ctx, path: &str) -> Result<String> {
    let normalized = validate_abs_path(path).map_err(|e| anyhow!(e))?;
    if is_protected_path(&normalized) {
        return Err(anyhow!(
            "refusing to create protected path '{}'",
            normalized
        ));
    }
    let target = Path::new(&normalized);
    if target.exists() {
        let err = format!("{} already exists", normalized);
        audit_files("create-dir", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let parent = target
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", normalized))?;
    if !parent.is_dir() {
        return Err(anyhow!("{} is not a directory", parent.display()));
    }
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would create directory {}", normalized));
        audit_files("create-dir", &normalized, &Ok(()), true);
        return Ok(format!("[dry-run] would create directory {}", normalized));
    }
    let res = fs::create_dir(target)
        .map_err(|e| e.to_string())
        .map(|_| ());
    if res.is_ok() {
        let _ = fs::set_permissions(target, fs::Permissions::from_mode(0o755));
    }
    audit_files("create-dir", &normalized, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Created directory {}", normalized))
}

pub fn rename_path(ctx: &mut Ctx, from: &str, to: &str) -> Result<String> {
    let from_n = validate_abs_path(from).map_err(|e| anyhow!(e))?;
    let to_n = validate_abs_path(to).map_err(|e| anyhow!(e))?;
    if is_protected_path(&from_n) || is_protected_path(&to_n) {
        let err = format!("refusing to move protected path ({} -> {})", from_n, to_n);
        audit_files("rename", &from_n, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let src = Path::new(&from_n);
    if fs::symlink_metadata(src).is_err() {
        let err = format!("{} does not exist", from_n);
        audit_files("rename", &from_n, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let dst = Path::new(&to_n);
    if let Some(parent) = dst.parent() {
        if !parent.is_dir() {
            let err = format!("{} is not a directory", parent.display());
            audit_files("rename", &from_n, &Err(err.clone()), ctx.dry_run);
            return Err(anyhow!(err));
        }
    }
    if fs::symlink_metadata(dst).is_ok() {
        let err = format!("{} already exists", to_n);
        audit_files("rename", &from_n, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would move {} -> {}", from_n, to_n));
        audit_files("rename", &from_n, &Ok(()), true);
        return Ok(format!("[dry-run] would move {} -> {}", from_n, to_n));
    }
    let res = fs::rename(src, dst).map_err(|e| e.to_string()).map(|_| ());
    audit_files("rename", &from_n, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Moved {} -> {}", from_n, to_n))
}

pub fn delete_path(ctx: &mut Ctx, path: &str, recursive: bool) -> Result<String> {
    let normalized = validate_abs_path(path).map_err(|e| anyhow!(e))?;
    if is_protected_path(&normalized) {
        let err = format!("refusing to delete protected path '{}'", normalized);
        audit_files("delete", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let target = Path::new(&normalized);
    let meta = fs::symlink_metadata(target).map_err(|e| {
        let msg = format!("cannot access {}: {}", normalized, e);
        audit_files("delete", &normalized, &Err(msg.clone()), ctx.dry_run);
        anyhow!(msg)
    })?;
    if meta.is_dir() && !meta.file_type().is_symlink() && !recursive {
        let err = format!(
            "refusing to delete directory {} without recursive confirmation",
            normalized
        );
        audit_files("delete", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would delete {}", normalized));
        audit_files("delete", &normalized, &Ok(()), true);
        return Ok(format!("[dry-run] would delete {}", normalized));
    }
    let res = if meta.is_dir() && !meta.file_type().is_symlink() {
        fs::remove_dir_all(target)
            .map_err(|e| e.to_string())
            .map(|_| ())
    } else {
        fs::remove_file(target)
            .map_err(|e| e.to_string())
            .map(|_| ())
    };
    audit_files("delete", &normalized, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Deleted {}", normalized))
}

/// Strict octal mode validation (`0000..=7777`, 3 or 4 octal digits).
pub fn parse_chmod_mode(raw: &str) -> Result<u32, String> {
    let raw = raw.trim();
    if raw.len() < 3 || raw.len() > 4 || !raw.chars().all(|c| ('0'..='7').contains(&c)) {
        return Err(format!(
            "invalid mode '{}': use 3 or 4 octal digits (0000-7777)",
            raw
        ));
    }
    let mode = u32::from_str_radix(raw, 8).map_err(|_| format!("invalid octal mode '{}'", raw))?;
    if mode > 0o7777 {
        return Err(format!("mode '{}' is outside 0000-7777", raw));
    }
    Ok(mode)
}

pub fn chmod_path(ctx: &mut Ctx, path: &str, mode_raw: &str) -> Result<String> {
    let normalized = validate_abs_path(path).map_err(|e| anyhow!(e))?;
    let mode = parse_chmod_mode(mode_raw).map_err(|e| anyhow!(e))?;
    if is_protected_path(&normalized) {
        let err = format!("refusing to chmod protected path '{}'", normalized);
        audit_files("chmod", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let target = Path::new(&normalized);
    if fs::symlink_metadata(target).is_err() {
        let err = format!("{} does not exist", normalized);
        audit_files("chmod", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would chmod {:04o} {}",
            mode, normalized
        ));
        audit_files("chmod", &normalized, &Ok(()), true);
        return Ok(format!("[dry-run] would chmod {:04o} {}", mode, normalized));
    }
    let res = fs::set_permissions(target, fs::Permissions::from_mode(mode))
        .map_err(|e| e.to_string())
        .map(|_| ());
    audit_files("chmod", &normalized, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Changed mode of {} to {:04o}", normalized, mode))
}

/// Resolve `user[:group]` against `/etc/passwd` and `/etc/group` contents.
pub fn resolve_chown(spec: &str, passwd: &str, group: &str) -> Result<(u32, u32), String> {
    let spec = spec.trim();
    if spec.is_empty() || spec.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("invalid owner specification".into());
    }
    let (user, group_name) = match spec.split_once(':') {
        Some((u, g)) => (u.trim(), Some(g.trim())),
        None => (spec, None),
    };
    if user.is_empty() {
        return Err("owner user is required".into());
    }
    let mut uid = None;
    let mut primary_gid = None;
    for line in passwd.lines() {
        let cols: Vec<&str> = line.split(':').collect();
        if cols.len() >= 4 && cols[0] == user {
            uid = cols[2].parse::<u32>().ok();
            primary_gid = cols[3].parse::<u32>().ok();
            break;
        }
    }
    let uid = uid.ok_or_else(|| format!("user '{}' does not exist", user))?;
    let gid = match group_name {
        Some(name) if !name.is_empty() => {
            let mut found = None;
            for line in group.lines() {
                let cols: Vec<&str> = line.split(':').collect();
                if cols.len() >= 3 && cols[0] == name {
                    found = cols[2].parse::<u32>().ok();
                    break;
                }
            }
            found.ok_or_else(|| format!("group '{}' does not exist", name))?
        }
        _ => primary_gid.unwrap_or(uid),
    };
    Ok((uid, gid))
}

pub fn chown_path(ctx: &mut Ctx, path: &str, spec: &str) -> Result<String> {
    let normalized = validate_abs_path(path).map_err(|e| anyhow!(e))?;
    if is_protected_path(&normalized) {
        let err = format!("refusing to chown protected path '{}'", normalized);
        audit_files("chown", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let group = fs::read_to_string("/etc/group").unwrap_or_default();
    let (uid, gid) = resolve_chown(spec, &passwd, &group).map_err(|e| anyhow!(e))?;
    let target = Path::new(&normalized);
    if fs::symlink_metadata(target).is_err() {
        let err = format!("{} does not exist", normalized);
        audit_files("chown", &normalized, &Err(err.clone()), ctx.dry_run);
        return Err(anyhow!(err));
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would chown {}:{} {}",
            uid, gid, normalized
        ));
        audit_files("chown", &normalized, &Ok(()), true);
        return Ok(format!(
            "[dry-run] would chown {}:{} {}",
            uid, gid, normalized
        ));
    }
    let c_path =
        std::ffi::CString::new(normalized.as_bytes()).map_err(|e| anyhow!(e.to_string()))?;
    let rc = unsafe { libc::chown(c_path.as_ptr(), uid, gid) };
    let res = if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    };
    audit_files("chown", &normalized, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!(
        "Changed owner of {} to {}:{}",
        normalized, uid, gid
    ))
}

/// Create a `.tar.gz` archive from a file or directory.
pub fn archive_tar_gz_raw(src: &str, dest: &str) -> Result<(), String> {
    let src = Path::new(src.trim());
    let dest = Path::new(dest.trim());
    if src.as_os_str().is_empty() || !src.exists() {
        return Err(format!("{} does not exist", src.display()));
    }
    let meta = fs::symlink_metadata(src).map_err(|e| e.to_string())?;
    let name = src
        .file_name()
        .ok_or_else(|| "refusing to archive '/'".to_string())?;
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(format!("{} is not a directory", parent.display()));
        }
    }
    let file = fs::File::create(dest).map_err(|e| e.to_string())?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(encoder);
    if meta.is_dir() {
        builder
            .append_dir_all(name, src)
            .map_err(|e| e.to_string())?;
    } else {
        builder
            .append_path_with_name(src, name)
            .map_err(|e| e.to_string())?;
    }
    let encoder = builder.into_inner().map_err(|e| e.to_string())?;
    encoder.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// Reject absolute paths, `..` components and empty member names.
pub fn validate_tar_member_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("empty archive member path".into());
    }
    if path.is_absolute() {
        return Err(format!(
            "unsafe archive member (absolute path): {}",
            path.display()
        ));
    }
    for component in path.components() {
        match component {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "unsafe archive member (path traversal): {}",
                    path.display()
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Extract a `.tar.gz` with a strict zip-slip guard on every member path.
pub fn extract_tar_gz_raw(archive: &str, dest_dir: &str) -> Result<usize, String> {
    let file = fs::File::open(archive.trim()).map_err(|e| format!("cannot open archive: {}", e))?;
    let decoder = GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    fs::create_dir_all(dest_dir).map_err(|e| format!("cannot create {}: {}", dest_dir, e))?;
    let entries = tar.entries().map_err(|e| e.to_string())?;
    let mut count = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        validate_tar_member_path(&path)?;
        if let Ok(Some(link)) = entry.link_name() {
            validate_tar_member_path(&link)?;
        }
        let unpacked = entry.unpack_in(dest_dir).map_err(|e| e.to_string())?;
        if !unpacked {
            return Err(format!(
                "refusing to extract unsafe archive member {}",
                path.display()
            ));
        }
        count += 1;
    }
    Ok(count)
}

pub fn archive_tar_gz(ctx: &mut Ctx, src: &str, dest: &str) -> Result<String> {
    if src.trim().is_empty() || dest.trim().is_empty() {
        return Err(anyhow!("source and destination are required"));
    }
    if ctx.dry_run {
        audit_files("archive", src, &Ok(()), true);
        return Ok(format!("[dry-run] would archive {} -> {}", src, dest));
    }
    let res = archive_tar_gz_raw(src, dest);
    audit_files("archive", src, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Archived {} -> {}", src, dest))
}

pub fn extract_tar_gz(ctx: &mut Ctx, archive: &str, dest_dir: &str) -> Result<String> {
    if archive.trim().is_empty() || dest_dir.trim().is_empty() {
        return Err(anyhow!("archive and destination are required"));
    }
    if ctx.dry_run {
        // Still validate member paths in dry-run so unsafe archives are refused.
        if let Ok(()) = validate_archive_members(archive) {
            audit_files("extract", archive, &Ok(()), true);
            return Ok(format!(
                "[dry-run] would extract {} into {}",
                archive, dest_dir
            ));
        }
        let res = validate_archive_members(archive);
        audit_files("extract", archive, &res, true);
        return Err(anyhow!(res.unwrap_err()));
    }
    let res = extract_tar_gz_raw(archive, dest_dir).map(|_| ());
    audit_files("extract", archive, &res, false);
    res.map_err(|e| anyhow!(e))?;
    Ok(format!("Extracted {} into {}", archive, dest_dir))
}

fn validate_archive_members(archive: &str) -> Result<(), String> {
    let file = fs::File::open(archive.trim()).map_err(|e| format!("cannot open archive: {}", e))?;
    let decoder = GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    let entries = tar.entries().map_err(|e| e.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        validate_tar_member_path(&path)?;
        if let Ok(Some(link)) = entry.link_name() {
            validate_tar_member_path(&link)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "temper-files-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn protected_paths_are_normalized_and_refused() {
        for path in [
            "/",
            "/etc",
            "/etc/",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/boot",
            "/proc",
            "/sys",
            "/dev",
            "/var",
            "/root",
            "/home",
            "/etc/../etc",
            "//etc//",
        ] {
            assert!(is_protected_path(path), "{} should be protected", path);
        }
        assert!(!is_protected_path("/tmp/example"));
        assert!(!is_protected_path("/etc/nginx/nginx.conf"));
        assert!(is_protected_path(""));
        assert_eq!(normalize_path("/tmp/../etc//x"), "/etc/x");
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(delete_path(&mut ctx, "/etc", true).is_err());
        assert!(rename_path(&mut ctx, "/", "/tmp/moved").is_err());
    }

    #[test]
    fn chmod_mode_validation_is_strict_octal() {
        assert_eq!(parse_chmod_mode("644"), Ok(0o644));
        assert_eq!(parse_chmod_mode("0644"), Ok(0o644));
        assert_eq!(parse_chmod_mode("4755"), Ok(0o4755));
        assert_eq!(parse_chmod_mode("0000"), Ok(0));
        assert_eq!(parse_chmod_mode("7777"), Ok(0o7777));
        assert!(parse_chmod_mode("888").is_err());
        assert!(parse_chmod_mode("10000").is_err());
        assert!(parse_chmod_mode("64").is_err());
        assert!(parse_chmod_mode("-644").is_err());
        assert!(parse_chmod_mode("644 ").is_ok());
        assert!(parse_chmod_mode("rwx").is_err());
    }

    #[test]
    fn read_text_file_rejects_binary_nul_and_oversized_files() {
        let dir = temp_dir("read");
        let text = dir.join("text.txt");
        fs::write(&text, "hello world\n").unwrap();
        assert_eq!(
            read_text_file(text.to_str().unwrap()).unwrap(),
            "hello world\n"
        );
        let binary = dir.join("bin.dat");
        fs::write(&binary, b"abc\0def").unwrap();
        assert!(read_text_file(binary.to_str().unwrap()).is_err());
        let big = dir.join("big.txt");
        fs::write(&big, vec![b'a'; (MAX_TEXT_FILE + 16) as usize]).unwrap();
        assert!(read_text_file(big.to_str().unwrap()).is_err());
        let utf8 = dir.join("bad.bin");
        fs::write(&utf8, b"\xff\xfe\xfa").unwrap();
        assert!(read_text_file(utf8.to_str().unwrap()).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_and_extract_roundtrip_and_traversal_is_rejected() {
        let dir = temp_dir("tar");
        let src = dir.join("payload");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("nested").join("data.txt"), "roundtrip-data\n").unwrap();
        let archive = dir.join("payload.tar.gz");
        archive_tar_gz_raw(src.to_str().unwrap(), archive.to_str().unwrap()).unwrap();
        assert!(archive.exists());
        let out = dir.join("out");
        let count = extract_tar_gz_raw(archive.to_str().unwrap(), out.to_str().unwrap()).unwrap();
        assert!(count >= 2);
        let extracted = out.join("payload").join("nested").join("data.txt");
        assert_eq!(fs::read_to_string(&extracted).unwrap(), "roundtrip-data\n");

        // Build a malicious archive containing `../evil.txt`.
        let evil_tar = dir.join("evil.tar.gz");
        let file = fs::File::create(&evil_tar).unwrap();
        let enc = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(enc);
        let data = b"evil";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        {
            let gnu = header.as_gnu_mut().unwrap();
            let name = b"../evil.txt";
            gnu.name[..name.len()].copy_from_slice(name);
        }
        header.set_cksum();
        builder.append(&header, &data[..]).unwrap();
        let enc = builder.into_inner().unwrap();
        enc.finish().unwrap();

        let evil_out = dir.join("evil_out");
        fs::create_dir_all(&evil_out).unwrap();
        let res = extract_tar_gz_raw(evil_tar.to_str().unwrap(), evil_out.to_str().unwrap());
        assert!(res.is_err());
        assert!(!evil_out.join("evil.txt").exists());
        assert!(!dir.join("evil.txt").exists());

        // Dry-run ctx still validates unsafe archives and refuses extraction.
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(extract_tar_gz(
            &mut ctx,
            evil_tar.to_str().unwrap(),
            evil_out.to_str().unwrap()
        )
        .is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn chown_resolution_checks_passwd_and_group() {
        let passwd =
            "root:x:0:0:root:/root:/bin/bash\nwww:x:33:33:www:/var/www:/usr/sbin/nologin\n";
        let group = "root:x:0:\nwww:x:33:\nwheel:x:10:root\n";
        assert_eq!(resolve_chown("root", passwd, group), Ok((0, 0)));
        assert_eq!(resolve_chown("www:wheel", passwd, group), Ok((33, 10)));
        assert_eq!(resolve_chown("www", passwd, group), Ok((33, 33)));
        assert!(resolve_chown("ghost", passwd, group).is_err());
        assert!(resolve_chown("www:ghost", passwd, group).is_err());
        assert!(resolve_chown("", passwd, group).is_err());
        assert!(resolve_chown("bad user", passwd, group).is_err());
    }
}
