// SPDX-License-Identifier: AGPL-3.0-or-later

use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Normalize setting keys and legacy env aliases to the canonical environment
/// variable name used by the settings macro.
fn canonical_setting_env(key: &str) -> String {
    let env = if key.starts_with("TEMPER_") {
        key.trim().to_string()
    } else {
        format!("TEMPER_{}", key.trim().to_ascii_uppercase())
    };
    match env.as_str() {
        "TEMPER_ADMIN_USER" | "TEMPER_TARGET_USER" => "TEMPER_TARGET_USER".to_string(),
        _ => env,
    }
}

macro_rules! define_settings {
    ( $( $field:ident => $env:literal : $default:expr ),* $(,)? ) => {
        #[derive(Debug, Clone, Serialize)]
        pub struct Settings {
            $( pub $field: String, )*
        }
        impl Default for Settings {
            fn default() -> Self {
                Self { $( $field: $default.to_string(), )* }
            }
        }
        impl Settings {
            pub fn set_by_key(&mut self, key: &str, value: String) -> bool {
                let env = canonical_setting_env(key);
                match env.as_str() {
                    $( $env => { self.$field = value; true } )*
                    _ => false,
                }
            }
            pub fn get_by_key(&self, key: &str) -> Option<&str> {
                let env = canonical_setting_env(key);
                match env.as_str() {
                    $( $env => Some(self.$field.as_str()), )*
                    _ => None,
                }
            }
            #[allow(dead_code)]
            pub fn field_name(key: &str) -> Option<&'static str> {
                let env = canonical_setting_env(key);
                match env.as_str() {
                    $( $env => Some(stringify!($field)), )*
                    _ => None,
                }
            }
            pub fn all_meta() -> &'static [(&'static str, &'static str)] {
                &[ $( ($env, stringify!($field)), )* ]
            }
            pub fn list_fields(&self) -> Vec<(&'static str, &'static str, &str)> {
                vec![ $( ($env, stringify!($field), self.$field.as_str()), )* ]
            }
            /// Apply dotted key form (`module.field = "value"`) used by TOML configs.
            pub fn set_dotted(&mut self, key: &str, value: String) -> bool {
                if self.set_by_key(key, value.clone()) {
                    return true;
                }
                if let Some((_, name)) = key.rsplit_once('.') {
                    let env = canonical_setting_env(name);
                    if let Some(real) = Settings::all_meta().iter().find(|(e, _)| *e == env) {
                        return self.set_by_key(real.0, value);
                    }
                }
                false
            }
        }
    };
}

define_settings! {
    config_url => "TEMPER_CONFIG_URL": "",
    state_file => "TEMPER_STATE_FILE": "/etc/temper/config.toml",
    preset_name => "TEMPER_PRESET_NAME": "",
    last_modules => "TEMPER_LAST_MODULES": "",
    last_run => "TEMPER_LAST_RUN": "",
    log_file => "TEMPER_LOG_FILE": "",
    backup_dir => "TEMPER_BACKUP_DIR": "/var/backups",
    modules => "TEMPER_MODULES": "all",
    dry_run => "TEMPER_DRY_RUN": "0",
    verbose => "TEMPER_VERBOSE": "0",
    extra_packages => "TEMPER_EXTRA_PACKAGES": "",

    proxy_url => "TEMPER_PROXY_URL": "",
    proxy_enabled => "TEMPER_PROXY_ENABLED": "0",
    no_proxy => "TEMPER_NO_PROXY": "localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16",
    proxy_scope => "TEMPER_PROXY_SCOPE": "persistent",
    proxy_remove => "TEMPER_PROXY_REMOVE": "0",
    proxy_apt => "TEMPER_PROXY_APT": "1",
    proxy_dnf => "TEMPER_PROXY_DNF": "1",
    proxy_env => "TEMPER_PROXY_ENV": "1",
    proxy_containers => "TEMPER_PROXY_CONTAINERS": "1",
    proxy_proxychains => "TEMPER_PROXY_PROXYCHAINS": "0",
    proxychains_conf => "TEMPER_PROXYCHAINS_CONF": "auto",

    update => "TEMPER_UPDATE": "1",
    auto_update_check => "TEMPER_AUTO_UPDATE_CHECK": "1",
    distro_upgrade => "TEMPER_DISTRO_UPGRADE": "0",
    cleanup => "TEMPER_CLEANUP": "1",
    timezone => "TEMPER_TIMEZONE": "UTC",
    ntp => "TEMPER_NTP": "1",
    hostname => "TEMPER_HOSTNAME": "",
    locale => "TEMPER_LOCALE": "en_US.UTF-8",
    qemu_agent => "TEMPER_QEMU_AGENT": "auto",

    packages => "TEMPER_PACKAGES": "curl,wget,git,jq,tmux,htop,btop,ncdu,mtr,rsync,unzip,ca-certificates,gnupg,dnsutils,iproute2,zstd,lsof,tcpdump",
    install_lsd => "TEMPER_INSTALL_LSD": "0",
    lsd_version => "TEMPER_LSD_VERSION": "latest",
    lsd_config_path => "TEMPER_LSD_CONFIG_PATH": "/etc/lsd/config.yaml",
    lsd_custom_config => "TEMPER_LSD_CUSTOM_CONFIG": "1",
    install_aliases => "TEMPER_INSTALL_ALIASES": "1",
    aliases_file => "TEMPER_ALIASES_FILE": "/etc/profile.d/aliases.sh",

    zram => "TEMPER_ZRAM": "1",
    zram_size => "TEMPER_ZRAM_SIZE": "min(ram / 2, 4096)",
    zram_algo => "TEMPER_ZRAM_ALGO": "zstd",
    zram_priority => "TEMPER_ZRAM_PRIORITY": "100",
    zram_method => "TEMPER_ZRAM_METHOD": "auto",
    swapfile => "TEMPER_SWAPFILE": "0",
    swapfile_size => "TEMPER_SWAPFILE_SIZE": "2G",
    swapfile_path => "TEMPER_SWAPFILE_PATH": "/swapfile",
    swapfile_priority => "TEMPER_SWAPFILE_PRIORITY": "10",

    tuned => "TEMPER_TUNED": "1",
    tuned_profile => "TEMPER_TUNED_PROFILE": "temper",
    tuned_base_profile => "TEMPER_TUNED_BASE_PROFILE": "auto",
    bbr => "TEMPER_BBR": "1",
    somaxconn => "TEMPER_SOMAXCONN": "4096",
    netdev_max_backlog => "TEMPER_NETDEV_MAX_BACKLOG": "16384",
    tcp_max_syn_backlog => "TEMPER_TCP_MAX_SYN_BACKLOG": "8192",
    tcp_fastopen => "TEMPER_TCP_FASTOPEN": "3",
    tcp_tw_reuse => "TEMPER_TCP_TW_REUSE": "1",
    rp_filter => "TEMPER_RP_FILTER": "2",
    inotify_watches => "TEMPER_INOTIFY_WATCHES": "524288",
    inotify_instances => "TEMPER_INOTIFY_INSTANCES": "1024",
    file_max => "TEMPER_FILE_MAX": "2097152",
    swappiness_zram => "TEMPER_SWAPPINESS_ZRAM": "180",
    swappiness_disk => "TEMPER_SWAPPINESS_DISK": "60",
    vfs_cache_pressure => "TEMPER_VFS_CACHE_PRESSURE": "50",
    dirty_background_ratio => "TEMPER_DIRTY_BACKGROUND_RATIO": "5",
    dirty_ratio => "TEMPER_DIRTY_RATIO": "10",

    systemd => "TEMPER_SYSTEMD": "1",
    journald_storage => "TEMPER_JOURNALD_STORAGE": "persistent",
    journald_system_max_use => "TEMPER_JOURNALD_SYSTEM_MAX_USE": "500M",
    journald_runtime_max_use => "TEMPER_JOURNALD_RUNTIME_MAX_USE": "64M",
    journald_max_retention => "TEMPER_JOURNALD_MAX_RETENTION": "1month",
    journald_compress => "TEMPER_JOURNALD_COMPRESS": "yes",
    journald_rate_limit_interval => "TEMPER_JOURNALD_RATE_LIMIT_INTERVAL": "30s",
    journald_rate_limit_burst => "TEMPER_JOURNALD_RATE_LIMIT_BURST": "10000",
    stop_timeout => "TEMPER_STOP_TIMEOUT": "15s",
    system_nofile => "TEMPER_SYSTEM_NOFILE": "524288",
    user_nofile => "TEMPER_USER_NOFILE": "524288",
    limits_nofile => "TEMPER_LIMITS_NOFILE": "1048576",

    admin_user => "TEMPER_TARGET_USER": "",
    admin_password => "TEMPER_ADMIN_PASSWORD": "",
    sudo_group => "TEMPER_SUDO_GROUP": "auto",
    sudo_nopasswd => "TEMPER_SUDO_NOPASSWD": "0",
    ssh_pubkey => "TEMPER_SSH_PUBKEY": "",
    ssh_key_file => "TEMPER_SSH_KEY_FILE": "",
    ssh_key_url => "TEMPER_SSH_KEY_URL": "",
    ssh_import_root_keys => "TEMPER_SSH_IMPORT_ROOT_KEYS": "0",
    ssh_key_target_user => "TEMPER_SSH_KEY_TARGET_USER": "",
    ssh_harden => "TEMPER_SSH_HARDEN": "1",
    ssh_port => "TEMPER_SSH_PORT": "22",
    permit_root_login => "TEMPER_PERMIT_ROOT_LOGIN": "prohibit-password",
    ssh_password_auth => "TEMPER_SSH_PASSWORD_AUTH": "yes",
    ssh_allow_tcp_forwarding => "TEMPER_SSH_ALLOW_TCP_FORWARDING": "yes",
    ssh_allow_agent_forwarding => "TEMPER_SSH_ALLOW_AGENT_FORWARDING": "no",
    ssh_x11_forwarding => "TEMPER_SSH_X11_FORWARDING": "no",
    ssh_max_auth_tries => "TEMPER_SSH_MAX_AUTH_TRIES": "3",
    ssh_login_grace_time => "TEMPER_SSH_LOGIN_GRACE_TIME": "30",
    ssh_client_alive_interval => "TEMPER_SSH_CLIENT_ALIVE_INTERVAL": "300",
    ssh_client_alive_count_max => "TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX": "2",
    ssh_permit_empty_passwords => "TEMPER_SSH_PERMIT_EMPTY_PASSWORDS": "no",
    ssh_rollback => "TEMPER_SSH_ROLLBACK": "auto",
    ssh_rollback_timeout => "TEMPER_SSH_ROLLBACK_TIMEOUT": "120",
    ssh_rollback_auto_disarm => "TEMPER_SSH_ROLLBACK_AUTO_DISARM": "1",
    ssh_penalty_exempt => "TEMPER_SSH_PENALTY_EXEMPT": "auto",

    firewall => "TEMPER_FIREWALL": "1",
    firewall_ports => "TEMPER_FIREWALL_PORTS": "",
    firewall_docker_protect => "TEMPER_FIREWALL_DOCKER_PROTECT": "0",
    fail2ban => "TEMPER_FAIL2BAN": "1",
    fail2ban_backend => "TEMPER_FAIL2BAN_BACKEND": "systemd",
    fail2ban_banaction => "TEMPER_FAIL2BAN_BANACTION": "auto",
    fail2ban_bantime => "TEMPER_FAIL2BAN_BANTIME": "1h",
    fail2ban_findtime => "TEMPER_FAIL2BAN_FINDTIME": "10m",
    fail2ban_maxretry => "TEMPER_FAIL2BAN_MAXRETRY": "5",
    fail2ban_ignoreip => "TEMPER_FAIL2BAN_IGNOREIP": "",
    fail2ban_ignore_ssh_client => "TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT": "auto",
    unattended_upgrades => "TEMPER_UNATTENDED_UPGRADES": "1",
    unattended_auto_reboot => "TEMPER_UNATTENDED_AUTO_REBOOT": "0",
    unattended_reboot_time => "TEMPER_UNATTENDED_REBOOT_TIME": "02:00",
    epel_on_rhel => "TEMPER_EPEL_ON_RHEL": "1",

    container_runtime => "TEMPER_CONTAINER_RUNTIME": "none",
    docker_repo => "TEMPER_DOCKER_REPO": "official",
    podman_repo => "TEMPER_PODMAN_REPO": "distro",
    compose_source => "TEMPER_COMPOSE_SOURCE": "github",
    docker_group => "TEMPER_DOCKER_GROUP": "1",
    docker_log_max_size => "TEMPER_DOCKER_LOG_MAX_SIZE": "10m",
    docker_log_max_file => "TEMPER_DOCKER_LOG_MAX_FILE": "3",
    docker_live_restore => "TEMPER_DOCKER_LIVE_RESTORE": "true",
    docker_userland_proxy => "TEMPER_DOCKER_USERLAND_PROXY": "false",
    compose_version => "TEMPER_COMPOSE_VERSION": "latest",
    podman_linger => "TEMPER_PODMAN_LINGER": "1",
    podman_unprivileged_ports => "TEMPER_PODMAN_UNPRIVILEGED_PORTS": "1",
    podman_pasta => "TEMPER_PODMAN_PASTA": "auto",
    registry_mirror => "TEMPER_REGISTRY_MIRROR": "",
    registry_mirror_insecure => "TEMPER_REGISTRY_MIRROR_INSECURE": "0",
    podman_docker_socket => "TEMPER_PODMAN_DOCKER_SOCKET": "1",
}

const EXCLUDED_FROM_STATE: &[&str] = &[
    "admin_password",
    "ssh_pubkey",
    "dry_run",
    "proxy_remove",
    "config_url",
    "state_file",
];

impl Settings {
    pub fn get(&self, field: &str) -> &str {
        self.get_by_key(field).unwrap_or("")
    }

    pub fn set(&mut self, field: &str, value: impl Into<String>) {
        self.set_by_key(field, value.into());
    }

    pub fn to_state_toml(&self) -> String {
        let mut map = toml::Table::new();
        for (env, field, value) in self.list_fields() {
            let _ = env;
            if EXCLUDED_FROM_STATE.contains(&field) {
                continue;
            }
            map.insert(field.to_string(), toml::Value::String(value.to_string()));
        }
        toml::to_string_pretty(&map).unwrap_or_default()
    }

    /// Load TOML formatted state/key-value file.
    pub fn load_toml(&mut self, text: &str) -> Result<usize> {
        let table: toml::Table = toml::from_str(text)?;
        Ok(self.apply_toml_table(&table))
    }

    fn apply_toml_table(&mut self, table: &toml::Table) -> usize {
        let mut count = 0;
        for (key, value) in table {
            let text = match value {
                toml::Value::String(s) => s.clone(),
                toml::Value::Integer(i) => i.to_string(),
                toml::Value::Float(f) => f.to_string(),
                toml::Value::Boolean(b) => {
                    if *b {
                        "1".to_string()
                    } else {
                        "0".to_string()
                    }
                }
                toml::Value::Table(inner) => {
                    for (k2, v2) in inner {
                        let vtext = match v2 {
                            toml::Value::String(s) => s.clone(),
                            toml::Value::Integer(i) => i.to_string(),
                            toml::Value::Float(f) => f.to_string(),
                            toml::Value::Boolean(b) => {
                                if *b {
                                    "1".to_string()
                                } else {
                                    "0".to_string()
                                }
                            }
                            other => other.to_string(),
                        };
                        let dotted = format!("{}.{}", key, k2);
                        if self.set_dotted(&dotted, vtext) {
                            count += 1;
                        }
                    }
                    continue;
                }
                other => other.to_string(),
            };
            if self.set_dotted(key, text) {
                count += 1;
            }
        }
        count
    }

    pub fn apply_kv_map(&mut self, map: &BTreeMap<String, String>) -> usize {
        let mut n = 0;
        for (k, v) in map {
            if self.set_dotted(k, v.clone()) {
                n += 1;
            }
        }
        n
    }
}

pub fn is_truthy(value: &str) -> bool {
    matches!(
        value.trim(),
        "1" | "true" | "TRUE" | "True" | "yes" | "YES" | "Yes" | "on" | "ON" | "On"
    )
}

impl Settings {
    pub fn flag(&self, field: &str) -> bool {
        self.get_by_key(field).map(is_truthy).unwrap_or(false)
    }
}

/// Capture TEMPER_* variables set in the caller's process environment.
pub fn explicit_env_snapshot() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (k, v) in std::env::vars() {
        if k.starts_with("TEMPER_") {
            map.insert(k, v);
        }
    }
    map
}

pub fn apply_explicit_env(settings: &mut Settings, snapshot: &BTreeMap<String, String>) {
    settings.apply_kv_map(snapshot);
    // TEMPER_TARGET_USER is the primary name; legacy TEMPER_ADMIN_USER is only
    // a fallback when the primary is absent.
    if let Some(v) = snapshot
        .get("TEMPER_TARGET_USER")
        .or_else(|| snapshot.get("TEMPER_ADMIN_USER"))
    {
        settings.admin_user = v.clone();
    }
    if snapshot
        .get("TEMPER_PROXY_URL")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        settings.proxy_enabled = "1".to_string();
    }
}

/// Parse a simple shell-style assignments file (`KEY=value`, optional `export`).
pub fn parse_shell_kv(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut key: Option<String> = None;
    let mut value = String::new();
    let mut quote: Option<char> = None;

    for raw_line in text.lines() {
        if key.is_none() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            key = Some(k.to_string());
            value.clear();
            let v = v.trim_start();
            // Consume quoted/multiline or plain until end of line.
            let mut chars = v.chars().peekable();
            let first = chars.peek().copied();
            if first == Some('\'') || first == Some('"') {
                let q = first.unwrap();
                chars.next();
                quote = Some(q);
                let mut closed = false;
                for c in chars {
                    if q == '"' && c == '\\' {
                        // Keep escapes for the simple unescape pass below.
                        value.push(c);
                        continue;
                    }
                    if c == q {
                        closed = true;
                        break;
                    }
                    value.push(c);
                }
                if closed {
                    quote = None;
                    if let Some(k) = key.take() {
                        map.insert(k, unescape_double(&value, q == '"'));
                    }
                    value.clear();
                }
            } else {
                // Unquoted: strip trailing comment and whitespace.
                let v = strip_shell_comment(v).trim().to_string();
                if let Some(k) = key.take() {
                    map.insert(k, v);
                }
                value.clear();
            }
        } else {
            // Continuation of a multiline quoted value.
            let q = quote.unwrap();
            let mut chars = raw_line.chars().peekable();
            let mut closed = false;
            let mut line_val = String::new();
            while let Some(c) = chars.next() {
                if q == '"' && c == '\\' {
                    line_val.push(c);
                    if let Some(n) = chars.next() {
                        line_val.push(n);
                    }
                    continue;
                }
                if c == q {
                    closed = true;
                    break;
                }
                line_val.push(c);
            }
            if closed {
                // Only append the newline for lines after the first.
                if !value.is_empty() || !line_val.is_empty() {
                    value.push('\n');
                }
                value.push_str(&line_val);
                quote = None;
                if let Some(k) = key.take() {
                    map.insert(k, unescape_double(&value, q == '"'));
                }
                value.clear();
            } else {
                if !value.is_empty() {
                    value.push('\n');
                }
                value.push_str(&line_val);
            }
        }
    }
    map
}

fn strip_shell_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut prev_space = true;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'#' && prev_space {
            return &s[..i];
        }
        prev_space = b.is_ascii_whitespace();
    }
    s
}

fn unescape_double(s: &str, double: bool) -> String {
    if !double {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('\'') => out.push('\''),
                Some('$') => out.push('$'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Load a config source from a local path or HTTP(S) URL.
pub fn load_config_source(src: &str, proxy_url: Option<&str>) -> Result<String> {
    if src.starts_with("http://") || src.starts_with("https://") {
        let agent = crate::sys::http::build_agent(proxy_url)?;
        let mut resp = agent
            .get(src)
            .call()
            .with_context(|| format!("Failed to download config from {}", src))?;
        let mut body = String::new();
        resp.body_mut()
            .as_reader()
            .read_to_string(&mut body)
            .with_context(|| format!("Failed to read config response from {}", src))?;
        Ok(body)
    } else {
        let path = src.strip_prefix("file://").unwrap_or(src);
        fs::read_to_string(path).with_context(|| format!("Failed to load config from {}", src))
    }
}

/// Parse config text as TOML if possible, otherwise as shell KEY=value lines.
pub fn parse_config_text(text: &str, settings: &mut Settings) -> Result<usize> {
    if let Ok(table) = toml::from_str::<toml::Table>(text) {
        let mut probe = settings.clone();
        let n = probe.apply_toml_table(&table);
        if n > 0 {
            *settings = probe;
            return Ok(n);
        }
    }
    let map = parse_shell_kv(text);
    if map.is_empty() {
        return Err(anyhow!("No valid settings found in config"));
    }
    let n = settings.apply_kv_map(&map);
    if n == 0 {
        return Err(anyhow!("No recognized TEMPER_* settings found in config"));
    }
    Ok(n)
}

pub fn default_state_path() -> PathBuf {
    PathBuf::from(
        std::env::var("TEMPER_STATE_FILE").unwrap_or_else(|_| "/etc/temper/config.toml".into()),
    )
}

pub fn load_state(settings: &mut Settings, no_state: bool, reset_state: bool) -> bool {
    if no_state || reset_state {
        return false;
    }
    let path = default_state_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return false;
    };
    let mut probe = settings.clone();
    match probe.load_toml(&text) {
        Ok(n) if n > 0 => {
            *settings = probe;
            true
        }
        _ => false,
    }
}

pub fn delete_state(dry_run: bool) -> Result<()> {
    let path = default_state_path();
    if !path.exists() {
        return Ok(());
    }
    if dry_run {
        return Ok(());
    }
    fs::remove_file(&path).with_context(|| format!("Failed to delete {}", path.display()))
}

pub fn save_state(settings: &mut Settings, dry_run: bool, no_state: bool) -> Result<()> {
    if dry_run || no_state {
        return Ok(());
    }
    let path = default_state_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Could not create {}", parent.display()))?;
    }
    settings.last_run = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let text = format!(
        "# temper saved config. Written automatically, root only (mode 0600).\n# Loaded on the next run. Command-line flags and explicit environment variables still win.\n{}",
        settings.to_state_toml()
    );
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    fs::write(&tmp, text.as_bytes())?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, &path)?;
    let _ = crate::sys::files::selinux_relabel(&path);
    Ok(())
}

#[allow(dead_code)]
pub fn write_state_to(path: &Path, settings: &Settings) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, settings.to_state_toml())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ENV: &[&str] = &[
        "TEMPER_CONFIG_URL",
        "TEMPER_STATE_FILE",
        "TEMPER_PRESET_NAME",
        "TEMPER_LAST_MODULES",
        "TEMPER_LAST_RUN",
        "TEMPER_LOG_FILE",
        "TEMPER_BACKUP_DIR",
        "TEMPER_MODULES",
        "TEMPER_DRY_RUN",
        "TEMPER_VERBOSE",
        "TEMPER_EXTRA_PACKAGES",
        "TEMPER_PROXY_URL",
        "TEMPER_PROXY_ENABLED",
        "TEMPER_NO_PROXY",
        "TEMPER_PROXY_SCOPE",
        "TEMPER_PROXY_REMOVE",
        "TEMPER_PROXY_APT",
        "TEMPER_PROXY_DNF",
        "TEMPER_PROXY_ENV",
        "TEMPER_PROXY_CONTAINERS",
        "TEMPER_PROXY_PROXYCHAINS",
        "TEMPER_PROXYCHAINS_CONF",
        "TEMPER_UPDATE",
        "TEMPER_AUTO_UPDATE_CHECK",
        "TEMPER_DISTRO_UPGRADE",
        "TEMPER_CLEANUP",
        "TEMPER_TIMEZONE",
        "TEMPER_NTP",
        "TEMPER_HOSTNAME",
        "TEMPER_LOCALE",
        "TEMPER_QEMU_AGENT",
        "TEMPER_PACKAGES",
        "TEMPER_INSTALL_LSD",
        "TEMPER_LSD_VERSION",
        "TEMPER_LSD_CONFIG_PATH",
        "TEMPER_LSD_CUSTOM_CONFIG",
        "TEMPER_INSTALL_ALIASES",
        "TEMPER_ALIASES_FILE",
        "TEMPER_ZRAM",
        "TEMPER_ZRAM_SIZE",
        "TEMPER_ZRAM_ALGO",
        "TEMPER_ZRAM_PRIORITY",
        "TEMPER_ZRAM_METHOD",
        "TEMPER_SWAPFILE",
        "TEMPER_SWAPFILE_SIZE",
        "TEMPER_SWAPFILE_PATH",
        "TEMPER_SWAPFILE_PRIORITY",
        "TEMPER_TUNED",
        "TEMPER_TUNED_PROFILE",
        "TEMPER_TUNED_BASE_PROFILE",
        "TEMPER_BBR",
        "TEMPER_SOMAXCONN",
        "TEMPER_NETDEV_MAX_BACKLOG",
        "TEMPER_TCP_MAX_SYN_BACKLOG",
        "TEMPER_TCP_FASTOPEN",
        "TEMPER_TCP_TW_REUSE",
        "TEMPER_RP_FILTER",
        "TEMPER_INOTIFY_WATCHES",
        "TEMPER_INOTIFY_INSTANCES",
        "TEMPER_FILE_MAX",
        "TEMPER_SWAPPINESS_ZRAM",
        "TEMPER_SWAPPINESS_DISK",
        "TEMPER_VFS_CACHE_PRESSURE",
        "TEMPER_DIRTY_BACKGROUND_RATIO",
        "TEMPER_DIRTY_RATIO",
        "TEMPER_SYSTEMD",
        "TEMPER_JOURNALD_STORAGE",
        "TEMPER_JOURNALD_SYSTEM_MAX_USE",
        "TEMPER_JOURNALD_RUNTIME_MAX_USE",
        "TEMPER_JOURNALD_MAX_RETENTION",
        "TEMPER_JOURNALD_COMPRESS",
        "TEMPER_JOURNALD_RATE_LIMIT_INTERVAL",
        "TEMPER_JOURNALD_RATE_LIMIT_BURST",
        "TEMPER_STOP_TIMEOUT",
        "TEMPER_SYSTEM_NOFILE",
        "TEMPER_USER_NOFILE",
        "TEMPER_LIMITS_NOFILE",
        "TEMPER_TARGET_USER",
        "TEMPER_ADMIN_PASSWORD",
        "TEMPER_SUDO_GROUP",
        "TEMPER_SUDO_NOPASSWD",
        "TEMPER_SSH_PUBKEY",
        "TEMPER_SSH_KEY_FILE",
        "TEMPER_SSH_KEY_URL",
        "TEMPER_SSH_IMPORT_ROOT_KEYS",
        "TEMPER_SSH_KEY_TARGET_USER",
        "TEMPER_SSH_HARDEN",
        "TEMPER_SSH_PORT",
        "TEMPER_PERMIT_ROOT_LOGIN",
        "TEMPER_SSH_PASSWORD_AUTH",
        "TEMPER_SSH_ALLOW_TCP_FORWARDING",
        "TEMPER_SSH_ALLOW_AGENT_FORWARDING",
        "TEMPER_SSH_X11_FORWARDING",
        "TEMPER_SSH_MAX_AUTH_TRIES",
        "TEMPER_SSH_LOGIN_GRACE_TIME",
        "TEMPER_SSH_CLIENT_ALIVE_INTERVAL",
        "TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX",
        "TEMPER_SSH_PERMIT_EMPTY_PASSWORDS",
        "TEMPER_SSH_ROLLBACK",
        "TEMPER_SSH_ROLLBACK_TIMEOUT",
        "TEMPER_SSH_ROLLBACK_AUTO_DISARM",
        "TEMPER_SSH_PENALTY_EXEMPT",
        "TEMPER_FIREWALL",
        "TEMPER_FIREWALL_PORTS",
        "TEMPER_FIREWALL_DOCKER_PROTECT",
        "TEMPER_FAIL2BAN",
        "TEMPER_FAIL2BAN_BACKEND",
        "TEMPER_FAIL2BAN_BANACTION",
        "TEMPER_FAIL2BAN_BANTIME",
        "TEMPER_FAIL2BAN_FINDTIME",
        "TEMPER_FAIL2BAN_MAXRETRY",
        "TEMPER_FAIL2BAN_IGNOREIP",
        "TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT",
        "TEMPER_UNATTENDED_UPGRADES",
        "TEMPER_UNATTENDED_AUTO_REBOOT",
        "TEMPER_UNATTENDED_REBOOT_TIME",
        "TEMPER_EPEL_ON_RHEL",
        "TEMPER_CONTAINER_RUNTIME",
        "TEMPER_DOCKER_REPO",
        "TEMPER_PODMAN_REPO",
        "TEMPER_COMPOSE_SOURCE",
        "TEMPER_DOCKER_GROUP",
        "TEMPER_DOCKER_LOG_MAX_SIZE",
        "TEMPER_DOCKER_LOG_MAX_FILE",
        "TEMPER_DOCKER_LIVE_RESTORE",
        "TEMPER_DOCKER_USERLAND_PROXY",
        "TEMPER_COMPOSE_VERSION",
        "TEMPER_PODMAN_LINGER",
        "TEMPER_PODMAN_DOCKER_SOCKET",
        "TEMPER_PODMAN_UNPRIVILEGED_PORTS",
        "TEMPER_PODMAN_PASTA",
        "TEMPER_REGISTRY_MIRROR",
        "TEMPER_REGISTRY_MIRROR_INSECURE",
    ];

    #[test]
    fn every_default_env_is_defined() {
        for env in ALL_ENV {
            assert!(
                Settings::field_name(env).is_some(),
                "missing field for {}",
                env
            );
        }
        assert_eq!(Settings::all_meta().len(), ALL_ENV.len());
    }

    #[test]
    fn auto_update_check_defaults_on_and_toggles_off() {
        let mut s = Settings::default();
        assert_eq!(s.auto_update_check, "1");
        assert_eq!(s.get("auto_update_check"), "1");
        assert_eq!(s.get("TEMPER_AUTO_UPDATE_CHECK"), "1");
        s.set("auto_update_check", "0");
        assert_eq!(s.auto_update_check, "0");
        assert!(s.set_by_key("TEMPER_AUTO_UPDATE_CHECK", "1".into()));
        assert_eq!(s.auto_update_check, "1");
    }

    #[test]
    fn lsd_custom_config_defaults_on_and_toggles_off() {
        let mut s = Settings::default();
        assert_eq!(s.lsd_custom_config, "1");
        assert!(s.set_by_key("TEMPER_LSD_CUSTOM_CONFIG", "0".into()));
        assert_eq!(s.lsd_custom_config, "0");
        assert_eq!(s.get("TEMPER_LSD_CUSTOM_CONFIG"), "0");
        // Legacy lsd keys still parse silently for older configs/presets.
        assert!(s.set_by_key("TEMPER_LSD_VERSION", "v1.0.0".into()));
        assert!(s.set_by_key("TEMPER_LSD_CONFIG_PATH", "/etc/lsd/config.yaml".into()));
        assert!(s.set_by_key("TEMPER_INSTALL_LSD", "1".into()));
    }

    #[test]
    fn state_excludes_secrets() {
        let s = Settings {
            admin_password: "hunter2".into(),
            ssh_pubkey: "ssh-ed25519 AAAA test".into(),
            proxy_url: "http://1.2.3.4:8080".into(),
            proxy_enabled: "0".into(),
            ..Default::default()
        };
        let out = s.to_state_toml();
        assert!(!out.contains("hunter2"));
        assert!(!out.contains("ssh-ed25519"));
        assert!(out.contains("proxy_url"));
        assert!(out.contains("proxy_enabled"));
    }

    #[test]
    fn roundtrip_state_load() {
        let s = Settings {
            proxy_url: "socks5://u:p@1.2.3.4:1080".into(),
            proxy_enabled: "0".into(),
            ssh_port: "2222".into(),
            ..Default::default()
        };
        let text = s.to_state_toml();
        let mut t = Settings::default();
        let n = t.load_toml(&text).unwrap();
        assert!(n > 100);
        assert_eq!(t.proxy_url, s.proxy_url);
        assert_eq!(t.proxy_enabled, "0");
        assert_eq!(t.ssh_port, "2222");
    }

    #[test]
    fn shell_kv_supports_multiline_and_quotes() {
        let map = parse_shell_kv(
            "TEMPER_PROXY_URL='http://u:p@1.2.3.4:8080'\n# comment\nexport TEMPER_SSH_PUBKEY=\"ssh-rsa AAAA\nsecond line\"\nTEMPER_SSH_PORT=2222 # port\n",
        );
        assert_eq!(
            map.get("TEMPER_PROXY_URL").unwrap(),
            "http://u:p@1.2.3.4:8080"
        );
        assert_eq!(
            map.get("TEMPER_SSH_PUBKEY").unwrap(),
            "ssh-rsa AAAA\nsecond line"
        );
        assert_eq!(map.get("TEMPER_SSH_PORT").unwrap(), "2222");
    }

    #[test]
    fn config_source_does_not_silently_enable_saved_proxy() {
        let mut s = Settings {
            proxy_url: "http://1.1.1.1:8080".into(),
            proxy_enabled: "0".into(),
            ..Default::default()
        };
        let saved = Settings {
            proxy_enabled: "0".into(),
            ..Default::default()
        };
        let toml = saved.to_state_toml();
        s.load_toml(&toml).unwrap();
        assert!(!s.flag("TEMPER_PROXY_ENABLED"));
        let mut snap = BTreeMap::new();
        snap.insert(
            "TEMPER_PROXY_URL".to_string(),
            "http://2.2.2.2:3128".to_string(),
        );
        apply_explicit_env(&mut s, &snap);
        assert!(s.flag("TEMPER_PROXY_ENABLED"));
    }

    #[test]
    fn explicit_env_overrides_state_and_config() {
        let mut saved_settings = Settings::default();
        saved_settings
            .load_toml(
                "proxy_url = \"http://saved:8080\"\nproxy_enabled = \"0\"\nssh_port = \"2200\"\n",
            )
            .unwrap();
        let mut loaded = Settings::default();
        loaded.load_toml(&saved_settings.to_state_toml()).unwrap();
        let mut snapshot = BTreeMap::new();
        snapshot.insert("TEMPER_SSH_PORT".to_string(), "2222".to_string());
        snapshot.insert(
            "TEMPER_PROXY_URL".to_string(),
            "http://env:3128".to_string(),
        );
        config_precedence_probe(
            &mut loaded,
            &snapshot,
            "ssh_port = \"2000\"\nproxy_url = \"http://cfg:9999\"\n",
        );
        assert_eq!(loaded.ssh_port, "2222");
        assert_eq!(loaded.proxy_url, "http://env:3128");
        assert!(loaded.flag("TEMPER_PROXY_ENABLED"));
    }

    fn config_precedence_probe(
        settings: &mut Settings,
        snapshot: &BTreeMap<String, String>,
        config: &str,
    ) {
        parse_config_text(config, settings).unwrap();
        apply_explicit_env(settings, snapshot);
    }

    #[test]
    fn state_keeps_last_modules_and_run_but_not_secrets() {
        let s = Settings {
            last_modules: "system,ssh".into(),
            last_run: "2026-01-01T00:00:00Z".into(),
            admin_password: "pw".into(),
            ssh_pubkey: "ssh-ed25519 AAAA".into(),
            ..Default::default()
        };
        let out = s.to_state_toml();
        assert!(out.contains("last_modules"));
        assert!(out.contains("last_run"));
        assert!(!out.contains("admin_password"));
        assert!(!out.contains("ssh_pubkey"));
        assert!(!out.contains("pw"));
    }

    #[test]
    fn parse_toml_config_and_dotted() {
        let mut s = Settings::default();
        let n = parse_config_text(
            "[proxy]\nproxy_url = \"http://1.2.3.4:8080\"\nproxy_enabled = \"1\"\n",
            &mut s,
        )
        .unwrap();
        assert!(n >= 1);
        assert_eq!(s.proxy_url, "http://1.2.3.4:8080");
    }

    #[test]
    fn target_user_env_primary_and_legacy_alias() {
        let mut s = Settings::default();
        assert!(s.set_by_key("TEMPER_TARGET_USER", "primary".into()));
        assert_eq!(s.admin_user, "primary");
        assert!(s.set_by_key("target_user", "alias".into()));
        assert_eq!(s.admin_user, "alias");
        assert!(s.set_by_key("TEMPER_ADMIN_USER", "legacy".into()));
        assert_eq!(s.admin_user, "legacy");
        assert_eq!(s.get_by_key("target_user"), Some("legacy"));
        assert_eq!(s.get("target_user"), "legacy");
        assert_eq!(s.get_by_key("TEMPER_TARGET_USER"), Some("legacy"));
        assert_eq!(
            Settings::field_name("TEMPER_ADMIN_USER"),
            Some("admin_user")
        );
        assert_eq!(
            Settings::field_name("TEMPER_TARGET_USER"),
            Some("admin_user")
        );
        assert_eq!(Settings::field_name("target_user"), Some("admin_user"));

        let mut dotted = Settings::default();
        assert!(dotted.set_dotted("target_user", "dot".into()));
        assert_eq!(dotted.admin_user, "dot");
        assert!(dotted.set_dotted("ssh.admin_user", "dotted".into()));
        assert_eq!(dotted.admin_user, "dotted");

        // Existing saved configs carry the admin_user field name.
        let mut saved = Settings::default();
        saved.load_toml("admin_user = \"saved\"\n").unwrap();
        assert_eq!(saved.admin_user, "saved");

        // TEMPER_TARGET_USER wins when both env names are set.
        let mut map = BTreeMap::new();
        map.insert("TEMPER_ADMIN_USER".to_string(), "legacy".to_string());
        map.insert("TEMPER_TARGET_USER".to_string(), "primary".to_string());
        let mut both = Settings::default();
        both.apply_kv_map(&map);
        assert_eq!(both.admin_user, "primary");
        both.admin_user.clear();
        apply_explicit_env(&mut both, &map);
        assert_eq!(both.admin_user, "primary");
        // Legacy fallback when only TEMPER_ADMIN_USER is set.
        let mut only = BTreeMap::new();
        only.insert("TEMPER_ADMIN_USER".to_string(), "old-admin".to_string());
        let mut legacy_only = Settings::default();
        apply_explicit_env(&mut legacy_only, &only);
        assert_eq!(legacy_only.admin_user, "old-admin");
        let mut parsed = Settings::default();
        parse_config_text("[ssh]\ntarget_user = \"deploy\"\n", &mut parsed).unwrap();
        assert_eq!(parsed.admin_user, "deploy");
    }

    #[test]
    fn preset_name_roundtrips_state_and_env_key() {
        let mut s = Settings::default();
        assert_eq!(s.preset_name, "");
        assert!(s.set_by_key("preset_name", "Fresh VPS Recommended".into()));
        assert_eq!(s.preset_name, "Fresh VPS Recommended");
        assert!(s.set_by_key("TEMPER_PRESET_NAME", "Docker Host".into()));
        assert_eq!(s.preset_name, "Docker Host");
        assert_eq!(s.get_by_key("TEMPER_PRESET_NAME"), Some("Docker Host"));
        let text = s.to_state_toml();
        assert!(text.contains("preset_name"));
        let mut loaded = Settings::default();
        let n = loaded.load_toml(&text).unwrap();
        assert!(n > 0);
        assert_eq!(loaded.preset_name, "Docker Host");
    }
}
