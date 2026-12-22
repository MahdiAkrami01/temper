// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{is_truthy, Settings};
use crate::sys::MODULE_ORDER;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumOption {
    pub value: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Enum(&'static [EnumOption]),
    SelectOrCustom(&'static [EnumOption]),
    Text,
    Password,
    MultilineText,
}

#[derive(Clone, Copy, Debug)]
pub struct SettingMeta {
    pub key: &'static str,
    pub env: &'static str,
    pub module: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub kind: SettingKind,
    pub hint: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct GroupMeta {
    pub module: &'static str,
    pub id: &'static str,
    pub title: &'static str,
    pub toggle_key: Option<&'static str>,
    pub show_if: Option<(&'static str, &'static [&'static str])>,
    pub dim_if: Option<(&'static str, &'static [&'static str])>,
    pub desc: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct ModuleInfo {
    pub key: &'static str,
    pub short: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
}

pub const MODULE_INFOS: &[ModuleInfo] = &[
    ModuleInfo {
        key: "proxy",
        short: "proxy",
        name: "Proxy",
        desc: "Proxy for APT, DNF, shell, containers and proxychains4.",
    },
    ModuleInfo {
        key: "system",
        short: "system",
        name: "System",
        desc: "Updates, timezone, NTP, hostname, locale and QEMU guest agent.",
    },
    ModuleInfo {
        key: "packages",
        short: "packages",
        name: "Packages & shell",
        desc: "Essential tools, optional lsd config and global aliases.",
    },
    ModuleInfo {
        key: "memory",
        short: "memory",
        name: "Memory",
        desc: "ZRAM compressed swap and an optional emergency disk swapfile.",
    },
    ModuleInfo {
        key: "tuned",
        short: "tuned",
        name: "Tuned",
        desc: "A tuned profile with TCP BBR/FQ and kernel network limits.",
    },
    ModuleInfo {
        key: "systemd",
        short: "systemd",
        name: "systemd",
        desc: "journald retention, manager timeouts and open-file limits.",
    },
    ModuleInfo {
        key: "ssh",
        short: "ssh",
        name: "SSH",
        desc: "Target user, sudo, SSH keys, hardening and auto-rollback safety guard.",
    },
    ModuleInfo {
        key: "security",
        short: "security",
        name: "Security",
        desc: "Firewall, fail2ban and automatic security updates.",
    },
    ModuleInfo {
        key: "containers",
        short: "containers",
        name: "Containers",
        desc: "Docker CE or Podman with the official Docker Compose binary.",
    },
];

pub fn module_info(key: &str) -> Option<&'static ModuleInfo> {
    MODULE_INFOS.iter().find(|m| m.key == key)
}

const fn opt(value: &'static str, label: &'static str, desc: &'static str) -> EnumOption {
    EnumOption { value, label, desc }
}

const PROXY_SCOPE_OPTS: &[EnumOption] = &[
    opt(
        "persistent",
        "persistent",
        "Write proxy configuration files to disk for all future sessions.",
    ),
    opt(
        "session",
        "session",
        "Export proxy environment variables for this run only.",
    ),
];
const QEMU_AGENT_OPTS: &[EnumOption] = &[
    opt(
        "auto",
        "auto",
        "Install only when KVM/QEMU/Proxmox is detected.",
    ),
    opt("yes", "yes", "Always install and start qemu-guest-agent."),
    opt("no", "no", "Never install qemu-guest-agent."),
];
const ZRAM_ALGO_OPTS: &[EnumOption] = &[
    opt(
        "zstd",
        "zstd",
        "Best compression ratio; recommended default.",
    ),
    opt("lz4", "lz4", "Fast compression with lower CPU use."),
    opt("lzo", "lzo", "Classic LZO compression."),
    opt("lzo-rle", "lzo-rle", "LZO with run-length encoding."),
    opt("lz4hc", "lz4hc", "High-compression LZ4 variant."),
    opt("deflate", "deflate", "Kernel deflate compression."),
    opt("842", "842", "IBM 842 compression where supported."),
];
const ZRAM_METHOD_OPTS: &[EnumOption] = &[
    opt(
        "auto",
        "auto",
        "Prefer zram-generator, then zram-tools, then native unit.",
    ),
    opt("generator", "generator", "Use systemd-zram-generator."),
    opt("zram-tools", "zram-tools", "Use Debian zram-tools."),
    opt("unit", "unit", "Use the native temper-zram.service unit."),
];
const TUNED_BASE_OPTS: &[EnumOption] = &[
    opt(
        "auto",
        "auto",
        "Pick virtual-guest on VMs, otherwise throughput-performance.",
    ),
    opt(
        "virtual-guest",
        "virtual-guest",
        "Tuned profile for virtual machines.",
    ),
    opt(
        "throughput-performance",
        "throughput-performance",
        "Tuned profile for bare-metal throughput.",
    ),
    opt(
        "balanced",
        "balanced",
        "Conservative balanced tuned profile.",
    ),
];
const JOURNALD_STORAGE_OPTS: &[EnumOption] = &[
    opt("persistent", "persistent", "Store the journal on disk."),
    opt("volatile", "volatile", "Keep the journal in memory only."),
    opt("auto", "auto", "Use systemd's automatic storage decision."),
];
const JOURNALD_COMPRESS_OPTS: &[EnumOption] = &[
    opt("yes", "yes", "Compress journal files."),
    opt("no", "no", "Store journal files uncompressed."),
];
const PERMIT_ROOT_LOGIN_OPTS: &[EnumOption] = &[
    opt(
        "prohibit-password",
        "prohibit-password",
        "Root may log in with keys only.",
    ),
    opt("no", "no", "Root may not log in over SSH."),
    opt("yes", "yes", "Root may log in with a password or key."),
];
const SSH_PASSWORD_AUTH_OPTS: &[EnumOption] = &[
    opt("yes", "yes", "Allow SSH password authentication."),
    opt("no", "no", "Require SSH keys only."),
];
const SSH_TCP_FORWARDING_OPTS: &[EnumOption] = &[
    opt("yes", "yes", "Allow local, remote and dynamic forwarding."),
    opt("local", "local", "Allow local (-L) forwarding only."),
    opt("remote", "remote", "Allow remote (-R) forwarding only."),
    opt("no", "no", "Disable TCP forwarding."),
];
const SSH_YES_NO_OPTS: &[EnumOption] =
    &[opt("yes", "yes", "Enabled."), opt("no", "no", "Disabled.")];
const SSH_ROLLBACK_OPTS: &[EnumOption] = &[
    opt(
        "auto",
        "auto",
        "Enabled in interactive mode, off in unattended runs.",
    ),
    opt("yes", "yes", "Always arm the temporary SSH rollback guard."),
    opt("no", "no", "Never arm the SSH rollback guard."),
];
const FAIL2BAN_BACKEND_OPTS: &[EnumOption] = &[
    opt(
        "systemd",
        "systemd",
        "Read logs from journald (recommended).",
    ),
    opt("auto", "auto", "Let fail2ban pick a backend."),
    opt("polling", "polling", "Poll log files."),
];
const FAIL2BAN_BANACTION_OPTS: &[EnumOption] = &[
    opt(
        "auto",
        "auto",
        "Use nftables when available, otherwise iptables.",
    ),
    opt(
        "nftables-multiport",
        "nftables-multiport",
        "Ban via nftables.",
    ),
    opt(
        "iptables-multiport",
        "iptables-multiport",
        "Ban via iptables.",
    ),
];
const FAIL2BAN_IGNORE_CLIENT_OPTS: &[EnumOption] = &[
    opt("auto", "auto", "Trust the current SSH client IP."),
    opt("yes", "yes", "Trust the current SSH client IP."),
    opt("no", "no", "Do not add the current SSH client IP."),
];
const CONTAINER_RUNTIME_OPTS: &[EnumOption] = &[
    opt("none", "none", "Do not install a container runtime."),
    opt(
        "docker",
        "docker",
        "Install Docker CE and the Compose plugin.",
    ),
    opt(
        "podman",
        "podman",
        "Install Podman and official Docker Compose.",
    ),
];
const DOCKER_REPO_OPTS: &[EnumOption] = &[
    opt("official", "official", "Use download.docker.com packages."),
    opt(
        "distro",
        "distro",
        "Use the distribution's Docker packages.",
    ),
];
const PASTA_OPTS: &[EnumOption] = &[
    opt(
        "auto",
        "auto",
        "Enable pasta when it is installed (recommended).",
    ),
    opt("yes", "yes", "Require pasta for rootless port forwarding."),
    opt(
        "no",
        "no",
        "Keep the rootless port forwarder at its default.",
    ),
];
const PODMAN_REPO_OPTS: &[EnumOption] = &[
    opt(
        "distro",
        "distro",
        "Use the distribution's Podman packages.",
    ),
    opt(
        "backports",
        "backports",
        "Use Debian backports when available.",
    ),
];
const COMPOSE_SOURCE_OPTS: &[EnumOption] = &[
    opt(
        "github",
        "github",
        "Download the verified official Compose binary.",
    ),
    opt(
        "distro",
        "distro",
        "Use the distribution's Compose package.",
    ),
];

const TIMEZONE_OPTS: &[EnumOption] = &[
    opt("", "[keep current]", "Keep the current value."),
    opt("UTC", "UTC", ""),
    opt("Asia/Tehran", "Asia/Tehran", ""),
    opt("Europe/Berlin", "Europe/Berlin", ""),
    opt("Europe/London", "Europe/London", ""),
    opt("America/New_York", "America/New_York", ""),
    opt("America/Los_Angeles", "America/Los_Angeles", ""),
    opt("Asia/Dubai", "Asia/Dubai", ""),
    opt("Asia/Singapore", "Asia/Singapore", ""),
];
const LOCALE_OPTS: &[EnumOption] = &[
    opt("", "[keep current]", "Keep the current value."),
    opt("en_US.UTF-8", "en_US.UTF-8", ""),
    opt("C.UTF-8", "C.UTF-8", ""),
    opt("en_GB.UTF-8", "en_GB.UTF-8", ""),
    opt("de_DE.UTF-8", "de_DE.UTF-8", ""),
];
const ZRAM_SIZE_OPTS: &[EnumOption] = &[
    opt("min(ram / 2, 4096)", "min(ram / 2, 4096)", ""),
    opt("ram / 2", "ram / 2", ""),
    opt("ram / 4", "ram / 4", ""),
    opt("ram", "ram", ""),
    opt("2048", "2048", ""),
    opt("4096", "4096", ""),
    opt("8192", "8192", ""),
];
const ZRAM_PRIORITY_OPTS: &[EnumOption] = &[
    opt("100", "100", ""),
    opt("200", "200", ""),
    opt("50", "50", ""),
];
const SWAPFILE_SIZE_OPTS: &[EnumOption] = &[
    opt("1G", "1G", ""),
    opt("2G", "2G", ""),
    opt("4G", "4G", ""),
    opt("8G", "8G", ""),
    opt("512M", "512M", ""),
];
const SWAPFILE_PRIORITY_OPTS: &[EnumOption] =
    &[opt("10", "10", ""), opt("0", "0", ""), opt("-2", "-2", "")];
const SOMAXCONN_OPTS: &[EnumOption] = &[
    opt("4096", "4096", ""),
    opt("8192", "8192", ""),
    opt("16384", "16384", ""),
    opt("32768", "32768", ""),
    opt("65535", "65535", ""),
];
const NETDEV_MAX_BACKLOG_OPTS: &[EnumOption] = &[
    opt("16384", "16384", ""),
    opt("4096", "4096", ""),
    opt("32768", "32768", ""),
    opt("65535", "65535", ""),
];
const TCP_MAX_SYN_BACKLOG_OPTS: &[EnumOption] = &[
    opt("8192", "8192", ""),
    opt("4096", "4096", ""),
    opt("16384", "16384", ""),
    opt("32768", "32768", ""),
];
const INOTIFY_WATCHES_OPTS: &[EnumOption] = &[
    opt("524288", "524288", ""),
    opt("262144", "262144", ""),
    opt("1048576", "1048576", ""),
];
const INOTIFY_INSTANCES_OPTS: &[EnumOption] = &[
    opt("1024", "1024", ""),
    opt("512", "512", ""),
    opt("2048", "2048", ""),
    opt("4096", "4096", ""),
];
const FILE_MAX_OPTS: &[EnumOption] = &[
    opt("2097152", "2097152", ""),
    opt("1048576", "1048576", ""),
    opt("4194304", "4194304", ""),
];
const SWAPPINESS_ZRAM_OPTS: &[EnumOption] = &[
    opt("100", "100", ""),
    opt("150", "150", ""),
    opt("180", "180", ""),
    opt("60", "60", ""),
];
const SWAPPINESS_DISK_OPTS: &[EnumOption] = &[
    opt("10", "10", ""),
    opt("1", "1", ""),
    opt("20", "20", ""),
    opt("60", "60", ""),
];
const VFS_CACHE_PRESSURE_OPTS: &[EnumOption] = &[
    opt("50", "50", ""),
    opt("100", "100", ""),
    opt("25", "25", ""),
];
const DIRTY_BACKGROUND_RATIO_OPTS: &[EnumOption] =
    &[opt("5", "5", ""), opt("3", "3", ""), opt("10", "10", "")];
const DIRTY_RATIO_OPTS: &[EnumOption] = &[
    opt("15", "15", ""),
    opt("10", "10", ""),
    opt("20", "20", ""),
];
const JOURNALD_SYSTEM_MAX_USE_OPTS: &[EnumOption] = &[
    opt("200M", "200M", ""),
    opt("500M", "500M", ""),
    opt("1G", "1G", ""),
    opt("2G", "2G", ""),
    opt("100M", "100M", ""),
];
const JOURNALD_RUNTIME_MAX_USE_OPTS: &[EnumOption] = &[
    opt("64M", "64M", ""),
    opt("128M", "128M", ""),
    opt("256M", "256M", ""),
    opt("32M", "32M", ""),
];
const JOURNALD_MAX_RETENTION_OPTS: &[EnumOption] = &[
    opt("2week", "2week", ""),
    opt("1month", "1month", ""),
    opt("90d", "90d", ""),
    opt("7d", "7d", ""),
];
const JOURNALD_RATE_LIMIT_INTERVAL_OPTS: &[EnumOption] = &[
    opt("30s", "30s", ""),
    opt("10s", "10s", ""),
    opt("60s", "60s", ""),
    opt("0", "0", ""),
];
const JOURNALD_RATE_LIMIT_BURST_OPTS: &[EnumOption] = &[
    opt("10000", "10000", ""),
    opt("5000", "5000", ""),
    opt("20000", "20000", ""),
    opt("0", "0", ""),
];
const STOP_TIMEOUT_OPTS: &[EnumOption] = &[
    opt("15s", "15s", ""),
    opt("10s", "10s", ""),
    opt("30s", "30s", ""),
    opt("60s", "60s", ""),
];
const SYSTEM_NOFILE_OPTS: &[EnumOption] = &[
    opt("65535", "65535", ""),
    opt("131072", "131072", ""),
    opt("262144", "262144", ""),
    opt("524288", "524288", ""),
    opt("1048576", "1048576", ""),
];
const USER_NOFILE_OPTS: &[EnumOption] = &[
    opt("65535", "65535", ""),
    opt("131072", "131072", ""),
    opt("262144", "262144", ""),
    opt("524288", "524288", ""),
    opt("1048576", "1048576", ""),
];
const LIMITS_NOFILE_OPTS: &[EnumOption] = &[
    opt("65535", "65535", ""),
    opt("131072", "131072", ""),
    opt("262144", "262144", ""),
    opt("524288", "524288", ""),
    opt("1048576", "1048576", ""),
];
const SUDO_GROUP_OPTS: &[EnumOption] = &[
    opt("auto", "auto", ""),
    opt("sudo", "sudo", ""),
    opt("wheel", "wheel", ""),
];
const SSH_PORT_OPTS: &[EnumOption] = &[
    opt("22", "22", ""),
    opt("2222", "2222", ""),
    opt("2200", "2200", ""),
    opt("22022", "22022", ""),
];
const SSH_MAX_AUTH_TRIES_OPTS: &[EnumOption] = &[
    opt("3", "3", ""),
    opt("4", "4", ""),
    opt("5", "5", ""),
    opt("6", "6", ""),
];
const SSH_LOGIN_GRACE_TIME_OPTS: &[EnumOption] = &[
    opt("30", "30", ""),
    opt("60", "60", ""),
    opt("120", "120", ""),
];
const SSH_CLIENT_ALIVE_INTERVAL_OPTS: &[EnumOption] = &[
    opt("300", "300", ""),
    opt("60", "60", ""),
    opt("120", "120", ""),
    opt("0", "0", ""),
];
const SSH_CLIENT_ALIVE_COUNT_MAX_OPTS: &[EnumOption] =
    &[opt("2", "2", ""), opt("3", "3", ""), opt("5", "5", "")];
const SSH_ROLLBACK_TIMEOUT_OPTS: &[EnumOption] = &[
    opt("120", "120", ""),
    opt("60", "60", ""),
    opt("180", "180", ""),
    opt("300", "300", ""),
];
const SSH_PENALTY_EXEMPT_OPTS: &[EnumOption] = &[opt("auto", "auto", ""), opt("none", "none", "")];
const FAIL2BAN_BANTIME_OPTS: &[EnumOption] = &[
    opt("1h", "1h", ""),
    opt("30m", "30m", ""),
    opt("6h", "6h", ""),
    opt("24h", "24h", ""),
    opt("1w", "1w", ""),
];
const FAIL2BAN_FINDTIME_OPTS: &[EnumOption] = &[
    opt("10m", "10m", ""),
    opt("5m", "5m", ""),
    opt("15m", "15m", ""),
    opt("30m", "30m", ""),
    opt("1h", "1h", ""),
];
const FAIL2BAN_MAXRETRY_OPTS: &[EnumOption] = &[
    opt("5", "5", ""),
    opt("3", "3", ""),
    opt("4", "4", ""),
    opt("6", "6", ""),
    opt("10", "10", ""),
];
const UNATTENDED_REBOOT_TIME_OPTS: &[EnumOption] = &[
    opt("02:00", "02:00", ""),
    opt("03:00", "03:00", ""),
    opt("03:30", "03:30", ""),
    opt("04:00", "04:00", ""),
    opt("05:00", "05:00", ""),
];
const DOCKER_LOG_MAX_SIZE_OPTS: &[EnumOption] = &[
    opt("10m", "10m", ""),
    opt("20m", "20m", ""),
    opt("50m", "50m", ""),
    opt("100m", "100m", ""),
];
const DOCKER_LOG_MAX_FILE_OPTS: &[EnumOption] =
    &[opt("3", "3", ""), opt("5", "5", ""), opt("10", "10", "")];
const REGISTRY_MIRROR_OPTS: &[EnumOption] = &[
    opt("", "[none]", ""),
    opt("docker.arvancloud.ir", "docker.arvancloud.ir", ""),
    opt("focker.ir", "focker.ir", ""),
    opt("mirror.gcr.io", "mirror.gcr.io", ""),
];
const COMPOSE_VERSION_OPTS: &[EnumOption] = &[opt("latest", "latest", "")];
const TCP_FASTOPEN_OPTS: &[EnumOption] = &[
    opt("3", "3", ""),
    opt("1", "1", ""),
    opt("2", "2", ""),
    opt("0", "0", ""),
];
const TCP_TW_REUSE_OPTS: &[EnumOption] = &[
    opt("2", "2", "Loopback only (Linux 4.12+ default)"),
    opt("1", "1", ""),
    opt("0", "0", ""),
];
const RP_FILTER_OPTS: &[EnumOption] = &[opt("2", "2", ""), opt("1", "1", ""), opt("0", "0", "")];

const ONLY_PERSISTENT: &[&str] = &["persistent"];
const ONLY_ON: &[&str] = &["1", "true", "yes", "on"];
const ONLY_DOCKER: &[&str] = &["docker"];
const ONLY_PODMAN: &[&str] = &["podman"];

const fn g(
    module: &'static str,
    id: &'static str,
    title: &'static str,
    toggle_key: Option<&'static str>,
    show_if: Option<(&'static str, &'static [&'static str])>,
    dim_if: Option<(&'static str, &'static [&'static str])>,
    desc: &'static str,
) -> GroupMeta {
    GroupMeta {
        module,
        id,
        title,
        toggle_key,
        show_if,
        dim_if,
        desc,
    }
}

pub const GROUPS: &[GroupMeta] = &[
    g(
        "proxy",
        "proxy_main",
        "",
        None,
        None,
        None,
        "Proxy configuration and immediate switch.",
    ),
    g(
        "proxy",
        "proxy_targets",
        "Persistent targets",
        None,
        None,
        Some(("proxy_scope", ONLY_PERSISTENT)),
        "Targets updated when the proxy scope is persistent.",
    ),
    g(
        "system",
        "system_updates",
        "Updates",
        Some("update"),
        None,
        None,
        "Package update and cleanup behaviour.",
    ),
    g(
        "system",
        "system_identity",
        "Identity & Time",
        None,
        None,
        None,
        "Timezone, NTP, hostname and locale.",
    ),
    g(
        "system",
        "system_virt",
        "Virtualization",
        None,
        None,
        None,
        "QEMU guest agent integration.",
    ),
    g(
        "packages",
        "packages_packages",
        "Packages",
        None,
        None,
        None,
        "Essential and extra command-line tools.",
    ),
    g(
        "packages",
        "packages_aliases",
        "Aliases",
        Some("install_aliases"),
        None,
        None,
        "Global shell aliases and zsh hook.",
    ),
    g(
        "memory",
        "memory_zram",
        "ZRAM swap",
        Some("zram"),
        None,
        None,
        "Compressed RAM swap configuration.",
    ),
    g(
        "memory",
        "memory_swap",
        "Disk swapfile",
        Some("swapfile"),
        None,
        None,
        "Optional emergency disk swapfile.",
    ),
    g(
        "tuned",
        "tuned_tuned",
        "Tuned profile",
        Some("tuned"),
        None,
        None,
        "Tuned profile selection and activation.",
    ),
    g(
        "tuned",
        "tuned_network",
        "BBR & Network",
        Some("bbr"),
        None,
        None,
        "TCP congestion control and network backlog.",
    ),
    g(
        "tuned",
        "tuned_limits",
        "Kernel limits & VM",
        None,
        None,
        None,
        "Inotify, file descriptors and VM tuning.",
    ),
    g(
        "systemd",
        "systemd_main",
        "",
        None,
        None,
        None,
        "Enable the systemd configuration module.",
    ),
    g(
        "systemd",
        "systemd_journald",
        "journald",
        None,
        None,
        Some(("systemd", ONLY_ON)),
        "Journald storage, retention and rate limits.",
    ),
    g(
        "systemd",
        "systemd_manager",
        "Manager",
        None,
        None,
        Some(("systemd", ONLY_ON)),
        "Systemd manager stop timeout.",
    ),
    g(
        "systemd",
        "systemd_limits",
        "Limits",
        None,
        None,
        Some(("systemd", ONLY_ON)),
        "Systemd and PAM open-file limits.",
    ),
    g(
        "ssh",
        "ssh_admin",
        "Target user",
        None,
        None,
        None,
        "Global target account for user-scoped settings and sudo rule.",
    ),
    g(
        "ssh",
        "ssh_keys",
        "SSH keys",
        None,
        None,
        None,
        "Public keys accepted for SSH login.",
    ),
    g(
        "ssh",
        "ssh_harden",
        "SSH hardening",
        Some("ssh_harden"),
        None,
        None,
        "Hardening drop-in for sshd.",
    ),
    g(
        "ssh",
        "ssh_rollback",
        "Auto-rollback safety guard",
        None,
        None,
        None,
        "Temporary dead-man's switch for SSH changes.",
    ),
    g(
        "security",
        "security_firewall",
        "Firewall",
        Some("firewall"),
        None,
        None,
        "UFW or firewalld inbound policy.",
    ),
    g(
        "security",
        "security_fail2ban",
        "fail2ban",
        Some("fail2ban"),
        None,
        None,
        "SSH brute-force protection.",
    ),
    g(
        "security",
        "security_updates",
        "Auto security updates",
        Some("unattended_upgrades"),
        None,
        None,
        "Security-only automatic updates.",
    ),
    g(
        "security",
        "security_epel",
        "",
        None,
        None,
        None,
        "Extra repositories.",
    ),
    g(
        "containers",
        "containers_main",
        "",
        None,
        None,
        None,
        "Container runtime choice.",
    ),
    g(
        "containers",
        "containers_docker",
        "Docker settings",
        None,
        Some(("container_runtime", ONLY_DOCKER)),
        None,
        "Settings for Docker CE.",
    ),
    g(
        "containers",
        "containers_podman",
        "Podman settings",
        None,
        Some(("container_runtime", ONLY_PODMAN)),
        None,
        "Settings for Podman and Compose.",
    ),
    g(
        "runtime",
        "runtime_main",
        "",
        None,
        None,
        None,
        "Global runtime paths and flags.",
    ),
];

#[allow(clippy::too_many_arguments)]
const fn m(
    key: &'static str,
    env: &'static str,
    module: &'static str,
    group: &'static str,
    label: &'static str,
    desc: &'static str,
    kind: SettingKind,
    hint: &'static str,
) -> SettingMeta {
    SettingMeta {
        key,
        env,
        module,
        group,
        label,
        desc,
        kind,
        hint,
    }
}

const BOOL: SettingKind = SettingKind::Bool;
const TEXT: SettingKind = SettingKind::Text;
const PASSWORD: SettingKind = SettingKind::Password;
const MULTILINE: SettingKind = SettingKind::MultilineText;

pub const METAS: &[SettingMeta] = &[
    // runtime
    m(
        "config_url",
        "TEMPER_CONFIG_URL",
        "runtime",
        "runtime_main",
        "Config URL",
        "Default config file URL or path loaded at startup.",
        TEXT,
        "Example: https://config.example.com/web.conf",
    ),
    m(
        "state_file",
        "TEMPER_STATE_FILE",
        "runtime",
        "runtime_main",
        "State file",
        "Saved config path (mode 0600).",
        TEXT,
        "Default: /etc/temper/config.toml",
    ),
    m(
        "preset_name",
        "TEMPER_PRESET_NAME",
        "runtime",
        "runtime_main",
        "Preset",
        "Name of the preset last applied in the TUI (shown in the header and --health).",
        TEXT,
        "Example: Fresh VPS Recommended",
    ),
    m(
        "last_modules",
        "TEMPER_LAST_MODULES",
        "runtime",
        "runtime_main",
        "Last modules",
        "Modules selected on the last run.",
        TEXT,
        "Comma-separated module names",
    ),
    m(
        "last_run",
        "TEMPER_LAST_RUN",
        "runtime",
        "runtime_main",
        "Last run",
        "UTC timestamp of the last saved run.",
        TEXT,
        "ISO-8601 UTC timestamp",
    ),
    m(
        "log_file",
        "TEMPER_LOG_FILE",
        "runtime",
        "runtime_main",
        "Log file",
        "Full log path (dry-run uses a temp file).",
        TEXT,
        "Default: /var/log/temper.log",
    ),
    m(
        "backup_dir",
        "TEMPER_BACKUP_DIR",
        "runtime",
        "runtime_main",
        "Backup directory",
        "Parent directory for temper backup folders.",
        TEXT,
        "Default: /var/backups",
    ),
    m(
        "modules",
        "TEMPER_MODULES",
        "runtime",
        "runtime_main",
        "Unattended modules",
        "Modules selected for --unattended runs.",
        TEXT,
        "all or comma-separated names",
    ),
    m(
        "dry_run",
        "TEMPER_DRY_RUN",
        "runtime",
        "runtime_main",
        "Dry run",
        "Preview changes without modifying the system.",
        BOOL,
        "1/0",
    ),
    m(
        "verbose",
        "TEMPER_VERBOSE",
        "runtime",
        "runtime_main",
        "Verbose",
        "Print debug log lines.",
        BOOL,
        "1/0",
    ),
    // proxy
    m(
        "proxy_enabled",
        "TEMPER_PROXY_ENABLED",
        "proxy",
        "proxy_main",
        "Proxy enabled",
        "Toggle the saved proxy switch.",
        BOOL,
        "1/0",
    ),
    m(
        "proxy_url",
        "TEMPER_PROXY_URL",
        "proxy",
        "proxy_main",
        "Proxy URL",
        "http://, https://, socks5:// or socks5h:// URL with optional user:pass@.",
        TEXT,
        "Example: socks5h://user:pass@host:1080",
    ),
    m(
        "proxy_scope",
        "TEMPER_PROXY_SCOPE",
        "proxy",
        "proxy_main",
        "Scope",
        "Persist proxy files to disk or export environment for this run only.",
        SettingKind::Enum(PROXY_SCOPE_OPTS),
        "persistent | session",
    ),
    m(
        "no_proxy",
        "TEMPER_NO_PROXY",
        "proxy",
        "proxy_main",
        "no_proxy list",
        "Comma-separated hosts and networks that bypass the proxy.",
        TEXT,
        "Comma-separated hosts/CIDRs",
    ),
    m(
        "proxy_remove",
        "TEMPER_PROXY_REMOVE",
        "proxy",
        "proxy_main",
        "Remove managed proxy",
        "Remove all temper-managed proxy configuration.",
        BOOL,
        "1/0",
    ),
    m(
        "proxy_apt",
        "TEMPER_PROXY_APT",
        "proxy",
        "proxy_targets",
        "APT",
        "Write /etc/apt/apt.conf.d/99proxy on Debian family systems.",
        BOOL,
        "1/0",
    ),
    m(
        "proxy_dnf",
        "TEMPER_PROXY_DNF",
        "proxy",
        "proxy_targets",
        "DNF",
        "Update proxy keys in /etc/dnf/dnf.conf [main] on RedHat family systems.",
        BOOL,
        "1/0",
    ),
    m(
        "proxy_env",
        "TEMPER_PROXY_ENV",
        "proxy",
        "proxy_targets",
        "Shell env",
        "Write /etc/profile.d/99-temper-proxy.sh.",
        BOOL,
        "1/0",
    ),
    m(
        "proxy_containers",
        "TEMPER_PROXY_CONTAINERS",
        "proxy",
        "proxy_targets",
        "Containers",
        "Configure Docker drop-in or Podman containers.conf proxy environment.",
        BOOL,
        "1/0",
    ),
    m(
        "proxy_proxychains",
        "TEMPER_PROXY_PROXYCHAINS",
        "proxy",
        "proxy_targets",
        "proxychains4",
        "Install and configure proxychains4 from the proxy URL.",
        BOOL,
        "1/0",
    ),
    m(
        "proxychains_conf",
        "TEMPER_PROXYCHAINS_CONF",
        "proxy",
        "proxy_targets",
        "proxychains conf",
        "Override the proxychains configuration path.",
        TEXT,
        "auto or absolute path",
    ),
    // system
    m(
        "update",
        "TEMPER_UPDATE",
        "system",
        "system_updates",
        "Apply updates",
        "Run distribution package updates and cleanup.",
        BOOL,
        "1/0",
    ),
    m(
        "distro_upgrade",
        "TEMPER_DISTRO_UPGRADE",
        "system",
        "system_updates",
        "Smart distro upgrade",
        "Use full-upgrade or distro-sync instead of the safe upgrade.",
        BOOL,
        "1/0",
    ),
    m(
        "cleanup",
        "TEMPER_CLEANUP",
        "system",
        "system_updates",
        "Cleanup",
        "Remove orphaned packages and clean package caches.",
        BOOL,
        "1/0",
    ),
    m(
        "auto_update_check",
        "TEMPER_AUTO_UPDATE_CHECK",
        "system",
        "system_updates",
        "Auto update check",
        "Check GitHub releases for a newer temper version on startup.",
        BOOL,
        "1/0",
    ),
    m(
        "timezone",
        "TEMPER_TIMEZONE",
        "system",
        "system_identity",
        "Timezone",
        "IANA timezone to configure; empty keeps the current timezone.",
        SettingKind::SelectOrCustom(TIMEZONE_OPTS),
        "Example: UTC or Europe/Berlin",
    ),
    m(
        "ntp",
        "TEMPER_NTP",
        "system",
        "system_identity",
        "NTP",
        "Enable time synchronization using chrony or systemd-timesyncd.",
        BOOL,
        "1/0",
    ),
    m(
        "hostname",
        "TEMPER_HOSTNAME",
        "system",
        "system_identity",
        "Hostname",
        "Hostname to set and map to 127.0.1.1 in /etc/hosts.",
        TEXT,
        "Empty keeps current hostname",
    ),
    m(
        "locale",
        "TEMPER_LOCALE",
        "system",
        "system_identity",
        "Locale",
        "UTF-8 locale to generate and configure; empty skips.",
        SettingKind::SelectOrCustom(LOCALE_OPTS),
        "Example: en_US.UTF-8",
    ),
    m(
        "qemu_agent",
        "TEMPER_QEMU_AGENT",
        "system",
        "system_virt",
        "QEMU guest agent",
        "Install qemu-guest-agent on KVM/QEMU/Proxmox or force on/off.",
        SettingKind::Enum(QEMU_AGENT_OPTS),
        "auto | yes | no",
    ),
    // packages
    m(
        "packages",
        "TEMPER_PACKAGES",
        "packages",
        "packages_packages",
        "Packages",
        "Comma-separated essential package list (names mapped per distro).",
        TEXT,
        "Comma-separated package names",
    ),
    m(
        "extra_packages",
        "TEMPER_EXTRA_PACKAGES",
        "packages",
        "packages_packages",
        "Extra packages",
        "Extra packages appended to the essentials list.",
        TEXT,
        "Space/comma-separated package names",
    ),
    m(
        "lsd_custom_config",
        "TEMPER_LSD_CUSTOM_CONFIG",
        "packages",
        "packages_aliases",
        "Custom lsd config",
        "Deploy temper's default config.yaml when lsd is selected in Packages",
        BOOL,
        "1/0",
    ),
    m(
        "install_aliases",
        "TEMPER_INSTALL_ALIASES",
        "packages",
        "packages_aliases",
        "Install aliases",
        "Deploy global aliases and zsh source hook.",
        BOOL,
        "1/0",
    ),
    m(
        "aliases_file",
        "TEMPER_ALIASES_FILE",
        "packages",
        "packages_aliases",
        "Aliases file",
        "Path for the global shell aliases file.",
        TEXT,
        "Default: /etc/profile.d/aliases.sh",
    ),
    // memory
    m(
        "zram",
        "TEMPER_ZRAM",
        "memory",
        "memory_zram",
        "ZRAM swap",
        "Enable compressed ZRAM swap.",
        BOOL,
        "1/0",
    ),
    m(
        "zram_size",
        "TEMPER_ZRAM_SIZE",
        "memory",
        "memory_zram",
        "Size",
        "MiB number or formula: ram, ram / N, min(ram / N, M).",
        SettingKind::SelectOrCustom(ZRAM_SIZE_OPTS),
        "Default: min(ram / 2, 4096)",
    ),
    m(
        "zram_algo",
        "TEMPER_ZRAM_ALGO",
        "memory",
        "memory_zram",
        "Compression",
        "Kernel zram compression algorithm.",
        SettingKind::Enum(ZRAM_ALGO_OPTS),
        "zstd | lz4 | lzo | lzo-rle | ...",
    ),
    m(
        "zram_priority",
        "TEMPER_ZRAM_PRIORITY",
        "memory",
        "memory_zram",
        "Priority",
        "ZRAM swap priority (1-65535).",
        SettingKind::SelectOrCustom(ZRAM_PRIORITY_OPTS),
        "Numeric port range 1-65535",
    ),
    m(
        "zram_method",
        "TEMPER_ZRAM_METHOD",
        "memory",
        "memory_zram",
        "Method",
        "How to configure ZRAM: generator, zram-tools or native unit.",
        SettingKind::Enum(ZRAM_METHOD_OPTS),
        "auto | generator | zram-tools | unit",
    ),
    m(
        "swapfile",
        "TEMPER_SWAPFILE",
        "memory",
        "memory_swap",
        "Disk swapfile",
        "Create a low-priority emergency disk swapfile.",
        BOOL,
        "1/0",
    ),
    m(
        "swapfile_size",
        "TEMPER_SWAPFILE_SIZE",
        "memory",
        "memory_swap",
        "Size",
        "Swapfile size in G/M or MiB (minimum 64M).",
        SettingKind::SelectOrCustom(SWAPFILE_SIZE_OPTS),
        "Example: 2G or 512M",
    ),
    m(
        "swapfile_path",
        "TEMPER_SWAPFILE_PATH",
        "memory",
        "memory_swap",
        "Path",
        "Swapfile path, persisted in /etc/fstab.",
        TEXT,
        "Default: /swapfile",
    ),
    m(
        "swapfile_priority",
        "TEMPER_SWAPFILE_PRIORITY",
        "memory",
        "memory_swap",
        "Priority",
        "Swapfile priority (1-65535).",
        SettingKind::SelectOrCustom(SWAPFILE_PRIORITY_OPTS),
        "Default: 10",
    ),
    // tuned
    m(
        "tuned",
        "TEMPER_TUNED",
        "tuned",
        "tuned_tuned",
        "Manage tuned",
        "Install and activate the custom tuned profile.",
        BOOL,
        "1/0",
    ),
    m(
        "tuned_profile",
        "TEMPER_TUNED_PROFILE",
        "tuned",
        "tuned_tuned",
        "Profile name",
        "Custom tuned profile name.",
        TEXT,
        "Alphanumeric, dot, dash, underscore",
    ),
    m(
        "tuned_base_profile",
        "TEMPER_TUNED_BASE_PROFILE",
        "tuned",
        "tuned_tuned",
        "Base profile",
        "Base profile included by the temper profile.",
        SettingKind::Enum(TUNED_BASE_OPTS),
        "auto | virtual-guest | throughput-performance | balanced",
    ),
    m(
        "bbr",
        "TEMPER_BBR",
        "tuned",
        "tuned_network",
        "TCP BBR + FQ",
        "Enable BBR congestion control and FQ qdisc when tcp_bbr loads.",
        BOOL,
        "1/0",
    ),
    m(
        "somaxconn",
        "TEMPER_SOMAXCONN",
        "tuned",
        "tuned_network",
        "somaxconn",
        "net.core.somaxconn listen backlog.",
        SettingKind::SelectOrCustom(SOMAXCONN_OPTS),
        "Integer",
    ),
    m(
        "netdev_max_backlog",
        "TEMPER_NETDEV_MAX_BACKLOG",
        "tuned",
        "tuned_network",
        "netdev_max_backlog",
        "Maximum packets queued per network interface.",
        SettingKind::SelectOrCustom(NETDEV_MAX_BACKLOG_OPTS),
        "Integer",
    ),
    m(
        "tcp_max_syn_backlog",
        "TEMPER_TCP_MAX_SYN_BACKLOG",
        "tuned",
        "tuned_network",
        "tcp_max_syn_backlog",
        "SYN queue length for connections waiting for ACK.",
        SettingKind::SelectOrCustom(TCP_MAX_SYN_BACKLOG_OPTS),
        "Integer",
    ),
    m(
        "tcp_fastopen",
        "TEMPER_TCP_FASTOPEN",
        "tuned",
        "tuned_network",
        "tcp_fastopen",
        "TCP Fast Open client/server modes.",
        SettingKind::Enum(TCP_FASTOPEN_OPTS),
        "0-3",
    ),
    m(
        "tcp_tw_reuse",
        "TEMPER_TCP_TW_REUSE",
        "tuned",
        "tuned_network",
        "tcp_tw_reuse",
        "Reuse TIME_WAIT sockets for new connections.",
        SettingKind::Enum(TCP_TW_REUSE_OPTS),
        "0 or 1",
    ),
    m(
        "rp_filter",
        "TEMPER_RP_FILTER",
        "tuned",
        "tuned_network",
        "rp_filter",
        "Reverse-path filter mode (loose mode keeps routing working).",
        SettingKind::Enum(RP_FILTER_OPTS),
        "0 | 1 | 2",
    ),
    m(
        "inotify_watches",
        "TEMPER_INOTIFY_WATCHES",
        "tuned",
        "tuned_limits",
        "inotify watches",
        "fs.inotify.max_user_watches.",
        SettingKind::SelectOrCustom(INOTIFY_WATCHES_OPTS),
        "Integer",
    ),
    m(
        "inotify_instances",
        "TEMPER_INOTIFY_INSTANCES",
        "tuned",
        "tuned_limits",
        "inotify instances",
        "fs.inotify.max_user_instances.",
        SettingKind::SelectOrCustom(INOTIFY_INSTANCES_OPTS),
        "Integer",
    ),
    m(
        "file_max",
        "TEMPER_FILE_MAX",
        "tuned",
        "tuned_limits",
        "file-max",
        "fs.file-max global open-file ceiling.",
        SettingKind::SelectOrCustom(FILE_MAX_OPTS),
        "Integer",
    ),
    m(
        "swappiness_zram",
        "TEMPER_SWAPPINESS_ZRAM",
        "tuned",
        "tuned_limits",
        "swappiness (ZRAM)",
        "vm.swappiness when only ZRAM swap is used.",
        SettingKind::SelectOrCustom(SWAPPINESS_ZRAM_OPTS),
        "0-200",
    ),
    m(
        "swappiness_disk",
        "TEMPER_SWAPPINESS_DISK",
        "tuned",
        "tuned_limits",
        "swappiness (disk)",
        "vm.swappiness when disk swap exists or ZRAM is off.",
        SettingKind::SelectOrCustom(SWAPPINESS_DISK_OPTS),
        "0-200",
    ),
    m(
        "vfs_cache_pressure",
        "TEMPER_VFS_CACHE_PRESSURE",
        "tuned",
        "tuned_limits",
        "vfs_cache_pressure",
        "Tendency to reclaim dentry and inode caches.",
        SettingKind::SelectOrCustom(VFS_CACHE_PRESSURE_OPTS),
        "Integer",
    ),
    m(
        "dirty_background_ratio",
        "TEMPER_DIRTY_BACKGROUND_RATIO",
        "tuned",
        "tuned_limits",
        "dirty_background_ratio",
        "Background dirty page flush threshold percentage.",
        SettingKind::SelectOrCustom(DIRTY_BACKGROUND_RATIO_OPTS),
        "Integer",
    ),
    m(
        "dirty_ratio",
        "TEMPER_DIRTY_RATIO",
        "tuned",
        "tuned_limits",
        "dirty_ratio",
        "Maximum dirty page ratio before blocking writes.",
        SettingKind::SelectOrCustom(DIRTY_RATIO_OPTS),
        "Integer",
    ),
    // systemd
    m(
        "systemd",
        "TEMPER_SYSTEMD",
        "systemd",
        "systemd_main",
        "Enable systemd settings",
        "Write journald, manager and limits drop-ins.",
        BOOL,
        "1/0",
    ),
    m(
        "journald_storage",
        "TEMPER_JOURNALD_STORAGE",
        "systemd",
        "systemd_journald",
        "Storage",
        "Where systemd-journald stores logs.",
        SettingKind::Enum(JOURNALD_STORAGE_OPTS),
        "persistent | volatile | auto",
    ),
    m(
        "journald_system_max_use",
        "TEMPER_JOURNALD_SYSTEM_MAX_USE",
        "systemd",
        "systemd_journald",
        "SystemMaxUse",
        "Maximum disk space for persistent journal files.",
        SettingKind::SelectOrCustom(JOURNALD_SYSTEM_MAX_USE_OPTS),
        "Example: 500M or 2G",
    ),
    m(
        "journald_runtime_max_use",
        "TEMPER_JOURNALD_RUNTIME_MAX_USE",
        "systemd",
        "systemd_journald",
        "RuntimeMaxUse",
        "Maximum memory for the runtime journal.",
        SettingKind::SelectOrCustom(JOURNALD_RUNTIME_MAX_USE_OPTS),
        "Example: 64M",
    ),
    m(
        "journald_max_retention",
        "TEMPER_JOURNALD_MAX_RETENTION",
        "systemd",
        "systemd_journald",
        "MaxRetentionSec",
        "Maximum log retention period.",
        SettingKind::SelectOrCustom(JOURNALD_MAX_RETENTION_OPTS),
        "Example: 1month or 90d",
    ),
    m(
        "journald_compress",
        "TEMPER_JOURNALD_COMPRESS",
        "systemd",
        "systemd_journald",
        "Compress",
        "Compress journal files on disk.",
        SettingKind::Enum(JOURNALD_COMPRESS_OPTS),
        "yes | no",
    ),
    m(
        "journald_rate_limit_interval",
        "TEMPER_JOURNALD_RATE_LIMIT_INTERVAL",
        "systemd",
        "systemd_journald",
        "RateLimitIntervalSec",
        "Window for journal message rate limiting.",
        SettingKind::SelectOrCustom(JOURNALD_RATE_LIMIT_INTERVAL_OPTS),
        "Example: 30s",
    ),
    m(
        "journald_rate_limit_burst",
        "TEMPER_JOURNALD_RATE_LIMIT_BURST",
        "systemd",
        "systemd_journald",
        "RateLimitBurst",
        "Burst messages allowed per rate-limit interval.",
        SettingKind::SelectOrCustom(JOURNALD_RATE_LIMIT_BURST_OPTS),
        "Integer",
    ),
    m(
        "stop_timeout",
        "TEMPER_STOP_TIMEOUT",
        "systemd",
        "systemd_manager",
        "DefaultTimeoutStopSec",
        "Default timeout for stopping services.",
        SettingKind::SelectOrCustom(STOP_TIMEOUT_OPTS),
        "Example: 15s",
    ),
    m(
        "system_nofile",
        "TEMPER_SYSTEM_NOFILE",
        "systemd",
        "systemd_limits",
        "System nofile",
        "DefaultLimitNOFILE in system.conf.d.",
        SettingKind::SelectOrCustom(SYSTEM_NOFILE_OPTS),
        "Integer",
    ),
    m(
        "user_nofile",
        "TEMPER_USER_NOFILE",
        "systemd",
        "systemd_limits",
        "User nofile",
        "DefaultLimitNOFILE in user.conf.d.",
        SettingKind::SelectOrCustom(USER_NOFILE_OPTS),
        "Integer",
    ),
    m(
        "limits_nofile",
        "TEMPER_LIMITS_NOFILE",
        "systemd",
        "systemd_limits",
        "Limits nofile",
        "nofile soft/hard limit in /etc/security/limits.d.",
        SettingKind::SelectOrCustom(LIMITS_NOFILE_OPTS),
        "Integer",
    ),
    // ssh
    m(
        "admin_user",
        "TEMPER_TARGET_USER (alias: TEMPER_ADMIN_USER)",
        "ssh",
        "ssh_admin",
        "Target user",
        "Global target account for all user-scoped settings (SSH keys & sudo, rootless Podman/containers, ~/.config files, lsd/shell aliases). Set to 'root' for root-only, leave empty to auto-detect the logged-in sudo user, or enter a non-root username (created automatically if missing).",
        TEXT,
        "e.g. mahdi, deploy, or root (empty = auto-detect)",
    ),
    m(
        "admin_password",
        "TEMPER_ADMIN_PASSWORD",
        "ssh",
        "ssh_admin",
        "Password",
        "Password for the target user (never logged or saved).",
        PASSWORD,
        "Empty keeps key-only/current password",
    ),
    m(
        "sudo_group",
        "TEMPER_SUDO_GROUP",
        "ssh",
        "ssh_admin",
        "Sudo group",
        "Sudo group name or auto (sudo/wheel).",
        SettingKind::SelectOrCustom(SUDO_GROUP_OPTS),
        "auto or group name",
    ),
    m(
        "sudo_nopasswd",
        "TEMPER_SUDO_NOPASSWD",
        "ssh",
        "ssh_admin",
        "Passwordless sudo",
        "Write NOPASSWD: ALL in /etc/sudoers.d/90-temper-<user>.",
        BOOL,
        "1/0",
    ),
    m(
        "ssh_pubkey",
        "TEMPER_SSH_PUBKEY",
        "ssh",
        "ssh_keys",
        "Public key (paste)",
        "Paste one or more OpenSSH public keys, validated with ssh-keygen.",
        MULTILINE,
        "ssh-ed25519 / ssh-rsa / ecdsa-sha2-...",
    ),
    m(
        "ssh_key_file",
        "TEMPER_SSH_KEY_FILE",
        "ssh",
        "ssh_keys",
        "Key file",
        "Path to a file containing OpenSSH public key(s).",
        TEXT,
        "Absolute file path",
    ),
    m(
        "ssh_key_url",
        "TEMPER_SSH_KEY_URL",
        "ssh",
        "ssh_keys",
        "Key URL (one-time)",
        "Fetch public key(s) once from an HTTPS URL; never stored.",
        TEXT,
        "https://... URL",
    ),
    m(
        "ssh_import_root_keys",
        "TEMPER_SSH_IMPORT_ROOT_KEYS",
        "ssh",
        "ssh_keys",
        "Import root keys",
        "Import keys from /root/.ssh/authorized_keys.",
        BOOL,
        "1/0",
    ),
    m(
        "ssh_key_target_user",
        "TEMPER_SSH_KEY_TARGET_USER",
        "ssh",
        "ssh_keys",
        "Target user",
        "User whose authorized_keys receives the public keys.",
        TEXT,
        "Empty uses target user or root",
    ),
    m(
        "ssh_harden",
        "TEMPER_SSH_HARDEN",
        "ssh",
        "ssh_harden",
        "Harden SSH",
        "Write and apply the temper sshd hardening drop-in.",
        BOOL,
        "1/0",
    ),
    m(
        "ssh_port",
        "TEMPER_SSH_PORT",
        "ssh",
        "ssh_harden",
        "Port",
        "SSH listening port (service, socket, SELinux, firewall).",
        SettingKind::SelectOrCustom(SSH_PORT_OPTS),
        "1-65535",
    ),
    m(
        "permit_root_login",
        "TEMPER_PERMIT_ROOT_LOGIN",
        "ssh",
        "ssh_harden",
        "PermitRootLogin",
        "Root login policy, subject to anti-lockout checks.",
        SettingKind::Enum(PERMIT_ROOT_LOGIN_OPTS),
        "prohibit-password | no | yes",
    ),
    m(
        "ssh_password_auth",
        "TEMPER_SSH_PASSWORD_AUTH",
        "ssh",
        "ssh_harden",
        "Password auth",
        "Allow or disable SSH password authentication.",
        SettingKind::Enum(SSH_PASSWORD_AUTH_OPTS),
        "yes | no",
    ),
    m(
        "ssh_allow_tcp_forwarding",
        "TEMPER_SSH_ALLOW_TCP_FORWARDING",
        "ssh",
        "ssh_harden",
        "TCP forwarding",
        "SSH TCP port forwarding policy.",
        SettingKind::Enum(SSH_TCP_FORWARDING_OPTS),
        "yes | local | remote | no",
    ),
    m(
        "ssh_allow_agent_forwarding",
        "TEMPER_SSH_ALLOW_AGENT_FORWARDING",
        "ssh",
        "ssh_harden",
        "Agent forwarding",
        "Allow SSH agent forwarding.",
        SettingKind::Enum(SSH_YES_NO_OPTS),
        "yes | no",
    ),
    m(
        "ssh_x11_forwarding",
        "TEMPER_SSH_X11_FORWARDING",
        "ssh",
        "ssh_harden",
        "X11 forwarding",
        "Allow SSH X11 forwarding.",
        SettingKind::Enum(SSH_YES_NO_OPTS),
        "yes | no",
    ),
    m(
        "ssh_max_auth_tries",
        "TEMPER_SSH_MAX_AUTH_TRIES",
        "ssh",
        "ssh_harden",
        "Max auth tries",
        "Maximum authentication attempts per connection.",
        SettingKind::SelectOrCustom(SSH_MAX_AUTH_TRIES_OPTS),
        "Integer",
    ),
    m(
        "ssh_login_grace_time",
        "TEMPER_SSH_LOGIN_GRACE_TIME",
        "ssh",
        "ssh_harden",
        "Login grace time",
        "Seconds allowed for successful authentication.",
        SettingKind::SelectOrCustom(SSH_LOGIN_GRACE_TIME_OPTS),
        "Seconds",
    ),
    m(
        "ssh_client_alive_interval",
        "TEMPER_SSH_CLIENT_ALIVE_INTERVAL",
        "ssh",
        "ssh_harden",
        "Client alive interval",
        "Seconds between keepalive messages.",
        SettingKind::SelectOrCustom(SSH_CLIENT_ALIVE_INTERVAL_OPTS),
        "Seconds",
    ),
    m(
        "ssh_client_alive_count_max",
        "TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX",
        "ssh",
        "ssh_harden",
        "Client alive count",
        "Keepalive messages before disconnect.",
        SettingKind::SelectOrCustom(SSH_CLIENT_ALIVE_COUNT_MAX_OPTS),
        "Integer",
    ),
    m(
        "ssh_permit_empty_passwords",
        "TEMPER_SSH_PERMIT_EMPTY_PASSWORDS",
        "ssh",
        "ssh_harden",
        "Permit empty passwords",
        "Allow login with empty passwords (keep no).",
        SettingKind::Enum(SSH_YES_NO_OPTS),
        "yes | no",
    ),
    m(
        "ssh_rollback",
        "TEMPER_SSH_ROLLBACK",
        "ssh",
        "ssh_rollback",
        "Mode",
        "Arm a temporary rollback guard when SSH config changes.",
        SettingKind::Enum(SSH_ROLLBACK_OPTS),
        "auto | yes | no",
    ),
    m(
        "ssh_rollback_timeout",
        "TEMPER_SSH_ROLLBACK_TIMEOUT",
        "ssh",
        "ssh_rollback",
        "Timeout (s)",
        "Seconds before an unverified SSH change is rolled back.",
        SettingKind::SelectOrCustom(SSH_ROLLBACK_TIMEOUT_OPTS),
        "10-3600 (default 120)",
    ),
    m(
        "ssh_penalty_exempt",
        "TEMPER_SSH_PENALTY_EXEMPT",
        "ssh",
        "ssh_rollback",
        "Penalty exempt list",
        "PerSourcePenaltyExemptList: auto, none, or IP/CIDR list (OpenSSH 9.9+ only).",
        SettingKind::SelectOrCustom(SSH_PENALTY_EXEMPT_OPTS),
        "auto | none | 203.0.113.5,10.0.0.0/8",
    ),
    m(
        "ssh_rollback_auto_disarm",
        "TEMPER_SSH_ROLLBACK_AUTO_DISARM",
        "ssh",
        "ssh_rollback",
        "Auto-disarm on login",
        "Disarm automatically when a new SSH login is detected.",
        BOOL,
        "1/0",
    ),
    // security
    m(
        "firewall",
        "TEMPER_FIREWALL",
        "security",
        "security_firewall",
        "Firewall",
        "Configure UFW (Debian) or firewalld (RedHat).",
        BOOL,
        "1/0",
    ),
    m(
        "firewall_ports",
        "TEMPER_FIREWALL_PORTS",
        "security",
        "security_firewall",
        "Extra ports",
        "Extra allowed ports, e.g. 80/tcp,443/tcp,9000:9010/tcp.",
        TEXT,
        "Comma/space-separated port entries",
    ),
    m(
        "firewall_docker_protect",
        "TEMPER_FIREWALL_DOCKER_PROTECT",
        "security",
        "security_firewall",
        "DOCKER-USER guard",
        "Restrict unsolicited inbound traffic to Docker published ports.",
        BOOL,
        "1/0",
    ),
    m(
        "fail2ban",
        "TEMPER_FAIL2BAN",
        "security",
        "security_fail2ban",
        "fail2ban",
        "Install and configure fail2ban SSH protection.",
        BOOL,
        "1/0",
    ),
    m(
        "fail2ban_backend",
        "TEMPER_FAIL2BAN_BACKEND",
        "security",
        "security_fail2ban",
        "Backend",
        "Log backend used by fail2ban.",
        SettingKind::Enum(FAIL2BAN_BACKEND_OPTS),
        "systemd | auto | polling",
    ),
    m(
        "fail2ban_banaction",
        "TEMPER_FAIL2BAN_BANACTION",
        "security",
        "security_fail2ban",
        "Ban action",
        "How fail2ban blocks abusive IPs.",
        SettingKind::Enum(FAIL2BAN_BANACTION_OPTS),
        "auto | nftables-multiport | iptables-multiport",
    ),
    m(
        "fail2ban_bantime",
        "TEMPER_FAIL2BAN_BANTIME",
        "security",
        "security_fail2ban",
        "Ban time",
        "Initial ban duration (increment enabled).",
        SettingKind::SelectOrCustom(FAIL2BAN_BANTIME_OPTS),
        "Example: 1h or 3600",
    ),
    m(
        "fail2ban_findtime",
        "TEMPER_FAIL2BAN_FINDTIME",
        "security",
        "security_fail2ban",
        "Find time",
        "Window used to count failed login attempts.",
        SettingKind::SelectOrCustom(FAIL2BAN_FINDTIME_OPTS),
        "Example: 10m",
    ),
    m(
        "fail2ban_maxretry",
        "TEMPER_FAIL2BAN_MAXRETRY",
        "security",
        "security_fail2ban",
        "Max retry",
        "Failed attempts before an IP is banned.",
        SettingKind::SelectOrCustom(FAIL2BAN_MAXRETRY_OPTS),
        "Integer",
    ),
    m(
        "fail2ban_ignoreip",
        "TEMPER_FAIL2BAN_IGNOREIP",
        "security",
        "security_fail2ban",
        "Extra ignoreip",
        "Additional IP/CIDR entries never banned.",
        TEXT,
        "Comma/space-separated IPs or CIDRs",
    ),
    m(
        "fail2ban_ignore_ssh_client",
        "TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT",
        "security",
        "security_fail2ban",
        "Ignore current SSH IP",
        "Add the current SSH client IP to ignoreip.",
        SettingKind::Enum(FAIL2BAN_IGNORE_CLIENT_OPTS),
        "auto | yes | no",
    ),
    m(
        "unattended_upgrades",
        "TEMPER_UNATTENDED_UPGRADES",
        "security",
        "security_updates",
        "Automatic updates",
        "Install security-only automatic updates.",
        BOOL,
        "1/0",
    ),
    m(
        "unattended_auto_reboot",
        "TEMPER_UNATTENDED_AUTO_REBOOT",
        "security",
        "security_updates",
        "Auto reboot",
        "Allow automatic reboot after updates.",
        BOOL,
        "1/0",
    ),
    m(
        "unattended_reboot_time",
        "TEMPER_UNATTENDED_REBOOT_TIME",
        "security",
        "security_updates",
        "Reboot time",
        "Time of day for automatic reboot (HH:MM).",
        SettingKind::SelectOrCustom(UNATTENDED_REBOOT_TIME_OPTS),
        "HH:MM, default 02:00",
    ),
    m(
        "epel_on_rhel",
        "TEMPER_EPEL_ON_RHEL",
        "security",
        "security_epel",
        "Enable EPEL on RHEL",
        "Install EPEL when fallback RedHat packages need it.",
        BOOL,
        "1/0",
    ),
    // containers
    m(
        "container_runtime",
        "TEMPER_CONTAINER_RUNTIME",
        "containers",
        "containers_main",
        "Container runtime",
        "Choose none, Docker CE or Podman + official Compose.",
        SettingKind::Enum(CONTAINER_RUNTIME_OPTS),
        "none | docker | podman",
    ),
    m(
        "docker_repo",
        "TEMPER_DOCKER_REPO",
        "containers",
        "containers_docker",
        "Docker source",
        "Docker CE package source.",
        SettingKind::Enum(DOCKER_REPO_OPTS),
        "official | distro",
    ),
    m(
        "docker_group",
        "TEMPER_DOCKER_GROUP",
        "containers",
        "containers_docker",
        "Add target user to docker group",
        "Add the target user to the docker group (root-equivalent).",
        BOOL,
        "1/0",
    ),
    m(
        "docker_log_max_size",
        "TEMPER_DOCKER_LOG_MAX_SIZE",
        "containers",
        "containers_docker",
        "Log max size",
        "daemon.json log-opts.max-size.",
        SettingKind::SelectOrCustom(DOCKER_LOG_MAX_SIZE_OPTS),
        "Example: 10m",
    ),
    m(
        "docker_log_max_file",
        "TEMPER_DOCKER_LOG_MAX_FILE",
        "containers",
        "containers_docker",
        "Log max files",
        "daemon.json log-opts.max-file.",
        SettingKind::SelectOrCustom(DOCKER_LOG_MAX_FILE_OPTS),
        "Integer",
    ),
    m(
        "docker_live_restore",
        "TEMPER_DOCKER_LIVE_RESTORE",
        "containers",
        "containers_docker",
        "Live restore",
        "daemon.json live-restore setting.",
        BOOL,
        "true/false or 1/0",
    ),
    m(
        "docker_userland_proxy",
        "TEMPER_DOCKER_USERLAND_PROXY",
        "containers",
        "containers_docker",
        "Userland proxy",
        "daemon.json userland-proxy setting.",
        BOOL,
        "true/false or 1/0",
    ),
    m(
        "podman_repo",
        "TEMPER_PODMAN_REPO",
        "containers",
        "containers_podman",
        "Podman source",
        "Podman package source (backports is Debian-only).",
        SettingKind::Enum(PODMAN_REPO_OPTS),
        "distro | backports",
    ),
    m(
        "compose_source",
        "TEMPER_COMPOSE_SOURCE",
        "containers",
        "containers_podman",
        "Compose source",
        "Official Docker Compose binary source.",
        SettingKind::Enum(COMPOSE_SOURCE_OPTS),
        "github | distro",
    ),
    m(
        "compose_version",
        "TEMPER_COMPOSE_VERSION",
        "containers",
        "containers_podman",
        "Compose version",
        "Latest or pinned vX.Y.Z official Compose version.",
        SettingKind::SelectOrCustom(COMPOSE_VERSION_OPTS),
        "latest or vX.Y.Z",
    ),
    m(
        "podman_linger",
        "TEMPER_PODMAN_LINGER",
        "containers",
        "containers_podman",
        "Rootless linger",
        "Enable linger and user podman.socket for target user.",
        BOOL,
        "1/0",
    ),
    m(
        "podman_unprivileged_ports",
        "TEMPER_PODMAN_UNPRIVILEGED_PORTS",
        "containers",
        "containers_podman",
        "Unprivileged ports",
        "Allow rootless containers to bind ports >= 80.",
        BOOL,
        "1/0",
    ),
    m(
        "podman_pasta",
        "TEMPER_PODMAN_PASTA",
        "containers",
        "containers_podman",
        "Pasta networking",
        "Preserve real client source IPs with pasta when installed.",
        SettingKind::Enum(PASTA_OPTS),
        "auto | yes | no",
    ),
    m(
        "registry_mirror",
        "TEMPER_REGISTRY_MIRROR",
        "containers",
        "containers_main",
        "Registry mirror",
        "Optional Docker Hub mirror host or URL.",
        SettingKind::SelectOrCustom(REGISTRY_MIRROR_OPTS),
        "docker.arvancloud.ir or https://mirror.example.com",
    ),
    m(
        "registry_mirror_insecure",
        "TEMPER_REGISTRY_MIRROR_INSECURE",
        "containers",
        "containers_main",
        "Insecure mirror",
        "Allow an HTTP/insecure registry mirror in Podman.",
        BOOL,
        "1/0",
    ),
    m(
        "podman_docker_socket",
        "TEMPER_PODMAN_DOCKER_SOCKET",
        "containers",
        "containers_podman",
        "Docker socket compat",
        "Install podman-docker and persist /run/docker.sock.",
        BOOL,
        "1/0",
    ),
];

pub fn setting_meta_by_key(key: &str) -> Option<&'static SettingMeta> {
    METAS.iter().find(|m| m.key == key)
}

#[allow(dead_code)]
pub fn setting_meta_by_env(env: &str) -> Option<&'static SettingMeta> {
    METAS.iter().find(|m| {
        m.env == env
            || m.env.split_whitespace().next() == Some(env)
            || (m.key == "admin_user" && env == "TEMPER_ADMIN_USER")
    })
}

#[allow(dead_code)]
pub fn metas_for_module(module: &str) -> Vec<&'static SettingMeta> {
    METAS.iter().filter(|m| m.module == module).collect()
}

#[allow(dead_code)]
pub fn groups_for_module(module: &str) -> Vec<&'static GroupMeta> {
    GROUPS.iter().filter(|g| g.module == module).collect()
}

pub fn default_value(meta: &SettingMeta) -> String {
    Settings::default().get(meta.key).to_string()
}

/// True when `key` differs from the last applied baseline (not from the
/// compiled default): an applied value is not "modified" any more.
pub fn setting_is_dirty(current: &Settings, baseline: &Settings, key: &str) -> bool {
    let cur = current.get(key);
    let base = baseline.get(key);
    if let Some(meta) = setting_meta_by_key(key) {
        if matches!(meta.kind, SettingKind::Bool) {
            return is_truthy(cur) != is_truthy(base);
        }
    }
    cur != base
}

pub fn module_modified_count(settings: &Settings, baseline: &Settings, module: &str) -> usize {
    METAS
        .iter()
        .filter(|m| m.module == module && setting_is_dirty(settings, baseline, m.key))
        .count()
}

pub fn reset_setting(settings: &mut Settings, key: &str) -> bool {
    let Some(meta) = setting_meta_by_key(key) else {
        return false;
    };
    let def = default_value(meta);
    let changed = settings.get(key) != def;
    settings.set(key, def);
    changed
}

pub fn reset_module(settings: &mut Settings, module: &str) -> usize {
    let mut changed = 0;
    for meta in METAS.iter().filter(|m| m.module == module) {
        if reset_setting(settings, meta.key) {
            changed += 1;
        }
    }
    changed
}

pub fn cycle_enum(settings: &mut Settings, meta: &SettingMeta, forward: bool) -> bool {
    let options = match meta.kind {
        SettingKind::Enum(options) | SettingKind::SelectOrCustom(options) => options,
        _ => return false,
    };
    if options.is_empty() {
        return false;
    }
    let current = settings.get(meta.key).to_ascii_lowercase();
    let idx = options
        .iter()
        .position(|o| o.value.eq_ignore_ascii_case(&current))
        .unwrap_or(0);
    let next = if forward {
        (idx + 1) % options.len()
    } else {
        (idx + options.len() - 1) % options.len()
    };
    let value = options[next].value;
    let changed = !settings.get(meta.key).eq_ignore_ascii_case(value);
    settings.set(meta.key, value);
    changed
}

pub fn formatted_value(settings: &Settings, meta: &SettingMeta) -> String {
    let raw = settings.get(meta.key);
    if meta.key == "proxy_url" && raw.trim().is_empty() {
        if let Some(detected) = crate::modules::proxy::detect_active_proxy_url() {
            return format!("{} (detected on disk)", detected);
        }
    }
    match meta.kind {
        SettingKind::Bool => {
            if is_truthy(raw) {
                "[ON]".into()
            } else {
                "[OFF]".into()
            }
        }
        SettingKind::Password => {
            if raw.is_empty() {
                "(not set)".into()
            } else {
                "••••••••".into()
            }
        }
        SettingKind::Enum(_) => raw.to_string(),
        SettingKind::SelectOrCustom(_) => {
            if raw.is_empty() {
                "(empty)".into()
            } else {
                raw.replace(['\r', '\n'], " ↵ ")
            }
        }
        SettingKind::Text | SettingKind::MultilineText => {
            if raw.is_empty() {
                "(empty)".into()
            } else {
                raw.replace(['\r', '\n'], " ↵ ")
            }
        }
    }
}

fn field_matches(settings: &Settings, field: &str, allowed: &[&str]) -> bool {
    let value = settings.get(field).trim().to_ascii_lowercase();
    allowed.iter().any(|a| value == a.to_ascii_lowercase())
}

fn group_show_if(settings: &Settings, group: &GroupMeta) -> bool {
    match group.show_if {
        Some((field, allowed)) => field_matches(settings, field, allowed),
        None => true,
    }
}

fn group_dim_if(settings: &Settings, group: &GroupMeta) -> bool {
    match group.dim_if {
        Some((field, allowed)) => !field_matches(settings, field, allowed),
        None => false,
    }
}

pub fn module_matches_filter(settings: &Settings, module: &str, filter: &str) -> bool {
    let filter = filter.trim().to_ascii_lowercase();
    if filter.is_empty() {
        return true;
    }
    if let Some(info) = module_info(module) {
        if info.key.to_ascii_lowercase().contains(&filter)
            || info.name.to_ascii_lowercase().contains(&filter)
            || info.desc.to_ascii_lowercase().contains(&filter)
        {
            return true;
        }
    }
    METAS.iter().filter(|m| m.module == module).any(|meta| {
        meta_matches(meta, &filter) || setting_meta_matches_value(settings, meta, &filter)
    })
}

fn setting_meta_matches_value(settings: &Settings, meta: &SettingMeta, filter: &str) -> bool {
    settings.get(meta.key).to_ascii_lowercase().contains(filter)
}

fn meta_matches(meta: &SettingMeta, filter: &str) -> bool {
    meta.label.to_ascii_lowercase().contains(filter)
        || meta.env.to_ascii_lowercase().contains(filter)
        || meta.key.to_ascii_lowercase().contains(filter)
        || meta.desc.to_ascii_lowercase().contains(filter)
        || meta.hint.to_ascii_lowercase().contains(filter)
}

fn group_has_visible_children(settings: &Settings, group: &GroupMeta) -> bool {
    METAS.iter().any(|meta| {
        meta.group == group.id
            && Some(meta.key) != group.toggle_key
            && group_show_if(settings, group)
    })
}

#[derive(Clone, Debug)]
pub enum TreeRow {
    Group {
        group: &'static GroupMeta,
        toggle: Option<&'static SettingMeta>,
        open: bool,
        dimmed: bool,
        modified_count: usize,
    },
    Setting {
        meta: &'static SettingMeta,
        depth: usize,
        dimmed: bool,
        modified: bool,
        last_child: bool,
        leaf: bool,
    },
}

impl TreeRow {
    #[allow(dead_code)]
    pub fn setting_key(&self) -> Option<&'static str> {
        match self {
            TreeRow::Group { toggle, .. } => toggle.map(|m| m.key),
            TreeRow::Setting { meta, .. } => Some(meta.key),
        }
    }
}

/// Clamp a cursor index to a list length. Empty lists reset to zero so a
/// filter or conditional group can never leave the cursor out of bounds.
pub fn clamp_index(idx: &mut usize, len: usize) {
    if len == 0 {
        *idx = 0;
    } else if *idx >= len {
        *idx = len - 1;
    }
}

pub fn build_tree(
    settings: &Settings,
    baseline: &Settings,
    module: &str,
    collapsed: &BTreeSet<String>,
    filter: &str,
) -> Vec<TreeRow> {
    let filter = filter.trim().to_ascii_lowercase();
    let module_matches = module_matches_filter(settings, module, &filter);
    let module_only_matches = module_matches
        && module_info(module)
            .map(|info| {
                !filter.is_empty()
                    && (info.key.to_ascii_lowercase().contains(&filter)
                        || info.name.to_ascii_lowercase().contains(&filter)
                        || info.desc.to_ascii_lowercase().contains(&filter))
            })
            .unwrap_or(false);
    let mut rows = Vec::new();
    for group in GROUPS.iter().filter(|g| g.module == module) {
        if !group_show_if(settings, group) {
            continue;
        }
        if !filter.is_empty() && !module_matches {
            continue;
        }
        let all_children: Vec<&'static SettingMeta> = METAS
            .iter()
            .filter(|m| m.group == group.id && Some(m.key) != group.toggle_key)
            .collect();
        let group_matches = filter.is_empty()
            || module_only_matches
            || group.title.to_ascii_lowercase().contains(&filter)
            || group.desc.to_ascii_lowercase().contains(&filter)
            || group.id.to_ascii_lowercase().contains(&filter)
            || group
                .toggle_key
                .and_then(setting_meta_by_key)
                .map(|meta| {
                    meta_matches(meta, &filter)
                        || setting_meta_matches_value(settings, meta, &filter)
                })
                .unwrap_or(false);
        let visible_children: Vec<&'static SettingMeta> =
            if filter.is_empty() || module_only_matches || group_matches {
                all_children.clone()
            } else {
                all_children
                    .iter()
                    .filter(|meta| {
                        meta_matches(meta, &filter)
                            || setting_meta_matches_value(settings, meta, &filter)
                    })
                    .copied()
                    .collect()
            };
        if !filter.is_empty()
            && !module_only_matches
            && !group_matches
            && visible_children.is_empty()
        {
            continue;
        }
        if !group_has_visible_children(settings, group)
            && group.toggle_key.is_none()
            && all_children.is_empty()
        {
            continue;
        }
        let toggle = group.toggle_key.and_then(setting_meta_by_key);
        let toggle_off = toggle
            .map(|meta| {
                matches!(meta.kind, SettingKind::Bool) && !is_truthy(settings.get(meta.key))
            })
            .unwrap_or(false);
        let dimmed = group_dim_if(settings, group) || toggle_off;
        let open = !collapsed.contains(group.id);
        let should_show_children = !collapsed.contains(group.id);
        let modified_count = toggle
            .filter(|meta| setting_is_dirty(settings, baseline, meta.key))
            .map(|_| 1usize)
            .unwrap_or(0)
            + visible_children
                .iter()
                .filter(|meta| setting_is_dirty(settings, baseline, meta.key))
                .count();
        if group.title.is_empty() {
            // A title-less group is just a container: emit its toggle first so
            // a master switch (for example TEMPER_SYSTEMD) is never lost.
            let dimmed = group_dim_if(settings, group);
            let mut emitted = 0usize;
            if let Some(meta) = toggle {
                emitted += 1;
                rows.push(TreeRow::Setting {
                    meta,
                    depth: 0,
                    dimmed,
                    modified: setting_is_dirty(settings, baseline, meta.key),
                    last_child: visible_children.is_empty(),
                    leaf: true,
                });
            }
            let total = emitted + visible_children.len();
            for (idx, meta) in visible_children.iter().enumerate() {
                rows.push(TreeRow::Setting {
                    meta,
                    depth: 0,
                    dimmed,
                    modified: setting_is_dirty(settings, baseline, meta.key),
                    last_child: emitted + idx + 1 == total,
                    leaf: true,
                });
            }
            continue;
        }
        rows.push(TreeRow::Group {
            group,
            toggle,
            open,
            dimmed,
            modified_count,
        });
        if should_show_children {
            for (idx, meta) in visible_children.iter().enumerate() {
                rows.push(TreeRow::Setting {
                    meta,
                    depth: 1,
                    dimmed,
                    modified: setting_is_dirty(settings, baseline, meta.key),
                    last_child: idx + 1 == visible_children.len(),
                    leaf: false,
                });
            }
        }
    }
    rows
}

pub struct Preset {
    #[allow(dead_code)]
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub modules: &'static [&'static str],
    pub overrides: &'static [(&'static str, &'static str)],
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "fresh",
        name: "Fresh VPS Recommended",
        desc: "System, packages, memory, tuned, systemd, SSH and security with safe defaults.",
        modules: &[
            "system", "packages", "memory", "tuned", "systemd", "ssh", "security",
        ],
        overrides: &[
            ("container_runtime", "none"),
            ("proxy_enabled", "0"),
            ("firewall", "1"),
            ("fail2ban", "1"),
            ("unattended_upgrades", "1"),
            ("ssh_harden", "1"),
            ("ssh_rollback", "auto"),
        ],
    },
    Preset {
        id: "minimal",
        name: "Minimal Security Only",
        desc: "SSH hardening and security updates only.",
        modules: &["ssh", "security"],
        overrides: &[
            ("firewall", "1"),
            ("fail2ban", "1"),
            ("unattended_upgrades", "1"),
            ("ssh_harden", "1"),
        ],
    },
    Preset {
        id: "docker",
        name: "Docker Host",
        desc: "Standard server setup plus Docker CE.",
        modules: &[
            "system",
            "packages",
            "memory",
            "tuned",
            "systemd",
            "ssh",
            "security",
            "containers",
        ],
        overrides: &[("container_runtime", "docker"), ("docker_repo", "official")],
    },
    Preset {
        id: "podman",
        name: "Podman Host",
        desc: "Standard server setup plus Podman and official Docker Compose.",
        modules: &[
            "system",
            "packages",
            "memory",
            "tuned",
            "systemd",
            "ssh",
            "security",
            "containers",
        ],
        overrides: &[
            ("container_runtime", "podman"),
            ("podman_repo", "distro"),
            ("compose_source", "github"),
        ],
    },
    Preset {
        id: "all",
        name: "Select All",
        desc: "Enable every module.",
        modules: MODULE_ORDER_PARTS,
        overrides: &[],
    },
    Preset {
        id: "none",
        name: "Select None",
        desc: "Deselect every module.",
        modules: &[],
        overrides: &[],
    },
];

const MODULE_ORDER_PARTS: &[&str] = &[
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

pub fn apply_preset(settings: &mut Settings, selected: &mut [bool; 9], preset: &Preset) {
    *selected = [false; 9];
    for (idx, module) in MODULE_ORDER.iter().enumerate() {
        if preset.modules.contains(module) {
            selected[idx] = true;
        }
    }
    for (key, value) in preset.overrides {
        settings.set(key, *value);
    }
    settings.preset_name = preset.name.to_string();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn metadata_covers_every_setting() {
        // Parsed silently for backward compatibility with older configs and
        // presets; intentionally absent from the Setup tree.
        const LEGACY_SILENT: [&str; 3] = ["install_lsd", "lsd_version", "lsd_config_path"];
        let defaults = Settings::default();
        for (env, field, _) in defaults.list_fields() {
            if LEGACY_SILENT.contains(&field) {
                assert!(setting_meta_by_key(field).is_none());
                continue;
            }
            let meta = setting_meta_by_key(field)
                .unwrap_or_else(|| panic!("missing metadata for field {}", field));
            if field == "admin_user" {
                assert_eq!(meta.env, "TEMPER_TARGET_USER (alias: TEMPER_ADMIN_USER)");
            } else {
                assert_eq!(meta.env, env);
            }
            assert!(!meta.label.is_empty());
            assert!(!meta.desc.is_empty());
            assert_eq!(
                METAS.iter().filter(|m| m.key == field).count(),
                1,
                "duplicate metadata for {}",
                field
            );
            assert!(!meta.hint.is_empty());
        }
    }

    #[test]
    fn container_user_labels_use_target_user_terminology() {
        let docker_group = setting_meta_by_key("docker_group").unwrap();
        assert_eq!(docker_group.label, "Add target user to docker group");
        let linger = setting_meta_by_key("podman_linger").unwrap();
        assert_eq!(
            linger.desc,
            "Enable linger and user podman.socket for target user."
        );
    }

    #[test]
    fn required_enum_settings_use_enum_kind() {
        let enum_keys = [
            "proxy_scope",
            "qemu_agent",
            "zram_algo",
            "zram_method",
            "tuned_base_profile",
            "journald_storage",
            "journald_compress",
            "permit_root_login",
            "ssh_password_auth",
            "ssh_allow_tcp_forwarding",
            "ssh_allow_agent_forwarding",
            "ssh_x11_forwarding",
            "ssh_permit_empty_passwords",
            "ssh_rollback",
            "fail2ban_backend",
            "fail2ban_banaction",
            "fail2ban_ignore_ssh_client",
            "container_runtime",
            "docker_repo",
            "podman_repo",
            "compose_source",
        ];
        for key in enum_keys {
            let meta = setting_meta_by_key(key).unwrap();
            match meta.kind {
                SettingKind::Enum(options) => {
                    assert!(!options.is_empty(), "empty enum for {}", key)
                }
                other => panic!("{} is not Enum: {:?}", key, other),
            }
        }
    }

    #[test]
    fn tree_grouping_and_conditional_groups() {
        let mut s = Settings::default();
        let closed = BTreeSet::new();
        let rows = build_tree(&s, &Settings::default(), "security", &closed, "");
        assert!(matches!(rows[0], TreeRow::Group { group, .. } if group.title == "Firewall"));
        assert!(rows.iter().any(
            |r| matches!(r, TreeRow::Setting { meta, depth: 1, .. } if meta.key == "firewall_ports")
        ));
        assert!(rows.iter().any(
            |r| matches!(r, TreeRow::Setting { meta, leaf: true, .. } if meta.key == "epel_on_rhel")
        ));

        s.container_runtime = "docker".into();
        let docker_rows = build_tree(&s, &Settings::default(), "containers", &closed, "");
        assert!(docker_rows
            .iter()
            .any(|r| matches!(r, TreeRow::Group { group, .. } if group.id == "containers_docker")));
        assert!(!docker_rows
            .iter()
            .any(|r| matches!(r, TreeRow::Group { group, .. } if group.id == "containers_podman")));
        s.container_runtime = "podman".into();
        let podman_rows = build_tree(&s, &Settings::default(), "containers", &closed, "");
        assert!(podman_rows
            .iter()
            .any(|r| matches!(r, TreeRow::Group { group, .. } if group.id == "containers_podman")));
        assert!(!podman_rows
            .iter()
            .any(|r| matches!(r, TreeRow::Group { group, .. } if group.id == "containers_docker")));

        let s_off = Settings {
            systemd: "0".into(),
            ..Default::default()
        };
        let off_rows = build_tree(&s_off, &Settings::default(), "systemd", &closed, "");
        assert!(off_rows.iter().any(|r| matches!(
            r,
            TreeRow::Setting {
                meta,
                dimmed: true,
                ..
            } if meta.key == "journald_storage"
        )));
    }

    #[test]
    fn empty_title_groups_keep_their_toggle() {
        let s = Settings::default();
        let rows = build_tree(&s, &Settings::default(), "systemd", &BTreeSet::new(), "");
        assert!(rows
            .iter()
            .any(|r| matches!(r, TreeRow::Setting { meta, .. } if meta.key == "systemd")));
        let proxy_rows = build_tree(&s, &Settings::default(), "proxy", &BTreeSet::new(), "");
        assert!(proxy_rows
            .iter()
            .any(|r| matches!(r, TreeRow::Setting { meta, .. } if meta.key == "proxy_enabled")));
    }

    #[test]
    fn cursor_clamps_when_tree_shrinks_or_filter_empties() {
        let mut idx = 5usize;
        clamp_index(&mut idx, 3);
        assert_eq!(idx, 2);
        clamp_index(&mut idx, 0);
        assert_eq!(idx, 0);
        let mut s = Settings {
            container_runtime: "podman".into(),
            ..Default::default()
        };
        let rows = build_tree(&s, &Settings::default(), "containers", &BTreeSet::new(), "");
        let mut cursor = rows.len().saturating_sub(1);
        s.container_runtime = "none".into();
        let shrunk = build_tree(&s, &Settings::default(), "containers", &BTreeSet::new(), "");
        assert!(shrunk.len() < rows.len());
        clamp_index(&mut cursor, shrunk.len());
        assert!(cursor < shrunk.len());
        let mut filtered_cursor = 4usize;
        let filtered = build_tree(
            &s,
            &Settings::default(),
            "containers",
            &BTreeSet::new(),
            "no-such-setting-xyz",
        );
        assert!(filtered.is_empty());
        clamp_index(&mut filtered_cursor, filtered.len());
        assert_eq!(filtered_cursor, 0);
    }

    #[test]
    fn modified_highlight_and_reset_field_and_module() {
        let mut s = Settings::default();
        assert_eq!(
            module_modified_count(&s, &Settings::default(), "security"),
            0
        );
        s.firewall = "0".into();
        let meta = setting_meta_by_key("firewall").unwrap();
        assert!(setting_is_dirty(&s, &Settings::default(), meta.key));
        assert_eq!(
            module_modified_count(&s, &Settings::default(), "security"),
            1
        );
        assert!(reset_setting(&mut s, "firewall"));
        assert!(!setting_is_dirty(&s, &Settings::default(), meta.key));
        s.fail2ban_bantime = "2h".into();
        s.firewall_ports = "80/tcp".into();
        assert_eq!(
            module_modified_count(&s, &Settings::default(), "security"),
            2
        );
        assert_eq!(reset_module(&mut s, "security"), 2);
        assert_eq!(
            module_modified_count(&s, &Settings::default(), "security"),
            0
        );
    }

    #[test]
    fn enum_cycle_and_presets() {
        let mut s = Settings::default();
        let meta = setting_meta_by_key("proxy_scope").unwrap();
        assert!(cycle_enum(&mut s, meta, true));
        assert_eq!(s.proxy_scope, "session");
        assert!(cycle_enum(&mut s, meta, false));
        assert_eq!(s.proxy_scope, "persistent");
        let mut selected = [false; 9];
        let docker = PRESETS.iter().find(|p| p.id == "docker").unwrap();
        apply_preset(&mut s, &mut selected, docker);
        assert_eq!(s.container_runtime, "docker");
        assert!(selected[8]);
    }
}
