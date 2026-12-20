// SPDX-License-Identifier: AGPL-3.0-or-later

//! systemd unit listing and guarded service actions.

use crate::audit;
use crate::sys::{Ctx, Logger};
use anyhow::{anyhow, Result};
use std::collections::BTreeMap;
use std::process::Command;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceSpec {
    pub name: String,
    pub description: String,
    pub exec_start: String,
    pub working_dir: String,
    pub user: String,
    pub restart: String,
    pub env_file: String,
    pub enable_now: bool,
}

impl ServiceSpec {
    pub fn unit_name(&self) -> String {
        let name = self.name.trim().trim_end_matches(".service");
        if name.is_empty() {
            "<name>.service".to_string()
        } else {
            format!("{}.service", name)
        }
    }
}

pub fn validate_spec(spec: &ServiceSpec, user_exists: bool) -> Result<()> {
    let name = spec.name.trim().trim_end_matches(".service");
    if name.is_empty()
        || name.len() > 64
        || name.contains('/')
        || name.contains("..")
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '_' | '.' | '-'))
    {
        return Err(anyhow!("invalid service name '{}'", spec.name));
    }
    if spec.description.contains('\n') || spec.description.contains('\r') {
        return Err(anyhow!("Description must be a single line"));
    }
    if spec.exec_start.trim().is_empty() {
        return Err(anyhow!("ExecStart is required"));
    }
    if spec.exec_start.contains('\n') || spec.exec_start.contains('\r') {
        return Err(anyhow!("ExecStart must be a single line"));
    }
    let first = spec.exec_start.split_whitespace().next().unwrap_or("");
    if !first.starts_with('/') {
        return Err(anyhow!(
            "ExecStart must begin with an absolute path (got '{}')",
            first
        ));
    }
    if !spec.working_dir.trim().is_empty()
        && (!spec.working_dir.starts_with('/')
            || spec.working_dir.contains('\n')
            || spec.working_dir.contains('\r'))
    {
        return Err(anyhow!(
            "WorkingDirectory must be an absolute single-line path"
        ));
    }
    if !spec.user.trim().is_empty() {
        if spec.user.contains('\n')
            || spec.user.contains('\r')
            || spec.user.contains(char::is_whitespace)
        {
            return Err(anyhow!("invalid user name"));
        }
        if !user_exists {
            return Err(anyhow!("user '{}' does not exist", spec.user));
        }
    }
    if !matches!(spec.restart.as_str(), "on-failure" | "always" | "no") {
        return Err(anyhow!(
            "Restart must be on-failure, always or no (got '{}')",
            spec.restart
        ));
    }
    if !spec.env_file.trim().is_empty()
        && (!spec.env_file.starts_with('/')
            || spec.env_file.contains('\n')
            || spec.env_file.contains('\r'))
    {
        return Err(anyhow!(
            "EnvironmentFile must be an absolute single-line path"
        ));
    }
    Ok(())
}

pub fn render_unit_file(spec: &ServiceSpec) -> String {
    let unit = spec.unit_name();
    let desc = if spec.description.trim().is_empty() {
        unit.clone()
    } else {
        spec.description.trim().to_string()
    };
    let mut out = format!(
        "[Unit]\nDescription={}\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nExecStart={}\nRestart={}\nRestartSec=5\n",
        desc,
        spec.exec_start.trim(),
        if spec.restart.is_empty() {
            "on-failure"
        } else {
            &spec.restart
        }
    );
    if !spec.working_dir.trim().is_empty() {
        out.push_str(&format!("WorkingDirectory={}\n", spec.working_dir.trim()));
    }
    if !spec.user.trim().is_empty() {
        out.push_str(&format!("User={}\n", spec.user.trim()));
    }
    if !spec.env_file.trim().is_empty() {
        out.push_str(&format!("EnvironmentFile=-{}\n", spec.env_file.trim()));
    }
    out.push_str("NoNewPrivileges=true\nPrivateTmp=true\nProtectSystem=full\nProtectControlGroups=true\nProtectKernelModules=true\n\n[Install]\nWantedBy=multi-user.target\n");
    out
}

pub fn create_service(ctx: &mut Ctx, spec: &ServiceSpec) -> Result<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let user_ok = spec.user.trim().is_empty()
        || crate::users::parse_passwd(&passwd)
            .iter()
            .any(|e| e.name == spec.user.trim());
    validate_spec(spec, user_ok)?;
    let unit = spec.unit_name();
    let path = format!("/etc/systemd/system/{}", unit);
    if std::path::Path::new(&path).exists() {
        return Err(anyhow!("{} already exists", path));
    }
    let content = render_unit_file(spec);
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would write {}:\n{}", path, content));
        return Ok(unit);
    }
    ctx.write_config_file(&path, 0o644, &content);
    if crate::sys::cmd::have("systemd-analyze") {
        match Command::new("systemd-analyze")
            .args(["verify", &path])
            .output()
        {
            Ok(out) if !out.status.success() => {
                ctx.log.warn(&format!(
                    "systemd-analyze verify reported issues for {}: {}",
                    path,
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            _ => {}
        }
    }
    let _ = ctx.run_cmd(
        "Reload systemd manager configuration",
        &["systemctl", "daemon-reload"],
    );
    if spec.enable_now {
        ctx.run_cmd(
            &format!("Enable and start {}", unit),
            &["systemctl", "enable", "--now", &unit],
        )?;
    }
    audit::append("service", "create", &unit, true, path.clone());
    Ok(unit)
}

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
    #[test]
    fn service_spec_validation_is_strict() {
        let mut spec = ServiceSpec {
            name: "demo".into(),
            description: "Demo".into(),
            exec_start: "/usr/bin/demo --flag".into(),
            restart: "on-failure".into(),
            env_file: "/etc/demo.env".into(),
            ..Default::default()
        };
        assert!(validate_spec(&spec, true).is_ok());
        spec.name = "bad name".into();
        assert!(validate_spec(&spec, true).is_err());
        spec.name = "../evil".into();
        assert!(validate_spec(&spec, true).is_err());
        spec.name = "demo".into();
        spec.exec_start = "relative --flag".into();
        assert!(validate_spec(&spec, true).is_err());
        spec.exec_start = "/usr/bin/demo --flag".into();
        for inject in ["bad\nexec", "bad\rline"] {
            spec.exec_start = inject.into();
            assert!(validate_spec(&spec, true).is_err());
            spec.exec_start = "/usr/bin/demo".into();
            spec.description = inject.into();
            assert!(validate_spec(&spec, true).is_err());
            spec.description = "Demo".into();
            spec.working_dir = inject.into();
            assert!(validate_spec(&spec, true).is_err());
            spec.working_dir = String::new();
            spec.env_file = inject.into();
            assert!(validate_spec(&spec, true).is_err());
            spec.env_file = "/etc/demo.env".into();
        }
        spec.restart = "sometimes".into();
        assert!(validate_spec(&spec, true).is_err());
        spec.restart = "always".into();
        spec.user = "ghost".into();
        assert!(validate_spec(&spec, false).is_err());
        assert!(validate_spec(&spec, true).is_ok());
    }

    #[test]
    fn unit_file_renders_expected_sections() {
        let spec = ServiceSpec {
            name: "demo".into(),
            description: "Demo".into(),
            exec_start: "/usr/bin/demo --flag".into(),
            env_file: "/etc/demo.env".into(),
            restart: "always".into(),
            ..Default::default()
        };
        let text = render_unit_file(&spec);
        for needle in [
            "[Unit]",
            "[Service]",
            "[Install]",
            "ExecStart=/usr/bin/demo --flag",
            "Restart=always",
            "EnvironmentFile=-/etc/demo.env",
            "WantedBy=multi-user.target",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        let empty = ServiceSpec::default();
        assert_eq!(empty.unit_name(), "<name>.service");
    }
}
