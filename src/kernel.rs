// SPDX-License-Identifier: AGPL-3.0-or-later

//! Kernel tuning backend for the `SYSTEM > Kernel` view
//! (`Sysctl | Modules | Tuned & Limits`). All writes honor `--dry-run` and are audited.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const SYSCTL_FILE: &str = "/etc/sysctl.d/99-temper-kernel.conf";

const JOURNALD_DROPIN: &str = "/etc/systemd/journald.conf.d/99-temper.conf";
const SYSTEM_NOFILE_DROPIN: &str = "/etc/systemd/system.conf.d/99-temper.conf";
const LIMITS_NOFILE_DROPIN: &str = "/etc/security/limits.d/99-temper.conf";
const TUNED_MAX_INCLUDE_DEPTH: usize = 8;

/// Curated high-value server sysctl keys (BBR/FQ, queues, SYN flood, routing,
/// memory writeback, file/inotify limits).
pub const CURATED_SYSCTL_KEYS: &[&str] = &[
    "net.ipv4.tcp_congestion_control",
    "net.core.default_qdisc",
    "net.core.somaxconn",
    "net.core.netdev_max_backlog",
    "net.ipv4.tcp_max_syn_backlog",
    "net.ipv4.tcp_fastopen",
    "net.ipv4.tcp_tw_reuse",
    "net.ipv4.tcp_syncookies",
    "net.ipv4.ip_forward",
    "net.ipv4.ip_unprivileged_port_start",
    "net.ipv4.conf.all.rp_filter",
    "vm.swappiness",
    "vm.vfs_cache_pressure",
    "vm.dirty_ratio",
    "vm.dirty_background_ratio",
    "fs.file-max",
    "fs.inotify.max_user_watches",
    "fs.inotify.max_user_instances",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SysctlMeta {
    pub default_val: &'static str,
    pub recommended: &'static str,
    pub desc: &'static str,
}

pub const SYSCTL_META: &[(&str, SysctlMeta)] = &[
    (
        "net.ipv4.tcp_congestion_control",
        SysctlMeta {
            default_val: "cubic",
            recommended: "bbr",
            desc: "TCP congestion-control algorithm; BBR improves throughput on lossy links",
        },
    ),
    (
        "net.core.default_qdisc",
        SysctlMeta {
            default_val: "fq_codel",
            recommended: "fq",
            desc: "Default queueing discipline; fq pairs with BBR pacing",
        },
    ),
    (
        "net.core.somaxconn",
        SysctlMeta {
            default_val: "4096",
            recommended: "4096",
            desc: "Maximum listen backlog for pending socket connections",
        },
    ),
    (
        "net.core.netdev_max_backlog",
        SysctlMeta {
            default_val: "1000",
            recommended: "16384",
            desc: "Maximum packets queued per CPU on network input",
        },
    ),
    (
        "net.ipv4.tcp_max_syn_backlog",
        SysctlMeta {
            default_val: "1024",
            recommended: "8192",
            desc: "Maximum queued SYN requests awaiting acknowledgement",
        },
    ),
    (
        "net.ipv4.tcp_fastopen",
        SysctlMeta {
            default_val: "1",
            recommended: "3",
            desc: "TCP Fast Open: 1 client, 2 server, 3 client and server",
        },
    ),
    (
        "net.ipv4.tcp_tw_reuse",
        SysctlMeta {
            default_val: "2",
            recommended: "1",
            desc: "Reuse TIME_WAIT sockets: 2 loopback only, 1 all connections, 0 off",
        },
    ),
    (
        "net.ipv4.tcp_syncookies",
        SysctlMeta {
            default_val: "1",
            recommended: "1",
            desc: "SYN cookie protection against SYN flood exhaustion",
        },
    ),
    (
        "net.ipv4.ip_forward",
        SysctlMeta {
            default_val: "0",
            recommended: "0",
            desc: "Enable IPv4 forwarding (needed for VPNs, containers and routing)",
        },
    ),
    (
        "net.ipv4.ip_unprivileged_port_start",
        SysctlMeta {
            default_val: "1024",
            recommended: "0",
            desc: "Lowest port unprivileged users may bind; 0 permits rootless containers",
        },
    ),
    (
        "net.ipv4.conf.all.rp_filter",
        SysctlMeta {
            default_val: "0",
            recommended: "2",
            desc: "Reverse-path filtering: 2 loose mode, 1 strict mode, 0 disabled",
        },
    ),
    (
        "vm.swappiness",
        SysctlMeta {
            default_val: "60",
            recommended: "10",
            desc: "Kernel tendency to swap anonymous pages; lower keeps memory resident",
        },
    ),
    (
        "vm.vfs_cache_pressure",
        SysctlMeta {
            default_val: "100",
            recommended: "50",
            desc: "Tendency to reclaim dentry and inode caches; lower keeps caches longer",
        },
    ),
    (
        "vm.dirty_ratio",
        SysctlMeta {
            default_val: "20",
            recommended: "10",
            desc: "Maximum dirty page-cache percentage before synchronous writeback",
        },
    ),
    (
        "vm.dirty_background_ratio",
        SysctlMeta {
            default_val: "10",
            recommended: "5",
            desc: "Dirty page-cache percentage that starts background writeback",
        },
    ),
    (
        "fs.file-max",
        SysctlMeta {
            default_val: "1048576",
            recommended: "2097152",
            desc: "System-wide maximum number of open file descriptors",
        },
    ),
    (
        "fs.inotify.max_user_watches",
        SysctlMeta {
            default_val: "8192",
            recommended: "524288",
            desc: "Maximum inotify watches per user (dev servers, editors, containers)",
        },
    ),
    (
        "fs.inotify.max_user_instances",
        SysctlMeta {
            default_val: "128",
            recommended: "1024",
            desc: "Maximum inotify instances per user (containers and build tools)",
        },
    ),
];

pub fn lookup_sysctl_meta(key: &str) -> Option<&'static SysctlMeta> {
    SYSCTL_META
        .iter()
        .find(|(name, _)| *name == key.trim())
        .map(|(_, meta)| meta)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SysctlRow {
    pub key: String,
    pub value: String,
    pub persisted: String,
    pub default_val: String,
    pub recommended: String,
    pub desc: String,
    pub tuned_owner: String,
}

impl SysctlRow {
    /// True when tuned manages this key while temper also persists it.
    pub fn has_tuned_conflict(&self) -> bool {
        !self.tuned_owner.trim().is_empty() && !self.persisted.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SysctlSnapshot {
    pub rows: Vec<SysctlRow>,
    pub active_tuned: String,
    pub tuned_sysctl_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TunedSysctl {
    pub key: String,
    pub value: String,
    pub owner: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModuleRow {
    pub name: String,
    pub size: u64,
    pub used_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LimitsSnapshot {
    pub tuned: String,
    pub tuned_installed: bool,
    pub tuned_service_active: bool,
    pub tuned_available: Vec<String>,
    pub tuned_custom_path: String,
    pub tuned_custom_exists: bool,
    pub tuned_sysctl_count: usize,
    /// `/proc/sys/net/ipv4/tcp_congestion_control` is `bbr`.
    pub bbr_active: bool,
    pub osrelease: String,
    pub cmdline: String,
    pub journald_max_use: String,
    pub journald_max_retention: String,
    pub nofile_system: String,
    pub nofile_limits: String,
    pub limits: Vec<(String, String)>,
}

pub fn validate_sysctl_key(key: &str) -> Result<(), String> {
    if key.chars().any(|c| c.is_control()) {
        return Err("invalid sysctl key: contains control characters".into());
    }
    let key = key.trim();
    if key.is_empty()
        || key.len() > 128
        || key.starts_with('.')
        || !key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'))
    {
        return Err(format!("invalid sysctl key '{}'", key));
    }
    Ok(())
}

pub fn validate_sysctl_value(value: &str) -> Result<(), String> {
    if value
        .chars()
        .any(|c| c.is_control() || c == '\n' || c == '\r')
    {
        return Err(
            "sysctl value must be a non-empty single line without control characters".into(),
        );
    }
    let value = value.trim();
    if value.is_empty() || value.len() > 255 {
        return Err(
            "sysctl value must be a non-empty single line without control characters".into(),
        );
    }
    Ok(())
}

pub fn validate_sysctl_pair(key: &str, value: &str) -> Result<(), String> {
    validate_sysctl_key(key)?;
    validate_sysctl_value(value)
}

pub fn validate_module_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 128
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!("invalid module name '{}'", name));
    }
    Ok(())
}

/// Parse `key = value` (or `key=value`) sysctl configuration lines.
pub fn parse_sysctl_conf(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let line = line.strip_prefix('-').unwrap_or(line).trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        out.push((key.to_string(), value.trim().to_string()));
    }
    out
}

/// Update or append one key while keeping untouched lines and comments
/// byte-for-byte intact.
pub fn upsert_sysctl_conf(text: &str, key: &str, value: &str) -> String {
    let key = key.trim();
    let value = value.trim();
    let trailing = text.ends_with('\n') || text.is_empty();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut replaced = false;
    for line in lines.iter_mut() {
        let body = line.split('#').next().unwrap_or("").trim();
        let body = body.strip_prefix('-').unwrap_or(body).trim();
        if let Some((k, _)) = body.split_once('=') {
            if k.trim() == key {
                *line = format!("{} = {}", key, value);
                replaced = true;
            }
        }
    }
    if !replaced {
        lines.push(format!("{} = {}", key, value));
    }
    let mut out = lines.join("\n");
    if trailing {
        out.push('\n');
    }
    out
}

fn proc_value(key: &str) -> Option<String> {
    let path = format!("/proc/sys/{}", key.replace('.', "/"));
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().replace('\t', " "))
}

fn sysctl_row(
    key: &str,
    persisted: &HashMap<String, String>,
    tuned: &HashMap<String, TunedSysctl>,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> SysctlRow {
    let persisted_val = persisted.get(key).cloned().unwrap_or_default();
    let tuned_row = tuned.get(key);
    let tuned_val = tuned_row.map(|t| t.value.clone()).unwrap_or_default();
    let value = match lookup(key) {
        Some(live) => live,
        None if !persisted_val.is_empty() => persisted_val.clone(),
        None if !tuned_val.is_empty() => tuned_val,
        None => "unknown".to_string(),
    };
    let meta = lookup_sysctl_meta(key).copied().unwrap_or_default();
    SysctlRow {
        key: key.to_string(),
        value,
        persisted: persisted_val,
        default_val: meta.default_val.to_string(),
        recommended: meta.recommended.to_string(),
        desc: meta.desc.to_string(),
        tuned_owner: tuned_row.map(|t| t.owner.clone()).unwrap_or_default(),
    }
}

/// Build sysctl rows from curated keys followed by any extra persisted/tuned
/// keys (sorted, deduplicated), using `lookup` for live values.
pub fn collect_sysctl_with_tuned(
    conf: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    active_tuned: &str,
    tuned_rows: &[TunedSysctl],
) -> Vec<SysctlRow> {
    let _ = active_tuned;
    let persisted: HashMap<String, String> = parse_sysctl_conf(conf).into_iter().collect();
    let tuned: HashMap<String, TunedSysctl> = tuned_rows
        .iter()
        .map(|row| (row.key.clone(), row.clone()))
        .collect();
    let mut out: Vec<SysctlRow> = CURATED_SYSCTL_KEYS
        .iter()
        .map(|key| sysctl_row(key, &persisted, &tuned, lookup))
        .collect();
    let mut extra: Vec<String> = persisted
        .keys()
        .chain(tuned.keys())
        .filter(|key| !CURATED_SYSCTL_KEYS.contains(&key.as_str()))
        .cloned()
        .collect();
    extra.sort();
    extra.dedup();
    for key in extra {
        out.push(sysctl_row(&key, &persisted, &tuned, lookup));
    }
    out
}

/// Build rows without a tuned profile (used by tests and callers without tuned).
#[cfg(test)]
pub fn collect_sysctl_with(conf: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<SysctlRow> {
    collect_sysctl_with_tuned(conf, lookup, "", &[])
}

pub fn sysctl_snapshot_with(
    conf: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    active_tuned: &str,
    tuned_rows: &[TunedSysctl],
) -> SysctlSnapshot {
    SysctlSnapshot {
        rows: collect_sysctl_with_tuned(conf, lookup, active_tuned, tuned_rows),
        active_tuned: active_tuned.to_string(),
        tuned_sysctl_count: tuned_rows.len(),
    }
}

/// Collect curated sysctl rows plus tuned ownership and extra persisted keys
/// from `/proc/sys` and the temper persistence file. Runs file reads and
/// tuned queries: call on a worker thread.
pub fn collect_sysctl() -> SysctlSnapshot {
    let conf = fs::read_to_string(SYSCTL_FILE).unwrap_or_default();
    let active = parse_active_tuned_profile(&tuned_profile());
    let tuned_rows = if active.is_empty() {
        Vec::new()
    } else {
        collect_tuned_sysctl_live(&active)
    };
    sysctl_snapshot_with(&conf, &|key| proc_value(key), &active, &tuned_rows)
}

/// Apply a sysctl value live (`sysctl -w key=value`) and persist it into
/// `/etc/sysctl.d/99-temper-kernel.conf` (mode 0644).
pub fn apply_sysctl(ctx: &mut Ctx, key: &str, value: &str) -> Result<String> {
    let key = key.trim();
    let value = value.trim();
    validate_sysctl_key(key).map_err(|e| anyhow!(e))?;
    validate_sysctl_value(value).map_err(|e| anyhow!(e))?;
    let assignment = format!("{}={}", key, value);
    let result = ctx.run_cmd(
        &format!("Set sysctl {}", assignment),
        &["sysctl", "-w", assignment.as_str()],
    );
    if let Err(e) = &result {
        audit::append("kernel", "sysctl", key, false, e.to_string());
        return Err(anyhow!(e.to_string()));
    }
    let existing = fs::read_to_string(SYSCTL_FILE).unwrap_or_default();
    let content = upsert_sysctl_conf(&existing, key, value);
    ctx.write_config_file(SYSCTL_FILE, 0o644, &content);
    audit::append(
        "kernel",
        "sysctl",
        key,
        true,
        if ctx.dry_run {
            format!("dry-run value {}", value)
        } else {
            format!("value {}", value)
        },
    );
    Ok(if ctx.dry_run {
        format!("[dry-run] would set {}={}", key, value)
    } else {
        format!("Applied {}={}", key, value)
    })
}

/// Curated multi-key sysctl presets surfaced by `[P] Presets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SysctlPreset {
    pub id: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
    pub values: &'static [(&'static str, &'static str)],
}

pub const SYSCTL_PRESETS: &[SysctlPreset] = &[
    SysctlPreset {
        id: "web",
        title: "Web server",
        desc: "High connection queues, fast open, syncookies and inotify headroom",
        values: &[
            ("net.core.somaxconn", "4096"),
            ("net.core.netdev_max_backlog", "16384"),
            ("net.ipv4.tcp_max_syn_backlog", "8192"),
            ("net.ipv4.tcp_fastopen", "3"),
            ("net.ipv4.tcp_tw_reuse", "1"),
            ("net.ipv4.tcp_syncookies", "1"),
            ("fs.file-max", "2097152"),
            ("fs.inotify.max_user_watches", "524288"),
            ("fs.inotify.max_user_instances", "1024"),
        ],
    },
    SysctlPreset {
        id: "containers",
        title: "Containers",
        desc: "Forwarding, unprivileged port binding, queues and inotify for Docker/Podman",
        values: &[
            ("net.ipv4.ip_forward", "1"),
            ("net.ipv4.ip_unprivileged_port_start", "0"),
            ("net.core.somaxconn", "4096"),
            ("net.core.netdev_max_backlog", "16384"),
            ("net.ipv4.tcp_max_syn_backlog", "8192"),
            ("fs.inotify.max_user_watches", "524288"),
            ("fs.inotify.max_user_instances", "1024"),
            ("fs.file-max", "2097152"),
        ],
    },
    SysctlPreset {
        id: "zram",
        title: "ZRAM swap",
        desc: "Prefer compressed RAM swap with lower cache/writeback pressure",
        values: &[
            ("vm.swappiness", "180"),
            ("vm.vfs_cache_pressure", "50"),
            ("vm.dirty_background_ratio", "5"),
            ("vm.dirty_ratio", "10"),
        ],
    },
    SysctlPreset {
        id: "disk-swap",
        title: "Disk swap",
        desc: "Conservative swappiness and writeback ratios for disk-backed swap",
        values: &[
            ("vm.swappiness", "60"),
            ("vm.vfs_cache_pressure", "50"),
            ("vm.dirty_background_ratio", "5"),
            ("vm.dirty_ratio", "10"),
        ],
    },
    SysctlPreset {
        id: "hardening",
        title: "Network hardening",
        desc: "SYN cookies, loose reverse-path filtering, conservative TIME_WAIT reuse",
        values: &[
            ("net.ipv4.tcp_syncookies", "1"),
            ("net.ipv4.conf.all.rp_filter", "2"),
            ("net.ipv4.tcp_tw_reuse", "2"),
            ("net.ipv4.tcp_fastopen", "1"),
            ("net.ipv4.tcp_max_syn_backlog", "8192"),
            ("net.core.somaxconn", "4096"),
        ],
    },
];

fn tuned_conflict_note(preset: &SysctlPreset, active_tuned: &str) -> String {
    if active_tuned.trim().is_empty() {
        return String::new();
    }
    let tuned = collect_tuned_sysctl_live(active_tuned);
    if tuned.is_empty() {
        return String::new();
    }
    let conflicts: Vec<&str> = preset
        .values
        .iter()
        .filter_map(|(key, _)| tuned.iter().any(|row| row.key == *key).then_some(*key))
        .collect();
    if conflicts.is_empty() {
        return String::new();
    }
    format!(
        "; note: tuned profile '{}' also sets {} key(s): {}",
        active_tuned,
        conflicts.len(),
        conflicts.join(", ")
    )
}

/// Validate and apply a curated sysctl preset: live `sysctl -w` for every key,
/// one atomic mode-0644 drop-in write, dry-run support, audit and a tuned
/// conflict note when the active profile owns any of the keys.
pub fn apply_sysctl_preset(ctx: &mut Ctx, idx: usize) -> Result<String> {
    let preset = SYSCTL_PRESETS
        .get(idx)
        .ok_or_else(|| anyhow!("invalid sysctl preset index {}", idx))?;
    for (key, value) in preset.values {
        validate_sysctl_pair(key, value).map_err(|e| anyhow!(e))?;
    }
    for (key, value) in preset.values {
        let assignment = format!("{}={}", key, value);
        if let Err(e) = ctx.run_cmd(
            &format!("Set sysctl {}", assignment),
            &["sysctl", "-w", assignment.as_str()],
        ) {
            audit::append("kernel", "sysctl-preset", preset.id, false, e.to_string());
            return Err(anyhow!(e.to_string()));
        }
    }
    let existing = fs::read_to_string(SYSCTL_FILE).unwrap_or_default();
    let mut content = existing;
    for (key, value) in preset.values {
        content = upsert_sysctl_conf(&content, key, value);
    }
    ctx.write_config_file(SYSCTL_FILE, 0o644, &content);
    let note = if ctx.dry_run {
        String::new()
    } else {
        let active = parse_active_tuned_profile(&tuned_profile());
        tuned_conflict_note(preset, &active)
    };
    audit::append(
        "kernel",
        "sysctl-preset",
        preset.id,
        true,
        if ctx.dry_run {
            format!("dry-run keys={}{}", preset.values.len(), note)
        } else {
            format!("keys={}{}", preset.values.len(), note)
        },
    );
    Ok(if ctx.dry_run {
        format!(
            "[dry-run] would apply sysctl preset '{}' ({} keys){}",
            preset.title,
            preset.values.len(),
            note
        )
    } else {
        format!(
            "Applied sysctl preset '{}' ({} keys){}",
            preset.title,
            preset.values.len(),
            note
        )
    })
}

/// Parse `/proc/modules` lines (`name size refcount used_by ...`).
pub fn parse_proc_modules(text: &str) -> Vec<ModuleRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let name = parts[0].trim();
        if name.is_empty() {
            continue;
        }
        let size: u64 = parts[1].parse().unwrap_or(0);
        let used_by = parts[3].to_string();
        out.push(ModuleRow {
            name: name.to_string(),
            size,
            used_by,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Read loaded kernel modules from `/proc/modules` on a worker thread.
pub fn collect_modules() -> Vec<ModuleRow> {
    let text = fs::read_to_string("/proc/modules").unwrap_or_default();
    parse_proc_modules(&text)
}

/// Load a validated module with `modprobe <name>`.
pub fn load_module(ctx: &mut Ctx, name: &str) -> Result<String> {
    let name = name.trim();
    validate_module_name(name).map_err(|e| anyhow!(e))?;
    let result = ctx.run_cmd(&format!("Load kernel module {}", name), &["modprobe", name]);
    if let Err(e) = &result {
        audit::append("kernel", "module-load", name, false, e.to_string());
        return Err(anyhow!(e.to_string()));
    }
    audit::append(
        "kernel",
        "module-load",
        name,
        true,
        if ctx.dry_run { "dry-run" } else { "ok" },
    );
    Ok(if ctx.dry_run {
        format!("[dry-run] would load module {}", name)
    } else {
        format!("Loaded module {}", name)
    })
}

pub fn parse_limits_conf(text: &str, source: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 4 {
            continue;
        }
        out.push((
            format!("{} {} {}", parts[0], parts[1], parts[2]),
            format!("{}  ({})", parts[3], source),
        ));
    }
    out
}

/// Parse `tuned-adm active` output into the active profile name.
pub fn parse_active_tuned_profile(text: &str) -> String {
    for raw in text.lines() {
        let line = raw.trim();
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("current active profile:") {
            let _ = rest;
            let offset = "Current active profile:".len();
            return line[offset..].trim().to_string();
        }
    }
    String::new()
}

/// Parse `tuned-adm list` output into ordered, unique profile names.
pub fn parse_tuned_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("available profiles")
            || lower.starts_with("current active")
            || lower.starts_with("profile")
        {
            continue;
        }
        let body = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line)
            .trim();
        let name = body.split_whitespace().next().unwrap_or("");
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        {
            continue;
        }
        if !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// Parse a tuned profile configuration: `(includes, sysctl entries)`.
pub fn parse_tuned_conf(text: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut includes = Vec::new();
    let mut sysctls = Vec::new();
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.split('#').next().unwrap_or("").trim();
        let value = value.trim_matches('"').trim_matches('\'').trim();
        if key.is_empty() {
            continue;
        }
        if section == "main" && key.eq_ignore_ascii_case("include") {
            for part in value.split(',') {
                let part = part.trim();
                if !part.is_empty() {
                    includes.push(part.to_string());
                }
            }
        } else if section == "sysctl" {
            sysctls.push((key.to_string(), value.to_string()));
        }
    }
    (includes, sysctls)
}

pub fn tuned_profile_roots() -> Vec<PathBuf> {
    [
        "/etc/tuned/profiles",
        "/etc/tuned",
        "/usr/lib/tuned/profiles",
        "/usr/lib/tuned",
        "/usr/share/tuned/profiles",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn profile_name_from_path(path: &Path, fallback: &str) -> String {
    if path.file_name().and_then(|s| s.to_str()) == Some("tuned.conf") {
        if let Some(parent) = path.parent() {
            if let Some(name) = parent.file_name().and_then(|s| s.to_str()) {
                return name.to_string();
            }
        }
    }
    if !fallback.trim().is_empty() {
        return fallback.trim().to_string();
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("tuned")
        .to_string()
}

fn resolve_tuned_include(include: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let include = include.trim();
    if include.is_empty() {
        return None;
    }
    let candidate = Path::new(include);
    if candidate.is_absolute() {
        if candidate.is_file() {
            return Some(candidate.to_path_buf());
        }
        let conf = candidate.join("tuned.conf");
        if conf.is_file() {
            return Some(conf);
        }
        return None;
    }
    if include.contains('/') {
        let direct = roots
            .iter()
            .map(|root| root.join(include))
            .find(|p| p.is_file());
        if direct.is_some() {
            return direct;
        }
        let conf = roots
            .iter()
            .map(|root| root.join(include).join("tuned.conf"))
            .find(|p| p.is_file());
        return conf;
    }
    for root in roots {
        let conf = root.join(include).join("tuned.conf");
        if conf.is_file() {
            return Some(conf);
        }
        let flat = root.join(format!("{}.conf", include));
        if flat.is_file() {
            return Some(flat);
        }
    }
    None
}

fn insert_tuned_override(out: &mut Vec<TunedSysctl>, key: String, value: String, owner: &str) {
    if let Some(existing) = out.iter_mut().find(|row| row.key == key) {
        existing.value = value;
        existing.owner = owner.to_string();
    } else {
        out.push(TunedSysctl {
            key,
            value,
            owner: owner.to_string(),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_tuned_profile(
    path: &Path,
    owner: &str,
    roots: &[PathBuf],
    visited: &mut HashSet<PathBuf>,
    depth: usize,
    out: &mut Vec<TunedSysctl>,
) {
    if depth > TUNED_MAX_INCLUDE_DEPTH {
        return;
    }
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canonical) {
        return;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let (includes, sysctls) = parse_tuned_conf(&text);
    if depth < TUNED_MAX_INCLUDE_DEPTH {
        for include in includes {
            if let Some(inc_path) = resolve_tuned_include(&include, roots) {
                let inc_owner = profile_name_from_path(&inc_path, &include);
                collect_tuned_profile(&inc_path, &inc_owner, roots, visited, depth + 1, out);
            }
        }
    }
    for (key, value) in sysctls {
        insert_tuned_override(out, key, value, owner);
    }
}

/// Recursively collect `[sysctl]` entries for `profile` from standard-style
/// tuned roots. Included profiles are applied before the child so child values
/// override parents; include cycles are skipped and recursion is capped at
/// depth 8.
pub fn collect_tuned_sysctl_from_roots(roots: &[PathBuf], profile: &str) -> Vec<TunedSysctl> {
    let profile = profile.trim();
    if profile.is_empty() {
        return Vec::new();
    }
    let Some(path) = resolve_tuned_include(profile, roots) else {
        return Vec::new();
    };
    let mut visited = HashSet::new();
    let mut out = Vec::new();
    let owner = profile_name_from_path(&path, profile);
    collect_tuned_profile(&path, &owner, roots, &mut visited, 0, &mut out);
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

/// Collect sysctls owned by the active tuned profile using the standard tuned
/// root directories.
pub fn collect_tuned_sysctl_live(active_profile: &str) -> Vec<TunedSysctl> {
    if active_profile.trim().is_empty() {
        return Vec::new();
    }
    collect_tuned_sysctl_from_roots(&tuned_profile_roots(), active_profile)
}

fn tuned_profile() -> String {
    if !have("tuned-adm") {
        return "tuned-adm not installed".into();
    }
    match Command::new("tuned-adm").arg("active").output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !stdout.is_empty() {
                stdout
            } else {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !stderr.is_empty() {
                    stderr
                } else {
                    "unavailable".into()
                }
            }
        }
        Err(e) => format!("unavailable: {}", e),
    }
}

fn tuned_service_active() -> bool {
    have("systemctl")
        && Command::new("systemctl")
            .args(["is-active", "--quiet", "tuned"])
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
}

fn tuned_available_profiles() -> Vec<String> {
    if have("tuned-adm") {
        if let Ok(out) = Command::new("tuned-adm").arg("list").output() {
            let profiles = parse_tuned_list(&String::from_utf8_lossy(&out.stdout));
            if !profiles.is_empty() {
                return profiles;
            }
        }
    }
    Vec::new()
}

fn tuned_custom_profile_path(profile: &str) -> (String, bool) {
    let profile = {
        let trimmed = profile.trim();
        if trimmed.is_empty() {
            "temper"
        } else {
            trimmed
        }
    };
    for root in tuned_profile_roots() {
        let path = root.join(profile).join("tuned.conf");
        if path.is_file() {
            return (path.to_string_lossy().to_string(), true);
        }
    }
    let base = crate::modules::tuned::tuned_profile_base_dir();
    let expected = PathBuf::from(base).join(profile).join("tuned.conf");
    (expected.to_string_lossy().to_string(), false)
}

fn ini_value_from_text(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = String::new();
    let mut found = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if !current.eq_ignore_ascii_case(section) {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case(key) {
                found = Some(v.trim().to_string());
            }
        }
    }
    found
}

fn conf_files_with_dropins(main: &str, dir: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if Path::new(main).is_file() {
        paths.push(PathBuf::from(main));
    }
    let mut dropins: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("conf"))
                .collect()
        })
        .unwrap_or_default();
    dropins.sort();
    paths.extend(dropins);
    paths
}

fn last_ini_value(paths: &[PathBuf], section: &str, key: &str) -> String {
    let mut value = String::new();
    for path in paths {
        if let Ok(text) = fs::read_to_string(path) {
            if let Some(found) = ini_value_from_text(&text, section, key) {
                value = found;
            }
        }
    }
    value
}

fn limits_conf_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if Path::new("/etc/security/limits.conf").is_file() {
        files.push(PathBuf::from("/etc/security/limits.conf"));
    }
    let mut dropins: Vec<PathBuf> = fs::read_dir("/etc/security/limits.d")
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf"))
                .collect()
        })
        .unwrap_or_default();
    dropins.sort();
    files.extend(dropins);
    files
}

fn last_limits_nofile(files: &[PathBuf]) -> String {
    let mut value = String::new();
    for file in files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        for raw in text.lines() {
            let line = raw.split('#').next().unwrap_or("").trim();
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() != 4 || parts[2] != "nofile" {
                continue;
            }
            if parts[1] == "soft" && (parts[0] == "*" || (value.is_empty() && parts[0] == "root")) {
                value = parts[3].to_string();
            }
        }
    }
    value
}

/// Collect tuned profile, kernel release/cmdline, journald/nofile effective
/// values and security limits entries. Runs file reads and tuned/systemctl
/// queries: call it on a worker thread.
pub fn collect_limits_with_profile(profile: &str) -> LimitsSnapshot {
    let files = limits_conf_files();
    let mut limits = Vec::new();
    for file in &files {
        if let Ok(text) = fs::read_to_string(file) {
            let source = file.to_string_lossy().to_string();
            limits.extend(parse_limits_conf(&text, &source));
        }
    }
    let raw_tuned = tuned_profile();
    let active = parse_active_tuned_profile(&raw_tuned);
    let installed = have("tuned-adm")
        || Path::new("/etc/tuned").is_dir()
        || Path::new("/usr/lib/tuned").is_dir();
    let tuned_rows = if active.is_empty() {
        Vec::new()
    } else {
        collect_tuned_sysctl_live(&active)
    };
    let (custom_path, custom_exists) = tuned_custom_profile_path(profile);
    let journald_paths =
        conf_files_with_dropins("/etc/systemd/journald.conf", "/etc/systemd/journald.conf.d");
    let nofile_paths =
        conf_files_with_dropins("/etc/systemd/system.conf", "/etc/systemd/system.conf.d");
    LimitsSnapshot {
        tuned: raw_tuned,
        tuned_installed: installed,
        tuned_service_active: tuned_service_active(),
        tuned_available: tuned_available_profiles(),
        tuned_custom_path: custom_path,
        tuned_custom_exists: custom_exists,
        tuned_sysctl_count: tuned_rows.len(),
        bbr_active: fs::read_to_string("/proc/sys/net/ipv4/tcp_congestion_control")
            .map(|t| t.trim().eq_ignore_ascii_case("bbr"))
            .unwrap_or(false),
        osrelease: fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        cmdline: fs::read_to_string("/proc/cmdline")
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        journald_max_use: last_ini_value(&journald_paths, "Journal", "SystemMaxUse"),
        journald_max_retention: last_ini_value(&journald_paths, "Journal", "MaxRetentionSec"),
        nofile_system: last_ini_value(&nofile_paths, "Manager", "DefaultLimitNOFILE"),
        nofile_limits: last_limits_nofile(&files),
        limits,
    }
}

pub fn collect_limits() -> LimitsSnapshot {
    collect_limits_with_profile("temper")
}

/// Install tuned and enable its service. Honors `--dry-run`.
pub fn install_tuned(ctx: &mut Ctx) -> Result<String> {
    crate::sys::pkg::pm_install(ctx, &["tuned".to_string()])?;
    ctx.run_cmd(
        "Enable and start tuned",
        &["systemctl", "enable", "--now", "tuned"],
    )?;
    audit::append(
        "kernel",
        "install",
        "tuned",
        true,
        if ctx.dry_run { "dry-run" } else { "installed" },
    );
    Ok(if ctx.dry_run {
        "[dry-run] would install tuned".into()
    } else {
        "tuned installed".into()
    })
}

fn write_managed_file(path: &str, content: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let target = Path::new(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = format!("{}.temper-{}.tmp", path, std::process::id());
    fs::write(&tmp, content)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Switch the active tuned profile. Honors `--dry-run`.
pub fn set_tuned_profile(ctx: &mut Ctx, profile: &str) -> Result<String> {
    let profile = profile.trim();
    if profile.is_empty()
        || profile.len() > 64
        || !profile
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(anyhow!("invalid tuned profile '{}'", profile));
    }
    ctx.run_cmd("Switch tuned profile", &["tuned-adm", "profile", profile])?;
    audit::append(
        "kernel",
        "tuned-profile",
        profile,
        true,
        if ctx.dry_run { "dry-run" } else { "applied" },
    );
    Ok(if ctx.dry_run {
        format!("[dry-run] would switch tuned to {}", profile)
    } else {
        format!("Tuned profile: {}", profile)
    })
}

/// Enable or disable BBR congestion control live and persisted.
pub fn toggle_bbr(ctx: &mut Ctx, enable: bool) -> Result<String> {
    if enable {
        apply_sysctl(ctx, "net.core.default_qdisc", "fq")?;
        apply_sysctl(ctx, "net.ipv4.tcp_congestion_control", "bbr")?;
    } else {
        apply_sysctl(ctx, "net.core.default_qdisc", "fq_codel")?;
        apply_sysctl(ctx, "net.ipv4.tcp_congestion_control", "cubic")?;
    }
    audit::append(
        "kernel",
        "bbr",
        if enable { "enable" } else { "disable" },
        true,
        if ctx.dry_run { "dry-run" } else { "applied" },
    );
    Ok(if ctx.dry_run {
        format!(
            "[dry-run] would {} BBR",
            if enable { "enable" } else { "disable" }
        )
    } else {
        format!("BBR {}", if enable { "enabled" } else { "disabled" })
    })
}

/// Merge one `key=value` under `[section]`, preserving comments, other keys
/// and other sections byte-for-byte.
pub fn upsert_ini_key(text: &str, section: &str, key: &str, value: &str) -> String {
    let trailing = text.ends_with('\n') || text.is_empty();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut section_start: Option<usize> = None;
    let mut section_end = lines.len();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let name = trimmed[1..trimmed.len() - 1].trim();
            if section_start.is_some() {
                section_end = idx;
                break;
            }
            if name.eq_ignore_ascii_case(section) {
                section_start = Some(idx);
            }
        }
    }
    if let Some(start) = section_start {
        let mut replaced = false;
        for line in lines.iter_mut().take(section_end).skip(start + 1) {
            let body = line.split('#').next().unwrap_or("").trim();
            if let Some((k, _)) = body.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    *line = format!("{}={}", key, value);
                    replaced = true;
                }
            }
        }
        if !replaced {
            lines.insert(section_end, format!("{}={}", key, value));
        }
    } else {
        if !lines.is_empty() && !lines.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
            lines.push(String::new());
        }
        lines.push(format!("[{}]", section));
        lines.push(format!("{}={}", key, value));
    }
    let mut out = lines.join("\n");
    if trailing {
        out.push('\n');
    }
    out
}

/// Update the four managed nofile lines (`*`/`root` × `soft`/`hard`) while
/// preserving every other limits line, comment and ordering byte-for-byte.
pub fn upsert_nofile_limits_conf(text: &str, value: &str) -> String {
    let trailing = text.ends_with('\n') || text.is_empty();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut seen: HashMap<(&'static str, &'static str), bool> = HashMap::new();
    for line in lines.iter_mut() {
        let body = line.split('#').next().unwrap_or("").trim();
        let parts: Vec<&str> = body.split_whitespace().collect();
        if parts.len() != 4 || parts[2] != "nofile" {
            continue;
        }
        let domain = match parts[0] {
            "*" => Some("*"),
            "root" => Some("root"),
            _ => None,
        };
        let kind = match parts[1] {
            "soft" => Some("soft"),
            "hard" => Some("hard"),
            _ => None,
        };
        if let (Some(domain), Some(kind)) = (domain, kind) {
            *line = format!("{} {} nofile {}", domain, kind, value);
            seen.insert((domain, kind), true);
        }
    }
    for (domain, kind) in [
        ("*", "soft"),
        ("*", "hard"),
        ("root", "soft"),
        ("root", "hard"),
    ] {
        if !seen.get(&(domain, kind)).copied().unwrap_or(false) {
            lines.push(format!("{} {} nofile {}", domain, kind, value));
        }
    }
    let mut out = lines.join("\n");
    if trailing {
        out.push('\n');
    }
    out
}

fn valid_journald_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'%'))
}

/// Persist journald disk limits (merging only `SystemMaxUse` and
/// `MaxRetentionSec` under `[Journal]`) and restart the service.
pub fn set_journald_limits(ctx: &mut Ctx, max_use: &str, retention: &str) -> Result<String> {
    let max_use = max_use.trim();
    let retention = retention.trim();
    if !valid_journald_value(max_use) || !valid_journald_value(retention) {
        return Err(anyhow!("invalid journald limit"));
    }
    let path = JOURNALD_DROPIN;
    let existing = fs::read_to_string(path).unwrap_or_default();
    let content = upsert_ini_key(
        &upsert_ini_key(&existing, "Journal", "SystemMaxUse", max_use),
        "Journal",
        "MaxRetentionSec",
        retention,
    );
    if ctx.dry_run {
        ctx.log.info(&format!("[dry-run] would write {}", path));
    } else {
        write_managed_file(path, &content)?;
    }
    ctx.run_cmd(
        "Restart systemd-journald",
        &["systemctl", "restart", "systemd-journald"],
    )?;
    audit::append(
        "kernel",
        "journald-limits",
        path,
        true,
        if ctx.dry_run { "dry-run" } else { "applied" },
    );
    Ok(format!("Journald limits: {} / {}", max_use, retention))
}

/// Persist the default open-file limit for systemd (merging only
/// `DefaultLimitNOFILE` under `[Manager]`) and login shells (merging only the
/// four `*`/`root` nofile lines), then daemon-reload under systemd.
pub fn set_nofile_limit(ctx: &mut Ctx, value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(anyhow!("invalid nofile limit '{}'", value));
    }
    let system_conf = SYSTEM_NOFILE_DROPIN;
    let limits_conf = LIMITS_NOFILE_DROPIN;
    let existing_system = fs::read_to_string(system_conf).unwrap_or_default();
    let system_content = upsert_ini_key(&existing_system, "Manager", "DefaultLimitNOFILE", value);
    let existing_limits = fs::read_to_string(limits_conf).unwrap_or_default();
    let limits_content = upsert_nofile_limits_conf(&existing_limits, value);
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would write {} and {}",
            system_conf, limits_conf
        ));
    } else {
        write_managed_file(system_conf, &system_content)?;
        write_managed_file(limits_conf, &limits_content)?;
    }
    if ctx.is_systemd() {
        ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        )?;
    }
    audit::append(
        "kernel",
        "nofile-limit",
        value,
        true,
        if ctx.dry_run { "dry-run" } else { "applied" },
    );
    Ok(format!("DefaultLimitNOFILE={}", value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "temper-kernel-{}-{}-{}",
            label,
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn sysctl_keys_and_values_are_strictly_validated() {
        assert!(validate_sysctl_key("net.ipv4.tcp_congestion_control").is_ok());
        assert!(validate_sysctl_key("vm.swappiness").is_ok());
        assert!(validate_sysctl_key("fs.inotify.max_user_watches").is_ok());
        assert!(validate_sysctl_key("").is_err());
        assert!(validate_sysctl_key("NET.IPV4.TCP_SYNC").is_err());
        assert!(validate_sysctl_key("net.ipv4;rm -rf /").is_err());
        assert!(validate_sysctl_key("net.ipv4.tcp\n").is_err());
        assert!(validate_sysctl_key(".hidden").is_err());

        assert!(validate_sysctl_value("bbr").is_ok());
        assert!(validate_sysctl_value("4096").is_ok());
        assert!(validate_sysctl_value("1 2 3").is_ok());
        assert!(validate_sysctl_value("").is_err());
        assert!(validate_sysctl_value("1\n2").is_err());
        assert!(validate_sysctl_value("1\r").is_err());
        assert!(validate_sysctl_value("a\x01b").is_err());

        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(apply_sysctl(&mut ctx, "net.ipv4.tcp_congestion_control", "bbr").is_ok());
        assert!(apply_sysctl(&mut ctx, "net.ipv4.tcp_congestion_control", "bad\nvalue").is_err());
        assert!(apply_sysctl(&mut ctx, "bad;key", "1").is_err());
        assert!(load_module(&mut ctx, "overlay").is_ok());
        assert!(load_module(&mut ctx, "bad module").is_err());
        assert!(load_module(&mut ctx, "x;rm").is_err());
    }

    #[test]
    fn sysctl_meta_covers_every_curated_key() {
        assert_eq!(SYSCTL_META.len(), CURATED_SYSCTL_KEYS.len());
        for key in CURATED_SYSCTL_KEYS {
            let meta = lookup_sysctl_meta(key).unwrap_or_else(|| panic!("missing meta for {key}"));
            assert!(!meta.default_val.is_empty(), "{key} default");
            assert!(!meta.recommended.is_empty(), "{key} recommended");
            assert!(!meta.desc.is_empty(), "{key} desc");
        }
        assert!(lookup_sysctl_meta("custom.unknown").is_none());
    }

    #[test]
    fn custom_persisted_sysctl_keys_are_retained_sorted_and_deduped() {
        let conf = "\
# custom settings
net.ipv4.tcp_congestion_control = bbr
custom.zeta = 2
custom.alpha = 1
custom.alpha = 1
";
        let rows = collect_sysctl_with(conf, &|key| match key {
            "net.ipv4.tcp_congestion_control" => Some("bbr".into()),
            "custom.alpha" => Some("1".into()),
            "custom.zeta" => Some("2".into()),
            _ => None,
        });
        assert_eq!(rows.len(), CURATED_SYSCTL_KEYS.len() + 2);
        assert_eq!(rows[0].key, "net.ipv4.tcp_congestion_control");
        assert_eq!(rows[0].recommended, "bbr");
        assert!(!rows[0].default_val.is_empty());
        assert!(!rows[0].desc.is_empty());
        let tail: Vec<&str> = rows[rows.len() - 2..]
            .iter()
            .map(|r| r.key.as_str())
            .collect();
        assert_eq!(tail, vec!["custom.alpha", "custom.zeta"]);
        assert_eq!(rows[rows.len() - 2].value, "1");
        assert_eq!(rows[rows.len() - 1].value, "2");
        assert_eq!(rows[rows.len() - 1].persisted, "2");
        // A custom key with no live /proc value falls back to the persisted value.
        let rows = collect_sysctl_with("custom.nolive = 7\n", &|_| None);
        let row = rows.iter().find(|r| r.key == "custom.nolive").unwrap();
        assert_eq!(row.value, "7");
        assert_eq!(row.persisted, "7");
    }

    #[test]
    fn tuned_parsers_parse_active_list_and_conf() {
        let active = parse_active_tuned_profile("Current active profile: virtual-guest\n");
        assert_eq!(active, "virtual-guest");
        assert!(parse_active_tuned_profile("tuned-adm not installed").is_empty());

        let list = "\
Available profiles:
- balanced                    - General non-specialized tuned profile
- virtual-guest               - Optimize for running inside a virtual guest
- throughput-performance      - Broadly applicable tuning that provides excellent performance
Current active profile: virtual-guest
";
        assert_eq!(
            parse_tuned_list(list),
            vec!["balanced", "virtual-guest", "throughput-performance"]
        );

        let (includes, sysctls) = parse_tuned_conf(
            "[main]\nsummary=demo\ninclude=base, balanced\n[sysctl]\nvm.swappiness = 60 # tune\nnet.core.somaxconn=4096\n[other]\nvm.swappiness = 1\n",
        );
        assert_eq!(includes, vec!["base", "balanced"]);
        assert_eq!(
            sysctls,
            vec![
                ("vm.swappiness".to_string(), "60".to_string()),
                ("net.core.somaxconn".to_string(), "4096".to_string()),
            ]
        );
    }

    #[test]
    fn tuned_sysctl_collector_resolves_includes_overrides_and_cycles() {
        let root = temp_root("tuned");
        let base = root.join("base");
        let child = root.join("child");
        let cycle_a = root.join("cycle-a");
        let cycle_b = root.join("cycle-b");
        for dir in [&base, &child, &cycle_a, &cycle_b] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(
            base.join("tuned.conf"),
            "[main]\nsummary=base\n[sysctl]\nvm.swappiness = 10\nnet.core.somaxconn = 128\n",
        )
        .unwrap();
        fs::write(
            child.join("tuned.conf"),
            "[main]\ninclude=base\n[sysctl]\nvm.swappiness = 60\n",
        )
        .unwrap();
        fs::write(
            cycle_a.join("tuned.conf"),
            "[main]\ninclude=cycle-b\n[sysctl]\nvm.dirty_ratio = 15\n",
        )
        .unwrap();
        fs::write(
            cycle_b.join("tuned.conf"),
            "[main]\ninclude=cycle-a\n[sysctl]\nvm.dirty_ratio = 20\n",
        )
        .unwrap();
        let rows = collect_tuned_sysctl_from_roots(std::slice::from_ref(&root), "child");
        assert_eq!(rows.len(), 2);
        let swappiness = rows.iter().find(|r| r.key == "vm.swappiness").unwrap();
        assert_eq!(swappiness.value, "60");
        assert_eq!(swappiness.owner, "child");
        assert_eq!(swappiness.owner, "child");
        let somaxconn = rows.iter().find(|r| r.key == "net.core.somaxconn").unwrap();
        assert_eq!(somaxconn.value, "128");
        assert_eq!(somaxconn.owner, "base");
        // Include cycle terminates and the outer child (cycle-a) overrides its include.
        let cyclic = collect_tuned_sysctl_from_roots(std::slice::from_ref(&root), "cycle-a");
        assert_eq!(cyclic.len(), 1);
        assert_eq!(cyclic[0].key, "vm.dirty_ratio");
        assert_eq!(cyclic[0].value, "15");
        assert_eq!(cyclic[0].owner, "cycle-a");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sysctl_snapshot_carries_tuned_owner_and_conflict() {
        let tuned = vec![TunedSysctl {
            key: "vm.swappiness".into(),
            value: "10".into(),
            owner: "temper".into(),
        }];
        let snapshot = sysctl_snapshot_with(
            "vm.swappiness = 60\n",
            &|key| (key == "vm.swappiness").then(|| "60".to_string()),
            "temper",
            &tuned,
        );
        assert_eq!(snapshot.active_tuned, "temper");
        assert_eq!(snapshot.tuned_sysctl_count, 1);
        let row = snapshot
            .rows
            .iter()
            .find(|row| row.key == "vm.swappiness")
            .unwrap();
        assert_eq!(row.tuned_owner, "temper");
        assert!(row.has_tuned_conflict());
        assert_eq!(row.value, "60");
        assert_eq!(row.persisted, "60");
    }

    #[test]
    fn kernel_conf_upsert_round_trips_and_preserves_comments() {
        let original = "# temper kernel settings\nvm.swappiness = 10\nnet.core.somaxconn = 128\n";
        let updated = upsert_sysctl_conf(original, "vm.swappiness", "60");
        assert!(updated.contains("# temper kernel settings"));
        assert!(updated.contains("vm.swappiness = 60\n"));
        assert!(!updated.contains("vm.swappiness = 10"));
        assert!(updated.contains("net.core.somaxconn = 128\n"));
        let added = upsert_sysctl_conf(&updated, "net.ipv4.tcp_congestion_control", "bbr");
        assert!(added.ends_with('\n'));
        let parsed = parse_sysctl_conf(&added);
        assert_eq!(parsed.len(), 3);
        assert!(parsed
            .iter()
            .any(|(k, v)| k == "net.ipv4.tcp_congestion_control" && v == "bbr"));
        // Idempotent second write of the same key/value.
        let again = upsert_sysctl_conf(&added, "vm.swappiness", "60");
        assert_eq!(again, added);
        let empty = upsert_sysctl_conf("", "fs.file-max", "2097152");
        assert_eq!(empty, "fs.file-max = 2097152\n");
    }

    #[test]
    fn ini_and_limits_merges_preserve_unmanaged_keys() {
        let original = "\
# keep me
[Journal]
Storage=persistent
SystemMaxUse=100M
# custom note
RateLimitBurst=9999

[Other]
SystemMaxUse=untouched
";
        let merged = upsert_ini_key(original, "Journal", "MaxRetentionSec", "2weeks");
        assert!(merged.contains("# keep me"));
        assert!(merged.contains("Storage=persistent"));
        assert!(merged.contains("SystemMaxUse=100M"));
        assert!(merged.contains("# custom note"));
        assert!(merged.contains("RateLimitBurst=9999"));
        assert!(merged.contains("MaxRetentionSec=2weeks"));
        assert!(merged.contains("[Other]\nSystemMaxUse=untouched"));
        let merged = upsert_ini_key(&merged, "Journal", "SystemMaxUse", "500M");
        assert!(merged.contains("SystemMaxUse=500M"));
        assert!(!merged.contains("SystemMaxUse=100M"));
        assert!(merged.contains("[Other]\nSystemMaxUse=untouched"));
        let fresh = upsert_ini_key("", "Manager", "DefaultLimitNOFILE", "524288");
        assert_eq!(fresh, "[Manager]\nDefaultLimitNOFILE=524288\n");

        let limits = "\
# limits
nginx soft nofile 1024
* soft nofile 1024
root hard nofile 2048
";
        let merged = upsert_nofile_limits_conf(limits, "524288");
        assert!(merged.contains("# limits"));
        assert!(merged.contains("nginx soft nofile 1024"));
        assert!(merged.contains("* soft nofile 524288"));
        assert!(merged.contains("* hard nofile 524288"));
        assert!(merged.contains("root soft nofile 524288"));
        assert!(merged.contains("root hard nofile 524288"));
        assert!(!merged.contains("root hard nofile 2048"));
        assert_eq!(merged.matches("* soft nofile 524288").count(), 1);
    }

    #[test]
    fn sysctl_presets_are_valid_and_apply_dry_run() {
        assert_eq!(SYSCTL_PRESETS.len(), 5);
        let ids: Vec<&str> = SYSCTL_PRESETS.iter().map(|preset| preset.id).collect();
        assert_eq!(
            ids,
            vec!["web", "containers", "zram", "disk-swap", "hardening"]
        );
        for preset in SYSCTL_PRESETS {
            assert!(!preset.title.is_empty());
            assert!(!preset.desc.is_empty());
            assert!(!preset.values.is_empty());
            for (key, value) in preset.values {
                validate_sysctl_pair(key, value).unwrap_or_else(|e| panic!("{}: {}", preset.id, e));
            }
        }
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(apply_sysctl_preset(&mut ctx, 99).is_err());
        let res = apply_sysctl_preset(&mut ctx, 0).unwrap();
        assert!(res.contains("[dry-run]"), "{res}");
        assert!(res.contains("Web server"), "{res}");
    }

    #[test]
    fn proc_modules_parse_and_sort() {
        let text = "\
overlay 212992 0 - Live 0x0000000000000000
nf_tables 364544 1 iptable_nat, Live 0x0000000000000000
ext4 1015808 3 - Live 0x0000000000000000
malformed
";
        let rows = parse_proc_modules(text);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "ext4");
        assert_eq!(rows[0].size, 1015808);
        assert_eq!(rows[0].used_by, "-");
        assert_eq!(rows[1].name, "nf_tables");
        assert_eq!(rows[1].used_by, "iptable_nat,");
        assert_eq!(rows[2].name, "overlay");
        assert!(parse_proc_modules("").is_empty());
    }

    #[test]
    fn limits_lines_parse_and_module_names_validate() {
        let text = "* soft nofile 65535\n# comment\nroot hard nproc 4096\nbroken line\n";
        let rows = parse_limits_conf(text, "/etc/security/limits.conf");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "* soft nofile");
        assert!(rows[0].1.starts_with("65535"));
        assert_eq!(rows[1].0, "root hard nproc");
        assert!(validate_module_name("overlay").is_ok());
        assert!(validate_module_name("nf_tables-v2").is_ok());
        assert!(validate_module_name("").is_err());
        assert!(validate_module_name("bad module").is_err());
        assert!(validate_module_name("x;rm").is_err());
    }
}
