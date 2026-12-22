// SPDX-License-Identifier: AGPL-3.0-or-later

//! Quick host settings: safe, single-action host tweaks with backups and audit.

use crate::audit;
use crate::sys::{cmd::have, Ctx};
use anyhow::{anyhow, Result};
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostsLine {
    Raw(String),
    Entry(HostEntry),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEntry {
    pub ip: String,
    pub names: Vec<String>,
}

/// Parse `/etc/hosts` while preserving comments and blank lines verbatim.
pub fn parse_hosts(text: &str) -> Vec<HostsLine> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push(HostsLine::Raw(line.to_string()));
            continue;
        }
        let content = line.split('#').next().unwrap_or("");
        let mut parts = content.split_whitespace();
        let Some(ip) = parts.next() else {
            out.push(HostsLine::Raw(line.to_string()));
            continue;
        };
        let names: Vec<String> = parts.map(str::to_string).collect();
        if names.is_empty() {
            out.push(HostsLine::Raw(line.to_string()));
        } else {
            out.push(HostsLine::Entry(HostEntry {
                ip: ip.to_string(),
                names,
            }));
        }
    }
    out
}

pub fn render_hosts(lines: &[HostsLine]) -> String {
    let mut out = String::new();
    for line in lines {
        match line {
            HostsLine::Raw(raw) => out.push_str(raw),
            HostsLine::Entry(entry) => {
                out.push_str(&format!("{}\t{}", entry.ip, entry.names.join(" ")));
            }
        }
        out.push('\n');
    }
    out
}

/// Replace (or insert) the `127.0.1.1` hostname mapping.
pub fn set_hostname_in_hosts(text: &str, name: &str) -> String {
    let mut lines = parse_hosts(text);
    let mut replaced = false;
    for line in lines.iter_mut() {
        if let HostsLine::Entry(entry) = line {
            if entry.ip == "127.0.1.1" {
                entry.names = vec![name.to_string()];
                replaced = true;
            }
        }
    }
    if !replaced {
        lines.push(HostsLine::Entry(HostEntry {
            ip: "127.0.1.1".to_string(),
            names: vec![name.to_string()],
        }));
    }
    render_hosts(&lines)
}

pub fn validate_dns_servers(input: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for token in input.split(|c: char| c == ',' || c.is_whitespace()) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let ip: IpAddr = token
            .parse()
            .map_err(|_| anyhow!("'{}' is not a valid IPv4 or IPv6 address", token))?;
        out.push(ip.to_string());
    }
    if out.is_empty() {
        return Err(anyhow!("enter at least one DNS server address"));
    }
    Ok(out)
}

/// Extract resolver addresses from the `[Resolve]` drop-in temper writes.
pub fn parse_dns_dropin(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("DNS="))
        .flat_map(|s| s.split_whitespace())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn read_dns_servers() -> Vec<String> {
    // When systemd-resolved owns resolution, resolv.conf only mirrors its
    // state; the drop-in temper wrote is the authoritative configuration.
    let link = fs::read_link("/etc/resolv.conf")
        .ok()
        .map(|p| p.to_string_lossy().to_string());
    let resolved_running = Path::new("/run/systemd/resolve").exists();
    if dns_target(link.as_deref(), resolved_running) == DnsTarget::ResolvedDropIn {
        if let Ok(text) = fs::read_to_string("/etc/systemd/resolved.conf.d/99-temper-dns.conf") {
            let servers = parse_dns_dropin(&text);
            if !servers.is_empty() {
                return servers;
            }
        }
    }
    if let Ok(text) = fs::read_to_string("/etc/resolv.conf") {
        return text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("nameserver "))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    Vec::new()
}

/// Localhost mappings that must never be removed from /etc/hosts.
pub fn is_protected_host_ip(ip: &str) -> bool {
    matches!(ip.trim(), "127.0.0.1" | "::1")
}

pub fn read_hostname() -> String {
    crate::sys::hostname()
}

#[allow(dead_code)]
pub fn timezones() -> Vec<String> {
    if have("timedatectl") {
        if let Ok(out) = Command::new("timedatectl").arg("list-timezones").output() {
            if out.status.success() {
                let list: Vec<String> = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                if !list.is_empty() {
                    return list;
                }
            }
        }
    }
    if let Ok(text) = fs::read_to_string("/usr/share/zoneinfo/zone.tab") {
        let mut list: Vec<String> = text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| l.split_whitespace().nth(2))
            .map(str::to_string)
            .collect();
        list.sort();
        list.dedup();
        if !list.is_empty() {
            return list;
        }
    }
    vec!["UTC".to_string()]
}

fn audit_action(action: &str, target: &str, result: &Result<()>) {
    audit::append(
        "quick-settings",
        action,
        target,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "applied".to_string()),
    );
}

fn set_hostname_with(ctx: &mut Ctx, name: &str, has_hostnamectl: bool) -> Result<()> {
    if has_hostnamectl {
        ctx.run_cmd("Set hostname", &["hostnamectl", "set-hostname", name])?;
    } else {
        ctx.write_config_file("/etc/hostname", 0o644, &format!("{}\n", name));
        ctx.run_cmd("Apply hostname", &["hostname", name])?;
    }
    let hosts = fs::read_to_string("/etc/hosts").unwrap_or_default();
    let updated = set_hostname_in_hosts(&hosts, name);
    ctx.write_config_file("/etc/hosts", 0o644, &updated);
    Ok(())
}

pub fn set_hostname(ctx: &mut Ctx, name: &str) -> Result<()> {
    let name = name.trim();
    if !crate::sys::valid_hostname(name) {
        return Err(anyhow!("invalid hostname '{}'", name));
    }
    let result = set_hostname_with(ctx, name, have("hostnamectl"));
    audit_action("set-hostname", name, &result);
    result
}

/// Where a DNS change should be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsTarget {
    /// systemd-resolved owns resolution: write a drop-in and restart it.
    ResolvedDropIn,
    /// Plain `/etc/resolv.conf` (possibly a symlink we must write through).
    ResolvConf,
}

/// Decide the DNS write target. A resolv.conf symlink pointing into
/// systemd/resolve means resolved owns the file; resolved running is enough
/// even when the symlink is absent. Any other setup edits resolv.conf itself.
pub fn dns_target(resolv_symlink: Option<&str>, resolved_running: bool) -> DnsTarget {
    let symlink_is_resolved = resolv_symlink
        .map(|t| t.contains("systemd/resolve") || t.contains("systemd-resolved"))
        .unwrap_or(false);
    if symlink_is_resolved || resolved_running {
        DnsTarget::ResolvedDropIn
    } else {
        DnsTarget::ResolvConf
    }
}

/// Rewrite only the `nameserver` lines, keeping `search`, `domain`, `options`
/// and any other administrator directives intact.
pub fn render_resolv_conf(existing: &str, servers: &[String]) -> String {
    let mut out = String::from("# Managed by temper\n");
    for server in servers {
        out.push_str(&format!("nameserver {}\n", server));
    }
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("nameserver")
            || trimmed == "# Managed by temper"
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn set_dns(ctx: &mut Ctx, servers: &[String]) -> Result<()> {
    if servers.is_empty() {
        return Err(anyhow!("no DNS servers supplied"));
    }
    let result: Result<()> = {
        let link = fs::read_link("/etc/resolv.conf")
            .ok()
            .map(|p| p.to_string_lossy().to_string());
        let resolved_running = Path::new("/run/systemd/resolve").exists();
        match dns_target(link.as_deref(), resolved_running) {
            DnsTarget::ResolvedDropIn => {
                let mut cfg = crate::dns::ResolvedConfig::load();
                cfg.set("dns", &servers.join(" "));
                crate::dns::apply_resolved_config(ctx, &cfg)?;
            }
            DnsTarget::ResolvConf => {
                // Never rename over a symlink: write through it to the real
                // file so a NetworkManager/resolved-managed link survives.
                let real = fs::canonicalize("/etc/resolv.conf")
                    .unwrap_or_else(|_| PathBuf::from("/etc/resolv.conf"));
                let existing = fs::read_to_string(&real).unwrap_or_default();
                let content = render_resolv_conf(&existing, servers);
                ctx.write_config_file(real.to_string_lossy().as_ref(), 0o644, &content);
            }
        };
        Ok(())
    };
    audit_action("set-dns", &servers.join(","), &result);
    result
}

pub fn set_hosts(ctx: &mut Ctx, lines: &[HostsLine]) -> Result<()> {
    let content = render_hosts(lines);
    let result: Result<()> = {
        ctx.write_config_file("/etc/hosts", 0o644, &content);
        Ok(())
    };
    audit_action("set-hosts", "entries", &result);
    result
}

pub fn set_timezone(ctx: &mut Ctx, tz: &str) -> Result<()> {
    let tz = tz.trim();
    if tz.is_empty()
        || !tz
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
    {
        return Err(anyhow!("invalid timezone '{}'", tz));
    }
    let result: Result<()> = {
        if have("timedatectl") {
            ctx.run_cmd("Set timezone", &["timedatectl", "set-timezone", tz])?;
        } else if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would set /etc/timezone to {} and link /etc/localtime",
                tz
            ));
        } else {
            ctx.write_config_file("/etc/timezone", 0o644, &format!("{}\n", tz));
            let target = format!("/usr/share/zoneinfo/{}", tz);
            if Path::new(&target).exists() {
                let _ = std::fs::remove_file("/etc/localtime");
                let _ = std::os::unix::fs::symlink(&target, "/etc/localtime");
            }
        }
        Ok(())
    };
    audit_action("set-timezone", tz, &result);
    result
}

fn parse_locale_lang(text: &str) -> Option<String> {
    let mut lang = String::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == "LANG" {
                lang = value
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
            }
        }
    }
    if lang.is_empty() {
        None
    } else {
        Some(lang)
    }
}

/// Read `LANG=...` from `/etc/locale.conf` contents (default `C.UTF-8`).
#[cfg(test)]
pub fn parse_locale_conf(text: &str) -> String {
    parse_locale_lang(text).unwrap_or_else(|| "C.UTF-8".to_string())
}

fn read_locale_from(paths: &[&str]) -> String {
    for path in paths {
        if let Ok(text) = fs::read_to_string(path) {
            if let Some(lang) = parse_locale_lang(&text) {
                return lang;
            }
        }
    }
    "C.UTF-8".to_string()
}

pub fn read_locale() -> String {
    read_locale_from(&["/etc/locale.conf", "/etc/default/locale"])
}

fn locale_fallback_path(family: &str) -> &'static str {
    if family == "debian" {
        "/etc/default/locale"
    } else {
        "/etc/locale.conf"
    }
}

pub fn validate_locale(locale: &str) -> Result<()> {
    let locale = locale.trim();
    if locale.is_empty()
        || locale.len() > 64
        || !locale
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err(anyhow!("invalid locale '{}'", locale));
    }
    Ok(())
}

pub fn render_locale_conf(existing: &str, locale: &str) -> String {
    let trailing = existing.ends_with('\n') || existing.is_empty();
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let mut replaced = false;
    for line in lines.iter_mut() {
        let body = line.split('#').next().unwrap_or("").trim();
        if let Some((key, _)) = body.split_once('=') {
            if key.trim() == "LANG" {
                *line = format!("LANG={}", locale);
                replaced = true;
            }
        }
    }
    if !replaced {
        lines.push(format!("LANG={}", locale));
    }
    let mut out = lines.join("\n");
    if trailing {
        out.push('\n');
    }
    out
}

pub fn set_locale(ctx: &mut Ctx, locale: &str) -> Result<()> {
    let locale = locale.trim();
    validate_locale(locale)?;
    let result: Result<()> = (|| {
        if have("localectl") {
            let assignment = format!("LANG={}", locale);
            ctx.run_cmd(
                "Set system locale",
                &["localectl", "set-locale", assignment.as_str()],
            )?;
        } else {
            let path = locale_fallback_path(&ctx.env.os_family);
            let existing = fs::read_to_string(path).unwrap_or_default();
            let content = render_locale_conf(&existing, locale);
            ctx.write_config_file(path, 0o644, &content);
        }
        Ok(())
    })();
    audit_action("set-locale", locale, &result);
    result
}

pub fn reboot(ctx: &mut Ctx) -> Result<()> {
    let result = ctx.run_cmd("Reboot the server", &["systemctl", "reboot"]);
    audit_action("reboot", "server", &result);
    result
}

pub fn poweroff(ctx: &mut Ctx) -> Result<()> {
    let result = ctx.run_cmd("Power off the server", &["systemctl", "poweroff"]);
    audit_action("poweroff", "server", &result);
    result
}

/// Chrony drop-in path and systemd unit for the detected platform family.
pub fn chrony_ntp_target(family: &str) -> (&'static str, &'static str) {
    if family == "rhel" {
        ("/etc/chrony.d/99-temper-ntp.conf", "chronyd")
    } else {
        ("/etc/chrony/conf.d/99-temper-ntp.conf", "chrony")
    }
}

fn set_ntp_with(ctx: &mut Ctx, server: &str, has_chrony: bool) -> Result<()> {
    if has_chrony {
        let (path, unit) = chrony_ntp_target(&ctx.env.os_family);
        ctx.write_config_file(path, 0o644, &format!("server {} iburst\n", server));
        let _ = ctx.run_cmd(
            &format!("Restart {}", unit),
            &["systemctl", "restart", unit],
        );
    } else {
        let content = format!("# Managed by temper\n[Time]\nNTP={}\n", server);
        ctx.write_config_file(
            "/etc/systemd/timesyncd.conf.d/99-temper.conf",
            0o644,
            &content,
        );
        let _ = ctx.run_cmd(
            "Restart systemd-timesyncd",
            &["systemctl", "restart", "systemd-timesyncd"],
        );
    }
    Ok(())
}

pub fn set_ntp(ctx: &mut Ctx, server: &str) -> Result<()> {
    let server = server.trim();
    if server.is_empty()
        || !server
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'))
    {
        return Err(anyhow!("invalid NTP server '{}'", server));
    }
    let result = set_ntp_with(ctx, server, have("chronyc") || have("chronyd"));
    audit_action("set-ntp", server, &result);
    result
}

pub fn sync_now(ctx: &mut Ctx) -> Result<()> {
    let result = (|| -> Result<()> {
        if have("chronyc") {
            ctx.run_cmd("Step the clock with chrony", &["chronyc", "makestep"])?;
        } else if ctx.is_systemd() {
            ctx.run_cmd(
                "Restart time sync",
                &["systemctl", "restart", "systemd-timesyncd"],
            )?;
        } else {
            return Err(anyhow!("no supported time sync service found"));
        }
        Ok(())
    })();
    audit_action("sync-now", "clock", &result);
    result
}

pub fn validate_password_input(user: &str, password: &str) -> Result<()> {
    let user = user.trim();
    if user.is_empty()
        || user.contains(':')
        || user.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(anyhow!("invalid user name"));
    }
    if password.len() < 6 {
        return Err(anyhow!("password must be at least 6 characters"));
    }
    // chpasswd reads one `user:password` record per line: a newline in either
    // field would inject a second record (e.g. for root).
    if password.chars().any(|c| c.is_control()) {
        return Err(anyhow!("password must not contain control characters"));
    }
    Ok(())
}

pub fn change_password(ctx: &mut Ctx, user: &str, password: &str) -> Result<()> {
    validate_password_input(user, password)?;
    let user = user.trim();
    let result = (|| -> Result<()> {
        if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would change the password for user {}",
                user
            ));
            return Ok(());
        }
        let mut child = Command::new("chpasswd")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow!("could not run chpasswd: {}", e))?;
        if let Some(stdin) = child.stdin.as_mut() {
            writeln!(stdin, "{}:{}", user, password)?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| anyhow!("chpasswd failed: {}", e))?;
        if !out.status.success() {
            return Err(anyhow!(
                "chpasswd failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(())
    })();
    audit_action("change-password", user, &result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localhost_entries_are_protected() {
        assert!(is_protected_host_ip("127.0.0.1"));
        assert!(is_protected_host_ip("::1"));
        assert!(!is_protected_host_ip("10.0.0.5"));
    }

    #[test]
    fn hosts_parse_and_render_roundtrip() {
        let text = "# header\n127.0.0.1\tlocalhost\n\n10.0.0.5 db.internal db # inline\n";
        let parsed = parse_hosts(text);
        let rendered = render_hosts(&parsed);
        assert_eq!(parse_hosts(&rendered), parsed);
        assert!(rendered.contains("10.0.0.5\tdb.internal db"));
    }

    #[test]
    fn hostname_mapping_is_replaced_not_duplicated() {
        let text = "127.0.0.1 localhost\n127.0.1.1 oldhost\n";
        let updated = set_hostname_in_hosts(text, "newhost");
        assert!(updated.contains("127.0.1.1\tnewhost"));
        assert!(!updated.contains("oldhost"));
        assert_eq!(updated.matches("127.0.1.1").count(), 1);
    }

    #[test]
    fn dns_validation_is_strict() {
        assert_eq!(
            validate_dns_servers("1.1.1.1, 8.8.8.8 2606:4700:4700::1111").unwrap(),
            vec!["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"]
        );
        assert!(validate_dns_servers("1.1.1.999").is_err());
        assert!(validate_dns_servers("not-an-ip").is_err());
        assert!(validate_dns_servers("   ").is_err());
    }

    #[test]
    fn dns_target_follows_resolved_only_when_it_owns_resolv_conf() {
        assert_eq!(
            dns_target(Some("../run/systemd/resolve/stub-resolv.conf"), false),
            DnsTarget::ResolvedDropIn
        );
        assert_eq!(dns_target(None, true), DnsTarget::ResolvedDropIn);
        // A symlink owned by NetworkManager must be edited via resolv.conf.
        assert_eq!(
            dns_target(Some("/run/NetworkManager/resolv.conf"), false),
            DnsTarget::ResolvConf
        );
        assert_eq!(dns_target(None, false), DnsTarget::ResolvConf);
    }

    #[test]
    fn resolv_conf_rewrite_keeps_search_and_options() {
        let existing =
            "# old header\nnameserver 9.9.9.9\nsearch example.com\noptions edns0 rotate\n";
        let out = render_resolv_conf(existing, &["1.1.1.1".to_string(), "::1".to_string()]);
        assert!(out.contains("nameserver 1.1.1.1"));
        assert!(out.contains("nameserver ::1"));
        assert!(!out.contains("9.9.9.9"));
        assert!(out.contains("search example.com"));
        assert!(out.contains("options edns0 rotate"));
        assert_eq!(out.matches("nameserver").count(), 2);
    }

    #[test]
    fn resolved_dropin_dns_is_parsed() {
        let text =
            "# Managed by temper\n[Resolve]\nDNS=1.1.1.1 2606:4700:4700::1111\nFallbackDNS=\n";
        assert_eq!(
            parse_dns_dropin(text),
            vec!["1.1.1.1", "2606:4700:4700::1111"]
        );
        assert!(parse_dns_dropin("[Resolve]\nDNS=\n").is_empty());
    }

    #[test]
    fn locale_reads_validates_and_writes_in_dry_run() {
        let text = "LANG=en_US.UTF-8\nLC_TIME=C\n";
        assert_eq!(parse_locale_conf(text), "en_US.UTF-8");
        assert_eq!(parse_locale_conf(""), "C.UTF-8");
        assert_eq!(parse_locale_conf("LANG=\"de_DE.UTF-8\"\n"), "de_DE.UTF-8");
        assert!(validate_locale("en_US.UTF-8").is_ok());
        assert!(validate_locale("C.UTF-8").is_ok());
        assert!(validate_locale("bad locale").is_err());
        assert!(validate_locale("x;rm -rf /").is_err());
        assert!(validate_locale("").is_err());
        let rendered = render_locale_conf("# comment\nLANG=C\nLC_TIME=C\n", "en_US.UTF-8");
        assert!(rendered.contains("# comment"));
        assert!(rendered.contains("LANG=en_US.UTF-8\n"));
        assert!(rendered.contains("LC_TIME=C\n"));
        assert!(!rendered.contains("LANG=C\n"));
        let appended = render_locale_conf("LC_TIME=C\n", "C.UTF-8");
        assert!(appended.contains("LANG=C.UTF-8\n"));
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(set_locale(&mut ctx, "en_US.UTF-8").is_ok());
        assert!(set_locale(&mut ctx, "bad locale").is_err());
    }

    #[test]
    fn power_actions_honor_dry_run() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(reboot(&mut ctx).is_ok());
        assert!(poweroff(&mut ctx).is_ok());
    }

    #[test]
    fn password_input_cannot_inject_extra_chpasswd_records() {
        assert!(validate_password_input("root", "goodpassword").is_ok());
        assert!(validate_password_input("root", "short").is_err());
        assert!(validate_password_input("root", "abc\ndef\nroot:evilpass").is_err());
        assert!(validate_password_input("root", "abc\rdef").is_err());
        assert!(validate_password_input("ro:ot", "goodpassword").is_err());
        assert!(validate_password_input("ro ot", "goodpassword").is_err());
        assert!(validate_password_input("", "goodpassword").is_err());
    }

    fn unique_tmp(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "temper-quick-{}-{}-{}",
            label,
            std::process::id(),
            nanos
        ))
    }

    fn dry_run_log(ctx: &Ctx) -> String {
        std::fs::read_to_string(ctx.log_file_path().expect("dry-run context has a log"))
            .unwrap_or_default()
    }

    #[test]
    fn locale_reads_both_paths_and_chooses_family_fallback_write_path() {
        let dir = unique_tmp("locale");
        fs::create_dir_all(&dir).unwrap();
        let rhel = dir.join("locale.conf");
        let debian = dir.join("default-locale");
        fs::write(&rhel, "LANG=de_DE.UTF-8\nLC_TIME=C\n").unwrap();
        fs::write(&debian, "LANG=fr_FR.UTF-8\n").unwrap();
        let both = [rhel.to_str().unwrap(), debian.to_str().unwrap()];
        assert_eq!(read_locale_from(&both), "de_DE.UTF-8");

        // A locale.conf without LANG falls through to /etc/default/locale.
        fs::write(&rhel, "LC_TIME=C\n").unwrap();
        assert_eq!(read_locale_from(&both), "fr_FR.UTF-8");

        // Missing or LANG-less files fall back to C.UTF-8.
        fs::write(&debian, "# no locale here\n").unwrap();
        assert_eq!(read_locale_from(&both), "C.UTF-8");
        assert_eq!(
            read_locale_from(&[dir.join("missing").to_str().unwrap()]),
            "C.UTF-8"
        );

        assert_eq!(locale_fallback_path("debian"), "/etc/default/locale");
        assert_eq!(locale_fallback_path("rhel"), "/etc/locale.conf");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hostname_fallback_writes_hostname_and_runs_hostname_command() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        set_hostname_with(&mut ctx, "edge-01", false).expect("fallback hostname in dry-run");
        let log = dry_run_log(&ctx);
        assert!(log.contains("[dry-run] would write /etc/hostname"), "{log}");
        assert!(
            log.contains("would run (Apply hostname): hostname edge-01"),
            "{log}"
        );
        assert!(log.contains("[dry-run] would write /etc/hosts"), "{log}");

        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        set_hostname_with(&mut ctx, "edge-02", true).expect("hostnamectl hostname in dry-run");
        let log = dry_run_log(&ctx);
        assert!(log.contains("hostnamectl set-hostname edge-02"), "{log}");
        assert!(!log.contains("Apply hostname"), "{log}");
    }

    #[test]
    fn ntp_targets_chrony_per_family_and_timesyncd_fallback() {
        assert_eq!(
            chrony_ntp_target("debian"),
            ("/etc/chrony/conf.d/99-temper-ntp.conf", "chrony")
        );
        assert_eq!(
            chrony_ntp_target("rhel"),
            ("/etc/chrony.d/99-temper-ntp.conf", "chronyd")
        );

        for (family, path, unit) in [
            ("debian", "/etc/chrony/conf.d/99-temper-ntp.conf", "chrony"),
            ("rhel", "/etc/chrony.d/99-temper-ntp.conf", "chronyd"),
        ] {
            let mut ctx =
                crate::sys::Ctx::new(crate::config::Settings::default(), false, true, false);
            ctx.env.os_family = family.into();
            set_ntp_with(&mut ctx, "time.cloudflare.com", true).unwrap();
            let log = dry_run_log(&ctx);
            assert!(log.contains(path), "{family}: {log}");
            assert!(
                log.contains(&format!("systemctl restart {}", unit)),
                "{family}: {log}"
            );
        }

        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        set_ntp_with(&mut ctx, "pool.ntp.org", false).unwrap();
        let log = dry_run_log(&ctx);
        assert!(
            log.contains("would write /etc/systemd/timesyncd.conf.d/99-temper.conf"),
            "{log}"
        );
        assert!(log.contains("systemctl restart systemd-timesyncd"), "{log}");
    }

    #[test]
    fn resolved_dns_update_preserves_tls_dnssec_and_fallback_dns() {
        let base = "[Resolve]\nDNS=1.1.1.1\nFallbackDNS=9.9.9.9\nDNSOverTLS=yes\nDNSSEC=allow-downgrade\nDomains=example.com\n";
        let mut cfg = crate::dns::ResolvedConfig::parse(base);
        cfg.set("dns", &["1.1.1.1", "8.8.8.8"].join(" "));
        let rendered = cfg.render();
        assert!(rendered.contains("DNS=1.1.1.1 8.8.8.8\n"), "{rendered}");
        assert!(rendered.contains("FallbackDNS=9.9.9.9\n"), "{rendered}");
        assert!(rendered.contains("DNSOverTLS=yes\n"), "{rendered}");
        assert!(rendered.contains("DNSSEC=allow-downgrade\n"), "{rendered}");
        assert!(rendered.contains("Domains=example.com\n"), "{rendered}");

        // set_dns honors dry-run on either target without touching the host.
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        set_dns(&mut ctx, &["1.1.1.1".to_string()]).expect("dry-run set_dns");
    }

    #[test]
    fn resolv_conf_rewrite_keeps_unrelated_directives() {
        let existing =
            "search corp.local\noptions edns0 trust-ad\ndomain local\nnameserver 10.0.0.2\n";
        let out = render_resolv_conf(
            existing,
            &["1.1.1.1".to_string(), "2606:4700:4700::1111".to_string()],
        );
        assert!(out.contains("nameserver 1.1.1.1\n"));
        assert!(out.contains("nameserver 2606:4700:4700::1111\n"));
        assert!(!out.contains("nameserver 10.0.0.2"));
        assert!(out.contains("search corp.local\n"));
        assert!(out.contains("options edns0 trust-ad\n"));
        assert!(out.contains("domain local\n"));
        assert_eq!(
            dns_target(Some("/run/systemd/resolve/stub-resolv.conf"), false),
            DnsTarget::ResolvedDropIn
        );
        assert_eq!(dns_target(None, true), DnsTarget::ResolvedDropIn);
        assert_eq!(
            dns_target(Some("/etc/resolv.conf"), false),
            DnsTarget::ResolvConf
        );
    }
}
