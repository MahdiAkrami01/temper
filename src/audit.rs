// SPDX-License-Identifier: AGPL-3.0-or-later

//! Compact JSONL audit trail for every state-changing action temper performs.

use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_AUDIT_PATH: &str = "/var/lib/temper/audit.jsonl";

/// Rotate once the trail reaches this size so a long-lived server cannot fill
/// its disk with audit lines. The previous file is kept as `audit.jsonl.1`.
pub const MAX_AUDIT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditRecord {
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detail: String,
}

impl AuditRecord {
    pub fn new(
        category: impl Into<String>,
        action: impl Into<String>,
        target: impl Into<String>,
        success: bool,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            timestamp: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            category: category.into(),
            action: action.into(),
            target: target.into(),
            status: if success { "Success" } else { "Failed" }.to_string(),
            detail: detail.into(),
        }
    }
}

pub fn default_path() -> PathBuf {
    PathBuf::from(
        std::env::var("TEMPER_AUDIT_FILE").unwrap_or_else(|_| DEFAULT_AUDIT_PATH.to_string()),
    )
}

/// Append one record. Never fails the caller: audit logging is best effort.
pub fn append_to(path: &Path, record: &AuditRecord) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    rotate_if_large(path)?;
    let line = serde_json::to_string(record).unwrap_or_else(|_| "{}".to_string());
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    // The mode above only applies to a new file; tighten an existing one.
    let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    writeln!(file, "{}", line)
}

fn rotate_if_large(path: &Path) -> std::io::Result<()> {
    let Ok(meta) = fs::metadata(path) else {
        return Ok(());
    };
    if meta.len() < MAX_AUDIT_BYTES {
        return Ok(());
    }
    let old = path.with_extension("jsonl.1");
    let _ = fs::remove_file(&old);
    fs::rename(path, &old)
}

pub fn append(
    category: impl Into<String>,
    action: impl Into<String>,
    target: impl Into<String>,
    success: bool,
    detail: impl Into<String>,
) {
    let record = AuditRecord::new(category, action, target, success, detail);
    let _ = append_to(&default_path(), &record);
}

pub fn read_from(path: &Path, limit: usize) -> Vec<AuditRecord> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let mut out: Vec<AuditRecord> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<AuditRecord>(l).ok())
        .collect();
    if limit > 0 && out.len() > limit {
        out = out.split_off(out.len() - limit);
    }
    out.reverse(); // newest first
    out
}

pub fn read(limit: usize) -> Vec<AuditRecord> {
    read_from(&default_path(), limit)
}

#[allow(dead_code)]
pub fn clear_from(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        fs::write(path, b"")
    } else {
        Ok(())
    }
}

#[allow(dead_code)]
pub fn clear() -> std::io::Result<()> {
    clear_from(&default_path())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    All,
    Success,
    Failed,
}

impl StatusFilter {
    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => "All",
            StatusFilter::Success => "Success",
            StatusFilter::Failed => "Failed",
        }
    }
    pub fn next(self) -> Self {
        match self {
            StatusFilter::All => StatusFilter::Success,
            StatusFilter::Success => StatusFilter::Failed,
            StatusFilter::Failed => StatusFilter::All,
        }
    }
}

pub fn filter<'a>(
    records: &'a [AuditRecord],
    query: &str,
    status: StatusFilter,
) -> Vec<&'a AuditRecord> {
    let q = query.trim().to_ascii_lowercase();
    records
        .iter()
        .filter(|r| match status {
            StatusFilter::All => true,
            StatusFilter::Success => r.status.eq_ignore_ascii_case("success"),
            StatusFilter::Failed => r.status.eq_ignore_ascii_case("failed"),
        })
        .filter(|r| {
            q.is_empty()
                || r.category.to_ascii_lowercase().contains(&q)
                || r.action.to_ascii_lowercase().contains(&q)
                || r.target.to_ascii_lowercase().contains(&q)
                || r.detail.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("temper-audit-{}-{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("audit.jsonl")
    }

    #[test]
    fn audit_file_is_root_only_and_rotates() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("permissions");
        // A pre-existing world-readable file is tightened on the next append.
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        append_to(
            &path,
            &AuditRecord::new("ssh", "ban", "1.2.3.4", true, "ok"),
        )
        .unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Oversized trails are rotated to audit.jsonl.1 and start fresh.
        fs::write(&path, vec![b'x'; MAX_AUDIT_BYTES as usize + 1]).unwrap();
        append_to(
            &path,
            &AuditRecord::new("ssh", "ban", "5.6.7.8", true, "ok"),
        )
        .unwrap();
        let rotated = path.with_extension("jsonl.1");
        assert!(rotated.exists(), "old trail not rotated");
        assert!(fs::metadata(&path).unwrap().len() < MAX_AUDIT_BYTES);
        assert_eq!(read_from(&path, 0).len(), 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn jsonl_roundtrip_and_filter() {
        let path = temp_path("roundtrip");
        append_to(
            &path,
            &AuditRecord::new("firewall", "add-port", "443/tcp", true, "allow"),
        )
        .unwrap();
        append_to(
            &path,
            &AuditRecord::new("ssh", "ban", "1.2.3.4", false, "fail2ban missing"),
        )
        .unwrap();
        let rows = read_from(&path, 0);
        assert_eq!(rows.len(), 2);
        // newest first
        assert_eq!(rows[0].action, "ban");
        assert_eq!(rows[1].status, "Success");
        let failed = filter(&rows, "", StatusFilter::Failed);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].target, "1.2.3.4");
        let search = filter(&rows, "443", StatusFilter::All);
        assert_eq!(search.len(), 1);
        clear_from(&path).unwrap();
        assert!(read_from(&path, 0).is_empty());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
