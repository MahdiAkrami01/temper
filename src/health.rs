// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::Settings;
use crate::sys::cmd::have;
use crate::sys::{
    cpu_cores, cpu_model, disk_root_summary, format_mb, is_zram_active, ram_available_mb,
    ram_total_mb, swap_summary, zram_device_exists, EnvInfo,
};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Skip,
    Fail,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Warn => "WARN",
            Status::Skip => "SKIP",
            Status::Fail => "FAIL",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HealthRow {
    pub status: Status,
    pub check: String,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct SystemInfo {
    pub os: String,
    pub family: String,
    pub pkg_mgr: String,
    pub kernel: String,
    pub arch: String,
    pub arch_raw: String,
    pub cpu: String,
    pub cores: usize,
    pub mem_total: u64,
    pub mem_avail: u64,
    pub disk: String,
    pub swap: String,
    pub virt: String,
    pub client_ip: String,
}

impl SystemInfo {
    pub fn collect() -> Self {
        let env = EnvInfo::detect();
        let os = if !env.os_pretty_name.is_empty() {
            env.os_pretty_name.clone()
        } else if !env.os_name.is_empty() {
            format!("{} {}", env.os_name, env.os_version_id)
        } else {
            format!("{} {}", env.os_id, env.os_version_id)
        };
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| String::from("unknown"));
        let cpu = cpu_model();
        let cpu_short: String = cpu.chars().take(60).collect();
        let client_ip = crate::sys::current_ssh_client_ip()
            .unwrap_or_else(|| "unknown (not an SSH session)".to_string());
        SystemInfo {
            os,
            family: env.os_family.clone(),
            pkg_mgr: env.pkg_mgr.clone(),
            kernel,
            arch: env.arch.clone(),
            arch_raw: env.arch_raw.clone(),
            cpu: cpu_short,
            cores: cpu_cores(),
            mem_total: ram_total_mb(),
            mem_avail: ram_available_mb(),
            disk: disk_root_summary(),
            swap: swap_summary(),
            virt: env.virt_label(),
            client_ip,
        }
    }

    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("OS ............ {}", self.os),
            format!(
                "Family ........ {} (package manager: {})",
                self.family,
                if self.pkg_mgr.is_empty() {
                    "unknown"
                } else {
                    &self.pkg_mgr
                }
            ),
            format!("Kernel ........ {}", self.kernel),
            format!("Architecture .. {} ({})", self.arch, self.arch_raw),
            format!("CPU ........... {} ({} cores)", self.cpu, self.cores),
            format!(
                "Memory ........ {} total, {} available",
                format_mb(self.mem_total),
                format_mb(self.mem_avail)
            ),
            format!("Disk (/) ...... {}", self.disk),
            format!("Swap / ZRAM ... {}", self.swap),
            format!("Virtualization  {}", self.virt),
            format!("SSH client IP . {}", self.client_ip),
        ]
    }
}

#[derive(Debug, Clone)]
pub struct HealthReport {
    pub info: SystemInfo,
    pub preset_name: String,
    pub rows: Vec<HealthRow>,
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

fn sysctl(key: &str) -> Option<String> {
    capture("sysctl", &["-n", key]).filter(|s| !s.is_empty())
}

fn zram_disksize_bytes() -> Option<u64> {
    fs::read_to_string("/sys/block/zram0/disksize")
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

fn zram_size_mib(reported: u64, disksize_bytes: Option<u64>) -> u64 {
    if reported == 0 {
        disksize_bytes.unwrap_or(0) / 1_048_576
    } else {
        reported
    }
}

fn sshd_bin() -> Option<String> {
    if have("sshd") {
        Some("sshd".into())
    } else if Path::new("/usr/sbin/sshd").exists() {
        Some("/usr/sbin/sshd".into())
    } else {
        None
    }
}

fn service_active(unit: &str) -> bool {
    Path::new("/run/systemd/system").is_dir()
        && have("systemctl")
        && Command::new("systemctl")
            .args(["is-active", "--quiet", unit])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
}

fn timed_run(program: &str, args: &[&str], secs: u64) -> String {
    if have("timeout") {
        let mut all = vec![secs.to_string(), program.to_string()];
        all.extend(args.iter().map(|s| s.to_string()));
        Command::new("timeout")
            .args(&all)
            .output()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
            })
            .unwrap_or_default()
    } else {
        capture_any(program, args).unwrap_or_default()
    }
}

fn auto_update_row(family: &str) -> HealthRow {
    if family == "debian" {
        if Path::new("/etc/apt/apt.conf.d/52-temper-unattended-upgrades").exists() {
            HealthRow {
                status: Status::Ok,
                check: "Auto security updates".into(),
                detail: "unattended-upgrades drop-in present".into(),
            }
        } else {
            HealthRow {
                status: Status::Skip,
                check: "Auto security updates".into(),
                detail: "not configured by temper".into(),
            }
        }
    } else if Path::new("/etc/dnf/automatic.conf").exists() {
        let security = fs::read_to_string("/etc/dnf/automatic.conf")
            .map(|t| {
                t.lines().any(|l| {
                    l.trim()
                        .strip_prefix("upgrade_type")
                        .map(|r| r.trim_start().starts_with('=') && r.contains("security"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if security {
            HealthRow {
                status: Status::Ok,
                check: "Auto security updates".into(),
                detail: "dnf-automatic security mode configured".into(),
            }
        } else {
            HealthRow {
                status: Status::Warn,
                check: "Auto security updates".into(),
                detail: "/etc/dnf/automatic.conf present but not security-only".into(),
            }
        }
    } else {
        HealthRow {
            status: Status::Skip,
            check: "Auto security updates".into(),
            detail: "not configured by temper".into(),
        }
    }
}

fn ssh_port_effective(settings: &Settings) -> String {
    if let Some(bin) = sshd_bin() {
        if let Some(out) = capture(&bin, &["-T"]) {
            for line in out.lines() {
                let mut parts = line.split_whitespace();
                if parts.next() == Some("port") {
                    if let Some(p) = parts.next() {
                        return p.to_string();
                    }
                }
            }
        }
    }
    if settings.ssh_port.is_empty() {
        "22".into()
    } else {
        settings.ssh_port.clone()
    }
}

fn docker_health_row() -> HealthRow {
    if !have("docker") {
        return HealthRow {
            status: Status::Fail,
            check: "Docker CE".into(),
            detail: "docker binary not found".into(),
        };
    }
    let dver = capture("docker", &["--version"]).unwrap_or_default();
    let dcver = capture("docker", &["compose", "version"]).unwrap_or_default();
    let dstate = if service_active("docker") {
        "active"
    } else {
        "inactive"
    };
    if !dcver.is_empty() {
        HealthRow {
            status: Status::Ok,
            check: "Docker CE".into(),
            detail: format!("{} | {} | service: {}", dver, dcver, dstate),
        }
    } else {
        HealthRow {
            status: Status::Warn,
            check: "Docker CE".into(),
            detail: format!(
                "{} | docker compose plugin unavailable | service: {}",
                dver, dstate
            ),
        }
    }
}

fn podman_health_row() -> HealthRow {
    if !have("podman") {
        return HealthRow {
            status: Status::Fail,
            check: "Podman + Compose".into(),
            detail: "podman binary not found".into(),
        };
    }
    let pver = capture("podman", &["--version"]).unwrap_or_default();
    let compose_out = timed_run("podman", &["compose", "-v"], 20);
    let compose_line = compose_out
        .lines()
        .find(|l| l.contains("Docker Compose version"))
        .unwrap_or("")
        .to_string();
    let mut compose_extra = String::new();
    if have("docker") {
        let docker_out = timed_run("docker", &["compose", "-v"], 20);
        if let Some(line) = docker_out
            .lines()
            .find(|l| l.contains("Docker Compose version"))
        {
            compose_extra = format!(" | docker compose -v: {}", line);
        }
    }
    let psock = if service_active("podman.socket") {
        "active"
    } else {
        "inactive"
    };
    if !compose_line.is_empty() {
        HealthRow {
            status: Status::Ok,
            check: "Podman + Compose".into(),
            detail: format!(
                "{} | podman compose -v: {}{} | podman.socket: {}",
                pver, compose_line, compose_extra, psock
            ),
        }
    } else {
        HealthRow {
            status: Status::Warn,
            check: "Podman + Compose".into(),
            detail: format!(
                "{} | podman compose needs Podman 4.7+; use /usr/local/bin/docker-compose directly (DOCKER_HOST=unix:///run/podman/podman.sock) | podman.socket: {}",
                pver, psock
            ),
        }
    }
}

fn collect_rows(settings: &Settings, info: &SystemInfo) -> Vec<HealthRow> {
    let mut rows = Vec::new();
    let hostname = capture("hostname", &[]).unwrap_or_else(|| "unknown".into());
    rows.push(HealthRow {
        status: Status::Ok,
        check: "Platform".into(),
        detail: format!(
            "{} ({}, {}) | kernel {} | {}",
            info.os,
            info.family,
            if info.pkg_mgr.is_empty() {
                "unknown"
            } else {
                &info.pkg_mgr
            },
            info.kernel,
            info.arch
        ),
    });
    rows.push(HealthRow {
        status: Status::Ok,
        check: "Hostname".into(),
        detail: format!("{} | virt: {}", hostname, info.virt),
    });

    // Timezone / NTP
    let systemd = Path::new("/run/systemd/system").is_dir() && have("systemctl");
    let mut tz = String::new();
    let mut ntp_state = String::new();
    if systemd && have("timedatectl") {
        if let Some(v) = capture("timedatectl", &["show", "-p", "Timezone", "--value"]) {
            tz = v;
        }
        if let Some(v) = capture("timedatectl", &["show", "-p", "NTPSynchronized", "--value"]) {
            ntp_state = v;
        }
    }
    if tz.is_empty() {
        if let Ok(t) = fs::read_to_string("/etc/timezone") {
            tz = t.lines().next().unwrap_or("").trim().to_string();
        }
    }
    if tz.is_empty() {
        tz = "unknown".into();
    }
    if !ntp_state.is_empty() {
        rows.push(HealthRow {
            status: Status::Ok,
            check: "Timezone / NTP".into(),
            detail: format!("timezone={} | NTP synchronized={}", tz, ntp_state),
        });
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "Timezone / NTP".into(),
            detail: format!(
                "timezone={} | timedatectl unavailable (non-systemd environment)",
                tz
            ),
        });
    }

    // ZRAM / swap
    let mut zram_detail = String::new();
    if have("zramctl") {
        if let Some(out) = capture(
            "zramctl",
            &["--noheadings", "--output", "NAME,ALGORITHM,DISKSIZE"],
        ) {
            if let Some(line) = out.lines().next() {
                let c: Vec<&str> = line.split_whitespace().collect();
                if c.len() >= 3 {
                    let mib = zram_size_mib(
                        c[2].parse::<u64>().unwrap_or(0) / 1_048_576,
                        zram_disksize_bytes(),
                    );
                    zram_detail = format!("{} algo={} size={}MiB", c[0], c[1], mib);
                }
            }
        }
    }
    if is_zram_active() {
        rows.push(HealthRow {
            status: Status::Ok,
            check: "ZRAM swap".into(),
            detail: format!(
                "active: {}",
                if zram_detail.is_empty() {
                    swap_summary()
                } else {
                    zram_detail.clone()
                }
            ),
        });
    } else if zram_device_exists() {
        rows.push(HealthRow {
            status: Status::Warn,
            check: "ZRAM swap".into(),
            detail: format!(
                "zram0 exists but is not active as swap ({})",
                if zram_detail.is_empty() {
                    "no zramctl"
                } else {
                    &zram_detail
                }
            ),
        });
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "ZRAM swap".into(),
            detail: format!("no zram device active | swap: {}", swap_summary()),
        });
    }
    rows.push(HealthRow {
        status: Status::Ok,
        check: "Swap devices".into(),
        detail: swap_summary(),
    });

    // tuned
    if have("tuned-adm") {
        let active = capture("tuned-adm", &["active"])
            .and_then(|o| {
                o.lines().find_map(|l| {
                    l.trim()
                        .strip_prefix("Current active profile:")
                        .map(|s| s.trim().to_string())
                })
            })
            .unwrap_or_default();
        if !active.is_empty() {
            rows.push(HealthRow {
                status: Status::Ok,
                check: "tuned".into(),
                detail: format!("active profile: {}", active),
            });
        } else {
            rows.push(HealthRow {
                status: Status::Warn,
                check: "tuned".into(),
                detail: "tuned-adm present but no active profile reported".into(),
            });
        }
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "tuned".into(),
            detail: "tuned-adm not installed".into(),
        });
    }

    // sysctl / BBR
    if have("sysctl") {
        let cc = sysctl("net.ipv4.tcp_congestion_control").unwrap_or_else(|| "?".into());
        let qdisc = sysctl("net.core.default_qdisc").unwrap_or_else(|| "?".into());
        let swappiness = sysctl("vm.swappiness").unwrap_or_else(|| "?".into());
        let rp = sysctl("net.ipv4.conf.all.rp_filter").unwrap_or_else(|| "?".into());
        if cc == "bbr" && qdisc == "fq" {
            rows.push(HealthRow {
                status: Status::Ok,
                check: "TCP BBR + FQ".into(),
                detail: format!(
                    "tcp_congestion_control={} default_qdisc={} swappiness={} rp_filter={}",
                    cc, qdisc, swappiness, rp
                ),
            });
        } else {
            rows.push(HealthRow {
                status: Status::Warn,
                check: "TCP BBR + FQ".into(),
                detail: format!(
                    "tcp_congestion_control={} default_qdisc={} (expected bbr + fq) swappiness={}",
                    cc, qdisc, swappiness
                ),
            });
        }
        let watches = sysctl("fs.inotify.max_user_watches").unwrap_or_else(|| "?".into());
        rows.push(HealthRow {
            status: Status::Ok,
            check: "inotify / file-max".into(),
            detail: format!("max_user_watches={}", watches),
        });
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "TCP BBR + FQ".into(),
            detail: "sysctl not available".into(),
        });
        rows.push(HealthRow {
            status: Status::Skip,
            check: "inotify / file-max".into(),
            detail: "sysctl not available".into(),
        });
    }

    // journald
    if Path::new("/etc/systemd/journald.conf.d/99-temper.conf").exists() {
        let state = if systemd {
            capture("systemctl", &["is-active", "systemd-journald"])
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "inactive".into())
        } else {
            "configured".into()
        };
        rows.push(HealthRow {
            status: Status::Ok,
            check: "journald".into(),
            detail: format!("drop-in present | service: {}", state),
        });
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "journald".into(),
            detail: "temper drop-in not present".into(),
        });
    }

    // SSH
    if let Some(bin) = sshd_bin() {
        let output = Command::new(&bin).arg("-t").output();
        let (test_ok, test_err) = match output {
            Ok(o) => (
                o.status.success(),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
                .to_ascii_lowercase(),
            ),
            Err(e) => (false, e.to_string().to_ascii_lowercase()),
        };
        let eff_port = ssh_port_effective(settings);
        let mut listens = "not detected";
        if have("ss") {
            if let Some(out) = capture("ss", &["-ltn"]) {
                let needle = format!(":{}", eff_port);
                if out.lines().any(|l| {
                    l.split_whitespace()
                        .nth(3)
                        .map(|a| a.ends_with(&needle))
                        .unwrap_or(false)
                }) {
                    listens = "listening";
                }
            }
        }
        if test_ok {
            rows.push(HealthRow {
                status: Status::Ok,
                check: "SSH".into(),
                detail: format!("sshd -t ok | effective port {} ({})", eff_port, listens),
            });
        } else {
            let non_root = unsafe { libc::geteuid() } != 0;
            let dropin_exists =
                Path::new("/etc/ssh/sshd_config.d/99-temper-hardening.conf").exists();
            let permission_denied = test_err.contains("permission denied");
            if non_root && (permission_denied || !dropin_exists) {
                rows.push(HealthRow {
                    status: Status::Skip,
                    check: "SSH".into(),
                    detail: "requires root for sshd -t".into(),
                });
            } else {
                rows.push(HealthRow {
                    status: Status::Fail,
                    check: "SSH".into(),
                    detail:
                        "sshd -t failed - inspect /etc/ssh/sshd_config.d/99-temper-hardening.conf"
                            .into(),
                });
            }
        }
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "SSH".into(),
            detail: "sshd not installed".into(),
        });
    }

    // Firewall
    match crate::firewall::backend() {
        "ufw" => {
            let full = capture("ufw", &["status"]).unwrap_or_default();
            let line = full
                .lines()
                .next()
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            if line == "Status: active" {
                let rules: Vec<String> = full
                    .lines()
                    .skip(1)
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && l.contains("ALLOW"))
                    .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect();
                let detail = if rules.is_empty() {
                    "active | no allow rules reported".to_string()
                } else {
                    format!(
                        "active | {}",
                        rules.iter().take(8).cloned().collect::<Vec<_>>().join("; ")
                    )
                };
                rows.push(HealthRow {
                    status: Status::Ok,
                    check: "Firewall (ufw)".into(),
                    detail,
                });
            } else {
                rows.push(HealthRow {
                    status: Status::Warn,
                    check: "Firewall (ufw)".into(),
                    detail: if line.is_empty() {
                        "status unavailable".into()
                    } else {
                        line
                    },
                });
            }
        }
        "firewalld" => {
            let running = Command::new("firewall-cmd")
                .arg("--state")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if running {
                let ports = capture("firewall-cmd", &["--list-ports"])
                    .map(|p| p.replace('\n', " "))
                    .filter(|p| !p.trim().is_empty())
                    .unwrap_or_else(|| "none".into());
                rows.push(HealthRow {
                    status: Status::Ok,
                    check: "Firewall (firewalld)".into(),
                    detail: format!("running | open ports: {}", ports.trim()),
                });
            } else {
                rows.push(HealthRow {
                    status: Status::Warn,
                    check: "Firewall (firewalld)".into(),
                    detail: "firewalld is not running".into(),
                });
            }
        }
        _ => {
            rows.push(HealthRow {
                status: Status::Skip,
                check: "Firewall".into(),
                detail: "no firewall tool installed".into(),
            });
        }
    }

    // fail2ban
    if have("fail2ban-client") {
        if service_active("fail2ban") {
            let jails = capture("fail2ban-client", &["status"])
                .and_then(|o| {
                    o.lines().find_map(|l| {
                        l.trim()
                            .strip_prefix("Jail list:")
                            .map(|s| s.trim().to_string())
                    })
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "none".into());
            rows.push(HealthRow {
                status: Status::Ok,
                check: "fail2ban".into(),
                detail: format!("active | jails: {}", jails),
            });
        } else if Path::new("/etc/fail2ban/jail.d/99-temper.local").exists() {
            rows.push(HealthRow {
                status: Status::Warn,
                check: "fail2ban".into(),
                detail: "configured but service is not active".into(),
            });
        } else {
            rows.push(HealthRow {
                status: Status::Skip,
                check: "fail2ban".into(),
                detail: "installed but not configured".into(),
            });
        }
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "fail2ban".into(),
            detail: "fail2ban-client not installed".into(),
        });
    }

    // SELinux / AppArmor MAC enforcement
    match crate::mac::detect_mac_kind() {
        crate::mac::MacKind::SeLinux => {
            let st = crate::mac::collect_selinux_status();
            match st.live_mode.as_str() {
                "Enforcing" => rows.push(HealthRow {
                    status: Status::Ok,
                    check: "SELinux / AppArmor".into(),
                    detail: format!(
                        "SELinux Enforcing ({}) | boot {}",
                        st.policy_type, st.boot_mode
                    ),
                }),
                "Permissive" => rows.push(HealthRow {
                    status: Status::Warn,
                    check: "SELinux / AppArmor".into(),
                    detail: format!(
                        "SELinux Permissive ({}) — recommended: setenforce 1",
                        st.policy_type
                    ),
                }),
                _ => rows.push(HealthRow {
                    status: Status::Warn,
                    check: "SELinux / AppArmor".into(),
                    detail: "SELinux Disabled — enable it in /etc/selinux/config and reboot".into(),
                }),
            }
        }
        crate::mac::MacKind::AppArmor => {
            let st = crate::mac::collect_apparmor_status();
            if st.active {
                rows.push(HealthRow {
                    status: Status::Ok,
                    check: "SELinux / AppArmor".into(),
                    detail: format!(
                        "AppArmor active ({} enforced, {} complain)",
                        st.enforced, st.complain
                    ),
                });
            } else {
                rows.push(HealthRow {
                    status: Status::Warn,
                    check: "SELinux / AppArmor".into(),
                    detail: "AppArmor is present but not active".into(),
                });
            }
        }
        crate::mac::MacKind::None => rows.push(HealthRow {
            status: Status::Skip,
            check: "SELinux / AppArmor".into(),
            detail: "no SELinux or AppArmor LSM detected".into(),
        }),
    }

    rows.push(auto_update_row(&info.family));

    // Containers — skip the Docker CE row when `docker` is the podman-docker
    // shim (Podman emulating the Docker CLI, not Docker Engine).
    let docker_shim = crate::containers::docker_is_podman_shim();
    match settings.container_runtime.to_ascii_lowercase().as_str() {
        "docker" => {
            if docker_shim {
                if have("podman") {
                    rows.push(podman_health_row());
                }
            } else {
                rows.push(docker_health_row());
            }
        }
        "podman" => rows.push(podman_health_row()),
        _ => {
            let docker_installed = have("docker") && !docker_shim;
            let podman_installed = have("podman");
            if docker_installed {
                rows.push(docker_health_row());
            }
            if podman_installed {
                rows.push(podman_health_row());
            }
            if !docker_installed && !podman_installed {
                rows.push(HealthRow {
                    status: Status::Skip,
                    check: "Containers".into(),
                    detail: "runtime = none (no Docker or Podman installed)".into(),
                });
            }
        }
    }

    // lsd & aliases
    if have("lsd") {
        let lver = capture("lsd", &["--version"]).unwrap_or_default();
        if Path::new(crate::modules::packages::LSD_CONFIG_CANONICAL).exists() {
            rows.push(HealthRow {
                status: Status::Ok,
                check: "lsd".into(),
                detail: format!(
                    "{} | global config {}",
                    lver,
                    crate::modules::packages::LSD_CONFIG_CANONICAL
                ),
            });
        } else {
            rows.push(HealthRow {
                status: Status::Warn,
                check: "lsd".into(),
                detail: format!("{} | global config missing", lver),
            });
        }
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "lsd".into(),
            detail: "not installed".into(),
        });
    }
    let aliases = if settings.aliases_file.is_empty() {
        "/etc/profile.d/aliases.sh".to_string()
    } else {
        settings.aliases_file.clone()
    };
    if Path::new(&aliases).exists() {
        rows.push(HealthRow {
            status: Status::Ok,
            check: "Global aliases".into(),
            detail: aliases,
        });
    } else {
        rows.push(HealthRow {
            status: Status::Skip,
            check: "Global aliases".into(),
            detail: "not deployed".into(),
        });
    }

    // Reboot required (parity with Dashboard reboot detection)
    let reboot = reboot_required_for(&info.family);
    if reboot {
        rows.push(HealthRow {
            status: Status::Warn,
            check: "Reboot required".into(),
            detail: "yes - reboot manually during a maintenance window".into(),
        });
    } else {
        rows.push(HealthRow {
            status: Status::Ok,
            check: "Reboot required".into(),
            detail: "no".into(),
        });
    }

    rows
}

pub fn collect(settings: &Settings) -> HealthReport {
    let info = SystemInfo::collect();
    let rows = collect_rows(settings, &info);
    HealthReport {
        info,
        preset_name: settings.preset_name.trim().to_string(),
        rows,
    }
}

pub fn render_report_rows(report: &HealthReport, color: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "  {:<6} {:<26} {}\n",
        "STATUS", "CHECK", "LIVE STATE"
    ));
    for row in &report.rows {
        let mark = if color {
            match row.status {
                Status::Ok => "\x1b[32m",
                Status::Warn => "\x1b[33m",
                Status::Skip => "\x1b[2m",
                Status::Fail => "\x1b[31m",
            }
        } else {
            ""
        };
        let reset = if color { "\x1b[0m" } else { "" };
        out.push_str(&format!(
            "  {}[{:<4}]{} {:<26} {}\n",
            mark,
            row.status.label(),
            reset,
            row.check,
            row.detail
        ));
    }
    out
}

pub fn render_text(report: &HealthReport, color: bool) -> String {
    let mut out = String::new();
    out.push_str("System information\n");
    for line in report.info.lines() {
        out.push_str(&line);
        out.push('\n');
    }
    if !report.preset_name.is_empty() {
        out.push_str(&format!("Preset: {}\n", report.preset_name));
    }
    out.push_str("\nVerification & health report\n");
    out.push_str(&render_report_rows(report, color));
    out
}

/// `needs-restarting -r` exits 1 when a reboot is recommended.
fn needs_restarting_exit_reboots(code: Option<i32>) -> bool {
    code == Some(1)
}

fn command_exit_code(program: &str, args: &[&str]) -> Option<i32> {
    Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .ok()
        .and_then(|s| s.code())
}

fn reboot_required_with(
    family: &str,
    marker_exists: impl Fn(&str) -> bool,
    needs_restarting: impl Fn() -> Option<i32>,
    dnf_available: bool,
    dnf_needs_restarting: impl Fn() -> Option<i32>,
) -> bool {
    if marker_exists("/var/run/reboot-required") || marker_exists("/run/reboot-required") {
        return true;
    }
    if family == "rhel" {
        if needs_restarting_exit_reboots(needs_restarting()) {
            return true;
        }
        if dnf_available && needs_restarting_exit_reboots(dnf_needs_restarting()) {
            return true;
        }
    }
    false
}

fn reboot_required_for(family: &str) -> bool {
    reboot_required_with(
        family,
        |path| Path::new(path).exists(),
        || command_exit_code("needs-restarting", &["-r"]),
        have("dnf"),
        || command_exit_code("dnf", &["needs-restarting", "-r"]),
    )
}

#[allow(dead_code)]
pub fn has_reboot_required() -> bool {
    reboot_required_for(&EnvInfo::detect().os_family)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zram_size_falls_back_to_sysfs_disksize() {
        assert_eq!(zram_size_mib(0, Some(8_589_934_592)), 8192);
        assert_eq!(zram_size_mib(512, Some(8_589_934_592)), 512);
        assert_eq!(zram_size_mib(0, None), 0);
    }

    #[test]
    fn needs_restarting_exit_code_one_only_means_reboot_required() {
        assert!(needs_restarting_exit_reboots(Some(1)));
        assert!(!needs_restarting_exit_reboots(Some(0)));
        assert!(!needs_restarting_exit_reboots(Some(2)));
        assert!(!needs_restarting_exit_reboots(Some(127)));
        assert!(!needs_restarting_exit_reboots(None));
    }
}
