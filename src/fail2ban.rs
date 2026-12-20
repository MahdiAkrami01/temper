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
