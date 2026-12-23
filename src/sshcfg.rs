// SPDX-License-Identifier: AGPL-3.0-or-later

//! Editable SSH server configuration for the `SSH (Config | Logins)` view:
//! parsing (`sshd -T` with a first-match-wins file fallback), validation,
//! anti-lockout checks, safe drop-in apply, `sshd -t` testing and logins.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

pub const DROPIN_PATH: &str = "/etc/ssh/sshd_config.d/99-temper-hardening.conf";
pub const LISTEN_DROPIN: &str = "/etc/systemd/system/ssh.socket.d/listen.conf";
pub const LISTEN_DROPIN_SSHD: &str = "/etc/systemd/system/sshd.socket.d/listen.conf";
pub const FIELD_COUNT: usize = 15;
pub const PENALTY_FIELD: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Int { min: i64, max: i64 },
    Enum(&'static [&'static str]),
    List,
}

#[derive(Debug, Clone, Copy)]
pub struct FieldSpec {
    pub label: &'static str,
    pub kind: FieldKind,
}

pub const FIELDS: [FieldSpec; FIELD_COUNT] = [
    FieldSpec {
        label: "Port",
        kind: FieldKind::Int { min: 1, max: 65535 },
    },
    FieldSpec {
        label: "PermitRootLogin",
        kind: FieldKind::Enum(&["no", "prohibit-password", "forced-commands-only", "yes"]),
    },
    FieldSpec {
        label: "PasswordAuthentication",
        kind: FieldKind::Enum(&["no", "yes"]),
    },
    FieldSpec {
        label: "PubkeyAuthentication",
        kind: FieldKind::Enum(&["yes", "no"]),
    },
    FieldSpec {
        label: "PermitEmptyPasswords",
        kind: FieldKind::Enum(&["no", "yes"]),
    },
    FieldSpec {
        label: "MaxAuthTries",
        kind: FieldKind::Int { min: 1, max: 20 },
    },
    FieldSpec {
        label: "LoginGraceTime",
        kind: FieldKind::Int { min: 10, max: 600 },
    },
    FieldSpec {
        label: "ClientAliveInterval",
        kind: FieldKind::Int { min: 0, max: 3600 },
    },
    FieldSpec {
        label: "ClientAliveCountMax",
        kind: FieldKind::Int { min: 0, max: 20 },
    },
    FieldSpec {
        label: "AllowTcpForwarding",
        kind: FieldKind::Enum(&["yes", "local", "remote", "no"]),
    },
    FieldSpec {
        label: "AllowAgentForwarding",
        kind: FieldKind::Enum(&["no", "yes"]),
    },
    FieldSpec {
        label: "X11Forwarding",
        kind: FieldKind::Enum(&["no", "yes"]),
    },
    FieldSpec {
        label: "AllowUsers",
        kind: FieldKind::List,
    },
    FieldSpec {
        label: "AllowGroups",
        kind: FieldKind::List,
    },
    FieldSpec {
        label: "PerSourcePenaltyExemptList",
        kind: FieldKind::List,
    },
];

/// Number of editable rows: PerSourcePenaltyExemptList only exists on
/// OpenSSH >= 9.8 and is auto-skipped on older builds (it is the last row).
pub fn visible_field_count(penalty_supported: bool) -> usize {
    if penalty_supported {
        FIELD_COUNT
    } else {
        FIELD_COUNT - 1
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshConfig {
    pub port: String,
    pub permit_root_login: String,
    pub password_authentication: String,
    pub pubkey_authentication: String,
    pub permit_empty_passwords: String,
    pub max_auth_tries: String,
    pub login_grace_time: String,
    pub client_alive_interval: String,
    pub client_alive_count_max: String,
    pub allow_tcp_forwarding: String,
    pub allow_agent_forwarding: String,
    pub x11_forwarding: String,
    pub allow_users: String,
    pub allow_groups: String,
    pub per_source_penalty_exempt_list: String,
}

impl Default for SshConfig {
    fn default() -> Self {
        Self {
            port: "22".into(),
            permit_root_login: "prohibit-password".into(),
            password_authentication: "yes".into(),
            pubkey_authentication: "yes".into(),
            permit_empty_passwords: "no".into(),
            max_auth_tries: "6".into(),
            login_grace_time: "120".into(),
            client_alive_interval: "0".into(),
            client_alive_count_max: "3".into(),
            allow_tcp_forwarding: "yes".into(),
            allow_agent_forwarding: "no".into(),
            x11_forwarding: "no".into(),
            allow_users: String::new(),
            allow_groups: String::new(),
            per_source_penalty_exempt_list: String::new(),
        }
    }
}

impl SshConfig {
    pub fn get(&self, idx: usize) -> String {
        match idx {
            0 => self.port.clone(),
            1 => self.permit_root_login.clone(),
            2 => self.password_authentication.clone(),
            3 => self.pubkey_authentication.clone(),
            4 => self.permit_empty_passwords.clone(),
            5 => self.max_auth_tries.clone(),
            6 => self.login_grace_time.clone(),
            7 => self.client_alive_interval.clone(),
            8 => self.client_alive_count_max.clone(),
            9 => self.allow_tcp_forwarding.clone(),
            10 => self.allow_agent_forwarding.clone(),
            11 => self.x11_forwarding.clone(),
            12 => self.allow_users.clone(),
            13 => self.allow_groups.clone(),
            14 => self.per_source_penalty_exempt_list.clone(),
            _ => String::new(),
        }
    }

    pub fn set(&mut self, idx: usize, value: &str) {
        let value = value.trim().to_string();
        match idx {
            0 => self.port = value,
            1 => self.permit_root_login = value,
            2 => self.password_authentication = value,
            3 => self.pubkey_authentication = value,
            4 => self.permit_empty_passwords = value,
            5 => self.max_auth_tries = value,
            6 => self.login_grace_time = value,
            7 => self.client_alive_interval = value,
            8 => self.client_alive_count_max = value,
            9 => self.allow_tcp_forwarding = value,
            10 => self.allow_agent_forwarding = value,
            11 => self.x11_forwarding = value,
            12 => self.allow_users = value,
            13 => self.allow_groups = value,
            14 => self.per_source_penalty_exempt_list = value,
            _ => {}
        }
    }

    /// Cycle enum rows in place; returns true when the row is an enum.
    pub fn cycle(&mut self, idx: usize) -> bool {
        let Some(spec) = FIELDS.get(idx) else {
            return false;
        };
        let FieldKind::Enum(options) = spec.kind else {
            return false;
        };
        let current = self.get(idx).to_ascii_lowercase();
        let pos = options
            .iter()
            .position(|o| *o == current)
            .unwrap_or(options.len().saturating_sub(1));
        let next = options[(pos + 1) % options.len()];
        self.set(idx, next);
        true
    }

    pub fn validate(&self) -> Result<(), String> {
        for idx in 0..FIELD_COUNT {
            self.validate_field(idx, &self.get(idx))?;
        }
        Ok(())
    }

    pub fn validate_field(&self, idx: usize, value: &str) -> Result<(), String> {
        let spec = &FIELDS[idx];
        if value.chars().any(|c| c.is_control()) {
            return Err(format!("{} contains control characters", spec.label));
        }
        let value = value.trim();
        match idx {
            12 | 13 => {
                for token in value.split_whitespace() {
                    if !token.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '*' | '@')
                    }) {
                        return Err(format!(
                            "{} contains an invalid entry '{}'",
                            spec.label, token
                        ));
                    }
                }
            }
            PENALTY_FIELD => {
                let mut tokens = value.split_whitespace();
                let first = tokens.next();
                let single_none = first
                    .map(|t| t.eq_ignore_ascii_case("none"))
                    .unwrap_or(false)
                    && tokens.next().is_none();
                if !single_none {
                    for token in value.split_whitespace() {
                        if !crate::modules::ssh::valid_ip_or_cidr(token) {
                            return Err(format!(
                                "{} entry '{}' is not a valid IP or CIDR",
                                spec.label, token
                            ));
                        }
                    }
                }
            }
            _ => match &spec.kind {
                FieldKind::Int { min, max } => {
                    let parsed: i64 = value
                        .parse()
                        .map_err(|_| format!("{} must be an integer", spec.label))?;
                    if parsed < *min || parsed > *max {
                        return Err(format!(
                            "{} must be between {} and {}",
                            spec.label, min, max
                        ));
                    }
                }
                FieldKind::Enum(options) => {
                    if !options.contains(&value) {
                        return Err(format!(
                            "{} must be one of {}",
                            spec.label,
                            options.join(", ")
                        ));
                    }
                }
                FieldKind::List => {}
            },
        }
        Ok(())
    }

    pub fn render(&self) -> String {
        let mut out = String::from("# Managed by temper - SSH hardening\n");
        for line in [
            format!("Port {}", self.port.trim()),
            format!("PermitRootLogin {}", self.permit_root_login.trim()),
            format!(
                "PasswordAuthentication {}",
                self.password_authentication.trim()
            ),
            format!("PubkeyAuthentication {}", self.pubkey_authentication.trim()),
            format!(
                "PermitEmptyPasswords {}",
                self.permit_empty_passwords.trim()
            ),
            format!("MaxAuthTries {}", self.max_auth_tries.trim()),
            format!("LoginGraceTime {}", self.login_grace_time.trim()),
            format!("ClientAliveInterval {}", self.client_alive_interval.trim()),
            format!("ClientAliveCountMax {}", self.client_alive_count_max.trim()),
            format!("AllowTcpForwarding {}", self.allow_tcp_forwarding.trim()),
            format!(
                "AllowAgentForwarding {}",
                self.allow_agent_forwarding.trim()
            ),
            format!("X11Forwarding {}", self.x11_forwarding.trim()),
        ] {
            out.push_str(&line);
            out.push('\n');
        }
        for (key, value) in [
            ("AllowUsers", &self.allow_users),
            ("AllowGroups", &self.allow_groups),
            (
                "PerSourcePenaltyExemptList",
                &self.per_source_penalty_exempt_list,
            ),
        ] {
            let value = value.trim();
            if !value.is_empty() && !value.eq_ignore_ascii_case("none") {
                out.push_str(&format!("{} {}\n", key, value));
            }
        }
        out
    }

    /// Warn when password logins are disabled and no `authorized_keys` file
    /// with a usable key exists for root, the current user or the admin user.
    pub fn anti_lockout_warning(&self, have_authorized_keys: bool) -> Option<String> {
        if self
            .password_authentication
            .trim()
            .eq_ignore_ascii_case("no")
            && !have_authorized_keys
        {
            return Some(
                "PasswordAuthentication=no but no authorized_keys exist for root/current/admin; this can lock you out."
                    .to_string(),
            );
        }
        None
    }
}

fn set_field_if_unset(cfg: &mut SshConfig, seen: &mut [bool; FIELD_COUNT], key: &str, value: &str) {
    let key = key.to_ascii_lowercase();
    let idx = match key.as_str() {
        "port" => 0,
        "permitrootlogin" => 1,
        "passwordauthentication" => 2,
        "pubkeyauthentication" => 3,
        "permitemptypasswords" => 4,
        "maxauthtries" => 5,
        "logingracetime" => 6,
        "clientaliveinterval" => 7,
        "clientalivecountmax" => 8,
        "allowtcpforwarding" => 9,
        "allowagentforwarding" => 10,
        "x11forwarding" => 11,
        "allowusers" => 12,
        "allowgroups" => 13,
        "persourcepenaltyexemptlist" => 14,
        _ => return,
    };
    if seen[idx] {
        return;
    }
    seen[idx] = true;
    let mut value = value.trim().to_string();
    if idx == 1 {
        let lower = value.to_ascii_lowercase();
        if lower == "without-password" {
            value = "prohibit-password".into();
        } else {
            value = lower;
        }
    }
    if matches!(idx, 1 | 2 | 3 | 4 | 9 | 10 | 11) {
        value = value.to_ascii_lowercase();
    }
    if matches!(idx, 12..=14) {
        let mut tokens = value.split_whitespace();
        if let (Some(token), None) = (tokens.next(), tokens.next()) {
            if token.eq_ignore_ascii_case("none") {
                value.clear();
            }
        }
    }
    cfg.set(idx, &value);
}

/// Parse `sshd -T` effective output (every line is `key value`).
pub fn parse_effective(text: &str) -> SshConfig {
    let mut cfg = SshConfig::default();
    let mut seen = [false; FIELD_COUNT];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(key) = parts.next() else {
            continue;
        };
        let value = parts.next().unwrap_or("").trim();
        set_field_if_unset(&mut cfg, &mut seen, key, value);
    }
    cfg
}

/// Parse configuration files in order, first-match-wins.
pub fn parse_files<'a, I: IntoIterator<Item = &'a str>>(texts: I) -> SshConfig {
    let mut cfg = SshConfig::default();
    let mut seen = [false; FIELD_COUNT];
    for text in texts {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.to_ascii_lowercase().starts_with("match ") {
                continue;
            }
            let mut parts = line.splitn(2, char::is_whitespace);
            let Some(key) = parts.next() else {
                continue;
            };
            let value = parts.next().unwrap_or("").trim();
            set_field_if_unset(&mut cfg, &mut seen, key, value);
        }
    }
    cfg
}

fn sshd_bin() -> String {
    if have("sshd") {
        "sshd".into()
    } else if Path::new("/usr/sbin/sshd").exists() {
        "/usr/sbin/sshd".into()
    } else {
        String::new()
    }
}

fn capture_cmd(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn fallback_config() -> SshConfig {
    let mut files: Vec<std::path::PathBuf> = fs::read_dir("/etc/ssh/sshd_config.d")
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files.push(std::path::PathBuf::from("/etc/ssh/sshd_config"));
    let texts: Vec<String> = files
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .collect();
    parse_files(texts.iter().map(String::as_str))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshConfigLoad {
    pub config: SshConfig,
    pub effective: bool,
    pub penalty_supported: bool,
    pub active: bool,
    pub ssh_client: Option<String>,
    pub guard_active: bool,
    pub has_authorized_keys: bool,
}

fn any_authorized_keys(target_user: &str) -> bool {
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let target = crate::sys::TargetUser::resolve(target_user);
    let mut users: Vec<String> = vec!["root".into()];
    if !target.name.trim().is_empty() {
        users.push(target.name.trim().to_string());
    }
    users.sort();
    users.dedup();
    for user in users {
        let home = passwd
            .lines()
            .find_map(|line| {
                let cols: Vec<&str> = line.split(':').collect();
                if cols.len() >= 6 && cols[0] == user {
                    Some(cols[5].to_string())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                if user == "root" {
                    "/root".into()
                } else {
                    format!("/home/{}", user)
                }
            });
        let path = Path::new(&home).join(".ssh").join("authorized_keys");
        if let Ok(text) = fs::read_to_string(&path) {
            if text.lines().any(|line| {
                let t = line.trim();
                !t.is_empty() && !t.starts_with('#')
            }) {
                return true;
            }
        }
    }
    false
}

const SSH_ACTIVE_UNITS: [&str; 4] = ["ssh.service", "sshd.service", "ssh.socket", "sshd.socket"];

fn ssh_active<F: FnMut(&str) -> bool>(mut is_active: F) -> bool {
    SSH_ACTIVE_UNITS.into_iter().any(&mut is_active)
}

/// Gather effective SSH configuration plus top-strip status. Runs
/// subprocesses: call it on a worker thread.
pub fn collect_ssh_config(target_user: &str) -> SshConfigLoad {
    let bin = sshd_bin();
    let effective_text = if bin.is_empty() {
        None
    } else {
        capture_cmd(&bin, &["-T"])
    };
    let (config, effective) = match effective_text {
        Some(text) if !text.trim().is_empty() => (parse_effective(&text), true),
        _ => (fallback_config(), false),
    };
    let penalty_supported = if bin.is_empty() {
        false
    } else {
        crate::modules::ssh::sshd_supports_penalty_exempt(&bin)
    };
    let active = ssh_active(|unit| {
        capture_cmd("systemctl", &["is-active", unit])
            .map(|s| s.trim() == "active")
            .unwrap_or(false)
    });
    let ssh_client = crate::sys::current_ssh_client_raw();
    SshConfigLoad {
        config,
        effective,
        penalty_supported,
        active,
        ssh_client,
        guard_active: crate::modules::ssh::guard_active(),
        has_authorized_keys: any_authorized_keys(target_user),
    }
}

/// Safe `sshd -t` test; captures the exit state and output.
pub fn test_sshd() -> Result<String, String> {
    let bin = sshd_bin();
    if bin.is_empty() {
        return Err("sshd binary not found".into());
    }
    let out = Command::new(&bin).arg("-t").output();
    match out {
        Ok(out) => {
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if out.status.success() {
                Ok(if combined.trim().is_empty() {
                    "sshd -t passed".into()
                } else {
                    format!("sshd -t passed: {}", combined.trim())
                })
            } else {
                Err(format!(
                    "sshd -t failed: {}",
                    if combined.trim().is_empty() {
                        "invalid configuration"
                    } else {
                        combined.trim()
                    }
                ))
            }
        }
        Err(e) => Err(format!("could not run sshd -t: {}", e)),
    }
}

fn socket_dropin_content(port: &str) -> String {
    format!(
        "# Managed by temper - socket-activated SSH listening port\n[Socket]\nListenStream=\nListenStream={}\n",
        port
    )
}

fn socket_dropin_path(unit: &str) -> String {
    if unit == "sshd.socket" {
        LISTEN_DROPIN_SSHD.to_string()
    } else {
        LISTEN_DROPIN.to_string()
    }
}

fn restore_listen_dropins(ctx: &Ctx) {
    ctx.restore_from_backup(LISTEN_DROPIN);
    ctx.restore_from_backup(LISTEN_DROPIN_SSHD);
}

fn detect_service_unit() -> Option<&'static str> {
    if cfg!(test) {
        return None;
    }
    ["ssh.service", "sshd.service"].into_iter().find(|unit| {
        capture_cmd("systemctl", &["list-unit-files", "--no-legend", unit])
            .map(|t| t.lines().any(|l| l.starts_with(unit)))
            .unwrap_or(false)
    })
}

fn preopen_firewall_port(ctx: &mut Ctx, port: &str) {
    if cfg!(test) || ctx.dry_run {
        return;
    }
    if have("ufw") {
        let active = Command::new("ufw")
            .arg("status")
            .stderr(std::process::Stdio::null())
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.starts_with("Status: active"))
            })
            .unwrap_or(false);
        if active {
            let _ = ctx.run_cmd(
                &format!("Pre-open SSH port {}/tcp in active UFW firewall", port),
                &["ufw", "allow", &format!("{}/tcp", port)],
            );
        }
    }
    if have("firewall-cmd")
        && Command::new("firewall-cmd")
            .arg("--state")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    {
        let _ = ctx.run_cmd(
            &format!("Pre-open SSH port {}/tcp in active firewalld", port),
            &[
                "firewall-cmd",
                "--permanent",
                &format!("--add-port={}/tcp", port),
            ],
        );
        let _ = ctx.run_cmd("Reload firewalld", &["firewall-cmd", "--reload"]);
    }
}

fn semanage_port_has_ssh_port_t(output: &str, port: &str) -> bool {
    output.lines().any(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        cols.len() >= 3
            && cols[0] == "ssh_port_t"
            && cols[1] == "tcp"
            && cols[2..].join(" ").split(',').any(|p| p.trim() == port)
    })
}

fn label_selinux_ssh_port(ctx: &mut Ctx, port: &str) {
    let enforcing = have("getenforce")
        && Command::new("getenforce")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "Enforcing")
            .unwrap_or(false);
    if !enforcing {
        return;
    }
    if !have("semanage") {
        ctx.log.warn(&format!(
            "SELinux is enforcing but semanage is unavailable; sshd may fail to bind port {}",
            port
        ));
        return;
    }
    let listed = Command::new("semanage")
        .args(["port", "-l"])
        .stderr(std::process::Stdio::null())
        .output()
        .map(|o| semanage_port_has_ssh_port_t(&String::from_utf8_lossy(&o.stdout), port))
        .unwrap_or(false);
    if listed {
        ctx.log.debug(&format!(
            "SELinux ssh_port_t already includes TCP port {}",
            port
        ));
        return;
    }
    let added = ctx.run_cmd(
        &format!("Label TCP port {} as ssh_port_t (SELinux)", port),
        &[
            "semanage",
            "port",
            "-a",
            "-t",
            "ssh_port_t",
            "-p",
            "tcp",
            port,
        ],
    );
    if added.is_err() {
        let modified = ctx.run_cmd(
            &format!("Update SELinux ssh_port_t to include TCP port {}", port),
            &[
                "semanage",
                "port",
                "-m",
                "-t",
                "ssh_port_t",
                "-p",
                "tcp",
                port,
            ],
        );
        if modified.is_err() {
            ctx.log
                .warn(&format!("Could not label TCP port {} as ssh_port_t", port));
        }
    }
}

fn record_audit(ok: bool, detail: String) {
    audit::append("ssh", "apply", "sshd_config", ok, detail);
}

/// Apply the edited config to the managed drop-in. Writes the drop-in (0600),
/// updates the ssh.socket drop-in when the port changes, pre-opens the new
/// port in active firewalls, validates with `sshd -t` BEFORE reload/restart,
/// arms the rollback guard and records an audit entry.
pub fn apply_ssh_config(
    ctx: &mut Ctx,
    cfg: &SshConfig,
    has_authorized_keys: bool,
    force: bool,
) -> Result<String> {
    cfg.validate().map_err(|e| anyhow!(e))?;
    if let Some(warning) = cfg.anti_lockout_warning(has_authorized_keys) {
        if !force {
            record_audit(false, warning.clone());
            return Err(anyhow!(warning));
        }
        ctx.log
            .warn(&format!("Anti-lockout override accepted: {}", warning));
    }
    let port = cfg.port.trim().to_string();
    let old_port = if ctx.dry_run {
        port.clone()
    } else {
        crate::modules::ssh::current_port()
    };
    let content = cfg.render();
    // Arm the rollback guard BEFORE writing any drop-in so its snapshot
    // captures the OLD configuration, never the newly written one.
    if !ctx.dry_run {
        if let Err(e) = crate::modules::ssh::arm_guard_for(ctx, &old_port) {
            record_audit(false, format!("could not arm rollback guard: {}", e));
            return Err(anyhow!("could not arm SSH rollback guard: {}", e));
        }
    }
    ctx.write_config_file(DROPIN_PATH, 0o600, &content);
    crate::modules::ssh::ensure_main_include(ctx);
    let socket_unit = crate::modules::ssh::active_socket_unit(ctx);
    if let Some(unit) = socket_unit {
        let path = socket_dropin_path(unit);
        let listen = socket_dropin_content(&port);
        let unchanged = fs::read_to_string(&path)
            .map(|c| c == listen)
            .unwrap_or(false);
        if !unchanged {
            ctx.write_config_file(&path, 0o644, &listen);
        }
    }
    preopen_firewall_port(ctx, &port);
    if !ctx.dry_run && port != old_port {
        label_selinux_ssh_port(ctx, &port);
    }
    if ctx.dry_run {
        record_audit(true, "dry-run".into());
        return Ok(format!(
            "[dry-run] would write {} (0600), validate with sshd -t and reload SSH on port {}",
            DROPIN_PATH, port
        ));
    }
    let bin = sshd_bin();
    if bin.is_empty() {
        ctx.restore_from_backup(DROPIN_PATH);
        restore_listen_dropins(ctx);
        let _ = crate::modules::ssh::confirm_guard(ctx);
        record_audit(false, "sshd binary not found".into());
        return Err(anyhow!("sshd binary not found"));
    }
    let _ = fs::create_dir_all("/run/sshd");
    let test = Command::new(&bin).arg("-t").output();
    let passed = test.as_ref().map(|o| o.status.success()).unwrap_or(false);
    if !passed {
        let detail = test
            .ok()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
                .trim()
                .to_string()
            })
            .unwrap_or_else(|| "sshd -t failed to run".into());
        ctx.restore_from_backup(DROPIN_PATH);
        restore_listen_dropins(ctx);
        let _ = crate::modules::ssh::confirm_guard(ctx);
        record_audit(false, format!("sshd -t failed: {}", detail));
        return Err(anyhow!("sshd -t failed: {}", detail));
    }
    let reload_result = if let Some(unit) = socket_unit {
        ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        )
        .and_then(|_| {
            ctx.run_cmd(
                &format!("Restart {} to listen on port {}", unit, port),
                &["systemctl", "restart", unit],
            )
        })
    } else if let Some(unit) = detect_service_unit() {
        ctx.run_cmd(
            &format!("Restart {}", unit),
            &["systemctl", "restart", unit],
        )
    } else {
        ctx.log
            .warn("No ssh/sshd systemd unit found; restart SSH manually");
        Ok(())
    };
    match reload_result {
        Ok(()) => {
            record_audit(true, format!("port {} applied and validated", port));
            Ok(format!("Applied SSH configuration on port {}", port))
        }
        Err(e) => {
            let _ = crate::modules::ssh::rollback_guard_now(ctx);
            record_audit(false, format!("reload failed: {}", e));
            Err(anyhow!("SSH reload failed (rolled back): {}", e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_output_parses_and_renders_dropin() {
        let text = "\
port 2222
permitrootlogin without-password
passwordauthentication no
pubkeyauthentication yes
permitemptypasswords no
maxauthtries 4
logingracetime 60
clientaliveinterval 300
clientalivecountmax 2
allowtcpforwarding local
allowagentforwarding no
x11forwarding no
allowusers root deploy
allowgroups sudo admin
persourcepenaltyexemptlist 203.0.113.5
";
        let cfg = parse_effective(text);
        assert_eq!(cfg.port, "2222");
        assert_eq!(cfg.permit_root_login, "prohibit-password");
        assert_eq!(cfg.password_authentication, "no");
        assert_eq!(cfg.allow_tcp_forwarding, "local");
        assert_eq!(cfg.allow_users, "root deploy");
        assert_eq!(cfg.per_source_penalty_exempt_list, "203.0.113.5");
        assert!(cfg.validate().is_ok());
        let rendered = cfg.render();
        assert!(rendered.contains("Port 2222\n"));
        assert!(rendered.contains("PermitRootLogin prohibit-password\n"));
        assert!(rendered.contains("PasswordAuthentication no\n"));
        assert!(rendered.contains("AllowUsers root deploy\n"));
        assert!(rendered.contains("PerSourcePenaltyExemptList 203.0.113.5\n"));
        let reparsed = parse_effective(&rendered);
        assert_eq!(reparsed, cfg);
    }

    #[test]
    fn single_token_none_clears_penalty_and_allow_lists() {
        let text = "\
persourcepenaltyexemptlist none
allowusers NONE
allowgroups None
";
        let effective = parse_effective(text);
        assert_eq!(effective.per_source_penalty_exempt_list, "");
        assert_eq!(effective.allow_users, "");
        assert_eq!(effective.allow_groups, "");
        assert!(effective.validate().is_ok());
        let rendered = effective.render();
        assert!(
            !rendered.contains("PerSourcePenaltyExemptList"),
            "{rendered}"
        );
        assert!(!rendered.contains("AllowUsers"), "{rendered}");
        assert!(!rendered.contains("AllowGroups"), "{rendered}");

        let files = parse_files([text]);
        assert_eq!(files.per_source_penalty_exempt_list, "");
        assert_eq!(files.allow_users, "");
        assert_eq!(files.allow_groups, "");
        assert!(files.validate().is_ok());

        // A multi-token value that merely starts with "none" is not the
        // single-token sentinel and must still be validated as an IP list.
        let bad = parse_effective("PerSourcePenaltyExemptList none 203.0.113.5\n");
        assert_eq!(bad.per_source_penalty_exempt_list, "none 203.0.113.5");
        assert!(bad.validate().is_err());
    }

    #[test]
    fn file_fallback_is_first_match_wins() {
        let dropin = "Port 2200\nPasswordAuthentication no\n";
        let main = "Port 22\nPasswordAuthentication yes\nMaxAuthTries 3\n";
        let cfg = parse_files([dropin, main]);
        assert_eq!(cfg.port, "2200");
        assert_eq!(cfg.password_authentication, "no");
        assert_eq!(cfg.max_auth_tries, "3");
        assert_eq!(cfg.client_alive_count_max, "3");
    }

    #[test]
    fn validation_rejects_bad_values_and_control_characters() {
        let mut cfg = SshConfig::default();
        assert!(cfg.validate().is_ok());
        cfg.port = "0".into();
        assert!(cfg.validate().is_err());
        cfg.port = "65536".into();
        assert!(cfg.validate().is_err());
        cfg.port = "22\nPermitRootLogin yes".into();
        assert!(cfg.validate().is_err());
        cfg.port = "2222".into();
        cfg.max_auth_tries = "21".into();
        assert!(cfg.validate().is_err());
        cfg.max_auth_tries = "6".into();
        cfg.login_grace_time = "5".into();
        assert!(cfg.validate().is_err());
        cfg.login_grace_time = "120".into();
        cfg.client_alive_interval = "-1".into();
        assert!(cfg.validate().is_err());
        cfg.client_alive_interval = "0".into();
        cfg.permit_root_login = "maybe".into();
        assert!(cfg.validate().is_err());
        cfg.permit_root_login = "no".into();
        cfg.allow_users = "root;rm".into();
        assert!(cfg.validate().is_err());
        cfg.allow_users = "root deploy".into();
        assert!(cfg.validate().is_ok());
        cfg.per_source_penalty_exempt_list = "not-an-ip".into();
        assert!(cfg.validate().is_err());
        cfg.per_source_penalty_exempt_list = "203.0.113.0/24 2001:db8::1".into();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn apply_validation_fails_first_and_guard_arms_before_writes() {
        // Invalid configuration is rejected before any file or guard action.
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let bad = SshConfig {
            port: "99999".into(),
            ..Default::default()
        };
        assert!(apply_ssh_config(&mut ctx, &bad, true, false).is_err());
        // Dry-run succeeds without arming the rollback guard or writing files.
        let good = SshConfig::default();
        assert!(apply_ssh_config(&mut ctx, &good, true, false).is_ok());
        assert!(!crate::modules::ssh::guard_active());
        // Ordering invariants: guard snapshot precedes drop-in writes, and
        // failures after arming restore backups then confirm/disarm the guard.
        let src = include_str!("sshcfg.rs");
        let arm = src.find("arm_guard_for(ctx, &old_port)").unwrap();
        let write_dropin = src.find("write_config_file(DROPIN_PATH").unwrap();
        assert!(arm < write_dropin, "guard must arm before drop-in write");
        let fail_branch = src[write_dropin..]
            .find("sshd -t failed: {}")
            .map(|pos| pos + write_dropin)
            .expect("sshd -t failure branch");
        let restore = src[..fail_branch]
            .rfind("restore_from_backup(DROPIN_PATH)")
            .unwrap();
        let confirm = src[..fail_branch].rfind("confirm_guard(ctx)").unwrap();
        assert!(
            restore < confirm,
            "rollback must restore backups before disarming the guard"
        );
        assert!(fail_branch < src.len());
    }

    #[test]
    fn anti_lockout_warning_requires_authorized_keys_when_password_auth_off() {
        let mut cfg = SshConfig {
            password_authentication: "no".into(),
            ..Default::default()
        };
        assert!(cfg.anti_lockout_warning(false).is_some());
        assert!(cfg.anti_lockout_warning(true).is_none());
        cfg.password_authentication = "yes".into();
        assert!(cfg.anti_lockout_warning(false).is_none());
        // Apply refuses PasswordAuthentication=no without keys before touching disk.
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(apply_ssh_config(&mut ctx, &cfg, false, false).is_ok());
        cfg.password_authentication = "no".into();
        assert!(apply_ssh_config(&mut ctx, &cfg, false, false).is_err());
        assert!(apply_ssh_config(&mut ctx, &cfg, false, true).is_ok());
    }

    #[test]
    fn penalty_field_visibility_and_enum_cycling() {
        assert_eq!(visible_field_count(false), 14);
        assert_eq!(visible_field_count(true), 15);
        let mut cfg = SshConfig::default();
        assert!(cfg.cycle(2));
        assert_eq!(cfg.password_authentication, "no");
        assert!(cfg.cycle(2));
        assert_eq!(cfg.password_authentication, "yes");
        assert!(!cfg.cycle(0));
    }

    #[test]
    fn active_ssh_detection_checks_service_and_socket_units() {
        let mut checked = Vec::new();
        assert!(!ssh_active(|unit| {
            checked.push(unit.to_string());
            false
        }));
        assert_eq!(
            checked,
            vec![
                "ssh.service".to_string(),
                "sshd.service".to_string(),
                "ssh.socket".to_string(),
                "sshd.socket".to_string(),
            ]
        );
        for unit in ["ssh.service", "sshd.service", "ssh.socket", "sshd.socket"] {
            assert!(ssh_active(|candidate| candidate == unit), "{unit}");
        }
        assert!(!ssh_active(|candidate| candidate == "telnet.socket"));
    }

    #[test]
    fn selinux_semanage_listing_detects_existing_ssh_port_t() {
        let listing = "SELinux Port Type              Proto    Port Number\n\
                       ssh_port_t                     tcp      22\n\
                       ssh_port_t                     tcp      2222, 2200\n\
                       http_port_t                    tcp      80\n";
        assert!(semanage_port_has_ssh_port_t(listing, "22"));
        assert!(semanage_port_has_ssh_port_t(listing, "2200"));
        assert!(semanage_port_has_ssh_port_t(listing, "2222"));
        assert!(!semanage_port_has_ssh_port_t(listing, "2223"));
        assert!(!semanage_port_has_ssh_port_t("", "22"));
        // socket-activated SSH config apply remains a safe dry-run without SELinux calls.
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let cfg = SshConfig {
            port: "2222".into(),
            ..Default::default()
        };
        assert!(apply_ssh_config(&mut ctx, &cfg, true, true).is_ok());
        let log =
            std::fs::read_to_string(ctx.log_file_path().expect("dry-run log")).unwrap_or_default();
        assert!(!log.contains("semanage"), "{log}");
    }

    #[test]
    fn sshcfg_helpers_cover_dropin_include_and_both_socket_units() {
        assert!(crate::modules::ssh::main_include_ok(
            "Include /etc/ssh/sshd_config.d/*.conf\nPort 22\n"
        ));
        assert!(!crate::modules::ssh::main_include_ok("Port 22\n"));
        assert_eq!(
            socket_dropin_path("ssh.socket"),
            "/etc/systemd/system/ssh.socket.d/listen.conf"
        );
        assert_eq!(
            socket_dropin_path("sshd.socket"),
            "/etc/systemd/system/sshd.socket.d/listen.conf"
        );
        assert_eq!(
            crate::modules::ssh::listen_dropin_path("sshd.socket"),
            socket_dropin_path("sshd.socket")
        );
    }
}
