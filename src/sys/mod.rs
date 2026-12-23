// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod cmd;
pub mod files;
pub mod http;
pub mod metrics;
pub mod pkg;

use crate::config::{is_truthy, Settings};
use crate::manifest::ModuleManifest;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

pub const MODULE_ORDER: &[&str] = &[
    "proxy",
    "system",
    "packages",
    "memory",
    "tuned",
    "systemd",
    "ssh",
    "security",
    "containers",
];

pub fn module_labels() -> BTreeMap<&'static str, &'static str> {
    let mut m = BTreeMap::new();
    m.insert(
        "proxy",
        "Proxy config (APT, DNF, shell env, containers, proxychains4)",
    );
    m.insert(
        "system",
        "Updates, timezone, NTP, hostname, locale, QEMU agent",
    );
    m.insert(
        "packages",
        "Essential tools, lsd global config, shell aliases",
    );
    m.insert("memory", "ZRAM (zstd) + optional emergency swapfile");
    m.insert(
        "tuned",
        "tuned profile, TCP BBR/FQ, network & sysctl tuning",
    );
    m.insert(
        "systemd",
        "journald, systemd manager drop-ins, security limits",
    );
    m.insert("ssh", "Target user, sudo, SSH keys, SSH hardening");
    m.insert(
        "security",
        "Firewall, fail2ban, unattended security updates",
    );
    m.insert(
        "containers",
        "Container runtime: Docker CE or Podman + official Compose",
    );
    m
}

/// True when a systemd unit file exists on disk in a standard unit path.
pub fn systemd_unit_file_exists(unit: &str) -> bool {
    unit_file_exists_in(
        unit,
        &[
            "/usr/lib/systemd/system",
            "/lib/systemd/system",
            "/etc/systemd/system",
            "/run/systemd/system",
        ],
    )
}

fn unit_file_exists_in(unit: &str, dirs: &[&str]) -> bool {
    dirs.iter()
        .any(|dir| std::path::Path::new(dir).join(unit).exists())
}

#[derive(Debug, Clone, Default)]
pub struct EnvInfo {
    pub os_id: String,
    pub os_like: String,
    pub os_version_id: String,
    pub os_version_codename: String,
    pub os_name: String,
    pub os_pretty_name: String,
    pub os_family: String,
    pub arch: String,
    pub arch_raw: String,
    pub pkg_mgr: String,
    pub virt_type: String,
    pub is_kvm: bool,
    pub is_container: bool,
    pub is_vm: bool,
    pub dmi: String,
}

impl EnvInfo {
    pub fn detect() -> Self {
        let mut e = EnvInfo::default();
        let content = fs::read_to_string("/etc/os-release").unwrap_or_default();
        for line in content.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let mut v = v.trim().to_string();
            let quoted = (v.starts_with('"') && v.ends_with('"'))
                || (v.starts_with('\'') && v.ends_with('\''));
            if quoted && v.len() >= 2 {
                v = v[1..v.len() - 1].to_string();
            }
            match k.trim() {
                "ID" => e.os_id = v,
                "ID_LIKE" => e.os_like = v,
                "VERSION_ID" => e.os_version_id = v,
                "VERSION_CODENAME" => e.os_version_codename = v,
                "UBUNTU_CODENAME" => {
                    if e.os_version_codename.is_empty() {
                        e.os_version_codename = v;
                    }
                }
                "NAME" => e.os_name = v,
                "PRETTY_NAME" => e.os_pretty_name = v,
                _ => {}
            }
        }
        e.os_id = e.os_id.to_ascii_lowercase();
        e.os_like = e.os_like.to_ascii_lowercase();
        e.os_family = match e.os_id.as_str() {
            "debian" | "ubuntu" | "linuxmint" | "pop" | "raspbian" | "kali" | "devuan" => {
                "debian".into()
            }
            "rhel" | "centos" | "rocky" | "almalinux" | "ol" | "oracle" | "fedora" | "amzn" => {
                "rhel".into()
            }
            _ => {
                let padded = format!(" {} ", e.os_like);
                if padded.contains(" debian ") || padded.contains(" ubuntu ") {
                    "debian".into()
                } else if padded.contains(" rhel ")
                    || padded.contains(" fedora ")
                    || padded.contains(" centos ")
                {
                    "rhel".into()
                } else {
                    "unknown".into()
                }
            }
        };
        let has = |c: &str| cmd::have(c);
        e.pkg_mgr = match e.os_family.as_str() {
            "debian" => "apt".into(),
            "rhel" => "dnf".into(),
            _ => {
                if has("apt-get") {
                    "apt".into()
                } else if has("dnf") {
                    "dnf".into()
                } else {
                    String::new()
                }
            }
        };

        let mut uname: libc::utsname = unsafe { std::mem::zeroed() };
        let raw_machine = if unsafe { libc::uname(&mut uname) } == 0 {
            unsafe { std::ffi::CStr::from_ptr(uname.machine.as_ptr()) }
                .to_string_lossy()
                .to_string()
        } else {
            std::env::consts::ARCH.to_string()
        };
        e.arch_raw = raw_machine.clone();
        e.arch = match raw_machine.as_str() {
            "x86_64" | "amd64" => "amd64".into(),
            "aarch64" | "arm64" => "arm64".into(),
            other => other.into(),
        };

        e.virt_type = if !cfg!(test) && has("systemd-detect-virt") {
            let out = std::process::Command::new("systemd-detect-virt")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if out.is_empty() {
                "none".into()
            } else {
                out
            }
        } else if Path::new("/.dockerenv").exists() {
            "docker".into()
        } else if Path::new("/run/.containerenv").exists() {
            "podman".into()
        } else {
            "none".into()
        };
        e.is_container = matches!(
            e.virt_type.as_str(),
            "docker"
                | "podman"
                | "lxc"
                | "lxc-libvirt"
                | "systemd-nspawn"
                | "openvz"
                | "rkt"
                | "wsl"
                | "proot"
                | "pouch"
                | "container-other"
        );
        if !e.is_container && e.virt_type != "none" {
            e.is_vm = true;
        }
        if e.virt_type == "kvm" || e.virt_type == "qemu" {
            e.is_kvm = true;
        }
        let mut dmi = String::new();
        if let Ok(v) = fs::read_to_string("/sys/class/dmi/id/sys_vendor") {
            dmi.push_str(v.trim());
        }
        if let Ok(v) = fs::read_to_string("/sys/class/dmi/id/product_name") {
            if !dmi.is_empty() {
                dmi.push(' ');
            }
            dmi.push_str(v.trim());
        }
        e.dmi = dmi.clone();
        if !e.is_container {
            let d = dmi.to_ascii_lowercase();
            if d.contains("qemu") || d.contains("kvm") || d.contains("proxmox") {
                e.is_kvm = true;
            }
        }
        e
    }

    pub fn is_fedora(&self) -> bool {
        self.os_id.eq_ignore_ascii_case("fedora")
    }

    /// EPEL is meaningful on the RHEL family except Fedora, which ships its
    /// own repositories and does not use EPEL.
    pub fn supports_epel(&self) -> bool {
        self.os_family == "rhel" && !self.is_fedora()
    }

    pub fn virt_label(&self) -> String {
        if self.is_kvm {
            let dmi = self.dmi.to_ascii_lowercase();
            if dmi.contains("proxmox") {
                "kvm (Proxmox VE)".into()
            } else {
                "kvm/qemu".into()
            }
        } else {
            self.virt_type.clone()
        }
    }

    pub fn os_label(&self) -> String {
        let name = if self.os_name.is_empty() {
            &self.os_id
        } else {
            &self.os_name
        };
        let mut s = format!("{} {}", name, self.os_version_id);
        if !self.os_version_codename.is_empty() {
            s.push_str(&format!(" ({})", self.os_version_codename));
        }
        s.trim().to_string()
    }

    /// Compact OS label for the TUI header, e.g. `Debian 13` or `Ubuntu 24.04`.
    pub fn os_short_label(&self) -> String {
        let brand = match self.os_id.as_str() {
            "debian" => "Debian".to_string(),
            "ubuntu" => "Ubuntu".to_string(),
            "rhel" => "RHEL".to_string(),
            "almalinux" => "AlmaLinux".to_string(),
            "rocky" | "rockylinux" => "Rocky Linux".to_string(),
            "centos" => "CentOS".to_string(),
            "fedora" => "Fedora".to_string(),
            "kali" => "Kali".to_string(),
            "raspbian" => "Raspbian".to_string(),
            _ => {
                let name = if self.os_name.is_empty() {
                    &self.os_id
                } else {
                    &self.os_name
                };
                name.split_whitespace().next().unwrap_or(name).to_string()
            }
        };
        if self.os_version_id.is_empty() {
            brand
        } else {
            format!("{} {}", brand, self.os_version_id)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Ok,
    Warn,
    Error,
    Debug,
    Section,
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub level: LogLevel,
    pub text: String,
}

pub struct Logger {
    pub file: Option<PathBuf>,
    pub verbose: bool,
    pub console: bool,
    pub tx: Option<Sender<LogLine>>,
}

impl Logger {
    pub fn new(
        file: Option<PathBuf>,
        verbose: bool,
        console: bool,
        tx: Option<Sender<LogLine>>,
    ) -> Self {
        Self {
            file,
            verbose,
            console,
            tx,
        }
    }

    fn use_color(&self) -> bool {
        self.console && std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
    }

    fn emit(&self, level: LogLevel, tag: &str, msg: &str) {
        let ts = chrono::Local::now().format("%H:%M:%S");
        let line = if level == LogLevel::Debug {
            format!("[{}] DEBUG {}", ts, msg)
        } else {
            format!("[{}] {:<5} {}", ts, tag, msg)
        };
        if let Some(path) = &self.file {
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{}", line);
            }
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(LogLine {
                level,
                text: msg.to_string(),
            });
        }
        if !self.console {
            return;
        }
        let color = self.use_color();
        let (c, reset) = if color {
            let c = match level {
                LogLevel::Info => "\x1b[36m",
                LogLevel::Ok => "\x1b[32m",
                LogLevel::Warn => "\x1b[33m",
                LogLevel::Error => "\x1b[31m",
                LogLevel::Debug => "\x1b[2m",
                LogLevel::Section => "\x1b[36m",
            };
            (c, "\x1b[0m")
        } else {
            ("", "")
        };
        match level {
            LogLevel::Warn | LogLevel::Error | LogLevel::Debug => {
                eprintln!("{}{}{}", c, line, reset);
            }
            _ => {
                println!("{}{}{}", c, line, reset);
            }
        }
    }

    pub fn info(&self, msg: &str) {
        self.emit(LogLevel::Info, "INFO", msg);
    }
    pub fn ok(&self, msg: &str) {
        self.emit(LogLevel::Ok, "OK", msg);
    }
    pub fn warn(&self, msg: &str) {
        self.emit(LogLevel::Warn, "WARN", msg);
    }
    pub fn error(&self, msg: &str) {
        self.emit(LogLevel::Error, "ERROR", msg);
    }
    pub fn debug(&self, msg: &str) {
        if self.verbose {
            self.emit(LogLevel::Debug, "DEBUG", msg);
        }
    }
    pub fn section(&self, title: &str) {
        let width = 78usize;
        let unicode = unicode_locale();
        let (tl, tr, bl, h) = if unicode {
            ("╭", "╮", "╰", "─")
        } else {
            ("+", "+", "+", "-")
        };
        let fill = width.saturating_sub(5 + title.chars().count()).max(4);
        let top = format!("{} {} {}", tl, title, h.repeat(fill));
        let bottom = format!("{}{}{}", bl, h.repeat(width - 2), tr);
        if self.console {
            if self.use_color() {
                println!(
                    "\n\x1b[1m\x1b[36m{}\x1b[0m\n\x1b[1m\x1b[36m{}\x1b[0m",
                    top, bottom
                );
            } else {
                println!("\n{}\n{}", top, bottom);
            }
        }
        if let Some(path) = &self.file {
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "\n{}\n", top);
            }
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(LogLine {
                level: LogLevel::Section,
                text: title.to_string(),
            });
        }
    }
}

/// How the global target user was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetUserSource {
    Explicit,
    SudoUser,
    LoginUid,
    RootDefault,
}

/// Resolved global target account for every user-scoped operation (SSH keys
/// and sudo, rootless Podman/containers, `~/.config` files, shell aliases).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetUser {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
    pub is_root: bool,
    pub exists: bool,
    pub source: TargetUserSource,
}

fn passwd_entry_by_name<'a>(
    passwd: &'a [crate::users::PasswdEntry],
    name: &str,
) -> Option<&'a crate::users::PasswdEntry> {
    passwd.iter().find(|e| e.name == name)
}

fn target_from_entry(entry: &crate::users::PasswdEntry, source: TargetUserSource) -> TargetUser {
    TargetUser {
        name: entry.name.clone(),
        uid: entry.uid,
        gid: entry.gid,
        home: if entry.home.trim().is_empty() {
            if entry.name == "root" {
                PathBuf::from("/root")
            } else {
                PathBuf::from(format!("/home/{}", entry.name))
            }
        } else {
            PathBuf::from(entry.home.clone())
        },
        is_root: entry.name == "root" || entry.uid == 0,
        exists: true,
        source,
    }
}

fn missing_target(name: &str, source: TargetUserSource) -> TargetUser {
    let is_root = name == "root";
    TargetUser {
        name: name.to_string(),
        uid: 0,
        gid: 0,
        home: if is_root {
            PathBuf::from("/root")
        } else {
            PathBuf::from(format!("/home/{}", name))
        },
        is_root,
        exists: false,
        source,
    }
}

impl TargetUser {
    /// Pure resolver with explicit inputs. Resolution order:
    /// 1. non-empty `configured` (including `"root"`) -> Explicit
    /// 2. non-empty `sudo_user` other than `"root"` -> SudoUser
    /// 3. `login_uid` (ignoring 0/u32::MAX) matching a regular account -> LoginUid
    /// 4. `root` -> RootDefault
    pub fn resolve_with(
        configured: &str,
        sudo_user: Option<&str>,
        login_uid: Option<u32>,
        passwd_text: &str,
    ) -> TargetUser {
        let passwd = crate::users::parse_passwd(passwd_text);
        let configured = configured.trim();
        if !configured.is_empty() {
            return match passwd_entry_by_name(&passwd, configured) {
                Some(entry) => target_from_entry(entry, TargetUserSource::Explicit),
                None => missing_target(configured, TargetUserSource::Explicit),
            };
        }
        if let Some(sudo) = sudo_user
            .map(str::trim)
            .filter(|u| !u.is_empty() && *u != "root")
        {
            return match passwd_entry_by_name(&passwd, sudo) {
                Some(entry) => target_from_entry(entry, TargetUserSource::SudoUser),
                None => missing_target(sudo, TargetUserSource::SudoUser),
            };
        }
        if let Some(uid) = login_uid.filter(|uid| *uid != 0 && *uid != u32::MAX) {
            if uid >= 1000 && uid != 65534 {
                if let Some(entry) = passwd
                    .iter()
                    .find(|e| e.uid == uid && e.uid >= 1000 && e.uid != 65534)
                {
                    return target_from_entry(entry, TargetUserSource::LoginUid);
                }
            }
        }
        match passwd
            .iter()
            .find(|e| e.name == "root")
            .or_else(|| passwd.iter().find(|e| e.uid == 0))
        {
            Some(entry) => target_from_entry(entry, TargetUserSource::RootDefault),
            None => missing_target("root", TargetUserSource::RootDefault),
        }
    }

    /// Resolve using the live process environment (`TEMPER_TARGET_USER` is
    /// passed in as `configured`), `SUDO_USER`/ancestor `/proc`, loginuid and
    /// `/etc/passwd`.
    pub fn resolve(configured: &str) -> TargetUser {
        let sudo = detect_sudo_user();
        let login_uid = detect_login_uid();
        let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
        Self::resolve_with(configured, sudo.as_deref(), login_uid, &passwd)
    }
}

fn parse_proc_environ_key(env_bytes: &[u8], key: &[u8]) -> Option<String> {
    for entry in env_bytes.split(|b| *b == 0) {
        if let Some(value) = entry.strip_prefix(key) {
            let value = String::from_utf8_lossy(value).trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn detect_sudo_user() -> Option<String> {
    if let Ok(value) = std::env::var("SUDO_USER") {
        let value = value.trim().to_string();
        if !value.is_empty() {
            return Some(value);
        }
    }
    let mut pid = std::process::id();
    for _ in 0..8 {
        let Some(ppid) = proc_ppid(pid) else {
            break;
        };
        if ppid <= 1 {
            break;
        }
        if let Ok(bytes) = fs::read(format!("/proc/{}/environ", ppid)) {
            if let Some(value) = parse_proc_environ_key(&bytes, b"SUDO_USER=") {
                return Some(value);
            }
        }
        pid = ppid;
    }
    None
}

fn detect_login_uid() -> Option<u32> {
    let text = fs::read_to_string("/proc/self/loginuid").ok()?;
    text.trim().parse::<u32>().ok()
}

fn chown_path_uid_gid(path: &Path, uid: u32, gid: u32) {
    if let Ok(cpath) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) {
        unsafe {
            libc::chown(cpath.as_ptr(), uid, gid);
        }
    }
}

pub struct Ctx {
    pub settings: Settings,
    pub target_user: TargetUser,
    pub dry_run: bool,
    pub unattended: bool,
    pub verbose: bool,
    pub env: EnvInfo,
    pub log: Logger,
    pub tmpdir: PathBuf,
    pub backup_root: PathBuf,
    pub backed_up: HashSet<String>,
    pub created: HashSet<String>,
    pub backup_initialized: bool,
    pub write_changed: bool,
    pub reboot_required: bool,
    pub pm_refreshed: bool,
    pub ssh_port_effective: String,
    pub admin_user_effective: String,
    pub installed_key_target: String,
    pub installed_key_count: usize,
    pub ssh_root_key_count: usize,
    pub ssh_admin_key_count: usize,
    pub ssh_admin_has_password: bool,
    pub proxy_disabled_for_run: bool,
    pub config_set_proxy_url: bool,
    pub compose_bin_effective: String,
    pub manifest: crate::manifest::Manifest,
    pub current_module: Option<String>,
    pub ssh_guard_armed: bool,
}

impl Ctx {
    pub fn new(settings: Settings, unattended: bool, dry_run: bool, verbose: bool) -> Self {
        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmpbase = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let tmpdir = tmpbase.join(format!(
            "temper.{}.{}",
            std::process::id(),
            nanos % 1_000_000
        ));
        let _ = fs::create_dir_all(&tmpdir);
        let backup_base = if settings.backup_dir.trim().is_empty() {
            "/var/backups".to_string()
        } else {
            settings.backup_dir.clone()
        };
        let backup_root = PathBuf::from(backup_base).join(format!("temper-{}", ts));
        let env = EnvInfo::detect();
        let target_user = TargetUser::resolve(&settings.admin_user);
        let ssh_port_effective = settings.ssh_port.clone();
        let log_settings_file = if settings.log_file.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(settings.log_file.clone()))
        };
        let target = if let Some(f) = log_settings_file {
            Some(f)
        } else if dry_run {
            Some(tmpdir.join("temper-dry-run.log"))
        } else {
            Some(PathBuf::from("/var/log/temper.log"))
        };
        let mut log_file = None;
        let mut fallback_warn = false;
        if let Some(target) = target {
            if let Some(parent) = target.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&target)
                .is_ok()
            {
                let _ = fs::set_permissions(
                    &target,
                    std::os::unix::fs::PermissionsExt::from_mode(0o640),
                );
                log_file = Some(target);
            } else {
                fallback_warn = true;
                let fallback = tmpdir.join("temper.log");
                let _ = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&fallback);
                log_file = Some(fallback);
            }
        }
        let log = Logger::new(
            log_file,
            verbose || is_truthy(&settings.verbose),
            true,
            None,
        );
        let ctx = Ctx {
            settings,
            target_user,
            dry_run,
            unattended,
            verbose,
            env,
            log,
            tmpdir,
            backup_root,
            backed_up: HashSet::new(),
            created: HashSet::new(),
            backup_initialized: false,
            write_changed: false,
            reboot_required: false,
            pm_refreshed: false,
            ssh_port_effective,
            admin_user_effective: String::new(),
            installed_key_target: String::new(),
            installed_key_count: 0,
            ssh_root_key_count: 0,
            ssh_admin_key_count: 0,
            ssh_admin_has_password: false,
            proxy_disabled_for_run: false,
            config_set_proxy_url: false,
            compose_bin_effective: String::new(),
            manifest: crate::manifest::Manifest::load(),
            current_module: None,
            ssh_guard_armed: false,
        };
        if fallback_warn {
            ctx.log.warn(&format!(
                "Cannot write to requested log target; logging to {}",
                ctx.tmpdir.join("temper.log").display()
            ));
        }
        ctx
    }

    /// Build a lightweight context for previewing plans and module summaries
    /// without creating temporary directories or touching the log file.
    pub fn preview(settings: Settings, dry_run: bool) -> Self {
        let env = EnvInfo::detect();
        let target_user = TargetUser::resolve(&settings.admin_user);
        let backup_base = if settings.backup_dir.trim().is_empty() {
            "/var/backups".to_string()
        } else {
            settings.backup_dir.clone()
        };
        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let backup_root = PathBuf::from(backup_base).join(format!("temper-{}", ts));
        let ssh_port_effective = if settings.ssh_port.trim().is_empty() {
            "22".to_string()
        } else {
            settings.ssh_port.clone()
        };
        let log_file = if settings.log_file.trim().is_empty() {
            if dry_run {
                Some(PathBuf::from(format!(
                    "/tmp/temper-dry-run-{}.log",
                    std::process::id()
                )))
            } else {
                Some(PathBuf::from("/var/log/temper.log"))
            }
        } else {
            Some(PathBuf::from(settings.log_file.clone()))
        };
        Self {
            settings,
            target_user,
            dry_run,
            unattended: false,
            verbose: false,
            env,
            log: Logger::new(log_file, false, false, None),
            tmpdir: std::env::temp_dir().join(format!("temper-preview-{}", std::process::id())),
            backup_root,
            backed_up: HashSet::new(),
            created: HashSet::new(),
            backup_initialized: false,
            write_changed: false,
            reboot_required: false,
            pm_refreshed: false,
            ssh_port_effective,
            admin_user_effective: String::new(),
            installed_key_target: String::new(),
            installed_key_count: 0,
            ssh_root_key_count: 0,
            ssh_admin_key_count: 0,
            ssh_admin_has_password: false,
            proxy_disabled_for_run: false,
            config_set_proxy_url: false,
            compose_bin_effective: String::new(),
            manifest: crate::manifest::Manifest::load(),
            current_module: None,
            ssh_guard_armed: false,
        }
    }

    pub fn target_user(&self) -> &TargetUser {
        &self.target_user
    }

    pub fn target_home(&self) -> &Path {
        &self.target_user.home
    }

    pub fn target_config_dir(&self) -> PathBuf {
        self.target_user.home.join(".config")
    }

    /// Atomically write a managed file under the target user's home. Creates
    /// parent directories, chowns created directories/file to the target
    /// uid:gid when the account is non-root and exists, tracks the manifest
    /// and honors `--dry-run`.
    pub fn write_user_config_file(&mut self, rel_path: &str, mode: u32, content: &str) -> bool {
        let rel = rel_path.trim_start_matches('/');
        let target = self.target_user.clone();
        let full = if rel.is_empty() {
            target.home.clone()
        } else {
            target.home.join(rel)
        };
        let path_str = full.to_string_lossy().to_string();
        if self.dry_run {
            return self.write_config_file(&path_str, mode, content);
        }
        let existed_before = full.exists() || fs::symlink_metadata(&full).is_ok();
        let mut created_dirs: Vec<PathBuf> = Vec::new();
        if let Some(parent) = full.parent() {
            let mut missing: Vec<PathBuf> = Vec::new();
            let mut cur = parent.to_path_buf();
            while !cur.exists() {
                missing.push(cur.clone());
                match cur.parent() {
                    Some(p) if p != cur => cur = p.to_path_buf(),
                    _ => break,
                }
            }
            if fs::create_dir_all(parent).is_ok() {
                for dir in missing.into_iter().rev() {
                    created_dirs.push(dir);
                }
            }
        }
        let changed = self.write_config_file(&path_str, mode, content);
        if !target.is_root && target.exists {
            for dir in &created_dirs {
                chown_path_uid_gid(dir, target.uid, target.gid);
            }
            if (changed || !existed_before) && full.exists() {
                chown_path_uid_gid(&full, target.uid, target.gid);
            }
        }
        for dir in &created_dirs {
            self.record_created_path(&dir.to_string_lossy());
        }
        changed
    }

    /// Run a command as the target user. Root runs directly; other accounts
    /// go through `runuser` with HOME/USER/XDG runtime variables set. Honors
    /// `--dry-run` and logs through the standard command runner.
    pub fn run_as_target_user(&mut self, desc: &str, args: &[&str]) -> anyhow::Result<()> {
        let target = self.target_user.clone();
        if target.is_root || target.name == "root" {
            return self.run_cmd(desc, args);
        }
        let xdg = format!("/run/user/{}", target.uid);
        let bus = format!("unix:path=/run/user/{}/bus", target.uid);
        let mut argv: Vec<String> = vec![
            "runuser".into(),
            "-u".into(),
            target.name.clone(),
            "--".into(),
            "env".into(),
            format!("HOME={}", target.home.display()),
            format!("USER={}", target.name),
            format!("XDG_RUNTIME_DIR={}", xdg),
            format!("DBUS_SESSION_BUS_ADDRESS={}", bus),
        ];
        argv.extend(args.iter().map(|a| (*a).to_string()));
        self.run_cmd(desc, &argv)
    }

    pub fn manifest_entry(&self, module: &str) -> Option<ModuleManifest> {
        self.manifest.entry(module).cloned()
    }

    pub fn record_created_path(&mut self, path: &str) {
        if self.dry_run {
            return;
        }
        if let Some(module) = self.current_module.clone() {
            self.manifest.record_created(&module, path);
        }
    }

    pub fn record_modified_path(&mut self, path: &str, backup: &str) {
        if self.dry_run {
            return;
        }
        if let Some(module) = self.current_module.clone() {
            self.manifest.record_modified(&module, path, backup);
        }
    }

    pub fn record_package(&mut self, package: &str) {
        if self.dry_run {
            return;
        }
        if let Some(module) = self.current_module.clone() {
            self.manifest.record_package(&module, package);
        }
    }

    pub fn record_meta(&mut self, key: &str, value: &str) {
        if self.dry_run {
            return;
        }
        if let Some(module) = self.current_module.clone() {
            self.manifest.set_meta(&module, key, value);
        }
    }

    pub fn mark_module_applied(&mut self, module: &str) {
        if !self.dry_run {
            self.manifest.mark_applied(module);
        }
    }

    pub fn save_manifest(&mut self) -> anyhow::Result<()> {
        if self.dry_run {
            return Ok(());
        }
        self.manifest.preset_name = self.settings.preset_name.trim().to_string();
        let path = crate::manifest::manifest_path();
        if self.manifest.modules.is_empty()
            && self.manifest.preset_name.is_empty()
            && !path.exists()
        {
            return Ok(());
        }
        // Merge with the manifest on disk so concurrent/earlier runs are kept.
        let existing = crate::manifest::Manifest::load_from(&path);
        let mut merged = existing;
        merged.merge(&self.manifest);
        merged.save_to(&path)?;
        self.manifest = merged;
        Ok(())
    }

    pub fn purge_file(&mut self, path: &str) {
        let p = Path::new(path);
        if !files::path_exists_or_symlink(p) {
            return;
        }
        if self.dry_run {
            self.log.info(&format!("[dry-run] would remove {}", path));
            return;
        }
        let _ = fs::remove_file(p);
        self.log.info(&format!("Removed {}", path));
    }

    pub fn purge_dir(&mut self, path: &str) {
        let p = Path::new(path);
        if !files::path_exists_or_symlink(p) {
            return;
        }
        if self.dry_run {
            self.log
                .info(&format!("[dry-run] would remove directory {}", path));
            return;
        }
        let _ = fs::remove_dir_all(p);
        self.log.info(&format!("Removed directory {}", path));
    }

    pub fn purge_write_file(&mut self, path: &str, mode: u32, content: &str) {
        let p = Path::new(path);
        if let Ok(existing) = fs::read(p) {
            if existing == content.as_bytes() {
                return;
            }
        }
        if self.dry_run {
            self.log.info(&format!(
                "[dry-run] would write {} (mode {:04o})",
                path, mode
            ));
            return;
        }
        if let Err(e) = files::write_atomic(p, mode, content.as_bytes()) {
            self.log.error(&format!("Could not write {}: {}", path, e));
            return;
        }
        let _ = files::selinux_relabel(p);
        self.log
            .info(&format!("Wrote {} (mode {:04o})", path, mode));
    }

    pub fn restore_backup_file(&mut self, backup: &str, destination: &str) -> bool {
        let bak = Path::new(backup);
        if !files::path_exists_or_symlink(bak) {
            return false;
        }
        if self.dry_run {
            self.log.info(&format!(
                "[dry-run] would restore {} from {}",
                destination, backup
            ));
            return true;
        }
        match files::copy_recursive(bak, Path::new(destination)) {
            Ok(()) => {
                let _ = files::selinux_relabel(Path::new(destination));
                self.log
                    .ok(&format!("Restored {} from {}", destination, backup));
                true
            }
            Err(e) => {
                self.log
                    .warn(&format!("Could not restore {}: {}", destination, e));
                false
            }
        }
    }

    pub fn is_systemd(&self) -> bool {
        Path::new("/run/systemd/system").is_dir() && cmd::have("systemctl")
    }

    pub fn log_file_path(&self) -> Option<PathBuf> {
        self.log.file.clone()
    }

    /// Write an idempotent managed file. Returns true when content or mode changed.
    pub fn write_config_file(&mut self, path: &str, mode: u32, content: &str) -> bool {
        self.write_changed = false;
        let p = Path::new(path);
        if let Ok(existing) = fs::read(p) {
            if existing == content.as_bytes() {
                use std::os::unix::fs::PermissionsExt;
                let cur = fs::metadata(p)
                    .map(|m| m.permissions().mode() & 0o7777)
                    .unwrap_or(0);
                if cur != mode {
                    self.write_changed = true;
                    if self.dry_run {
                        self.log
                            .info(&format!("[dry-run] would chmod {:04o} {}", mode, path));
                    } else {
                        self.backup_file(path);
                        let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
                        let rel = path.trim_start_matches('/');
                        let backup = self.backup_root.join(rel).to_string_lossy().to_string();
                        self.record_modified_path(path, &backup);
                        self.log
                            .info(&format!("Adjusted permissions on {} to {:04o}", path, mode));
                    }
                } else {
                    self.log.debug(&format!("Unchanged: {}", path));
                }
                return self.write_changed;
            }
        }
        self.write_changed = true;
        if self.dry_run {
            self.log.info(&format!(
                "[dry-run] would write {} (mode {:04o})",
                path, mode
            ));
            return true;
        }
        let existed = p.exists() || fs::symlink_metadata(p).is_ok();
        if !existed {
            self.created.insert(path.to_string());
        }
        self.backup_file(path);
        let rel = path.trim_start_matches('/');
        let backup = self.backup_root.join(rel).to_string_lossy().to_string();
        if existed {
            self.record_modified_path(path, &backup);
        } else {
            self.record_created_path(path);
        }
        if let Err(e) = files::write_atomic(p, mode, content.as_bytes()) {
            self.log.error(&format!("Could not write {}: {}", path, e));
        }
        let _ = files::selinux_relabel(p);
        self.log
            .info(&format!("Wrote {} (mode {:04o})", path, mode));
        true
    }

    pub fn remove_file(&mut self, path: &str) {
        let p = Path::new(path);
        if !p.exists() && fs::symlink_metadata(p).is_err() {
            return;
        }
        if self.dry_run {
            self.log.info(&format!("[dry-run] would remove {}", path));
            return;
        }
        self.backup_file(path);
        let rel = path.trim_start_matches('/');
        let backup = self.backup_root.join(rel).to_string_lossy().to_string();
        self.record_modified_path(path, &backup);
        let _ = fs::remove_file(p);
        self.log.info(&format!("Removed {}", path));
    }

    pub fn backup_file(&mut self, path: &str) {
        let p = Path::new(path);
        if !p.exists() && fs::symlink_metadata(p).is_err() {
            return;
        }
        if self.backed_up.contains(path) || self.dry_run {
            return;
        }
        if !self.backup_initialized {
            let _ = fs::create_dir_all(&self.backup_root);
            self.backup_initialized = true;
        }
        let rel = path.trim_start_matches('/');
        let dest = self.backup_root.join(rel);
        if files::copy_recursive(p, &dest).is_ok() {
            self.backed_up.insert(path.to_string());
            self.log
                .debug(&format!("Backed up {} -> {}", path, dest.display()));
        }
    }

    pub fn restore_from_backup(&self, path: &str) {
        let rel = path.trim_start_matches('/');
        let bak = self.backup_root.join(rel);
        if !self.backup_root.as_os_str().is_empty()
            && (bak.exists() || fs::symlink_metadata(&bak).is_ok())
        {
            let _ = files::copy_recursive(&bak, Path::new(path));
        } else if self.created.contains(path) {
            let _ = fs::remove_file(path);
        }
    }

    pub fn run_cmd<S: AsRef<std::ffi::OsStr>>(
        &mut self,
        desc: &str,
        args: &[S],
    ) -> anyhow::Result<()> {
        self.run_cmd_env(desc, &[], args)
    }

    pub fn run_cmd_env<S: AsRef<std::ffi::OsStr>>(
        &mut self,
        desc: &str,
        envs: &[(&str, &str)],
        args: &[S],
    ) -> anyhow::Result<()> {
        let args_display = args
            .iter()
            .map(|a| a.as_ref().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" ");
        if self.dry_run {
            self.log
                .info(&format!("[dry-run] would run ({}): {}", desc, args_display));
            return Ok(());
        }
        if args.is_empty() {
            return Ok(());
        }
        self.log.info(desc);
        if let Some(lf) = &self.log.file {
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(lf) {
                let _ = writeln!(
                    f,
                    "\n+ [{}] {}\n+ {}",
                    chrono::Local::now().format("%F %T"),
                    desc,
                    args_display
                );
            }
        }
        let mut cmd = std::process::Command::new(args[0].as_ref());
        for a in &args[1..] {
            cmd.arg(a.as_ref());
        }
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let output = match cmd.output() {
            Ok(o) => o,
            Err(e) => {
                self.log.error(&format!("{} failed to start: {}", desc, e));
                return Err(anyhow::anyhow!("{} failed to start: {}", desc, e));
            }
        };
        if let Some(lf) = &self.log.file {
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(lf) {
                let _ = f.write_all(&output.stdout);
                let _ = f.write_all(&output.stderr);
            }
        }
        if output.status.success() {
            return Ok(());
        }
        let rc = output.status.code().unwrap_or(1);
        self.log.error(&format!("{} failed (exit {})", desc, rc));
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let lines: Vec<&str> = combined.lines().collect();
        let start = lines.len().saturating_sub(25);
        for line in &lines[start..] {
            self.log.error(&format!("  {}", line));
        }
        Err(anyhow::anyhow!("{} failed (exit {})", desc, rc))
    }

    pub fn service_active(&self, unit: &str) -> bool {
        self.is_systemd()
            && std::process::Command::new("systemctl")
                .args(["is-active", "--quiet", unit])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
    }

    pub fn service_enabled(&self, unit: &str) -> bool {
        self.is_systemd()
            && std::process::Command::new("systemctl")
                .args(["is-enabled", "--quiet", unit])
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
    }

    pub fn service_enable_now(&mut self, unit: &str) -> anyhow::Result<()> {
        if !self.is_systemd() {
            self.log.warn(&format!(
                "systemd is not running (container/chroot); skipping enable/start of {}",
                unit
            ));
            return Ok(());
        }
        self.run_cmd(
            &format!("Enable and start {}", unit),
            &["systemctl", "enable", "--now", unit],
        )
    }
}

#[cfg(test)]
impl Drop for Ctx {
    fn drop(&mut self) {
        let is_temper = self
            .tmpdir
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.starts_with("temper."))
            .unwrap_or(false);
        if is_temper {
            let _ = fs::remove_dir_all(&self.tmpdir);
        }
    }
}

pub fn kernel_release() -> String {
    let mut uname: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut uname) } == 0 {
        return unsafe { std::ffi::CStr::from_ptr(uname.release.as_ptr()) }
            .to_string_lossy()
            .into_owned();
    }
    "unknown".to_string()
}

/// True when the active locale advertises UTF-8, so box drawing and emoji
/// are safe to print. C/POSIX locales fall back to plain ASCII.
pub fn unicode_locale() -> bool {
    for key in ["LC_ALL", "LC_CTYPE", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            if !value.is_empty() {
                let lower = value.to_ascii_lowercase();
                return lower.contains("utf-8") || lower.contains("utf8");
            }
        }
    }
    false
}

pub fn hostname() -> String {
    if let Ok(text) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let h = text.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        if let Some(pos) = buf.iter().position(|b| *b == 0) {
            return String::from_utf8_lossy(&buf[..pos]).into_owned();
        }
        return String::from_utf8_lossy(&buf).trim().to_string();
    }
    "unknown".to_string()
}

pub fn valid_port(p: &str) -> bool {
    if p.is_empty() || p.len() > 5 || !p.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    matches!(p.parse::<u32>(), Ok(n) if (1..=65535).contains(&n))
}

pub fn valid_ip(ip: &str) -> bool {
    // Strict parse: the old character whitelist accepted garbage such as
    // "...." or "dead.beef" which then reached ufw as-is.
    ip.parse::<std::net::IpAddr>().is_ok()
}

/// Strip brackets and a CIDR suffix, and unwrap IPv4-mapped IPv6 addresses
/// (`::ffff:1.2.3.4` -> `1.2.3.4`) so the same peer compares equal whichever
/// form the kernel or `ss` reports. Non-IP text is returned trimmed.
pub fn normalize_ip(text: &str) -> String {
    let bare = text.trim().trim_start_matches('[').trim_end_matches(']');
    let base = bare.split('/').next().unwrap_or("");
    match base.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) => v6
            .to_ipv4_mapped()
            .map(|v4| v4.to_string())
            .unwrap_or_else(|| base.to_string()),
        _ => base.to_string(),
    }
}

pub fn valid_hostname(h: &str) -> bool {
    if h.is_empty() || h.len() > 63 {
        return false;
    }
    let bytes = h.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

pub fn valid_proxy_url(url: &str) -> bool {
    parse_proxy_url(url).is_ok()
}

pub fn valid_firewall_port(entry: &str) -> bool {
    let (portpart, proto) = match entry.split_once('/') {
        Some((p, proto)) => (p, Some(proto)),
        None => (entry, None),
    };
    if let Some(proto) = proto {
        if proto != "tcp" && proto != "udp" {
            return false;
        }
    }
    let check_num =
        |s: &str| !s.is_empty() && s.len() <= 5 && s.chars().all(|c| c.is_ascii_digit());
    if let Some((start, end)) = portpart.split_once(':') {
        check_num(start) && check_num(end)
    } else {
        check_num(portpart)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyParts {
    pub scheme: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub pass: String,
    pub url_clean: String,
    pub url_noauth: String,
}

pub fn parse_proxy_url(url: &str) -> Result<ProxyParts, ()> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://").ok_or(())?;
    let scheme_l = scheme.to_ascii_lowercase();
    if !matches!(scheme_l.as_str(), "http" | "https" | "socks5" | "socks5h") {
        return Err(());
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace()) {
        return Err(());
    }
    let (userinfo, hostport) = match rest.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, rest),
    };
    let mut user = String::new();
    let mut pass = String::new();
    if let Some(u) = userinfo {
        if u.is_empty() {
            return Err(());
        }
        if let Some((us, ps)) = u.split_once(':') {
            user = us.to_string();
            pass = ps.to_string();
        } else {
            user = u.to_string();
        }
    }
    if hostport.is_empty() || hostport.contains('/') || hostport.contains('@') {
        return Err(());
    }
    let (host, mut port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (h, p) = rest.split_once(']').ok_or(())?;
        if h.is_empty() {
            return Err(());
        }
        if p.is_empty() {
            (h.to_string(), String::new())
        } else if let Some(pp) = p.strip_prefix(':') {
            (h.to_string(), pp.to_string())
        } else {
            return Err(());
        }
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        if h.contains(':') {
            // Unbracketed IPv6 is ambiguous/invalid.
            return Err(());
        }
        (h.to_string(), p.to_string())
    } else {
        (hostport.to_string(), String::new())
    };
    if host.is_empty()
        || host
            .chars()
            .any(|c| c == '/' || c == '@' || c.is_whitespace())
    {
        return Err(());
    }
    if !port.is_empty() {
        if port.len() > 5 || !port.chars().all(|c| c.is_ascii_digit()) {
            return Err(());
        }
        if port
            .parse::<u32>()
            .map(|n| !(1..=65535).contains(&n))
            .unwrap_or(true)
        {
            return Err(());
        }
    }
    if port.is_empty() {
        port = match scheme_l.as_str() {
            "http" => "80",
            "https" => "443",
            "socks5" | "socks5h" => "1080",
            _ => "",
        }
        .to_string();
    }
    let host_url = if host.contains(':') {
        format!("[{}]", host)
    } else {
        host.clone()
    };
    let url_noauth = format!("{}://{}:{}", scheme_l, host_url, port);
    let url_clean = if !user.is_empty() {
        format!("{}://{}:{}@{}:{}", scheme_l, user, pass, host_url, port)
    } else {
        url_noauth.clone()
    };
    Ok(ProxyParts {
        scheme: scheme_l,
        host,
        port,
        user,
        pass,
        url_clean,
        url_noauth,
    })
}

/// Parse `SSH_CLIENT` (preferred) or `SSH_CONNECTION` out of a NUL-separated
/// `/proc/<pid>/environ` blob.
pub fn parse_proc_environ_ssh(env_bytes: &[u8]) -> Option<String> {
    let mut connection: Option<String> = None;
    for entry in env_bytes.split(|b| *b == 0) {
        if let Some(value) = entry.strip_prefix(b"SSH_CLIENT=") {
            let value = String::from_utf8_lossy(value).trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        } else if let Some(value) = entry.strip_prefix(b"SSH_CONNECTION=") {
            let value = String::from_utf8_lossy(value).trim().to_string();
            if !value.is_empty() && connection.is_none() {
                connection = Some(value);
            }
        }
    }
    connection
}

fn proc_ppid(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    let rest = stat.rsplit_once(')')?.1.trim_start();
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse().ok()
}

/// Raw `SSH_CLIENT`/`SSH_CONNECTION` value from the environment, or from an
/// ancestor process when running under `sudo` (which strips the variables).
pub fn current_ssh_client_raw() -> Option<String> {
    for key in ["SSH_CLIENT", "SSH_CONNECTION"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    let mut pid = std::process::id();
    for _ in 0..8 {
        let ppid = proc_ppid(pid)?;
        if ppid <= 1 {
            break;
        }
        if let Ok(bytes) = fs::read(format!("/proc/{}/environ", ppid)) {
            if let Some(value) = parse_proc_environ_ssh(&bytes) {
                return Some(value);
            }
        }
        pid = ppid;
    }
    None
}

pub fn current_ssh_client_ip() -> Option<String> {
    let src = current_ssh_client_raw()?;
    let ip = src.split_whitespace().next().unwrap_or("");
    if valid_ip(ip) {
        Some(ip.to_string())
    } else {
        None
    }
}

pub fn meminfo_kb(key: &str) -> u64 {
    let Ok(text) = fs::read_to_string("/proc/meminfo") else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            if let Some(rest) = rest.strip_prefix(':') {
                return rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
            }
        }
    }
    0
}

pub fn ram_total_mb() -> u64 {
    meminfo_kb("MemTotal") / 1024
}

pub fn ram_available_mb() -> u64 {
    meminfo_kb("MemAvailable") / 1024
}

pub fn format_mb(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GiB", mb as f64 / 1024.0)
    } else {
        format!("{} MiB", mb)
    }
}

pub fn cpu_model() -> String {
    if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim() == "model name" {
                    let v = v.trim();
                    if !v.is_empty() {
                        return v.to_string();
                    }
                }
            }
        }
    }
    let mut uname: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut uname) } == 0 {
        let m = unsafe { std::ffi::CStr::from_ptr(uname.machine.as_ptr()) }
            .to_string_lossy()
            .to_string();
        if !m.is_empty() {
            return m;
        }
    }
    "unknown".into()
}

pub fn cpu_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

pub fn disk_root_summary() -> String {
    let out = std::process::Command::new("df").args(["-Ph", "/"]).output();
    if let Ok(o) = out {
        let text = String::from_utf8_lossy(&o.stdout);
        let mut lines = text.lines();
        lines.next();
        if let Some(line) = lines.next() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 5 {
                return format!("{} used / {} ({})", cols[2], cols[1], cols[4]);
            }
        }
    }
    "unknown".into()
}

pub fn swap_summary() -> String {
    if let Ok(text) = fs::read_to_string("/proc/swaps") {
        let mut total_kb = 0u64;
        let mut names = Vec::new();
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 3 {
                total_kb += cols[2].parse::<u64>().unwrap_or(0);
                names.push(cols[0].to_string());
            }
        }
        if !names.is_empty() {
            return format!("{} MiB ({})", total_kb / 1024, names.join(", "));
        }
    }
    "none".into()
}

pub fn is_zram_active() -> bool {
    fs::read_to_string("/proc/swaps")
        .map(|t| {
            t.lines().skip(1).any(|l| {
                l.split_whitespace()
                    .next()
                    .map(|n| n.contains("zram"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn zram_device_exists() -> bool {
    Path::new("/sys/block/zram0").exists()
}

pub fn has_disk_swap() -> bool {
    fs::read_to_string("/proc/swaps")
        .map(|t| {
            t.lines().skip(1).any(|l| {
                l.split_whitespace()
                    .next()
                    .map(|n| !n.contains("zram"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn escape_dq(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_url_parsing_ipv6_and_auth() {
        let p = parse_proxy_url("socks5h://user:p%40ss@[2001:db8::1]:1080").unwrap();
        assert_eq!(p.scheme, "socks5h");
        assert_eq!(p.host, "2001:db8::1");
        assert_eq!(p.port, "1080");
        assert_eq!(p.user, "user");
        assert_eq!(p.pass, "p%40ss");
        assert_eq!(p.url_noauth, "socks5h://[2001:db8::1]:1080");
        assert_eq!(p.url_clean, "socks5h://user:p%40ss@[2001:db8::1]:1080");
    }

    #[test]
    fn proxy_url_defaults_and_rejects() {
        let p = parse_proxy_url("http://proxy.local").unwrap();
        assert_eq!(p.port, "80");
        assert_eq!(p.url_noauth, "http://proxy.local:80");
        assert!(parse_proxy_url("ftp://x:21").is_err());
        assert!(parse_proxy_url("http://").is_err());
        assert!(parse_proxy_url("http://host:99999").is_err());
        assert!(parse_proxy_url("socks5://u:p@1.2.3.4:1080/").is_ok());
    }

    #[test]
    fn validators() {
        assert!(valid_port("22"));
        assert!(!valid_port("0"));
        assert!(!valid_port("65536"));
        assert!(valid_hostname("web-01"));
        assert!(!valid_hostname("-bad"));
        assert!(valid_firewall_port("8080:8090/tcp"));
        assert!(!valid_firewall_port("8080:8090/icmp"));
        assert!(valid_ip("10.0.0.1"));
        assert!(valid_ip("::1"));
        assert!(valid_ip("::ffff:10.0.0.1"));
        assert!(!valid_ip("localhost"));
        assert!(!valid_ip("...."));
        assert!(!valid_ip("dead.beef"));
        assert!(!valid_ip(""));
        assert_eq!(normalize_ip("[::ffff:1.2.3.4]"), "1.2.3.4");
        assert_eq!(normalize_ip("::ffff:127.0.0.1"), "127.0.0.1");
        assert_eq!(normalize_ip(" 10.0.0.0/8 "), "10.0.0.0");
        assert_eq!(normalize_ip("[2001:db8::1]"), "2001:db8::1");
        assert_eq!(normalize_ip("::1"), "::1");
        assert_eq!(normalize_ip("not-an-ip"), "not-an-ip");
    }

    #[test]
    fn fedora_detection_and_epel_support() {
        let mut env = EnvInfo {
            os_id: "fedora".into(),
            os_family: "rhel".into(),
            ..Default::default()
        };
        assert!(env.is_fedora());
        assert!(!env.supports_epel());
        env.os_id = "rocky".into();
        assert!(!env.is_fedora());
        assert!(env.supports_epel());
        env.os_id = "debian".into();
        env.os_family = "debian".into();
        assert!(!env.supports_epel());
        env.os_id = "Fedora".into();
        env.os_family = "rhel".into();
        assert!(env.is_fedora());
        assert!(!env.supports_epel());
    }

    #[test]
    fn systemd_unit_file_lookup_checks_standard_dirs() {
        let dir = std::env::temp_dir().join(format!("temper-unit-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let unit = "temper-sample.service";
        assert!(!unit_file_exists_in(unit, &[dir.to_str().unwrap()]));
        fs::write(dir.join(unit), "[Unit]\n").unwrap();
        assert!(unit_file_exists_in(unit, &[dir.to_str().unwrap()]));
        assert!(unit_file_exists_in(
            unit,
            &["/nonexistent", dir.to_str().unwrap()]
        ));
        assert!(!unit_file_exists_in(
            "other.service",
            &[dir.to_str().unwrap()]
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_proc_environ_ssh_prefers_ssh_client_and_falls_back() {
        let blob = b"HOME=/root\0SSH_CLIENT=203.0.113.5 51234 22\0SSH_CONNECTION=198.51.100.9 40000 203.0.113.2 22\0";
        assert_eq!(
            parse_proc_environ_ssh(blob).as_deref(),
            Some("203.0.113.5 51234 22")
        );
        let fallback = b"PATH=/usr/bin\0SSH_CONNECTION=198.51.100.9 40000 203.0.113.2 22\0";
        assert_eq!(
            parse_proc_environ_ssh(fallback).as_deref(),
            Some("198.51.100.9 40000 203.0.113.2 22")
        );
        assert_eq!(parse_proc_environ_ssh(b"HOME=/root\0"), None);
    }

    const SAMPLE_PASSWD: &str = "\
root:x:0:0:root:/root:/bin/bash
mahdi:x:1000:1000:Mahdi:/home/mahdi:/bin/bash
deploy:x:1001:1001:Deploy:/srv/deploy:/bin/sh
nobody:x:65534:65534:Nobody:/nonexistent:/usr/sbin/nologin
";

    #[test]
    fn target_user_resolution_order_and_sources() {
        // Explicit non-root wins over SUDO_USER and loginuid.
        let u = TargetUser::resolve_with("deploy", Some("mahdi"), Some(1000), SAMPLE_PASSWD);
        assert_eq!(u.name, "deploy");
        assert_eq!(u.uid, 1001);
        assert_eq!(u.gid, 1001);
        assert_eq!(u.home, PathBuf::from("/srv/deploy"));
        assert!(!u.is_root);
        assert!(u.exists);
        assert_eq!(u.source, TargetUserSource::Explicit);

        // Explicit "root" also wins over SUDO_USER/loginuid.
        let root = TargetUser::resolve_with(" root ", Some("mahdi"), Some(1000), SAMPLE_PASSWD);
        assert_eq!(root.name, "root");
        assert!(root.is_root);
        assert!(root.exists);
        assert_eq!(root.home, PathBuf::from("/root"));
        assert_eq!(root.source, TargetUserSource::Explicit);

        // Empty configured falls back to SUDO_USER.
        let sudo = TargetUser::resolve_with("", Some("mahdi"), Some(1001), SAMPLE_PASSWD);
        assert_eq!(sudo.name, "mahdi");
        assert_eq!(sudo.uid, 1000);
        assert_eq!(sudo.home, PathBuf::from("/home/mahdi"));
        assert_eq!(sudo.source, TargetUserSource::SudoUser);

        // SUDO_USER=root is ignored; loginuid picks the regular account.
        let login = TargetUser::resolve_with("", Some("root"), Some(1000), SAMPLE_PASSWD);
        assert_eq!(login.name, "mahdi");
        assert_eq!(login.source, TargetUserSource::LoginUid);

        // Empty configured + no sudo user falls back to loginuid.
        let login2 = TargetUser::resolve_with("", None, Some(1001), SAMPLE_PASSWD);
        assert_eq!(login2.name, "deploy");
        assert_eq!(login2.source, TargetUserSource::LoginUid);

        // loginuid 0 and u32::MAX are ignored -> root default.
        for bad in [0u32, u32::MAX] {
            let def = TargetUser::resolve_with("", None, Some(bad), SAMPLE_PASSWD);
            assert_eq!(def.name, "root");
            assert!(def.is_root);
            assert_eq!(def.source, TargetUserSource::RootDefault);
        }
        // loginuid 65534 (nobody) is ignored -> root default.
        let nobody = TargetUser::resolve_with("", None, Some(65534), SAMPLE_PASSWD);
        assert_eq!(nobody.name, "root");
        assert_eq!(nobody.source, TargetUserSource::RootDefault);
    }

    #[test]
    fn target_user_missing_passwd_entries_have_expected_shape() {
        let ghost = TargetUser::resolve_with("ghost", None, None, SAMPLE_PASSWD);
        assert_eq!(ghost.name, "ghost");
        assert!(!ghost.exists);
        assert!(!ghost.is_root);
        assert_eq!(ghost.home, PathBuf::from("/home/ghost"));
        assert_eq!(ghost.source, TargetUserSource::Explicit);

        let root = TargetUser::resolve_with("root", None, None, "");
        assert_eq!(root.name, "root");
        assert!(!root.exists);
        assert!(root.is_root);
        assert_eq!(root.home, PathBuf::from("/root"));
        assert_eq!(root.source, TargetUserSource::Explicit);

        let empty_root = TargetUser::resolve_with("", None, None, "");
        assert_eq!(empty_root.name, "root");
        assert!(empty_root.is_root);
        assert_eq!(empty_root.source, TargetUserSource::RootDefault);
    }

    #[test]
    fn ctx_exposes_target_user_helpers() {
        let settings = Settings {
            admin_user: "root".into(),
            ..Settings::default()
        };
        let ctx = Ctx::new(settings, false, true, false);
        assert_eq!(ctx.target_user().name, "root");
        assert!(ctx.target_user().is_root);
        assert_eq!(ctx.target_home(), Path::new("/root"));
        assert_eq!(ctx.target_config_dir(), PathBuf::from("/root/.config"));

        // Write helper creates target dirs/file under the target home and
        // honors dry-run.
        let dir = std::env::temp_dir().join(format!("temper-target-user-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let settings = Settings {
            admin_user: "root".into(),
            ..Settings::default()
        };
        let mut writer = Ctx::new(settings, false, false, false);
        writer.target_user = TargetUser {
            name: "deploy".into(),
            uid: 1001,
            gid: 1001,
            home: dir.clone(),
            is_root: false,
            exists: false,
            source: TargetUserSource::Explicit,
        };
        assert!(writer.write_user_config_file(".config/temper/test.conf", 0o600, "x\n"));
        assert_eq!(
            fs::read_to_string(dir.join(".config/temper/test.conf")).unwrap(),
            "x\n"
        );
        let mut dry = Ctx::new(Settings::default(), false, true, false);
        let dry_dir =
            std::env::temp_dir().join(format!("temper-target-user-dry-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dry_dir);
        dry.target_user = TargetUser {
            name: "deploy".into(),
            uid: 1001,
            gid: 1001,
            home: dry_dir.clone(),
            is_root: false,
            exists: false,
            source: TargetUserSource::Explicit,
        };
        assert!(dry.write_user_config_file(".config/temper/test.conf", 0o600, "x\n"));
        assert!(!dry_dir.exists());
        let log = fs::read_to_string(dry.log_file_path().expect("dry-run log")).unwrap();
        assert!(
            log.contains("[dry-run] would write") && log.contains(".config/temper/test.conf"),
            "{log}"
        );

        // run_as_target_user root runs directly and honors dry-run.
        let settings = Settings {
            admin_user: "root".into(),
            ..Settings::default()
        };
        let mut root_ctx = Ctx::new(settings, false, true, false);
        assert!(root_ctx.run_as_target_user("noop", &["true"]).is_ok());
        // Non-root target wraps through runuser with target environment.
        root_ctx.target_user = TargetUser {
            name: "deploy".into(),
            uid: 1001,
            gid: 1001,
            home: PathBuf::from("/srv/deploy"),
            is_root: false,
            exists: true,
            source: TargetUserSource::Explicit,
        };
        root_ctx
            .run_as_target_user("env check", &["env"])
            .expect("dry-run runuser succeeds");
        let log = fs::read_to_string(root_ctx.log_file_path().expect("dry-run log")).unwrap();
        assert!(log.contains("runuser -u deploy -- env"), "{log}");
        assert!(log.contains("HOME=/srv/deploy"), "{log}");
        assert!(log.contains("USER=deploy"), "{log}");
        assert!(log.contains("XDG_RUNTIME_DIR=/run/user/1001"), "{log}");
        assert!(
            log.contains("DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1001/bus"),
            "{log}"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
