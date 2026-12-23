// SPDX-License-Identifier: AGPL-3.0-or-later

//! Interactive security audit with a weighted 0..=100 score and safe fixes.

use crate::audit;
use crate::config::Settings;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, bail, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditStatus {
    Pass,
    Warn,
    Fail,
}

impl AuditStatus {
    pub fn label(self) -> &'static str {
        match self {
            AuditStatus::Pass => "PASS",
            AuditStatus::Warn => "WARN",
            AuditStatus::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FixAction {
    FixSshPerms { path: String, mode: u32 },
    BlockPort { port: u16, proto: String },
    SetSysctl { key: String, value: String },
    EnableService { unit: String },
    SetSelinuxEnforcing,
}

impl FixAction {
    pub fn label(&self) -> String {
        match self {
            FixAction::FixSshPerms { path, mode } => {
                format!("chmod {:04o} {}", mode, path)
            }
            FixAction::BlockPort { port, proto } => {
                format!("Block {}/{} in the firewall", port, proto)
            }
            FixAction::SetSysctl { key, value } => format!("Set {} = {}", key, value),
            FixAction::EnableService { unit } => format!("Enable and start {}", unit),
            FixAction::SetSelinuxEnforcing => "Run setenforce 1".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuditCheck {
    pub id: String,
    pub category: String,
    pub title: String,
    pub status: AuditStatus,
    pub weight: u8,
    pub detail: String,
    pub fix: Option<FixAction>,
}

#[derive(Debug, Clone, Default)]
pub struct SecurityAuditReport {
    pub score: u8,
    pub max_score: u8,
    pub checks: Vec<AuditCheck>,
}

pub fn compute_score(checks: &[AuditCheck]) -> u8 {
    let max: u32 = checks.iter().map(|c| c.weight as u32).sum();
    if max == 0 {
        return 100;
    }
    let earned: u32 = checks
        .iter()
        .map(|c| match c.status {
            AuditStatus::Pass => c.weight as u32,
            AuditStatus::Warn => c.weight as u32 / 2,
            AuditStatus::Fail => 0,
        })
        .sum();
    ((earned * 100 + max / 2) / max) as u8
}

fn check(
    id: &str,
    category: &str,
    title: &str,
    status: AuditStatus,
    weight: u8,
    detail: String,
    fix: Option<FixAction>,
) -> AuditCheck {
    AuditCheck {
        id: id.into(),
        category: category.into(),
        title: title.into(),
        status,
        weight,
        detail,
        fix,
    }
}

fn run(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

pub fn parse_ssh_config(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if let (Some(key), Some(value)) = (parts.next(), parts.next()) {
            // OpenSSH uses first-match-wins semantics.
            map.entry(key.to_ascii_lowercase())
                .or_insert_with(|| value.to_string());
        }
    }
    map
}

fn sshd_binary() -> Option<String> {
    if have("sshd") {
        Some("sshd".to_string())
    } else if std::path::Path::new("/usr/sbin/sshd").exists() {
        Some("/usr/sbin/sshd".to_string())
    } else {
        None
    }
}

fn ssh_effective() -> BTreeMap<String, String> {
    if let Some(bin) = sshd_binary() {
        let out = run(&bin, &["-T"]);
        if out.contains("permitrootlogin") || out.contains("passwordauthentication") {
            return parse_ssh_config(&out);
        }
    }
    // Match OpenSSH: drop-ins are read in sorted order BEFORE the main file,
    // and the first value for a key wins.
    let mut files: Vec<std::path::PathBuf> = fs::read_dir("/etc/ssh/sshd_config.d")
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut text = String::new();
    for file in files {
        text.push_str(&fs::read_to_string(file).unwrap_or_default());
        text.push('\n');
    }
    text.push_str(&fs::read_to_string("/etc/ssh/sshd_config").unwrap_or_default());
    parse_ssh_config(&text)
}

fn ssh_value_detail(name: &str, value: &str, is_root: bool) -> String {
    if value.is_empty() {
        if !is_root {
            format!("{} is unknown (requires root for sshd -T)", name)
        } else {
            format!("{} is 'unknown'", name)
        }
    } else {
        format!("{} is '{}'", name, value)
    }
}

fn ssh_checks(eff: &BTreeMap<String, String>, is_root: bool) -> Vec<AuditCheck> {
    let mut out = Vec::new();
    let root = eff.get("permitrootlogin").cloned().unwrap_or_default();
    let root_status = match root.to_ascii_lowercase().as_str() {
        "no" | "prohibit-password" | "forced-commands-only" => AuditStatus::Pass,
        "yes" => AuditStatus::Fail,
        _ => AuditStatus::Warn,
    };
    out.push(check(
        "ssh-root",
        "SSH",
        "PermitRootLogin",
        root_status,
        20,
        if root_status == AuditStatus::Pass {
            ssh_value_detail("PermitRootLogin", &root, is_root)
        } else {
            format!(
                "PermitRootLogin is '{}' — recommended: 'no'",
                if root.is_empty() {
                    "unknown"
                } else {
                    root.as_str()
                }
            )
        },
        None,
    ));
    let pw = eff
        .get("passwordauthentication")
        .cloned()
        .unwrap_or_default();
    out.push(check(
        "ssh-password",
        "SSH",
        "PasswordAuthentication",
        if pw.eq_ignore_ascii_case("no") {
            AuditStatus::Pass
        } else {
            AuditStatus::Warn
        },
        12,
        if pw.eq_ignore_ascii_case("no") {
            "PasswordAuthentication is 'no'".to_string()
        } else {
            format!(
                "PasswordAuthentication is '{}' — recommended: 'no' (key-only auth)",
                if pw.is_empty() {
                    "unknown"
                } else {
                    pw.as_str()
                }
            )
        },
        None,
    ));
    let empty = eff.get("permitemptypasswords").cloned().unwrap_or_default();
    out.push(check(
        "ssh-empty",
        "SSH",
        "PermitEmptyPasswords",
        if empty.eq_ignore_ascii_case("yes") {
            AuditStatus::Fail
        } else {
            AuditStatus::Pass
        },
        18,
        if empty.eq_ignore_ascii_case("yes") {
            "PermitEmptyPasswords is 'yes' — recommended: 'no'".to_string()
        } else if empty.is_empty() {
            ssh_value_detail("PermitEmptyPasswords", "", is_root)
        } else {
            format!("PermitEmptyPasswords is '{}'", empty)
        },
        None,
    ));
    let tries: u32 = eff
        .get("maxauthtries")
        .and_then(|v| v.parse().ok())
        .unwrap_or(6);
    out.push(check(
        "ssh-max-auth",
        "SSH",
        "MaxAuthTries",
        if tries <= 4 {
            AuditStatus::Pass
        } else {
            AuditStatus::Warn
        },
        8,
        if tries <= 4 {
            format!("MaxAuthTries is {}", tries)
        } else {
            format!("MaxAuthTries is {} — recommended: 3 or less", tries)
        },
        None,
    ));
    out
}

fn service_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", unit])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
        .unwrap_or(false)
}

fn service_installed(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["list-unit-files", "--no-legend", unit])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.starts_with(unit))
        })
        .unwrap_or(false)
}

fn auto_updates_active_with(is_active: impl Fn(&str) -> bool) -> bool {
    [
        "unattended-upgrades",
        "dnf5-automatic.timer",
        "dnf-automatic.timer",
        "dnf-automatic-install.timer",
    ]
    .into_iter()
    .any(is_active)
}

fn auto_updates_fix_unit(installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    if installed("dnf5-automatic.timer") {
        Some("dnf5-automatic.timer")
    } else if installed("dnf-automatic.timer") {
        Some("dnf-automatic.timer")
    } else {
        None
    }
}

pub fn duplicate_uid0(passwd: &str) -> Vec<String> {
    crate::users::parse_passwd(passwd)
        .into_iter()
        .filter(|e| e.uid == 0 && e.name != "root")
        .map(|e| e.name)
        .collect()
}

pub fn empty_password_accounts(shadow: &str) -> Vec<String> {
    shadow
        .lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() >= 2 && f[1].is_empty() {
                Some(f[0].to_string())
            } else {
                None
            }
        })
        .collect()
}

pub fn perm_issue(path: &Path, want: u32) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::metadata(path).ok()?;
    let mode = meta.permissions().mode() & 0o777;
    if mode != want {
        Some(mode)
    } else {
        None
    }
}

const SENSITIVE_PORTS: &[(u16, &str)] = &[
    (3306, "MySQL/MariaDB"),
    (5432, "PostgreSQL"),
    (6379, "Redis"),
    (27017, "MongoDB"),
    (11211, "Memcached"),
    (9200, "Elasticsearch"),
    (2375, "Docker API (unencrypted)"),
];

fn is_public_bind(bind: &str) -> bool {
    let b = bind.trim();
    b == "0.0.0.0" || b == "::" || b == "*" || b.is_empty()
}

/// Sensitive ports listening on a public address that the firewall does not deny.
pub fn exposed_ports(
    ports: &[crate::netinfo::ListenPort],
    firewall: &BTreeMap<(u16, String), String>,
) -> Vec<(u16, String)> {
    let mut out = Vec::new();
    for (port, _) in SENSITIVE_PORTS {
        for listen in ports.iter().filter(|p| p.port == *port) {
            if !is_public_bind(&listen.bind) {
                continue;
            }
            let blocked = firewall
                .get(&(*port, listen.proto.clone()))
                .map(|v| v == "DENY")
                .unwrap_or(false);
            if !blocked && !out.iter().any(|(p, _)| p == port) {
                out.push((*port, listen.proto.clone()));
            }
        }
    }
    out
}

pub fn fix_allowed(action: &FixAction, ssh_port: &str) -> bool {
    match action {
        FixAction::BlockPort { port, .. } => port.to_string() != ssh_port.trim(),
        _ => true,
    }
}

/// Pure MAC audit check builder so scoring and recommendation logic are
/// unit-testable without a live SELinux/AppArmor host.
pub fn mac_audit_check(
    kind: crate::mac::MacKind,
    selinux_mode: &str,
    policy_type: &str,
    apparmor_active: bool,
    apparmor_enforced: usize,
) -> AuditCheck {
    match kind {
        crate::mac::MacKind::SeLinux => match selinux_mode {
            "Enforcing" => check(
                "mac",
                "MAC",
                "SELinux / AppArmor",
                AuditStatus::Pass,
                10,
                format!("SELinux is Enforcing ({})", policy_type),
                None,
            ),
            "Permissive" => check(
                "mac",
                "MAC",
                "SELinux / AppArmor",
                AuditStatus::Warn,
                10,
                format!(
                    "SELinux is Permissive ({}) — recommended: setenforce 1",
                    policy_type
                ),
                Some(FixAction::SetSelinuxEnforcing),
            ),
            _ => check(
                "mac",
                "MAC",
                "SELinux / AppArmor",
                AuditStatus::Fail,
                10,
                "SELinux is Disabled — recommended: enable SELinux in /etc/selinux/config and reboot"
                    .into(),
                None,
            ),
        },
        crate::mac::MacKind::AppArmor => {
            if apparmor_active && apparmor_enforced > 0 {
                check(
                    "mac",
                    "MAC",
                    "SELinux / AppArmor",
                    AuditStatus::Pass,
                    10,
                    format!("AppArmor is active ({} profiles enforced)", apparmor_enforced),
                    None,
                )
            } else if apparmor_active {
                check(
                    "mac",
                    "MAC",
                    "SELinux / AppArmor",
                    AuditStatus::Warn,
                    10,
                    "AppArmor is active but no profiles are enforced — recommended: aa-enforce <profile>"
                        .into(),
                    None,
                )
            } else {
                check(
                    "mac",
                    "MAC",
                    "SELinux / AppArmor",
                    AuditStatus::Warn,
                    10,
                    "AppArmor is installed but not active — recommended: enable and start apparmor"
                        .into(),
                    Some(FixAction::EnableService {
                        unit: "apparmor".into(),
                    }),
                )
            }
        }
        crate::mac::MacKind::None => check(
            "mac",
            "MAC",
            "SELinux / AppArmor",
            AuditStatus::Pass,
            10,
            "No SELinux or AppArmor LSM detected".into(),
            None,
        ),
    }
}

const SYSCTL_CHECKS: &[(&str, &str, &str)] = &[
    ("net.ipv4.tcp_syncookies", "1", "syncookies"),
    (
        "net.ipv4.icmp_echo_ignore_broadcasts",
        "1",
        "icmp-broadcast",
    ),
    ("kernel.kptr_restrict", "1", "kptr"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshPermIssue {
    pub path: String,
    pub is_key: bool,
    pub mode: u32,
}

#[derive(Debug, Clone)]
pub struct MacProbe {
    pub kind: crate::mac::MacKind,
    pub selinux_mode: String,
    pub policy_type: String,
    pub apparmor_active: bool,
    pub apparmor_enforced: usize,
}

impl Default for MacProbe {
    fn default() -> Self {
        Self {
            kind: crate::mac::MacKind::None,
            selinux_mode: "Disabled".into(),
            policy_type: "targeted".into(),
            apparmor_active: false,
            apparmor_enforced: 0,
        }
    }
}

/// Snapshot of every host observation the security audit evaluates. Building
/// one of these is the only place the audit touches the live host; the scoring
/// and check wording in [`evaluate_audit`] are pure functions of this data.
#[derive(Debug, Clone, Default)]
pub struct AuditProbe {
    pub euid_root: bool,
    pub ssh_effective: BTreeMap<String, String>,
    pub firewall_status: String,
    pub firewall_backend: String,
    pub fail2ban_active: bool,
    pub fail2ban_installed: bool,
    pub mac: MacProbe,
    pub auto_updates_active: bool,
    pub auto_updates_fix_unit: Option<String>,
    pub listen_ports: Vec<crate::netinfo::ListenPort>,
    pub firewall_port_map: BTreeMap<(u16, String), String>,
    pub passwd: String,
    pub shadow: Option<String>,
    pub ssh_perm_issues: Vec<SshPermIssue>,
    pub sysctl_values: BTreeMap<String, String>,
}

impl AuditProbe {
    pub fn collect(_settings: &Settings) -> Self {
        let fw = crate::firewall::status_text();
        let f2b = service_active("fail2ban");
        let mac = match crate::mac::detect_mac_kind() {
            crate::mac::MacKind::SeLinux => {
                let st = crate::mac::collect_selinux_status();
                MacProbe {
                    kind: crate::mac::MacKind::SeLinux,
                    selinux_mode: st.live_mode,
                    policy_type: st.policy_type,
                    apparmor_active: false,
                    apparmor_enforced: 0,
                }
            }
            crate::mac::MacKind::AppArmor => {
                let st = crate::mac::collect_apparmor_status();
                MacProbe {
                    kind: crate::mac::MacKind::AppArmor,
                    selinux_mode: "Disabled".into(),
                    policy_type: "targeted".into(),
                    apparmor_active: st.active,
                    apparmor_enforced: st.enforced,
                }
            }
            crate::mac::MacKind::None => MacProbe::default(),
        };
        let auto_updates_active = auto_updates_active_with(service_active);
        let auto_fix_unit = if auto_updates_active {
            None
        } else {
            auto_updates_fix_unit(service_installed).map(str::to_string)
        };
        let listen_ports = crate::netinfo::listening_ports();
        let rules = crate::firewall::rules();
        let firewall_port_map = crate::netinfo::firewall_port_map(&rules);
        let ssh_perm_issues = collect_ssh_perm_issues();
        let mut sysctl_values = BTreeMap::new();
        for &(key, _, _) in SYSCTL_CHECKS {
            let path = format!("/proc/sys/{}", key.replace('.', "/"));
            let value = fs::read_to_string(&path)
                .unwrap_or_default()
                .trim()
                .to_string();
            sysctl_values.insert(key.to_string(), value);
        }
        Self {
            euid_root: unsafe { libc::geteuid() } == 0,
            ssh_effective: ssh_effective(),
            firewall_status: fw,
            firewall_backend: crate::firewall::backend().to_string(),
            fail2ban_active: f2b,
            fail2ban_installed: !f2b && service_installed("fail2ban"),
            mac,
            auto_updates_active,
            auto_updates_fix_unit: auto_fix_unit,
            listen_ports,
            firewall_port_map,
            passwd: fs::read_to_string("/etc/passwd").unwrap_or_default(),
            shadow: fs::read_to_string("/etc/shadow").ok(),
            ssh_perm_issues,
            sysctl_values,
        }
    }
}

fn collect_ssh_perm_issues() -> Vec<SshPermIssue> {
    let mut issues = Vec::new();
    let mut ssh_homes: Vec<std::path::PathBuf> = vec![Path::new("/root/.ssh").to_path_buf()];
    if let Ok(rd) = fs::read_dir("/home") {
        for entry in rd.flatten() {
            ssh_homes.push(entry.path().join(".ssh"));
        }
    }
    for ssh in ssh_homes {
        if !ssh.exists() {
            continue;
        }
        if let Some(mode) = perm_issue(&ssh, 0o700) {
            issues.push(SshPermIssue {
                path: ssh.display().to_string(),
                is_key: false,
                mode,
            });
        }
        let auth = ssh.join("authorized_keys");
        if let Some(mode) = perm_issue(&auth, 0o600) {
            issues.push(SshPermIssue {
                path: auth.display().to_string(),
                is_key: true,
                mode,
            });
        }
    }
    issues
}

pub fn evaluate_audit(probe: &AuditProbe) -> SecurityAuditReport {
    let mut checks = ssh_checks(&probe.ssh_effective, probe.euid_root);

    let fw = &probe.firewall_status;
    let fw_active = fw.contains("Status: active");
    checks.push(check(
        "firewall",
        "Network",
        "Firewall active",
        if fw_active {
            AuditStatus::Pass
        } else {
            AuditStatus::Fail
        },
        18,
        {
            let line = fw.lines().next().unwrap_or("firewall status unknown");
            if fw_active {
                line.to_string()
            } else {
                format!(
                    "{} — recommended: enable ufw or firewalld and allow only the ports you serve",
                    line
                )
            }
        },
        if !fw_active && probe.firewall_backend == "firewalld" {
            Some(FixAction::EnableService {
                unit: "firewalld".into(),
            })
        } else {
            None
        },
    ));
    let f2b = probe.fail2ban_active;
    checks.push(check(
        "fail2ban",
        "Network",
        "Fail2ban active",
        if f2b {
            AuditStatus::Pass
        } else {
            AuditStatus::Fail
        },
        10,
        if f2b {
            "fail2ban.service is active".into()
        } else {
            "fail2ban.service is not active — recommended: install fail2ban and enable it".into()
        },
        if !f2b && probe.fail2ban_installed {
            Some(FixAction::EnableService {
                unit: "fail2ban".into(),
            })
        } else {
            None
        },
    ));

    checks.push(mac_audit_check(
        probe.mac.kind,
        &probe.mac.selinux_mode,
        &probe.mac.policy_type,
        probe.mac.apparmor_active,
        probe.mac.apparmor_enforced,
    ));

    let auto = probe.auto_updates_active;
    checks.push(check(
        "auto-updates",
        "Updates",
        "Automatic security updates",
        if auto {
            AuditStatus::Pass
        } else {
            AuditStatus::Warn
        },
        8,
        if auto {
            "automatic updates are active".into()
        } else {
            "no unattended-upgrades / dnf-automatic timer is active — recommended: enable automatic security updates"
                .into()
        },
        if !auto {
            probe
                .auto_updates_fix_unit
                .as_ref()
                .map(|unit| FixAction::EnableService { unit: unit.clone() })
        } else {
            None
        },
    ));

    let exposed = exposed_ports(&probe.listen_ports, &probe.firewall_port_map);
    if exposed.is_empty() {
        checks.push(check(
            "exposed-ports",
            "Exposure",
            "Sensitive ports",
            AuditStatus::Pass,
            16,
            "No sensitive database/API port is publicly exposed.".into(),
            None,
        ));
    } else {
        for (port, proto) in exposed {
            let name = SENSITIVE_PORTS
                .iter()
                .find(|(p, _)| *p == port)
                .map(|(_, n)| *n)
                .unwrap_or("sensitive service");
            checks.push(check(
                &format!("exposed-{}", port),
                "Exposure",
                &format!("{} exposed on {}/{}", name, port, proto),
                AuditStatus::Fail,
                16,
                format!(
                    "Port {}/{} listens publicly and is not blocked by the firewall — recommended: block it or bind it to localhost.",
                    port, proto
                ),
                Some(FixAction::BlockPort { port, proto }),
            ));
        }
    }

    let dup = duplicate_uid0(&probe.passwd);
    checks.push(check(
        "uid0",
        "Accounts",
        "Only root has UID 0",
        if dup.is_empty() {
            AuditStatus::Pass
        } else {
            AuditStatus::Fail
        },
        15,
        if dup.is_empty() {
            "No duplicate UID 0 account.".into()
        } else {
            format!(
                "Non-root UID 0 accounts: {} — recommended: remove UID 0 from them",
                dup.join(", ")
            )
        },
        None,
    ));
    match &probe.shadow {
        Some(shadow) => {
            let empty = empty_password_accounts(shadow);
            checks.push(check(
                "empty-passwords",
                "Accounts",
                "No empty password hashes",
                if empty.is_empty() {
                    AuditStatus::Pass
                } else {
                    AuditStatus::Fail
                },
                15,
                if empty.is_empty() {
                    "No account has an empty password hash.".into()
                } else {
                    format!(
                        "Accounts with empty password: {} — recommended: lock them or set a password",
                        empty.join(", ")
                    )
                },
                None,
            ));
        }
        None => checks.push(check(
            "empty-passwords",
            "Accounts",
            "No empty password hashes",
            AuditStatus::Warn,
            15,
            "Cannot read /etc/shadow without root — recommended: re-run the audit as root.".into(),
            None,
        )),
    }

    for issue in &probe.ssh_perm_issues {
        if !issue.is_key {
            checks.push(check(
                &format!("ssh-perm-{}", issue.path),
                "Accounts",
                &format!("Permissions on {}", issue.path),
                AuditStatus::Warn,
                8,
                format!("Directory is {:04o} — recommended: 0700.", issue.mode),
                Some(FixAction::FixSshPerms {
                    path: issue.path.clone(),
                    mode: 0o700,
                }),
            ));
        } else {
            checks.push(check(
                &format!("key-perm-{}", issue.path),
                "Accounts",
                &format!("Permissions on {}", issue.path),
                AuditStatus::Warn,
                8,
                format!("File is {:04o} — recommended: 0600.", issue.mode),
                Some(FixAction::FixSshPerms {
                    path: issue.path.clone(),
                    mode: 0o600,
                }),
            ));
        }
    }

    for &(key, want, id) in SYSCTL_CHECKS {
        let value = probe.sysctl_values.get(key).cloned().unwrap_or_default();
        let ok = if key == "kernel.kptr_restrict" {
            value.parse::<u32>().unwrap_or(0) >= 1
        } else {
            value == want
        };
        checks.push(check(
            &format!("sysctl-{}", id),
            "Kernel",
            key,
            if ok {
                AuditStatus::Pass
            } else {
                AuditStatus::Warn
            },
            6,
            if ok {
                format!("current value {}", value)
            } else if value.is_empty() {
                format!("value unavailable — recommended: {}", want)
            } else {
                format!("current value {} — recommended: {}", value, want)
            },
            if ok {
                None
            } else {
                Some(FixAction::SetSysctl {
                    key: key.to_string(),
                    value: want.to_string(),
                })
            },
        ));
    }

    let score = compute_score(&checks);
    SecurityAuditReport {
        score,
        max_score: 100,
        checks,
    }
}

pub fn run_audit(settings: &Settings) -> SecurityAuditReport {
    evaluate_audit(&AuditProbe::collect(settings))
}

pub fn apply_fix(ctx: &mut Ctx, action: &FixAction, ssh_port: &str) -> Result<()> {
    if !fix_allowed(action, ssh_port) {
        bail!("refusing to block the SSH port");
    }
    let result: Result<()> = match action {
        FixAction::FixSshPerms { path, mode } => {
            if ctx.dry_run {
                ctx.log
                    .info(&format!("[dry-run] would chmod {:04o} {}", mode, path));
                Ok(())
            } else {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(*mode))
                    .map_err(|e| anyhow!("chmod {}: {}", path, e))
            }
        }
        FixAction::BlockPort { port, proto } => crate::firewall::block_port(ctx, *port, proto),
        FixAction::SetSysctl { key, value } => {
            let path = "/etc/sysctl.d/99-temper-audit.conf";
            let mut lines: Vec<String> = fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter(|l| !l.trim_start().starts_with(&format!("{}=", key)))
                .map(str::to_string)
                .collect();
            lines.push(format!("{}={}", key, value));
            ctx.write_config_file(path, 0o644, &format!("{}\n", lines.join("\n")));
            ctx.run_cmd(
                &format!("Apply {}", key),
                &["sysctl", "-w", &format!("{}={}", key, value)],
            )
        }
        FixAction::EnableService { unit } => ctx.run_cmd(
            &format!("Enable and start {}", unit),
            &["systemctl", "enable", "--now", unit],
        ),
        FixAction::SetSelinuxEnforcing => crate::mac::set_selinux_runtime(ctx, true),
    };
    audit::append(
        "security-audit",
        "fix",
        action.label(),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "applied".into()),
    );
    result
}

pub fn render_text(report: &SecurityAuditReport, color: bool) -> String {
    let paint = |text: &str, code: &str| -> String {
        if color {
            format!("\x1b[{}m{}\x1b[0m", code, text)
        } else {
            text.to_string()
        }
    };
    let mut out = format!(
        "Security audit: {}/{} ({})\n",
        report.score,
        report.max_score,
        if report.score >= 80 {
            "good"
        } else if report.score >= 60 {
            "needs work"
        } else {
            "at risk"
        }
    );
    for check in &report.checks {
        let (code, tag) = match check.status {
            AuditStatus::Pass => ("32", "PASS"),
            AuditStatus::Warn => ("33", "WARN"),
            AuditStatus::Fail => ("31", "FAIL"),
        };
        out.push_str(&format!(
            "[{}] {:<10} {}\n",
            paint(tag, code),
            check.category,
            check.title
        ));
        out.push_str(&format!("       {}\n", check.detail));
        if let Some(fix) = &check.fix {
            out.push_str(&format!("       fix: {}\n", fix.label()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(status: AuditStatus, weight: u8) -> AuditCheck {
        AuditCheck {
            id: "x".into(),
            category: "c".into(),
            title: "t".into(),
            status,
            weight,
            detail: String::new(),
            fix: None,
        }
    }

    #[test]
    fn score_is_weighted_and_normalized() {
        assert_eq!(compute_score(&[]), 100);
        assert_eq!(compute_score(&[sample(AuditStatus::Pass, 10)]), 100);
        assert_eq!(
            compute_score(&[sample(AuditStatus::Pass, 10), sample(AuditStatus::Fail, 10)]),
            50
        );
        assert_eq!(
            compute_score(&[sample(AuditStatus::Warn, 10), sample(AuditStatus::Fail, 10)]),
            25
        );
        let score = compute_score(&[
            sample(AuditStatus::Pass, 3),
            sample(AuditStatus::Warn, 3),
            sample(AuditStatus::Fail, 3),
        ]);
        assert!(score <= 100);
    }

    #[test]
    fn ssh_config_parsing_is_case_insensitive() {
        let map = parse_ssh_config(
            "# comment\nPermitRootLogin yes\nPasswordAuthentication no\nMaxAuthTries 3\n",
        );
        assert_eq!(map.get("permitrootlogin").unwrap(), "yes");
        assert_eq!(map.get("passwordauthentication").unwrap(), "no");
        assert_eq!(map.get("maxauthtries").unwrap(), "3");
    }

    #[test]
    fn colored_output_uses_real_ansi_bytes() {
        let report = SecurityAuditReport {
            score: 50,
            max_score: 100,
            checks: vec![sample(AuditStatus::Fail, 10)],
        };
        let colored = render_text(&report, true);
        assert!(colored.as_bytes().contains(&0x1b), "{colored:?}");
        assert!(!colored.contains("\\x1b"), "{colored:?}");
        let plain = render_text(&report, false);
        assert!(!plain.as_bytes().contains(&0x1b));
    }

    #[test]
    fn ssh_config_first_value_wins() {
        let map = parse_ssh_config(
            "PermitRootLogin yes\nPermitRootLogin no\nPasswordAuthentication no\n",
        );
        assert_eq!(map.get("permitrootlogin").unwrap(), "yes");
        assert_eq!(map.get("passwordauthentication").unwrap(), "no");
    }

    #[test]
    fn exposed_public_ports_only() {
        let port = |bind: &str| crate::netinfo::ListenPort {
            port: 3306,
            proto: "tcp".into(),
            bind: bind.into(),
            ..Default::default()
        };
        let mut fw = BTreeMap::new();
        assert_eq!(exposed_ports(&[port("0.0.0.0")], &fw).len(), 1);
        assert!(exposed_ports(&[port("127.0.0.1")], &fw).is_empty());
        fw.insert((3306, "tcp".into()), "DENY".to_string());
        assert!(exposed_ports(&[port("0.0.0.0")], &fw).is_empty());
        fw.insert((3306, "tcp".into()), "ALLOW".to_string());
        assert_eq!(exposed_ports(&[port("::")], &fw).len(), 1);
    }

    #[test]
    fn account_checks_find_uid0_and_empty_hashes() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\nevil:x:0:0:evil:/root:/bin/sh\n";
        assert_eq!(duplicate_uid0(passwd), vec!["evil"]);
        let shadow = "root:$6$abc:1:2:3:4:5:6:7\nbackdoor::1:2:3:4:5:6:7\n";
        assert_eq!(empty_password_accounts(shadow), vec!["backdoor"]);
    }

    #[test]
    fn ssh_permission_issue_detects_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("temper-perm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(perm_issue(&dir, 0o700), Some(0o755));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(perm_issue(&dir, 0o700), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dnf5_automatic_timer_is_recognized_for_status_and_fix_selection() {
        assert!(auto_updates_active_with(
            |unit| unit == "dnf5-automatic.timer"
        ));
        assert!(auto_updates_active_with(
            |unit| unit == "unattended-upgrades"
        ));
        assert!(!auto_updates_active_with(|_| false));
        assert_eq!(
            auto_updates_fix_unit(|unit| unit == "dnf5-automatic.timer"),
            Some("dnf5-automatic.timer")
        );
        assert_eq!(
            auto_updates_fix_unit(
                |unit| unit == "dnf5-automatic.timer" || unit == "dnf-automatic.timer"
            ),
            Some("dnf5-automatic.timer")
        );
        assert_eq!(
            auto_updates_fix_unit(|unit| unit == "dnf-automatic.timer"),
            Some("dnf-automatic.timer")
        );
        assert_eq!(auto_updates_fix_unit(|_| false), None);
    }

    #[test]
    fn mac_audit_scores_and_fixes_permissive_selinux() {
        let pass = mac_audit_check(
            crate::mac::MacKind::SeLinux,
            "Enforcing",
            "targeted",
            false,
            0,
        );
        assert_eq!(pass.status, AuditStatus::Pass);
        assert_eq!(pass.weight, 10);
        assert!(pass.fix.is_none());

        let permissive = mac_audit_check(
            crate::mac::MacKind::SeLinux,
            "Permissive",
            "targeted",
            false,
            0,
        );
        assert_eq!(permissive.status, AuditStatus::Warn);
        assert_eq!(permissive.weight, 10);
        assert_eq!(permissive.fix, Some(FixAction::SetSelinuxEnforcing));
        assert!(permissive.detail.contains("setenforce 1"));
        assert_eq!(compute_score(&[pass.clone(), permissive.clone()]), 75);

        let disabled = mac_audit_check(
            crate::mac::MacKind::SeLinux,
            "Disabled",
            "targeted",
            false,
            0,
        );
        assert_eq!(disabled.status, AuditStatus::Fail);
        assert!(disabled.fix.is_none());
        assert!(disabled
            .detail
            .contains("enable SELinux in /etc/selinux/config and reboot"));

        let aa_inactive = mac_audit_check(
            crate::mac::MacKind::AppArmor,
            "Disabled",
            "targeted",
            false,
            0,
        );
        assert_eq!(aa_inactive.status, AuditStatus::Warn);
        assert_eq!(
            aa_inactive.fix,
            Some(FixAction::EnableService {
                unit: "apparmor".into()
            })
        );

        let ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(fix_allowed(&FixAction::SetSelinuxEnforcing, "22"));
        let _ = ctx;
    }

    #[test]
    fn blocking_the_ssh_port_is_refused() {
        let action = FixAction::BlockPort {
            port: 22,
            proto: "tcp".into(),
        };
        assert!(!fix_allowed(&action, "22"));
        assert!(fix_allowed(&action, "2222"));
        let other = FixAction::BlockPort {
            port: 8080,
            proto: "tcp".into(),
        };
        assert!(fix_allowed(&other, "2222"));
        assert!(!fix_allowed(&other, "8080"));
    }
}
