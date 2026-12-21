// SPDX-License-Identifier: AGPL-3.0-or-later

//! Kernel tuning backend for the `SYSTEM > Kernel` view
//! (`Sysctl | Modules | Limits`). All writes honor `--dry-run` and are audited.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

pub const SYSCTL_CONF_PATH: &str = "/etc/sysctl.d/99-temper-kernel.conf";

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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SysctlRow {
    pub key: String,
    pub value: String,
    pub persisted: String,
}

impl SysctlRow {
    pub fn display_value(&self) -> String {
        if !self.persisted.is_empty() && self.persisted != self.value {
            format!("{} (persisted: {})", self.value, self.persisted)
        } else {
            self.value.clone()
        }
    }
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
    /// `/proc/sys/net/ipv4/tcp_congestion_control` is `bbr`.
    pub bbr_active: bool,
    pub osrelease: String,
    pub cmdline: String,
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
    lookup: &dyn Fn(&str) -> Option<String>,
) -> SysctlRow {
    let persisted_val = persisted.get(key).cloned().unwrap_or_default();
    let value = match lookup(key) {
        Some(live) => live,
        None if !persisted_val.is_empty() => persisted_val.clone(),
        None => "unknown".to_string(),
    };
    SysctlRow {
        key: key.to_string(),
        value,
        persisted: persisted_val,
    }
}

/// Build sysctl rows from curated keys followed by any extra persisted keys
/// (sorted, deduplicated), using `lookup` for live values.
pub fn collect_sysctl_with(conf: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<SysctlRow> {
    let persisted: HashMap<String, String> = parse_sysctl_conf(conf).into_iter().collect();
    let mut out: Vec<SysctlRow> = CURATED_SYSCTL_KEYS
        .iter()
        .map(|key| sysctl_row(key, &persisted, lookup))
        .collect();
    let mut extra: Vec<String> = persisted
        .keys()
        .filter(|key| !CURATED_SYSCTL_KEYS.contains(&key.as_str()))
        .cloned()
        .collect();
    extra.sort();
    extra.dedup();
    for key in extra {
        out.push(sysctl_row(&key, &persisted, lookup));
    }
    out
}

/// Collect curated sysctl rows plus extra persisted keys from `/proc/sys` and
/// the temper persistence file. Runs file reads: call on a worker thread.
pub fn collect_sysctl() -> Vec<SysctlRow> {
    let conf = fs::read_to_string(SYSCTL_CONF_PATH).unwrap_or_default();
    collect_sysctl_with(&conf, &|key| proc_value(key))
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
    let existing = fs::read_to_string(SYSCTL_CONF_PATH).unwrap_or_default();
    let content = upsert_sysctl_conf(&existing, key, value);
    ctx.write_config_file(SYSCTL_CONF_PATH, 0o644, &content);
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

/// Collect tuned profile, kernel release/cmdline and security limits entries.
/// Runs file reads and `tuned-adm`: call it on a worker thread.
pub fn collect_limits() -> LimitsSnapshot {
    let mut limits = Vec::new();
    if let Ok(text) = fs::read_to_string("/etc/security/limits.conf") {
        limits.extend(parse_limits_conf(&text, "/etc/security/limits.conf"));
    }
    let mut files: Vec<PathBuf> = fs::read_dir("/etc/security/limits.d")
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    for file in files {
        if let Ok(text) = fs::read_to_string(&file) {
            let source = file.to_string_lossy().to_string();
            limits.extend(parse_limits_conf(&text, &source));
        }
    }
    LimitsSnapshot {
        tuned: tuned_profile(),
        bbr_active: fs::read_to_string("/proc/sys/net/ipv4/tcp_congestion_control")
            .map(|t| t.trim().eq_ignore_ascii_case("bbr"))
            .unwrap_or(false),
        osrelease: fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        cmdline: fs::read_to_string("/proc/cmdline")
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        limits,
    }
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
    let target = std::path::Path::new(path);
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

fn valid_journald_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'%'))
}

/// Persist journald disk limits and restart the service.
pub fn set_journald_limits(ctx: &mut Ctx, max_use: &str, retention: &str) -> Result<String> {
    let max_use = max_use.trim();
    let retention = retention.trim();
    if !valid_journald_value(max_use) || !valid_journald_value(retention) {
        return Err(anyhow!("invalid journald limit"));
    }
    let path = "/etc/systemd/journald.conf.d/99-temper.conf";
    if ctx.dry_run {
        ctx.log.info(&format!("[dry-run] would write {}", path));
    } else {
        write_managed_file(
            path,
            &format!(
                "[Journal]\nSystemMaxUse={}\nMaxRetentionSec={}\n",
                max_use, retention
            ),
        )?;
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

/// Persist the default open-file limit for systemd and login shells.
pub fn set_nofile_limit(ctx: &mut Ctx, value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(anyhow!("invalid nofile limit '{}'", value));
    }
    let system_conf = "/etc/systemd/system.conf.d/99-temper.conf";
    let limits_conf = "/etc/security/limits.d/99-temper.conf";
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would write {} and {}",
            system_conf, limits_conf
        ));
    } else {
        write_managed_file(
            system_conf,
            &format!("[Manager]\nDefaultLimitNOFILE={}\n", value),
        )?;
        write_managed_file(
            limits_conf,
            &format!("* soft nofile {}\n* hard nofile {}\n", value, value),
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
