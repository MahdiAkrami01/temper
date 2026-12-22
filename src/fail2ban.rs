// SPDX-License-Identifier: AGPL-3.0-or-later
#![allow(dead_code)]

//! Safe edits of fail2ban configuration files, live jail inspection and
//! guarded ban/unban actions. The only rule that matters: updating `bantime`
//! must never clobber `bantime.increment`, `bantime.factor` or any other
//! dotted sibling key.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::{current_ssh_client_ip, Ctx};
use anyhow::{anyhow, Result};
use std::process::Command;

fn is_section(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('[') && t.ends_with(']')
}

fn key_of(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with(';') || is_section(t) {
        return None;
    }
    t.split_once('=').map(|(k, _)| k.trim())
}

/// Replace the value of every plain `bantime = …` key, leaving
/// `bantime.increment`, `bantime.factor` and comments byte-for-byte intact.
pub fn set_bantime(text: &str, value: &str) -> String {
    let trailing_newline = text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut replaced = false;
    for line in lines.iter_mut() {
        if key_of(line) == Some("bantime") {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            *line = format!("{}bantime = {}", indent, value);
            replaced = true;
        }
    }
    if !replaced {
        // Insert under the first section (or at the top when none exists).
        let mut insert_at = 0usize;
        if let Some(pos) = lines.iter().position(|l| is_section(l)) {
            insert_at = pos + 1;
        }
        lines.insert(insert_at, format!("bantime = {}", value));
    }
    let mut out = lines.join("\n");
    if trailing_newline || text.is_empty() {
        out.push('\n');
    }
    out
}

/// Read the effective plain `bantime` value, if present.
pub fn current_bantime(text: &str) -> Option<String> {
    for line in text.lines() {
        if key_of(line) == Some("bantime") {
            let (_, v) = line.split_once('=')?;
            return Some(v.trim().to_string());
        }
    }
    None
}

/// True when the text declares `bantime.increment`.
pub fn has_increment(text: &str) -> bool {
    text.lines().any(|l| key_of(l) == Some("bantime.increment"))
}

/// Preferred jail files in the order fail2ban reads them.
pub fn candidate_files() -> [&'static str; 3] {
    [
        "/etc/fail2ban/jail.d/99-temper.local",
        "/etc/fail2ban/jail.local",
        "/etc/fail2ban/jail.conf",
    ]
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JailStatus {
    pub name: String,
    pub currently_failed: usize,
    pub total_failed: usize,
    pub currently_banned: usize,
    pub total_banned: usize,
    pub banned_ips: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fail2banSnapshot {
    pub installed: bool,
    pub active: bool,
    pub jails: Vec<JailStatus>,
}

/// Parse the jail names out of `fail2ban-client status`:
/// `|- Jail list:\tsshd, nginx-http-auth`.
pub fn parse_jail_list(text: &str) -> Vec<String> {
    for line in text.lines() {
        if let Some((_, value)) = line.split_once("Jail list:") {
            return value
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
    }
    Vec::new()
}

fn number(value: &str) -> usize {
    value.trim().parse::<usize>().unwrap_or(0)
}

/// Parse one `fail2ban-client status <jail>` block, tolerating the `|-` / `` `- ``
/// tree prefixes fail2ban prints.
pub fn parse_jail_status(text: &str) -> JailStatus {
    let mut jail = JailStatus::default();
    for raw in text.lines() {
        let line = raw.trim_start_matches(['|', '`', '-', '+', ' ']);
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Status for the jail" => jail.name = value.to_string(),
            "Currently failed" => jail.currently_failed = number(value),
            "Total failed" => jail.total_failed = number(value),
            "Currently banned" => jail.currently_banned = number(value),
            "Total banned" => jail.total_banned = number(value),
            "Banned IP list" => {
                jail.banned_ips = value
                    .split_whitespace()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
            }
            _ => {}
        }
    }
    jail
}

fn capture(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Inspect fail2ban from disk-free sources only (client + systemd). Runs
/// subprocesses: call it on a worker thread.
pub fn collect() -> Fail2banSnapshot {
    if !have("fail2ban-client") {
        return Fail2banSnapshot::default();
    }
    let active = capture("systemctl", &["is-active", "fail2ban"])
        .map(|s| s.trim() == "active")
        .unwrap_or(false);
    let mut snapshot = Fail2banSnapshot {
        installed: true,
        active,
        jails: Vec::new(),
    };
    if !active {
        return snapshot;
    }
    let listing = capture("fail2ban-client", &["status"]).unwrap_or_default();
    for name in parse_jail_list(&listing) {
        let status = capture("fail2ban-client", &["status", &name]).unwrap_or_default();
        let mut jail = parse_jail_status(&status);
        if jail.name.is_empty() {
            jail.name = name;
        }
        snapshot.jails.push(jail);
    }
    snapshot.jails.sort_by(|a, b| a.name.cmp(&b.name));
    snapshot
}

pub fn valid_jail_name(jail: &str) -> bool {
    let jail = jail.trim();
    if jail.is_empty() || jail.len() > 64 || jail.starts_with('-') {
        return false;
    }
    jail.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn valid_jail(jail: &str) -> Result<&str> {
    let jail = jail.trim();
    if jail.is_empty() {
        return Err(anyhow!("no fail2ban jail selected"));
    }
    if !valid_jail_name(jail) {
        return Err(anyhow!("invalid fail2ban jail name: {}", jail));
    }
    Ok(jail)
}

fn record(action: &str, jail: &str, ip: &str, result: &Result<()>) {
    audit::append(
        "fail2ban",
        action,
        format!("{}:{}", jail, ip),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
}

fn ban_checked(ctx: &mut Ctx, jail: &str, ip: &str, client_ip: Option<&str>) -> Result<()> {
    let jail = valid_jail(jail)?;
    let ip = ip.trim();
    crate::firewall::guard_ban(ip, client_ip)?;
    let result = ctx
        .run_cmd(
            &format!("Ban {} in fail2ban jail {}", ip, jail),
            &["fail2ban-client", "set", jail, "banip", ip],
        )
        .map_err(|e| anyhow!(e.to_string()));
    record("ban", jail, ip, &result);
    result
}

/// Ban an address in one jail. The anti-lockout guard refuses invalid and
/// loopback addresses and the current SSH client.
pub fn ban_ip(ctx: &mut Ctx, jail: &str, ip: &str) -> Result<()> {
    let client = current_ssh_client_ip();
    ban_checked(ctx, jail, ip, client.as_deref())
}

pub fn unban_ip(ctx: &mut Ctx, jail: &str, ip: &str) -> Result<()> {
    let jail = valid_jail(jail)?;
    let ip = ip.trim();
    if ip.is_empty() {
        return Err(anyhow!("no IP address selected"));
    }
    let result = ctx
        .run_cmd(
            &format!("Unban {} in fail2ban jail {}", ip, jail),
            &["fail2ban-client", "set", jail, "unbanip", ip],
        )
        .map_err(|e| anyhow!(e.to_string()));
    record("unban", jail, ip, &result);
    result
}

/// Install fail2ban (EPEL first on the RHEL family), seed a baseline drop-in
/// and enable its service. Honors `--dry-run`.
pub fn install_fail2ban(ctx: &mut Ctx) -> Result<String> {
    if ctx.env.supports_epel() && !crate::sys::pkg::pkg_is_installed(ctx, "epel-release") {
        let _ = crate::sys::pkg::pm_install(ctx, &["epel-release".to_string()]);
    }
    crate::sys::pkg::pm_install(ctx, &["fail2ban".to_string()])?;
    let dropin = std::path::Path::new("/etc/fail2ban/jail.d/99-temper.local");
    if !dropin.exists() && !ctx.dry_run {
        if let Some(parent) = dropin.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(
            dropin,
            "[DEFAULT]\nbackend = systemd\nbantime = 1h\nfindtime = 10m\nmaxretry = 5\n\n[sshd]\nenabled = true\n",
        );
    }
    ctx.run_cmd(
        "Enable and start fail2ban",
        &["systemctl", "enable", "--now", "fail2ban"],
    )?;
    audit::append(
        "fail2ban",
        "install",
        "fail2ban",
        true,
        if ctx.dry_run { "dry-run" } else { "installed" },
    );
    Ok(if ctx.dry_run {
        "[dry-run] would install and start fail2ban".into()
    } else {
        "fail2ban installed and started".into()
    })
}

/// Enable and start an already-installed fail2ban.
pub fn start_fail2ban(ctx: &mut Ctx) -> Result<String> {
    ctx.run_cmd(
        "Enable and start fail2ban",
        &["systemctl", "enable", "--now", "fail2ban"],
    )?;
    audit::append(
        "fail2ban",
        "start",
        "fail2ban",
        true,
        if ctx.dry_run { "dry-run" } else { "enabled" },
    );
    Ok(if ctx.dry_run {
        "[dry-run] would enable and start fail2ban".into()
    } else {
        "fail2ban enabled and started".into()
    })
}

/// Drop-in whose `[DEFAULT]` keys mirror the Setup > fail2ban settings.
pub const TEMPER_JAIL: &str = "/etc/fail2ban/jail.d/99-temper.local";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fail2banConfig {
    pub backend: String,
    pub banaction: String,
    pub bantime: String,
    pub findtime: String,
    pub maxretry: String,
    pub ignoreip: String,
}

pub const CONFIG_ROWS: &[&str] = &[
    "Backend",
    "Ban action",
    "Bantime",
    "Findtime",
    "Max retries",
    "Ignore IPs",
];

impl Fail2banConfig {
    pub fn rows(&self) -> Vec<(&'static str, String)> {
        vec![
            (CONFIG_ROWS[0], self.backend.clone()),
            (CONFIG_ROWS[1], self.banaction.clone()),
            (CONFIG_ROWS[2], self.bantime.clone()),
            (CONFIG_ROWS[3], self.findtime.clone()),
            (CONFIG_ROWS[4], self.maxretry.clone()),
            (CONFIG_ROWS[5], self.ignoreip.clone()),
        ]
    }

    pub fn set(&mut self, idx: usize, value: &str) {
        match idx {
            0 => self.backend = value.to_string(),
            1 => self.banaction = value.to_string(),
            2 => self.bantime = value.to_string(),
            3 => self.findtime = value.to_string(),
            4 => self.maxretry = value.to_string(),
            5 => self.ignoreip = value.to_string(),
            _ => {}
        }
    }
}

pub fn parse_config(text: &str) -> Fail2banConfig {
    let mut cfg = Fail2banConfig::default();
    let mut in_default = true;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_default = line.eq_ignore_ascii_case("[DEFAULT]");
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || !in_default {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "backend" => cfg.backend = value.to_string(),
            "banaction" => cfg.banaction = value.to_string(),
            "bantime" => cfg.bantime = value.to_string(),
            "findtime" => cfg.findtime = value.to_string(),
            "maxretry" => cfg.maxretry = value.to_string(),
            "ignoreip" => {
                if cfg.ignoreip.is_empty() {
                    cfg.ignoreip = value.to_string();
                } else if !cfg.ignoreip.split_whitespace().any(|ip| ip == value) {
                    cfg.ignoreip.push(' ');
                    cfg.ignoreip.push_str(value);
                }
            }
            _ => {}
        }
    }
    cfg
}

/// Merge parsed layers in fail2ban precedence order (later wins).
pub fn parse_config_merged(texts: &[String]) -> Fail2banConfig {
    let mut cfg = Fail2banConfig::default();
    for text in texts {
        let layer = parse_config(text);
        if !layer.backend.is_empty() {
            cfg.backend = layer.backend;
        }
        if !layer.banaction.is_empty() {
            cfg.banaction = layer.banaction;
        }
        if !layer.bantime.is_empty() {
            cfg.bantime = layer.bantime;
        }
        if !layer.findtime.is_empty() {
            cfg.findtime = layer.findtime;
        }
        if !layer.maxretry.is_empty() {
            cfg.maxretry = layer.maxretry;
        }
        if !layer.ignoreip.is_empty() {
            cfg.ignoreip = layer.ignoreip;
        }
    }
    cfg
}

pub fn read_config() -> Fail2banConfig {
    let texts: Vec<String> = [
        "/etc/fail2ban/jail.conf",
        "/etc/fail2ban/jail.local",
        TEMPER_JAIL,
    ]
    .iter()
    .filter_map(|p| std::fs::read_to_string(p).ok())
    .collect();
    parse_config_merged(&texts)
}

/// Update the managed keys in the `[DEFAULT]` section, preserving every other
/// key and section. Missing keys are inserted right under the header.
pub fn merge_config_text(content: &str, cfg: &Fail2banConfig) -> String {
    let pairs = [
        ("backend", cfg.backend.as_str()),
        ("banaction", cfg.banaction.as_str()),
        ("bantime", cfg.bantime.as_str()),
        ("findtime", cfg.findtime.as_str()),
        ("maxretry", cfg.maxretry.as_str()),
        ("ignoreip", cfg.ignoreip.as_str()),
    ];
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();
    let mut in_default = false;
    let mut insert_at: Option<usize> = None;
    let mut seen: Vec<&'static str> = Vec::new();
    let mut changes: Vec<(usize, String, &'static str)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_default = trimmed.eq_ignore_ascii_case("[DEFAULT]");
            if in_default {
                insert_at = Some(idx + 1);
            }
            continue;
        }
        if !in_default {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            if let Some((name, value)) = pairs.iter().find(|(n, _)| *n == key) {
                changes.push((idx, format!("{} = {}", name, value), name));
            }
        }
    }
    for (idx, text, name) in changes {
        lines[idx] = text;
        if !seen.contains(&name) {
            seen.push(name);
        }
    }
    let mut at = match insert_at {
        Some(at) => at,
        None => {
            lines.insert(0, "[DEFAULT]".to_string());
            1
        }
    };
    for (name, value) in pairs {
        if !seen.contains(&name) {
            lines.insert(at, format!("{} = {}", name, value));
            at += 1;
        }
    }
    lines.join("\n")
}

/// Write the managed drop-in and reload fail2ban. Honors `--dry-run`.
pub fn write_config(ctx: &mut Ctx, cfg: &Fail2banConfig) -> Result<String> {
    let content = std::fs::read_to_string(TEMPER_JAIL).unwrap_or_default();
    let merged = merge_config_text(&content, cfg);
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would write {}", TEMPER_JAIL));
    } else {
        if let Some(parent) = std::path::Path::new(TEMPER_JAIL).parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = format!("{}.temper-{}.tmp", TEMPER_JAIL, std::process::id());
        std::fs::write(&tmp, &merged)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        std::fs::rename(&tmp, TEMPER_JAIL)?;
    }
    ctx.run_cmd("Reload fail2ban", &["systemctl", "reload", "fail2ban"])?;
    audit::append(
        "fail2ban",
        "apply-config",
        TEMPER_JAIL,
        true,
        if ctx.dry_run { "dry-run" } else { "applied" },
    );
    Ok(if ctx.dry_run {
        "[dry-run] would apply the fail2ban configuration".into()
    } else {
        "fail2ban configuration applied and reloaded".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[DEFAULT]\nbackend = systemd\nbantime = 1h\nbantime.increment = true\nbantime.factor = 1\nfindtime = 10m\nmaxretry = 5\n\n[sshd]\nenabled = true\nbantime = 1h\n";

    #[test]
    fn updating_bantime_preserves_increment_and_factor() {
        let out = set_bantime(SAMPLE, "24h");
        assert!(out.contains("bantime = 24h\nbantime.increment = true\nbantime.factor = 1"));
        assert_eq!(out.matches("bantime = 24h").count(), 2);
        assert!(has_increment(&out));
        assert_eq!(current_bantime(&out).as_deref(), Some("24h"));
    }

    #[test]
    fn config_layers_merge_jail_conf_local_then_temper_last_wins() {
        let base = "[DEFAULT]\nbackend = auto\nbanaction = iptables-multiport\nbantime = 10m\nfindtime = 5m\nmaxretry = 3\nignoreip = 127.0.0.1\n";
        let local = "[DEFAULT]\nbantime = 1h\nignoreip = 10.0.0.5\n";
        let temper = "[DEFAULT]\nbantime = 24h\nmaxretry = 5\n";
        let merged =
            parse_config_merged(&[base.to_string(), local.to_string(), temper.to_string()]);
        assert_eq!(merged.backend, "auto");
        assert_eq!(merged.banaction, "iptables-multiport");
        assert_eq!(merged.bantime, "24h");
        assert_eq!(merged.findtime, "5m");
        assert_eq!(merged.maxretry, "5");
        // A later layer without ignoreip must not clear the earlier value.
        assert_eq!(merged.ignoreip, "10.0.0.5");
        // A local drop-in stays represented when it is the last layer.
        let local_wins = parse_config_merged(&[base.to_string(), local.to_string()]);
        assert_eq!(local_wins.bantime, "1h");
        assert_eq!(local_wins.maxretry, "3");
        assert_eq!(parse_config_merged(&[]), Fail2banConfig::default());
    }

    #[test]
    fn parse_config_only_reads_default_section_and_ignores_jail_overrides() {
        let base = "[DEFAULT]\nbackend = systemd\nbanaction = nftables-multiport\nbantime = 10m\nfindtime = 5m\nmaxretry = 3\nignoreip = 127.0.0.1\n\n[recidive]\nbantime = 1w\nfindtime = 1d\nmaxretry = 10\nignoreip = 192.0.2.1\nbackend = polling\nbanaction = iptables\n\n[sshd]\nenabled = true\nbantime = 2h\n";
        let parsed = parse_config(base);
        assert_eq!(parsed.backend, "systemd");
        assert_eq!(parsed.banaction, "nftables-multiport");
        assert_eq!(parsed.bantime, "10m");
        assert_eq!(parsed.findtime, "5m");
        assert_eq!(parsed.maxretry, "3");
        assert_eq!(parsed.ignoreip, "127.0.0.1");

        let local = "[recidive]\nbantime = 3w\nfindtime = 2d\nmaxretry = 20\n";
        let hidden_default = "[default]\nbantime = 4h\n\n[custom]\nbantime = 9h\n";
        let merged = parse_config_merged(&[
            base.to_string(),
            local.to_string(),
            hidden_default.to_string(),
        ]);
        assert_eq!(merged.backend, "systemd");
        assert_eq!(merged.banaction, "nftables-multiport");
        assert_eq!(merged.bantime, "4h");
        assert_eq!(merged.findtime, "5m");
        assert_eq!(merged.maxretry, "3");
        assert_eq!(merged.ignoreip, "127.0.0.1");
    }

    #[test]
    fn non_bantime_keys_and_comments_are_untouched() {
        let text = "# bantime = 1h\n[DEFAULT]\n# bantime.increment = false\nbantime = 10m\nbantime.increment = false\n";
        let out = set_bantime(text, "2h");
        assert!(out.contains("# bantime = 1h"));
        assert!(out.contains("# bantime.increment = false"));
        assert!(out.contains("\nbantime.increment = false\n"));
        assert!(out.contains("\nbantime = 2h\n"));
        assert_eq!(current_bantime(&out).as_deref(), Some("2h"));
    }

    #[test]
    fn inserts_when_missing() {
        let out = set_bantime("[DEFAULT]\nmaxretry = 5\n", "1h");
        assert!(out.contains("[DEFAULT]\nbantime = 1h\nmaxretry = 5"));
        assert_eq!(set_bantime("", "1h"), "bantime = 1h\n");
        assert_eq!(current_bantime("no key here"), None);
    }

    #[test]
    fn jail_list_is_parsed_from_client_status() {
        let text = "Status\n|- Number of jail:\t2\n`- Jail list:\tsshd, nginx-http-auth\n";
        assert_eq!(
            parse_jail_list(text),
            vec!["sshd".to_string(), "nginx-http-auth".to_string()]
        );
        assert!(parse_jail_list("no jails here").is_empty());
        assert!(parse_jail_list("`- Jail list:\t\n").is_empty());
    }

    #[test]
    fn jail_status_is_parsed_with_tree_prefixes() {
        let text = "Status for the jail: sshd\n\
|- Filter\n\
|  |- Currently failed:\t5\n\
|  |- Total failed:\t42\n\
|  `- Journal matches:\t_SYSTEMD_UNIT=sshd.service\n\
`- Actions\n\
   |- Currently banned:\t2\n\
   |- Total banned:\t7\n\
   `- Banned IP list:\t203.0.113.5 2001:db8::1\n";
        let jail = parse_jail_status(text);
        assert_eq!(jail.name, "sshd");
        assert_eq!(jail.currently_failed, 5);
        assert_eq!(jail.total_failed, 42);
        assert_eq!(jail.currently_banned, 2);
        assert_eq!(jail.total_banned, 7);
        assert_eq!(jail.banned_ips, vec!["203.0.113.5", "2001:db8::1"]);
        // Missing counters degrade to zero instead of panicking.
        let empty = parse_jail_status("Status for the jail: x");
        assert_eq!(empty.name, "x");
        assert_eq!(empty.total_banned, 0);
        assert!(empty.banned_ips.is_empty());
    }

    #[test]
    fn jail_names_allow_internal_hyphens_and_reject_leading_dash() {
        assert!(valid_jail_name("nginx-http-auth"));
        assert!(valid_jail_name("sshd"));
        assert!(!valid_jail_name("-bad"));
        assert!(!valid_jail_name("bad name"));
        assert!(!valid_jail_name("bad;rm"));
        assert!(!valid_jail_name(""));
    }

    #[test]
    fn ban_refuses_loopback_and_the_active_ssh_client() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(ban_ip(&mut ctx, "sshd", "127.0.0.1").is_err());
        assert!(ban_ip(&mut ctx, "sshd", "not-an-ip").is_err());
        assert!(ban_checked(&mut ctx, "sshd", "203.0.113.9", Some("203.0.113.9")).is_err());
        assert!(ban_ip(&mut ctx, "", "203.0.113.9").is_err());
        // Dry-run with a safe address records the intent without touching the system.
        assert!(ban_checked(&mut ctx, "sshd", "203.0.113.9", None).is_ok());
        assert!(unban_ip(&mut ctx, "sshd", "203.0.113.9").is_ok());
    }
}
