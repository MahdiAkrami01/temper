// SPDX-License-Identifier: AGPL-3.0-or-later

//! systemd unit listing and guarded service actions.

use crate::audit;
use crate::sys::{Ctx, Logger};
use anyhow::{anyhow, Result};
use std::collections::BTreeMap;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceRow {
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
    pub enabled: String,
}

impl ServiceRow {
    pub fn is_active(&self) -> bool {
        self.active == "active"
    }

    pub fn is_enabled(&self) -> bool {
        matches!(self.enabled.as_str(), "enabled" | "static" | "alias")
    }
}

fn looks_like_unit(token: &str) -> bool {
    token.ends_with(".service") || token.ends_with(".timer") || token.ends_with(".socket")
}

/// Parse `systemctl list-units --type=service --all --no-pager --no-legend`.
pub fn parse_units(text: &str) -> Vec<ServiceRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(pos) = fields.iter().position(|f| looks_like_unit(f)) else {
            continue;
        };
        let rest = &fields[pos..];
        if rest.len() < 4 {
            continue;
        }
        let description = if rest.len() > 4 {
            rest[4..].join(" ")
        } else {
            String::new()
        };
        out.push(ServiceRow {
            unit: rest[0].to_string(),
            load: rest[1].to_string(),
            active: rest[2].to_string(),
            sub: rest[3].to_string(),
            description,
            enabled: String::new(),
        });
    }
    out
}

/// Parse `systemctl list-unit-files --type=service --no-pager --no-legend`.
pub fn parse_unit_files(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        if looks_like_unit(fields[0]) {
            out.insert(fields[0].to_string(), fields[1].to_string());
        }
    }
    out
}

pub fn merge_unit_files(rows: &mut [ServiceRow], states: &BTreeMap<String, String>) {
    for row in rows.iter_mut() {
        if let Some(state) = states.get(&row.unit) {
            row.enabled = state.clone();
        }
    }
}

fn run(args: &[&str]) -> String {
    Command::new("systemctl")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Collect every service unit and its enablement state. Intended to run on a
/// background thread: it shells out to `systemctl`.
pub fn collect() -> Vec<ServiceRow> {
    let units = run(&[
        "list-units",
        "--type=service",
        "--all",
        "--no-pager",
        "--no-legend",
        "--plain",
    ]);
    let files = run(&[
        "list-unit-files",
        "--type=service",
        "--no-pager",
        "--no-legend",
        "--plain",
    ]);
    let states = parse_unit_files(&files);
    let mut rows = parse_units(&units);
    merge_unit_files(&mut rows, &states);
    // Include unit files that are not loaded at all (disabled/static).
    for (unit, state) in &states {
        if !rows.iter().any(|r| &r.unit == unit) {
            rows.push(ServiceRow {
                unit: unit.clone(),
                load: "not-loaded".into(),
                active: "inactive".into(),
                sub: "dead".into(),
                description: String::new(),
                enabled: state.clone(),
            });
        }
    }
    rows.sort_by(|a, b| a.unit.cmp(&b.unit));
    rows
}

/// Units whose stop/disable can lock the operator out or destabilize the
/// host: SSH access, the journal, and the message bus / login manager.
pub fn is_critical_unit(unit: &str) -> bool {
    let base = unit.split(['.', '@']).next().unwrap_or("");
    matches!(
        base,
        "ssh" | "sshd" | "systemd-journald" | "dbus" | "dbus-broker" | "systemd-logind"
    )
}

pub fn valid_unit(unit: &str) -> bool {
    let unit = unit.trim();
    if unit.is_empty() || unit.len() > 256 || unit.starts_with('-') || unit.contains('/') {
        return false;
    }
    unit.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '@' | '_' | '-' | ':' | '\\'))
}

/// Run one guarded systemctl verb against a validated unit name.
pub fn action(ctx: &mut Ctx, unit: &str, verb: &str) -> Result<()> {
    if !matches!(
        verb,
        "start" | "stop" | "restart" | "enable" | "disable" | "reload"
    ) {
        return Err(anyhow!("unsupported service action '{}'", verb));
    }
    if !valid_unit(unit) {
        return Err(anyhow!("invalid unit name '{}'", unit));
    }
    let result = ctx.run_cmd(
        &format!("systemctl {} {}", verb, unit),
        &["systemctl", verb, unit],
    );
    if let Some(log) = log_ref(ctx) {
        log.debug(&format!("service {} -> {}", unit, verb));
    }
    audit::append(
        "services",
        verb,
        unit,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result
}

fn log_ref(ctx: &Ctx) -> Option<&Logger> {
    Some(&ctx.log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units_and_handles_bullets() {
        let text = "\
  ssh.service loaded active running OpenBSD Secure Shell server
* cron.service loaded failed failed Regular background program processing daemon
  getty@tty1.service loaded active running Getty on tty1
";
        let rows = parse_units(text);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].unit, "ssh.service");
        assert!(rows[0].is_active());
        assert_eq!(rows[0].description, "OpenBSD Secure Shell server");
        assert_eq!(rows[1].active, "failed");
        assert_eq!(rows[1].sub, "failed");
    }

    #[test]
    fn merges_unit_file_state() {
        let files = "\
ssh.service           enabled         enabled
cron.service          enabled         enabled
apache2.service       disabled        disabled
";
        let mut rows = parse_units("  ssh.service loaded active running OpenSSH\n");
        let states = parse_unit_files(files);
        merge_unit_files(&mut rows, &states);
        assert_eq!(rows[0].enabled, "enabled");
        assert!(states.contains_key("apache2.service"));
    }

    #[test]
    fn critical_units_are_recognised() {
        for unit in [
            "ssh.service",
            "sshd.service",
            "ssh.socket",
            "ssh@instance.service",
            "systemd-journald.service",
            "dbus.service",
            "dbus.socket",
            "dbus-broker.service",
            "systemd-logind.service",
        ] {
            assert!(is_critical_unit(unit), "{} should be critical", unit);
        }
        for unit in [
            "cron.service",
            "nginx.service",
            "getty@tty1.service",
            "docker.socket",
        ] {
            assert!(!is_critical_unit(unit), "{} should not be critical", unit);
        }
    }

    #[test]
    fn unit_validation_rejects_flags_and_paths() {
        assert!(valid_unit("ssh.service"));
        assert!(valid_unit("getty@tty1.service"));
        assert!(!valid_unit("--all"));
        assert!(!valid_unit("../../etc/passwd"));
        assert!(!valid_unit(""));
        assert!(!valid_unit("ssh service"));
    }
}
