// SPDX-License-Identifier: AGPL-3.0-or-later
#![allow(dead_code)]

//! UFW rule parsing, safe rule deletion and IP ban guards.
//!
//! Every guard here exists to stop a single keystroke from locking the
//! operator out: the SSH allow rule, loopback addresses and the address of the
//! currently connected SSH client are all refused.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::{valid_ip, Ctx};
use anyhow::{anyhow, Result};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub num: u32,
    pub to: String,
    pub action: String,
    pub from: String,
}

impl Rule {
    /// The first port named by the rule, e.g. `22` from `22/tcp`.
    pub fn port(&self) -> Option<u16> {
        let first = self
            .to
            .split_whitespace()
            .next()
            .unwrap_or("")
            .split('/')
            .next()
            .unwrap_or("");
        first.split(',').next().and_then(|p| p.trim().parse().ok())
    }

    pub fn proto(&self) -> &str {
        self.to
            .split_once('/')
            .map(|(_, p)| p.trim())
            .unwrap_or("any")
    }

    pub fn allows(&self) -> bool {
        self.action.to_ascii_uppercase().contains("ALLOW")
    }
}

fn is_verb(token: &str) -> bool {
    matches!(
        token.to_ascii_uppercase().as_str(),
        "ALLOW" | "DENY" | "REJECT" | "LIMIT"
    )
}

/// Parse `ufw status numbered` output.
pub fn parse_numbered(text: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let Some((num, tail)) = rest.split_once(']') else {
            continue;
        };
        let Ok(num) = num.trim().parse::<u32>() else {
            continue;
        };
        let fields: Vec<&str> = tail.split_whitespace().collect();
        let Some(verb_at) = fields.iter().position(|f| is_verb(f)) else {
            continue;
        };
        let to = fields[..verb_at].join(" ");
        if to.is_empty() {
            continue;
        }
        let mut action = fields[verb_at].to_string();
        let mut from_at = verb_at + 1;
        if let Some(next) = fields.get(verb_at + 1) {
            if matches!(next.to_ascii_uppercase().as_str(), "IN" | "OUT" | "FWD") {
                action.push(' ');
                action.push_str(next);
                from_at = verb_at + 2;
            }
        }
        let from = fields[from_at.min(fields.len())..].join(" ");
        out.push(Rule {
            num,
            to,
            action,
            from,
        });
    }
    out
}

fn normalise_ip(text: &str) -> String {
    crate::sys::normalize_ip(text)
}

pub fn is_loopback(ip: &str) -> bool {
    let ip = normalise_ip(ip);
    ip == "::1" || ip == "localhost" || ip.starts_with("127.")
}

/// True for sources that mean "the whole internet", which must never be
/// deleted blindly.
pub fn is_blanket(from: &str) -> bool {
    let from = from.trim().to_ascii_lowercase();
    matches!(
        from.as_str(),
        "anywhere" | "anywhere (v6)" | "0.0.0.0/0" | "::/0" | "any" | ""
    )
}

/// Guard a deletion. `ssh_port` is the port SSH listens on; `client_ip` is the
/// address currently connected over SSH, if any.
pub fn guard_delete(rule: &Rule, ssh_port: &str, client_ip: Option<&str>) -> Result<()> {
    if rule.port().map(|p| p.to_string()).as_deref() == Some(ssh_port.trim()) && rule.allows() {
        return Err(anyhow!(
            "refusing to delete the SSH allow rule ({}) — you would lose remote access",
            rule.to
        ));
    }
    if is_blanket(&rule.from) {
        return Err(anyhow!(
            "refusing to delete rule #{} because it applies to every source",
            rule.num
        ));
    }
    let from = normalise_ip(&rule.from);
    if is_loopback(&from) {
        return Err(anyhow!(
            "refusing to delete rule #{} for the loopback address {}",
            rule.num,
            from
        ));
    }
    if let Some(client) = client_ip {
        if from == normalise_ip(client) {
            return Err(anyhow!(
                "refusing to delete rule #{} for your own SSH client address {}",
                rule.num,
                from
            ));
        }
    }
    Ok(())
}

/// Guard adding a deny/ban rule for a remote address.
pub fn guard_ban(ip: &str, client_ip: Option<&str>) -> Result<()> {
    let ip = normalise_ip(ip);
    if !valid_ip(&ip) {
        return Err(anyhow!("'{}' is not a valid IP address", ip));
    }
    if is_loopback(&ip) {
        return Err(anyhow!("refusing to ban the loopback address {}", ip));
    }
    if let Some(client) = client_ip {
        if ip == normalise_ip(client) {
            return Err(anyhow!(
                "refusing to ban your own SSH client address {}",
                ip
            ));
        }
    }
    Ok(())
}

fn run(args: &[&str]) -> Result<String> {
    let out = Command::new("ufw")
        .args(args)
        .output()
        .map_err(|e| anyhow!("could not run ufw: {}", e))?;
    if !out.status.success() {
        return Err(anyhow!(
            "ufw failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// ufw accepts a single port, a comma list, or an inclusive range, with an
/// optional tcp/udp protocol.
pub fn valid_rule_target(port: &str, proto: &str) -> bool {
    if !matches!(proto, "tcp" | "udp") {
        return false;
    }
    !port.trim().is_empty()
        && port.split(',').all(|part| {
            let part = part.trim();
            match part.split_once(':') {
                Some((start, end)) => {
                    crate::sys::valid_port(start)
                        && crate::sys::valid_port(end)
                        && start.parse::<u32>().unwrap_or(u32::MAX)
                            <= end.parse::<u32>().unwrap_or(0)
                }
                None => crate::sys::valid_port(part),
            }
        })
}

/// Locate the exact rule again in a fresh `ufw status numbered` listing.
/// Rule numbers shift whenever a rule above them changes, so a stale number
/// must never be deleted blindly.
pub fn find_same_rule(fresh: &[Rule], stale: &Rule) -> Option<Rule> {
    fresh
        .iter()
        .find(|r| {
            r.num == stale.num
                && r.to == stale.to
                && r.action == stale.action
                && r.from == stale.from
        })
        .cloned()
}

pub fn available() -> bool {
    have("ufw")
}

fn firewall_cmd(args: &[&str]) -> Result<String> {
    let out = Command::new("firewall-cmd")
        .args(args)
        .output()
        .map_err(|e| anyhow!("could not run firewall-cmd: {}", e))?;
    if !out.status.success() {
        return Err(anyhow!(
            "firewall-cmd failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// firewalld has no numbered rule table like ufw: expose its ports and
/// services as read-only pseudo-rules for the UI.
pub fn parse_firewalld(ports: &str, services: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    let mut num = 1u32;
    for port in ports.split_whitespace() {
        out.push(Rule {
            num,
            to: port.to_string(),
            action: "ALLOW (firewalld)".into(),
            from: "anywhere".into(),
        });
        num += 1;
    }
    for service in services.split_whitespace() {
        out.push(Rule {
            num,
            to: format!("{} (service)", service),
            action: "ALLOW (firewalld)".into(),
            from: "anywhere".into(),
        });
        num += 1;
    }
    out
}

pub fn firewalld_status(state: &str) -> String {
    if state.trim() == "running" {
        "Status: active (firewalld)".to_string()
    } else {
        "Status: inactive (firewalld)".to_string()
    }
}

/// Explain why firewall edits are unavailable, if they are. ufw is the only
/// backend temper can write safely; firewalld is exposed read-only.
pub fn manage_note() -> Option<&'static str> {
    if have("ufw") {
        None
    } else if have("firewall-cmd") {
        Some("firewalld is read-only here: manage rules with firewall-cmd")
    } else {
        Some("no supported firewall frontend found")
    }
}

pub fn status_text() -> String {
    if have("ufw") {
        return run(&["status"]).unwrap_or_else(|e| format!("(ufw unavailable: {})", e));
    }
    if have("firewall-cmd") {
        let state = Command::new("firewall-cmd")
            .arg("--state")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        return firewalld_status(&state);
    }
    "(no supported firewall frontend found)".to_string()
}

pub fn rules() -> Vec<Rule> {
    if have("ufw") {
        return run(&["status", "numbered"])
            .map(|t| parse_numbered(&t))
            .unwrap_or_default();
    }
    if have("firewall-cmd") {
        let ports = firewall_cmd(&["--list-ports"]).unwrap_or_default();
        let services = firewall_cmd(&["--list-services"]).unwrap_or_default();
        return parse_firewalld(&ports, &services);
    }
    Vec::new()
}

pub fn is_active() -> bool {
    status_text().contains("Status: active")
}

pub fn add_rule(ctx: &mut Ctx, port: &str, proto: &str, from: Option<&str>) -> Result<()> {
    let proto = if proto.is_empty() { "tcp" } else { proto };
    if !valid_rule_target(port, proto) {
        return Err(anyhow!(
            "invalid firewall port '{}' or protocol '{}' (use e.g. 80/tcp or 9000:9010/udp)",
            port,
            proto
        ));
    }
    let mut args: Vec<String> = vec!["allow".into()];
    if let Some(from) = from.map(str::trim).filter(|f| !f.is_empty()) {
        if !valid_ip(from) {
            return Err(anyhow!("'{}' is not a valid source address", from));
        }
        args.push("from".into());
        args.push(from.to_string());
        args.push("to".into());
        args.push("any".into());
        args.push("port".into());
        args.push(port.to_string());
        args.push("proto".into());
        args.push(proto.to_string());
    } else {
        args.push(format!("{}/{}", port, proto));
    }
    let mut full: Vec<String> = vec!["ufw".to_string()];
    full.extend(args);
    let result = ctx.run_cmd(
        &format!("Allow {} {}/{}", from.unwrap_or("any"), port, proto),
        &full,
    );
    audit::append(
        "firewall",
        "add-rule",
        format!("{}/{}", port, proto),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "allowed".into()),
    );
    result
}

pub fn delete_rule(ctx: &mut Ctx, rule: &Rule) -> Result<()> {
    if !have("ufw") {
        return Err(anyhow!(
            "firewalld is read-only here: manage rules with firewall-cmd (or install ufw)"
        ));
    }
    let ssh_port = ctx.ssh_port_effective.clone();
    let client = crate::sys::current_ssh_client_ip();
    guard_delete(rule, &ssh_port, client.as_deref())?;
    // Re-read the live table: if anything was added or removed since the UI
    // snapshot, rule #N may now be a different (possibly SSH) rule.
    let fresh = match run(&["status", "numbered"]) {
        Ok(text) => parse_numbered(&text),
        Err(e) => {
            return Err(anyhow!(
                "cannot re-read firewall rules before deleting ({}); nothing was deleted",
                e
            ))
        }
    };
    let Some(confirmed) = find_same_rule(&fresh, rule) else {
        return Err(anyhow!(
            "firewall rule #{} changed since the list was loaded; refresh and retry",
            rule.num
        ));
    };
    guard_delete(&confirmed, &ssh_port, client.as_deref())?;
    let num = confirmed.num.to_string();
    let result = ctx.run_cmd(
        &format!("Delete firewall rule #{}", confirmed.num),
        &["ufw", "--force", "delete", &num],
    );
    audit::append(
        "firewall",
        "delete-rule",
        format!("#{} {}", confirmed.num, confirmed.to),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "deleted".into()),
    );
    result
}

pub fn ban_ip(ctx: &mut Ctx, ip: &str) -> Result<()> {
    if !have("ufw") {
        return Err(anyhow!(
            "firewalld is read-only here: add a deny rule with firewall-cmd (or install ufw)"
        ));
    }
    guard_ban(ip, crate::sys::current_ssh_client_ip().as_deref())?;
    let result = ctx.run_cmd(
        &format!("Ban {}", ip),
        &["ufw", "insert", "1", "deny", "from", ip],
    );
    audit::append(
        "firewall",
        "ban",
        ip,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "banned".into()),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = "\
Status: active

     To                         Action      From
     --                         ------      ----
[ 1] 22/tcp                     ALLOW IN    Anywhere
[ 2] 80,443/tcp                 ALLOW IN    Anywhere
[ 3] 5432/tcp                   DENY IN     203.0.113.9
[ 4] Anywhere                   DENY IN     198.51.100.7
";

    #[test]
    fn parses_numbered_ufw_output() {
        let rows = parse_numbered(STATUS);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].num, 1);
        assert_eq!(rows[0].port(), Some(22));
        assert_eq!(rows[0].proto(), "tcp");
        assert!(rows[0].allows());
        assert_eq!(rows[1].port(), Some(80));
        assert!(!rows[2].allows());
        assert_eq!(rows[2].from, "203.0.113.9");
        assert_eq!(rows[3].to, "Anywhere");
    }

    #[test]
    fn parses_firewalld_ports_and_services() {
        let rows = parse_firewalld("80/tcp 443/tcp 1025-65535/udp", "ssh dhcpv6-client");
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].to, "80/tcp");
        assert!(rows[0].allows());
        assert_eq!(rows[0].port(), Some(80));
        assert_eq!(rows[3].to, "ssh (service)");
        assert_eq!(firewalld_status("running"), "Status: active (firewalld)");
        assert_eq!(
            firewalld_status("not running"),
            "Status: inactive (firewalld)"
        );
    }

    #[test]
    fn rule_targets_are_validated() {
        assert!(valid_rule_target("22", "tcp"));
        assert!(valid_rule_target("80,443", "tcp"));
        assert!(valid_rule_target("9000:9010", "udp"));
        assert!(!valid_rule_target("0", "tcp"));
        assert!(!valid_rule_target("70000", "tcp"));
        assert!(!valid_rule_target("9010:9000", "tcp"));
        assert!(!valid_rule_target("22", "icmp"));
        assert!(!valid_rule_target("22 -j ACCEPT", "tcp"));
        assert!(!valid_rule_target("", "tcp"));
    }

    #[test]
    fn stale_rule_numbers_are_detected() {
        let stale = parse_numbered(STATUS).remove(0);
        // Same listing: the rule is found.
        assert!(find_same_rule(&parse_numbered(STATUS), &stale).is_some());
        // A rule inserted above shifts every number: #1 is now something else.
        let shifted = parse_numbered(
            "[ 1] 8080/tcp                   ALLOW IN    Anywhere\n[ 2] 22/tcp                     ALLOW IN    Anywhere\n",
        );
        assert!(find_same_rule(&shifted, &stale).is_none());
        // Same number but the content changed.
        let changed = parse_numbered("[ 1] 22/tcp                     ALLOW IN    10.0.0.0/8\n");
        assert!(find_same_rule(&changed, &stale).is_none());
    }

    #[test]
    fn ssh_rule_delete_is_refused() {
        let rows = parse_numbered(STATUS);
        let err = guard_delete(&rows[0], "22", None).unwrap_err().to_string();
        assert!(err.contains("SSH allow rule"), "{err}");
    }

    #[test]
    fn blanket_and_loopback_rules_are_refused() {
        let rows = parse_numbered(STATUS);
        assert!(guard_delete(&rows[1], "2222", None).is_err());
        let loopback = Rule {
            num: 9,
            to: "8080/tcp".into(),
            action: "DENY IN".into(),
            from: "127.0.0.1".into(),
        };
        assert!(guard_delete(&loopback, "22", None).is_err());
        let client = Rule {
            num: 10,
            to: "9000/tcp".into(),
            action: "DENY IN".into(),
            from: "192.0.2.10".into(),
        };
        assert!(guard_delete(&client, "22", Some("192.0.2.10")).is_err());
        // A normal, non-blanket rule for another port is deletable.
        let ok = Rule {
            num: 11,
            to: "8443/tcp".into(),
            action: "ALLOW IN".into(),
            from: "203.0.113.5".into(),
        };
        assert!(guard_delete(&ok, "22", None).is_ok());
    }

    #[test]
    fn ban_guard_protects_loopback_and_client() {
        assert!(guard_ban("127.0.0.1", None).is_err());
        assert!(guard_ban("::1", None).is_err());
        assert!(guard_ban("192.0.2.10", Some("192.0.2.10")).is_err());
        assert!(guard_ban("not-an-ip", None).is_err());
        assert!(guard_ban("198.51.100.7", Some("192.0.2.10")).is_ok());
    }

    #[test]
    fn mapped_ipv6_forms_still_hit_the_guards() {
        // `ss` can report the SSH client as ::ffff:192.0.2.10 while
        // $SSH_CLIENT says 192.0.2.10; both must be recognised as the same.
        assert!(guard_ban("::ffff:192.0.2.10", Some("192.0.2.10")).is_err());
        assert!(guard_ban("192.0.2.10", Some("::ffff:192.0.2.10")).is_err());
        assert!(guard_ban("::ffff:127.0.0.1", None).is_err());
        let rule = Rule {
            num: 12,
            to: "9000/tcp".into(),
            action: "ALLOW IN".into(),
            from: "::ffff:192.0.2.10".into(),
        };
        assert!(guard_delete(&rule, "22", Some("192.0.2.10")).is_err());
    }
}
