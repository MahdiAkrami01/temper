// SPDX-License-Identifier: AGPL-3.0-or-later

//! SELinux / AppArmor mandatory access control (MAC) inspection and safe,
//! audited, `--dry-run`-honoring actions.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, bail, Result};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MacKind {
    SeLinux,
    AppArmor,
    #[default]
    None,
}

impl MacKind {
    pub fn label(self) -> &'static str {
        match self {
            MacKind::SeLinux => "SELinux",
            MacKind::AppArmor => "AppArmor",
            MacKind::None => "MAC",
        }
    }
}

/// Detect the active/configured MAC subsystem without invoking slow commands
/// beyond a PATH lookup. Safe to call once at startup and cache on the UI.
pub fn detect_mac_kind() -> MacKind {
    if Path::new("/sys/fs/selinux").exists()
        || have("getenforce")
        || Path::new("/etc/selinux/config").exists()
    {
        MacKind::SeLinux
    } else if Path::new("/sys/kernel/security/apparmor").exists() || have("aa-status") {
        MacKind::AppArmor
    } else {
        MacKind::None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeLinuxStatus {
    pub live_mode: String,
    pub boot_mode: String,
    pub policy_type: String,
    pub semanage_installed: bool,
    pub audit2why_installed: bool,
    pub autorelabel_pending: bool,
}

impl Default for SeLinuxStatus {
    fn default() -> Self {
        Self {
            live_mode: "Disabled".into(),
            boot_mode: "disabled".into(),
            policy_type: "targeted".into(),
            semanage_installed: false,
            audit2why_installed: false,
            autorelabel_pending: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeBoolean {
    pub name: String,
    pub live: bool,
    pub persistent: bool,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SePort {
    pub port_type: String,
    pub proto: String,
    pub ports: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MacDenial {
    pub timestamp: String,
    pub comm: String,
    pub source: String,
    pub target: String,
    pub tclass: String,
    pub perms: String,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AaProfile {
    pub name: String,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppArmorStatus {
    pub active: bool,
    pub profiles_loaded: usize,
    pub enforced: usize,
    pub complain: usize,
    pub unconfined: usize,
    pub utils_installed: bool,
    pub profiles: Vec<AaProfile>,
}

#[derive(Debug, Clone, Default)]
pub struct MacSnapshot {
    pub kind: MacKind,
    pub selinux: Option<SeLinuxStatus>,
    pub apparmor: Option<AppArmorStatus>,
    pub booleans: Vec<SeBoolean>,
    pub ports: Vec<SePort>,
    pub denials: Vec<MacDenial>,
}

fn capture(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn capture_any(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program).args(args).output().ok().map(|o| {
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

/// Parse `/etc/selinux/config`: returns `(boot_mode, policy_type)`.
/// Comments and unrelated keys are ignored; unknown/missing values fall back
/// to `"disabled"` and `"targeted"`.
pub fn parse_selinux_config(text: &str) -> (String, String) {
    let mut mode = String::new();
    let mut policy = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some((key, value)) = t.split_once('=') else {
            continue;
        };
        let value = value
            .split('#')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_lowercase();
        match key.trim() {
            "SELINUX" if mode.is_empty() => mode = value,
            "SELINUXTYPE" if policy.is_empty() => policy = value,
            _ => {}
        }
    }
    if mode.is_empty() {
        mode = "disabled".into();
    }
    if policy.is_empty() {
        policy = "targeted".into();
    }
    (mode, policy)
}

/// Update only `SELINUX=` in `/etc/selinux/config`, preserving comments,
/// blank lines, indentation and `SELINUXTYPE=` (and every other key).
pub fn render_selinux_config(existing: &str, mode: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in existing.lines() {
        let trimmed = line.trim_start();
        let key = trimmed.split('=').next().unwrap_or("").trim();
        if !trimmed.starts_with('#') && trimmed.contains('=') && key == "SELINUX" {
            if !replaced {
                let indent = &line[..line.len() - trimmed.len()];
                let suffix = trimmed
                    .split_once('=')
                    .map(|(_, rest)| rest)
                    .and_then(|rest| rest.find('#').map(|idx| rest[idx..].to_string()))
                    .filter(|comment| !comment.is_empty())
                    .map(|comment| format!(" {}", comment.trim()))
                    .unwrap_or_default();
                lines.push(format!("{}SELINUX={}{}", indent, mode, suffix));
                replaced = true;
            }
            // Drop duplicate SELINUX= assignments so the file stays unambiguous.
            continue;
        }
        lines.push(line.to_string());
    }
    if !replaced {
        lines.push(format!("SELINUX={}", mode));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub fn validate_boot_mode(mode: &str) -> Result<String> {
    let m = mode.trim().to_ascii_lowercase();
    if matches!(m.as_str(), "enforcing" | "permissive" | "disabled") {
        Ok(m)
    } else {
        bail!("mode must be enforcing, permissive or disabled")
    }
}

fn selinux_live_mode() -> String {
    if let Ok(text) = fs::read_to_string("/sys/fs/selinux/enforce") {
        return if text.trim() == "1" {
            "Enforcing".into()
        } else {
            "Permissive".into()
        };
    }
    if let Some(out) = capture("getenforce", &[]) {
        match out.trim().to_ascii_lowercase().as_str() {
            "enforcing" => return "Enforcing".into(),
            "permissive" => return "Permissive".into(),
            "disabled" => return "Disabled".into(),
            _ => {}
        }
    }
    if Path::new("/etc/selinux/config").exists() {
        let (boot, _) =
            parse_selinux_config(&fs::read_to_string("/etc/selinux/config").unwrap_or_default());
        if boot == "disabled" {
            return "Disabled".into();
        }
    }
    "Disabled".into()
}

pub fn collect_selinux_status() -> SeLinuxStatus {
    let config = fs::read_to_string("/etc/selinux/config").unwrap_or_default();
    let (boot_mode, policy_type) = parse_selinux_config(&config);
    SeLinuxStatus {
        live_mode: selinux_live_mode(),
        boot_mode,
        policy_type,
        semanage_installed: have("semanage"),
        audit2why_installed: have("audit2why"),
        autorelabel_pending: Path::new("/.autorelabel").exists(),
    }
}

/// Switch the live SELinux mode without touching the boot configuration.
pub fn set_selinux_runtime(ctx: &mut Ctx, enforcing: bool) -> Result<()> {
    let live = selinux_live_mode();
    if live == "Disabled" {
        let msg =
            "SELinux is disabled; change the boot mode in /etc/selinux/config and reboot first";
        audit::append("mac", "set-runtime", "SELinux", false, msg);
        bail!(msg);
    }
    let value = if enforcing { "1" } else { "0" };
    let desc = format!(
        "Set SELinux runtime mode to {}",
        if enforcing { "Enforcing" } else { "Permissive" }
    );
    let result = ctx.run_cmd(&desc, &["setenforce", value]);
    audit::append(
        "mac",
        "set-runtime",
        "SELinux",
        result.is_ok(),
        if result.is_ok() {
            format!("setenforce {}", value)
        } else {
            result
                .as_ref()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default()
        },
    );
    result
}

/// Write the SELinux boot mode atomically. Enabling from `disabled` schedules
/// a full filesystem relabel with `/.autorelabel` for the next boot.
pub fn set_selinux_boot_mode(ctx: &mut Ctx, mode: &str) -> Result<()> {
    let mode = validate_boot_mode(mode)?;
    let config_path = "/etc/selinux/config";
    let existing = fs::read_to_string(config_path).unwrap_or_default();
    let (old_mode, _) = parse_selinux_config(&existing);
    let rendered = render_selinux_config(&existing, &mode);
    let changed = ctx.write_config_file(config_path, 0o644, &rendered);
    let mut relabel = false;
    if old_mode == "disabled" && matches!(mode.as_str(), "enforcing" | "permissive") {
        relabel = true;
        if ctx.dry_run {
            ctx.log
                .info("[dry-run] would touch /.autorelabel for the next boot");
        } else {
            ctx.run_cmd(
                "Schedule SELinux relabel for next boot",
                &["touch", "/.autorelabel"],
            )?;
        }
    }
    audit::append(
        "mac",
        "set-boot-mode",
        config_path,
        true,
        format!(
            "SELINUX={} (previous {}){}{}",
            mode,
            old_mode,
            if relabel {
                "; /.autorelabel pending"
            } else {
                ""
            },
            if changed { "" } else { "; unchanged" }
        ),
    );
    Ok(())
}

fn valid_boolean_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Parse `semanage boolean -l`: `name (live, persistent) description`.
pub fn parse_semanage_booleans(text: &str) -> Vec<SeBoolean> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("SELinux boolean") || line.starts_with("Boolean") {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(name) = parts.next() else {
            continue;
        };
        if !valid_boolean_name(name) {
            continue;
        }
        let rest = parts.next().unwrap_or("").trim();
        if !rest.starts_with('(') {
            continue;
        }
        let Some(close) = rest.find(')') else {
            continue;
        };
        let inside = &rest[1..close];
        let mut values = inside
            .split(',')
            .map(|v| v.trim().eq_ignore_ascii_case("on"));
        let live = values.next().unwrap_or(false);
        let persistent = values.next().unwrap_or(live);
        let description = rest[close + 1..].trim().to_string();
        out.push(SeBoolean {
            name: name.to_string(),
            live,
            persistent,
            description,
        });
    }
    out
}

/// Parse `getsebool -a`: `name --> on|off`.
pub fn parse_getsebool(text: &str) -> Vec<SeBoolean> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else {
            continue;
        };
        let Some(arrow) = parts.next() else {
            continue;
        };
        if !matches!(arrow, "-->" | "=>") || !valid_boolean_name(name) {
            continue;
        }
        let Some(value) = parts.next() else {
            continue;
        };
        let on = value.eq_ignore_ascii_case("on");
        out.push(SeBoolean {
            name: name.to_string(),
            live: on,
            persistent: on,
            description: String::new(),
        });
    }
    out
}

fn collect_selinux_booleans() -> Vec<SeBoolean> {
    if have("semanage") {
        if let Some(out) = capture("semanage", &["boolean", "-l"]) {
            let parsed = parse_semanage_booleans(&out);
            if !parsed.is_empty() {
                return parsed;
            }
        }
    }
    if let Some(out) = capture("getsebool", &["-a"]) {
        return parse_getsebool(&out);
    }
    Vec::new()
}

pub fn set_selinux_boolean(
    ctx: &mut Ctx,
    name: &str,
    enabled: bool,
    persistent: bool,
) -> Result<()> {
    if !valid_boolean_name(name) {
        bail!("invalid SELinux boolean name");
    }
    let value = if enabled { "on" } else { "off" };
    let mut args: Vec<&str> = vec!["setsebool"];
    if persistent {
        args.push("-P");
    }
    args.push(name);
    args.push(value);
    let desc = format!(
        "Set SELinux boolean {} to {}{}",
        name,
        value,
        if persistent { " (persistent)" } else { "" }
    );
    let result = ctx.run_cmd(&desc, &args);
    audit::append(
        "mac",
        "set-boolean",
        name,
        result.is_ok(),
        if result.is_ok() {
            selinux_boolean_audit_detail(name, value, persistent)
        } else {
            result
                .as_ref()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default()
        },
    );
    result
}

fn selinux_boolean_audit_detail(name: &str, value: &str, persistent: bool) -> String {
    format!(
        "setsebool {}{} {}",
        if persistent { "-P " } else { "" },
        name,
        value
    )
}

/// Parse `semanage port -l`: `type proto port[, port...]`.
pub fn parse_semanage_ports(text: &str) -> Vec<SePort> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let port_type = cols[0];
        let proto = cols[1].to_ascii_lowercase();
        if !matches!(proto.as_str(), "tcp" | "udp") || !valid_port_type(port_type) {
            continue;
        }
        let ports = cols[2..].join(" ");
        out.push(SePort {
            port_type: port_type.to_string(),
            proto,
            ports,
        });
    }
    out
}

fn collect_selinux_ports() -> Vec<SePort> {
    if let Some(out) = capture("semanage", &["port", "-l"]) {
        return parse_semanage_ports(&out);
    }
    Vec::new()
}

fn valid_port_type(port_type: &str) -> bool {
    !port_type.is_empty()
        && port_type
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn validate_port_type_public(port_type: &str) -> Result<()> {
    if valid_port_type(port_type) {
        Ok(())
    } else {
        bail!("invalid SELinux port type")
    }
}

fn validate_port_range(port: &str) -> Result<()> {
    let p = port.trim();
    if p.is_empty() || p != port && port.chars().any(|c| c.is_whitespace()) {
        bail!("invalid port '{}'", port);
    }
    if p.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("invalid port '{}'", port);
    }
    let parse_one = |s: &str| -> Result<u16> {
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit()) {
            bail!("invalid port '{}'", port);
        }
        let n: u32 = s.parse().map_err(|_| anyhow!("invalid port '{}'", port))?;
        if n == 0 || n > 65535 {
            bail!("port out of range '{}'", port);
        }
        Ok(n as u16)
    };
    match p.split_once('-') {
        Some((a, b)) => {
            let start = parse_one(a)?;
            let end = parse_one(b)?;
            if start > end {
                bail!("invalid port range '{}'", port);
            }
        }
        None => {
            parse_one(p)?;
        }
    }
    Ok(())
}

pub fn normalize_port_spec(proto: &str, port: &str) -> Result<(String, String)> {
    let proto = proto.trim().to_ascii_lowercase();
    if !matches!(proto.as_str(), "tcp" | "udp") {
        bail!("protocol must be tcp or udp");
    }
    let port = port.trim().to_string();
    validate_port_range(&port)?;
    Ok((proto, port))
}

pub fn add_selinux_port(ctx: &mut Ctx, port_type: &str, proto: &str, port: &str) -> Result<()> {
    if !valid_port_type(port_type) {
        bail!("invalid SELinux port type");
    }
    let (proto, port) = normalize_port_spec(proto, port)?;
    let desc_add = format!("Add SELinux port {} {}/{}", port_type, proto, port);
    let mut result = ctx.run_cmd(
        &desc_add,
        &[
            "semanage", "port", "-a", "-t", port_type, "-p", &proto, &port,
        ],
    );
    if result.is_err() {
        let desc_mod = format!("Modify SELinux port {} {}/{}", port_type, proto, port);
        result = ctx.run_cmd(
            &desc_mod,
            &[
                "semanage", "port", "-m", "-t", port_type, "-p", &proto, &port,
            ],
        );
    }
    audit::append(
        "mac",
        "add-port",
        format!("{} {}/{}", port_type, proto, port),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "semanage port applied".into()),
    );
    result
}

fn port_covers(port: &str, wanted: &str) -> bool {
    let p = port.trim();
    let w = wanted.trim();
    if p == w {
        return true;
    }
    if let (Some((a, b)), Ok(w)) = (p.split_once('-'), w.parse::<u16>()) {
        if let (Ok(a), Ok(b)) = (a.parse::<u16>(), b.parse::<u16>()) {
            return w >= a && w <= b;
        }
    }
    false
}

/// Anti-lockout guard: refuse deleting `ssh_port_t` for the active SSH port.
pub fn selinux_port_delete_guard(
    port_type: &str,
    proto: &str,
    port: &str,
    ssh_port: &str,
) -> Result<()> {
    let _ = proto;
    if port_type == "ssh_port_t" && port_covers(port, ssh_port) {
        bail!(
            "refusing to delete ssh_port_t for the active SSH port {}",
            ssh_port
        );
    }
    Ok(())
}

fn active_ssh_port(ctx: &Ctx) -> String {
    if !ctx.settings.ssh_port.trim().is_empty() {
        ctx.settings.ssh_port.trim().to_string()
    } else if !ctx.ssh_port_effective.trim().is_empty() {
        ctx.ssh_port_effective.trim().to_string()
    } else {
        "22".to_string()
    }
}

fn ssh_ports_to_guard(configured: &str, live: &str) -> Vec<String> {
    let mut ports = vec![configured.trim().to_string()];
    let live = live.trim();
    if !live.is_empty() && !ports.iter().any(|port| port == live) {
        ports.push(live.to_string());
    }
    ports
}

pub fn del_selinux_port(ctx: &mut Ctx, port_type: &str, proto: &str, port: &str) -> Result<()> {
    if !valid_port_type(port_type) {
        bail!("invalid SELinux port type");
    }
    let (proto, port) = normalize_port_spec(proto, port)?;
    if port_type == "ssh_port_t" {
        let configured_ssh_port = active_ssh_port(ctx);
        let live_ssh_port = if ctx.dry_run {
            String::new()
        } else {
            crate::modules::ssh::current_port()
        };
        for ssh_port in ssh_ports_to_guard(&configured_ssh_port, &live_ssh_port) {
            if let Err(e) = selinux_port_delete_guard(port_type, &proto, &port, &ssh_port) {
                audit::append(
                    "mac",
                    "delete-port",
                    format!("{} {}/{}", port_type, proto, port),
                    false,
                    e.to_string(),
                );
                return Err(e);
            }
        }
    }
    let desc = format!("Delete SELinux port {} {}/{}", port_type, proto, port);
    let result = ctx.run_cmd(
        &desc,
        &[
            "semanage", "port", "-d", "-t", port_type, "-p", &proto, &port,
        ],
    );
    audit::append(
        "mac",
        "delete-port",
        format!("{} {}/{}", port_type, proto, port),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "semanage port removed".into()),
    );
    result
}

fn extract_audit_timestamp(line: &str) -> Option<String> {
    let idx = line.find("audit(")?;
    let rest = &line[idx + 6..];
    let end = rest.find(')')?;
    let inner = &rest[..end];
    Some(inner.split(':').next().unwrap_or(inner).to_string())
}

fn extract_quoted(line: &str, key: &str) -> Option<String> {
    let idx = line.find(key)?;
    let rest = &line[idx + key.len()..];
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn extract_field(line: &str, key: &str) -> Option<String> {
    let idx = line.find(key)?;
    let rest = &line[idx + key.len()..];
    let value: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '"')
        .collect();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn extract_perms(line: &str) -> Option<String> {
    let denied = line.find("denied")?;
    let rest = &line[denied..];
    let open = rest.find('{')?;
    let rest = &rest[open + 1..];
    let close = rest.find('}')?;
    let perms: Vec<&str> = rest[..close].split_whitespace().collect();
    if perms.is_empty() {
        None
    } else {
        Some(perms.join(" "))
    }
}

/// Parse one SELinux AVC denial line (`avc: denied { ... } for ...`).
pub fn parse_avc_denial(line: &str) -> Option<MacDenial> {
    if !line.contains("avc:") || !line.contains("denied") {
        return None;
    }
    let timestamp = extract_audit_timestamp(line).unwrap_or_default();
    let comm = extract_quoted(line, "comm=").unwrap_or_else(|| "?".into());
    let source = extract_field(line, "scontext=")
        .or_else(|| extract_field(line, "src="))
        .unwrap_or_default();
    let target = extract_field(line, "tcontext=")
        .or_else(|| extract_field(line, "dest="))
        .unwrap_or_default();
    let tclass = extract_field(line, "tclass=").unwrap_or_default();
    let perms = extract_perms(line).unwrap_or_default();
    Some(MacDenial {
        timestamp,
        comm,
        source,
        target,
        tclass,
        perms,
        raw: line.trim().to_string(),
    })
}

/// Parse one AppArmor denial line (`apparmor="DENIED" ...`).
pub fn parse_apparmor_denial(line: &str) -> Option<MacDenial> {
    if !line.contains("apparmor=\"DENIED\"") && !line.contains("apparmor=DENIED") {
        return None;
    }
    let timestamp = extract_audit_timestamp(line).unwrap_or_default();
    let comm = extract_quoted(line, "comm=").unwrap_or_else(|| "?".into());
    let source = extract_quoted(line, "profile=").unwrap_or_default();
    let target = extract_quoted(line, "name=")
        .or_else(|| extract_quoted(line, "target="))
        .unwrap_or_default();
    let tclass = extract_quoted(line, "operation=")
        .or_else(|| extract_quoted(line, "class="))
        .unwrap_or_default();
    let perms = extract_quoted(line, "denied_mask=")
        .or_else(|| extract_quoted(line, "requested_mask="))
        .unwrap_or_default();
    Some(MacDenial {
        timestamp,
        comm,
        source,
        target,
        tclass,
        perms,
        raw: line.trim().to_string(),
    })
}

fn collect_selinux_denials() -> Vec<MacDenial> {
    let mut out = Vec::new();
    if have("ausearch") {
        if let Some(text) = capture_any("ausearch", &["-m", "avc,user_avc", "-ts", "recent"]) {
            for line in text.lines() {
                if let Some(d) = parse_avc_denial(line) {
                    out.push(d);
                }
            }
        }
    }
    if out.is_empty() {
        if let Some(text) = capture_any("journalctl", &["-k", "-n", "200", "--no-pager"]) {
            for line in text.lines() {
                if (line.contains("avc:  denied") || line.contains("avc: denied"))
                    && parse_avc_denial(line).is_some()
                {
                    if let Some(d) = parse_avc_denial(line) {
                        out.push(d);
                    }
                }
            }
        }
    }
    out.reverse();
    out.truncate(200);
    out
}

fn collect_apparmor_denials() -> Vec<MacDenial> {
    let mut out = Vec::new();
    if let Some(text) = capture_any("journalctl", &["-k", "-n", "200", "--no-pager"]) {
        for line in text.lines() {
            if let Some(d) = parse_apparmor_denial(line) {
                out.push(d);
            }
        }
    }
    out.reverse();
    out.truncate(200);
    out
}

/// Optional plain-language explanation from `audit2why`, when installed.
pub fn explain_denial(raw: &str) -> Option<String> {
    if !have("audit2why") {
        return None;
    }
    let mut child = Command::new("audit2why")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(raw.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    let output = child.wait_with_output().ok()?;
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let trimmed = combined.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Validate a path for `restorecon`: absolute, never `/`, no `..`, whitespace
/// or control characters.
pub fn validate_restorecon_path(path: &str) -> Result<()> {
    if path.is_empty() || !path.starts_with('/') {
        bail!("path must be absolute");
    }
    if path == "/" {
        bail!("refusing to relabel /");
    }
    if path.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("path must not contain whitespace or control characters");
    }
    if path.split('/').any(|part| part == "..") {
        bail!("path must not contain '..'");
    }
    Ok(())
}

pub fn restorecon_path(ctx: &mut Ctx, path: &str) -> Result<()> {
    validate_restorecon_path(path)?;
    let desc = format!("Restore SELinux contexts on {}", path);
    let result = ctx.run_cmd(&desc, &["restorecon", "-Rv", path]);
    audit::append(
        "mac",
        "restorecon",
        path,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "restorecon -Rv applied".into()),
    );
    result
}

fn selinux_tools_package(os_family: &str) -> &'static str {
    if matches!(os_family, "rhel" | "debian") {
        "policycoreutils-python-utils"
    } else {
        "policycoreutils"
    }
}

pub fn install_semanage(ctx: &mut Ctx) -> Result<()> {
    let family = ctx.env.os_family.clone();
    let package = selinux_tools_package(&family);
    let result = crate::sys::pkg::pm_install(ctx, &[package.to_string()]);
    audit::append(
        "mac",
        "install-tools",
        package,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "installed".into()),
    );
    result
}

/// Parse `aa-status --json`.
pub fn parse_aa_status_json(text: &str) -> Option<AppArmorStatus> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let profiles_value = value.get("profiles");
    let mut profiles: Vec<AaProfile> = Vec::new();
    if let Some(map) = profiles_value.and_then(|v| v.as_object()) {
        for (name, mode) in map {
            profiles.push(AaProfile {
                name: name.clone(),
                mode: mode.as_str().unwrap_or("disable").to_ascii_lowercase(),
            });
        }
    }
    profiles.sort_by(|a, b| a.name.cmp(&b.name));
    let enforced_profiles = profiles
        .iter()
        .filter(|p| p.mode.starts_with("enforce"))
        .count();
    let complain_profiles = profiles
        .iter()
        .filter(|p| p.mode.starts_with("complain"))
        .count();
    let enforced = value
        .get("enforce")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(enforced_profiles);
    let complain = value
        .get("complain")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(complain_profiles);
    let unconfined = value
        .get("unconfined")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(0);
    let loaded = value
        .get("profiles")
        .and_then(|v| v.as_object())
        .map(|m| m.len())
        .unwrap_or(enforced + complain);
    let active = profiles_value.is_some()
        || value.get("processes").is_some()
        || value.get("enforce").is_some()
        || value.get("complain").is_some();
    Some(AppArmorStatus {
        active,
        profiles_loaded: loaded,
        enforced,
        complain,
        unconfined,
        utils_installed: true,
        profiles,
    })
}

/// Parse plain `aa-status` text output.
pub fn parse_aa_status_text(text: &str) -> AppArmorStatus {
    let mut status = AppArmorStatus::default();
    let mut mode: Option<&'static str> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("apparmor module is loaded") {
            status.active = true;
            continue;
        }
        let leading = trimmed
            .split_whitespace()
            .next()
            .and_then(|t| t.parse::<usize>().ok());
        if trimmed.contains("profiles are loaded") {
            if let Some(n) = leading {
                status.profiles_loaded = n;
            }
            mode = None;
            continue;
        }
        if trimmed.contains("profiles are in enforce mode") {
            if let Some(n) = leading {
                status.enforced = n;
            }
            mode = Some("enforce");
            continue;
        }
        if trimmed.contains("profiles are in complain mode") {
            if let Some(n) = leading {
                status.complain = n;
            }
            mode = Some("complain");
            continue;
        }
        if trimmed.contains("profiles are in kill mode")
            || trimmed.contains("profiles are in unconfined mode")
            || trimmed.contains("processes")
            || trimmed.contains("process are")
        {
            if trimmed.contains("unconfined") {
                if let Some(n) = leading {
                    status.unconfined = n;
                }
            }
            mode = None;
            continue;
        }
        if line.starts_with(char::is_whitespace) {
            if let Some(profile_mode) = mode {
                if !trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    status.profiles.push(AaProfile {
                        name: trimmed.to_string(),
                        mode: profile_mode.to_string(),
                    });
                }
            }
        } else {
            mode = None;
        }
    }
    status.profiles.sort_by(|a, b| a.name.cmp(&b.name));
    if status.profiles_loaded == 0 {
        status.profiles_loaded = status.profiles.len();
    }
    status
}

pub fn collect_apparmor_status() -> AppArmorStatus {
    let utils_installed = have("aa-status");
    if utils_installed {
        if let Some(json) = capture("aa-status", &["--json"]) {
            if json.trim_start().starts_with('{') {
                if let Some(status) = parse_aa_status_json(&json) {
                    return AppArmorStatus {
                        utils_installed: true,
                        ..status
                    };
                }
            }
        }
        if let Some(text) = capture_any("aa-status", &[]) {
            let mut status = parse_aa_status_text(&text);
            status.utils_installed = true;
            if !status.active && !text.trim().is_empty() {
                status.active = Path::new("/sys/kernel/security/apparmor").exists()
                    || Path::new("/sys/module/apparmor/parameters/enabled").is_file()
                        && fs::read_to_string("/sys/module/apparmor/parameters/enabled")
                            .map(|s| s.trim().eq_ignore_ascii_case("Y"))
                            .unwrap_or(false);
            }
            return status;
        }
    }
    let enabled = Path::new("/sys/kernel/security/apparmor").exists()
        || (Path::new("/sys/module/apparmor/parameters/enabled").is_file()
            && fs::read_to_string("/sys/module/apparmor/parameters/enabled")
                .map(|s| s.trim().eq_ignore_ascii_case("Y"))
                .unwrap_or(false));
    AppArmorStatus {
        active: enabled,
        utils_installed,
        ..AppArmorStatus::default()
    }
}

pub fn validate_apparmor_profile_public(profile: &str) -> Result<()> {
    validate_apparmor_profile(profile)
}

fn validate_apparmor_profile(profile: &str) -> Result<()> {
    if profile.is_empty() {
        bail!("profile name is empty");
    }
    if profile.starts_with('-') {
        bail!("profile name must not start with '-'");
    }
    if profile.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("profile name must not contain whitespace or control characters");
    }
    if !profile
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '/' | ':' | '@' | '+'))
    {
        bail!("profile name contains unsupported characters");
    }
    Ok(())
}

pub fn set_apparmor_profile(ctx: &mut Ctx, profile: &str, mode: &str) -> Result<()> {
    validate_apparmor_profile(profile)?;
    let mode = mode.trim().to_ascii_lowercase();
    let binary = match mode.as_str() {
        "enforce" => "aa-enforce",
        "complain" => "aa-complain",
        "disable" => "aa-disable",
        _ => bail!("mode must be enforce, complain or disable"),
    };
    let desc = format!("Set AppArmor profile {} to {}", profile, mode);
    let result = ctx.run_cmd(&desc, &[binary, profile]);
    audit::append(
        "mac",
        "set-profile",
        profile,
        result.is_ok(),
        if result.is_ok() {
            format!("{} {}", binary, profile)
        } else {
            result
                .as_ref()
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default()
        },
    );
    result
}

pub fn install_apparmor_utils(ctx: &mut Ctx) -> Result<()> {
    let package = "apparmor-utils";
    let result = crate::sys::pkg::pm_install(ctx, &[package.to_string()]);
    audit::append(
        "mac",
        "install-tools",
        package,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "installed".into()),
    );
    result
}

/// Collect everything needed by the SELinux / AppArmor view. Intended for a
/// worker thread; never call from `render()`.
pub fn collect_mac_snapshot() -> MacSnapshot {
    let kind = detect_mac_kind();
    let mut snapshot = MacSnapshot {
        kind,
        ..MacSnapshot::default()
    };
    match kind {
        MacKind::SeLinux => {
            snapshot.selinux = Some(collect_selinux_status());
            snapshot.booleans = collect_selinux_booleans();
            snapshot.ports = collect_selinux_ports();
            snapshot.denials = collect_selinux_denials();
        }
        MacKind::AppArmor => {
            snapshot.apparmor = Some(collect_apparmor_status());
            snapshot.denials = collect_apparmor_denials();
        }
        MacKind::None => {}
    }
    snapshot
}

/// Compact summary `(kind, state, healthy/enforcing)` for the Dashboard and
/// the Health view.
pub fn mac_summary_for_dashboard() -> (MacKind, String, bool) {
    let kind = detect_mac_kind();
    match kind {
        MacKind::SeLinux => {
            let st = collect_selinux_status();
            match st.live_mode.as_str() {
                "Enforcing" => (kind, format!("Enforcing ({})", st.policy_type), true),
                "Permissive" => (kind, "Permissive".into(), false),
                _ => (kind, "Disabled".into(), false),
            }
        }
        MacKind::AppArmor => {
            let st = collect_apparmor_status();
            if st.active {
                (kind, format!("active ({} enforced)", st.enforced), true)
            } else {
                (kind, "not active".into(), false)
            }
        }
        MacKind::None => (kind, "not detected".into(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selinux_config_parses_and_preserves_comments_and_type() {
        let text = "# managed by hand\nSELINUX=enforcing\nSELINUXTYPE=mls\n# keep me\n";
        assert_eq!(
            parse_selinux_config(text),
            ("enforcing".to_string(), "mls".to_string())
        );
        let rendered = render_selinux_config(text, "permissive");
        assert!(rendered.contains("# managed by hand"));
        assert!(rendered.contains("# keep me"));
        assert!(rendered.contains("SELINUXTYPE=mls"));
        assert!(rendered.contains("SELINUX=permissive"));
        assert!(!rendered.contains("SELINUX=enforcing"));
        let (mode, policy) = parse_selinux_config(&rendered);
        assert_eq!(mode, "permissive");
        assert_eq!(policy, "mls");
        assert_eq!(
            render_selinux_config("# comment\n", "enforcing"),
            "# comment\nSELINUX=enforcing\n"
        );
    }

    #[test]
    fn selinux_config_preserves_inline_comment() {
        let rendered = render_selinux_config("SELINUX=disabled # default\n", "enforcing");
        assert!(rendered.contains("SELINUX=enforcing # default"));
    }

    #[test]
    fn semanage_and_getsebool_parsers() {
        let semanage = "SELinux boolean                State  Default Description\n\nhttpd_can_network_connect      (off  ,  off)  Allow httpd to can network connect\nabrt_anon_write                (on   ,   on)  Allow ABRT files\nfoo_bar                        (on, off) Mixed state\n";
        let parsed = parse_semanage_booleans(semanage);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].name, "httpd_can_network_connect");
        assert!(!parsed[0].live && !parsed[0].persistent);
        assert_eq!(parsed[0].description, "Allow httpd to can network connect");
        assert!(parsed[1].live && parsed[1].persistent);
        assert!(parsed[2].live && !parsed[2].persistent);
        let getsebool = "httpd_can_network_connect --> off\nabrt_anon_write --> on\n";
        let fallback = parse_getsebool(getsebool);
        assert_eq!(fallback.len(), 2);
        assert!(fallback[0].name == "httpd_can_network_connect" && !fallback[0].live);
        assert!(fallback[1].live && fallback[1].persistent);
    }

    #[test]
    fn semanage_port_parser() {
        let text = "SELinux Port Type              Proto    Port Number\n\nhttp_port_t                    tcp      80, 81, 443, 488\nssh_port_t                     tcp      22\nssh_port_t                     udp      22\n";
        let ports = parse_semanage_ports(text);
        assert_eq!(ports.len(), 3);
        assert_eq!(ports[0].port_type, "http_port_t");
        assert_eq!(ports[0].proto, "tcp");
        assert_eq!(ports[0].ports, "80, 81, 443, 488");
        assert_eq!(ports[1].port_type, "ssh_port_t");
    }

    #[test]
    fn ssh_port_anti_lockout_guard_refuses_deleting_active_ssh_port() {
        let action = || {
            let ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
            let mut ctx = ctx;
            ctx.settings.ssh_port = "2222".into();
            del_selinux_port(&mut ctx, "ssh_port_t", "tcp", "2222")
        };
        let err = action().unwrap_err().to_string();
        assert!(err.contains("refusing to delete ssh_port_t"), "{err}");
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        ctx.settings.ssh_port = "2222".into();
        assert!(selinux_port_delete_guard("ssh_port_t", "tcp", "22", "2222").is_ok());
        assert!(selinux_port_delete_guard("ssh_port_t", "tcp", "2000-3000", "2222").is_err());
        assert!(selinux_port_delete_guard("http_port_t", "tcp", "80", "2222").is_ok());
        // Non-SSH port types are deletable in dry-run.
        assert!(del_selinux_port(&mut ctx, "http_port_t", "tcp", "8080").is_ok());

        // Both the configured port and the live sshd port are guarded.
        let guarded = ssh_ports_to_guard("22", "2222");
        assert_eq!(guarded, vec!["22".to_string(), "2222".to_string()]);
        assert!(guarded.iter().any(|port| selinux_port_delete_guard(
            "ssh_port_t",
            "tcp",
            "2222",
            port
        )
        .is_err()));
        assert_eq!(ssh_ports_to_guard("2222", "2222"), vec!["2222".to_string()]);
    }

    #[test]
    fn selinux_tools_package_uses_semanage_package_on_debian_and_rhel() {
        assert_eq!(
            selinux_tools_package("debian"),
            "policycoreutils-python-utils"
        );
        assert_eq!(
            selinux_tools_package("rhel"),
            "policycoreutils-python-utils"
        );
        assert_eq!(selinux_tools_package("other"), "policycoreutils");
    }

    #[test]
    fn selinux_boolean_audit_detail_keeps_spacing() {
        assert_eq!(
            selinux_boolean_audit_detail("httpd_can_network_connect", "on", false),
            "setsebool httpd_can_network_connect on"
        );
        assert_eq!(
            selinux_boolean_audit_detail("httpd_can_network_connect", "off", true),
            "setsebool -P httpd_can_network_connect off"
        );
    }

    #[test]
    fn avc_denial_parser_extracts_fields() {
        let line = r#"type=AVC msg=audit(1700000000.123:456): avc:  denied  { read write } for  pid=1234 comm="httpd" name="foo" dev="dm-0" ino=123 scontext=system_u:system_r:httpd_t:s0 tcontext=system_u:object_r:foo_t:s0 tclass=file permissive=0"#;
        let d = parse_avc_denial(line).expect("denial");
        assert_eq!(d.timestamp, "1700000000.123");
        assert_eq!(d.comm, "httpd");
        assert_eq!(d.source, "system_u:system_r:httpd_t:s0");
        assert_eq!(d.target, "system_u:object_r:foo_t:s0");
        assert_eq!(d.tclass, "file");
        assert_eq!(d.perms, "read write");
        assert!(parse_avc_denial("not an avc line").is_none());
    }

    #[test]
    fn apparmor_json_and_text_parsers() {
        let json = r#"{"version":"4.0.1","profiles":{"/usr/bin/foo":"enforce","/usr/bin/bar":"complain"},"enforce":1,"complain":1,"unconfined":5}"#;
        let parsed = parse_aa_status_json(json).expect("json");
        assert!(parsed.active);
        assert_eq!(parsed.profiles_loaded, 2);
        assert_eq!(parsed.enforced, 1);
        assert_eq!(parsed.complain, 1);
        assert_eq!(parsed.unconfined, 5);
        assert_eq!(parsed.profiles.len(), 2);
        assert_eq!(parsed.profiles[0].name, "/usr/bin/bar");
        assert_eq!(parsed.profiles[0].mode, "complain");

        let text = "apparmor module is loaded.\n2 profiles are loaded.\n1 profiles are in enforce mode.\n   /usr/bin/foo\n1 profiles are in complain mode.\n   /usr/bin/bar\n0 processes are in complain mode.\n";
        let parsed = parse_aa_status_text(text);
        assert!(parsed.active);
        assert_eq!(parsed.profiles_loaded, 2);
        assert_eq!(parsed.enforced, 1);
        assert_eq!(parsed.complain, 1);
        assert_eq!(parsed.profiles.len(), 2);
        assert!(parsed
            .profiles
            .iter()
            .any(|p| p.name == "/usr/bin/foo" && p.mode == "enforce"));
    }

    #[test]
    fn restorecon_path_validation_rejects_unsafe_paths() {
        assert!(validate_restorecon_path("/etc/nginx").is_ok());
        assert!(validate_restorecon_path("/").is_err());
        assert!(validate_restorecon_path("etc/nginx").is_err());
        assert!(validate_restorecon_path("/etc/../etc/passwd").is_err());
        assert!(validate_restorecon_path("/etc/my file").is_err());
        assert!(validate_restorecon_path("/etc/bad\npath").is_err());
    }

    #[test]
    fn apparmor_profile_validation_and_ports() {
        assert!(validate_apparmor_profile("/usr/bin/foo").is_ok());
        assert!(validate_apparmor_profile("docker-default").is_ok());
        assert!(validate_apparmor_profile("").is_err());
        assert!(validate_apparmor_profile("-rf").is_err());
        assert!(validate_apparmor_profile("bad name").is_err());
        assert!(validate_port_range("22").is_ok());
        assert!(validate_port_range("8000-8010").is_ok());
        assert!(validate_port_range("0").is_err());
        assert!(validate_port_range("70000").is_err());
        assert!(validate_port_range("8010-8000").is_err());
        assert_eq!(
            normalize_port_spec("TCP", " 2222 ").unwrap(),
            ("tcp".to_string(), "2222".to_string())
        );
    }
}
