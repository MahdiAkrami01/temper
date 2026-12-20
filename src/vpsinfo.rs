// SPDX-License-Identifier: AGPL-3.0-or-later

//! Read-only host diagnostics for the VPS inspector: hardware identity,
//! virtualization flags, disks and kernel boot options.

use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct DiskInfo {
    pub name: String,
    pub size_gb: f64,
    pub rotational: bool,
    pub model: String,
}

#[derive(Debug, Clone, Default)]
pub struct VpsInfo {
    pub virt: String,
    pub product: String,
    pub vendor: String,
    pub board: String,
    pub cpu_model: String,
    pub cores: usize,
    pub threads: usize,
    pub flags: Vec<String>,
    pub aes: bool,
    pub virt_flags: bool,
    pub mem_total_mb: u64,
    pub swap_total_mb: u64,
    pub disks: Vec<DiskInfo>,
    pub kernel_cmdline: String,
    pub timezone: String,
    pub init: String,
    pub pkg_mgr: String,
    pub temps: Vec<(String, f32)>,
}

fn read_trim(path: &str) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn read_u64(path: &str) -> u64 {
    read_trim(path).parse().unwrap_or(0)
}

/// Extract the IANA zone from a `/etc/localtime` target such as
/// `/usr/share/zoneinfo/Asia/Tehran`.
pub fn parse_zoneinfo_target(link: &str) -> Option<String> {
    let idx = link.find("zoneinfo/")?;
    let zone = link[idx + "zoneinfo/".len()..].trim_matches('/');
    if zone.is_empty() {
        None
    } else {
        Some(zone.to_string())
    }
}

fn detect_timezone() -> String {
    let direct = read_trim("/etc/timezone");
    if !direct.is_empty() {
        return direct;
    }
    if let Ok(link) = fs::read_link("/etc/localtime") {
        if let Some(zone) = parse_zoneinfo_target(&link.to_string_lossy()) {
            return zone;
        }
    }
    let out = Command::new("timedatectl")
        .args(["show", "-p", "Timezone", "--value"])
        .output();
    if let Ok(out) = out {
        let zone = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !zone.is_empty() {
            return zone;
        }
    }
    "unknown".to_string()
}

/// Read hardware temperatures from sysfs (millidegrees Celsius), falling back
/// to thermal zones when hwmon reports nothing. Zero subprocesses, capped at
/// 12 entries.
pub fn collect_temperatures_from(hwmon_root: &Path, thermal_root: &Path) -> Vec<(String, f32)> {
    let mut out: Vec<(String, f32)> = Vec::new();
    if let Ok(rd) = fs::read_dir(hwmon_root) {
        let mut dirs: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if out.len() >= 12 {
                break;
            }
            let chip = fs::read_to_string(dir.join("name"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| {
                    dir.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                });
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut inputs: Vec<std::path::PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("temp") && n.ends_with("_input"))
                        .unwrap_or(false)
                })
                .collect();
            inputs.sort();
            for input in inputs {
                if out.len() >= 12 {
                    break;
                }
                let Ok(raw) = fs::read_to_string(&input) else {
                    continue;
                };
                let Ok(milli) = raw.trim().parse::<i64>() else {
                    continue;
                };
                let temp = milli as f32 / 1000.0;
                // Bogus sentinel readings (for example -273150) are ignored.
                if !(-50.0..=150.0).contains(&temp) {
                    continue;
                }
                let label = input
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.replace("_input", "_label"))
                    .and_then(|label| fs::read_to_string(dir.join(label)).ok())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let name = if label.is_empty() || label == chip {
                    chip.clone()
                } else {
                    format!("{} ({})", chip, label)
                };
                out.push((name, temp));
            }
        }
    }
    if out.is_empty() {
        if let Ok(rd) = fs::read_dir(thermal_root) {
            let mut zones: Vec<std::path::PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("thermal_zone"))
                        .unwrap_or(false)
                })
                .collect();
            zones.sort();
            for zone in zones {
                if out.len() >= 12 {
                    break;
                }
                let Ok(raw) = fs::read_to_string(zone.join("temp")) else {
                    continue;
                };
                let Ok(milli) = raw.trim().parse::<i64>() else {
                    continue;
                };
                let temp = milli as f32 / 1000.0;
                if !(-50.0..=150.0).contains(&temp) {
                    continue;
                }
                let zone_type = fs::read_to_string(zone.join("type"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|_| {
                        zone.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    });
                out.push((zone_type, temp));
            }
        }
    }
    out.truncate(12);
    out
}

pub fn parse_cpuinfo(text: &str) -> (String, usize, Vec<String>) {
    let mut model = String::new();
    let mut logical = 0usize;
    let mut flags: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let value = v.trim();
            match key {
                "processor" => logical += 1,
                "model name" if model.is_empty() => model = value.to_string(),
                "flags" if flags.is_empty() => {
                    flags = value.split_whitespace().map(str::to_string).collect();
                }
                _ => {}
            }
        }
    }
    (model, logical, flags)
}

/// Parse `/sys/block/<dev>/size` (512-byte sectors) into GiB.
pub fn sectors_to_gb(sectors: u64) -> f64 {
    sectors as f64 * 512.0 / (1024.0 * 1024.0 * 1024.0)
}

pub fn collect() -> VpsInfo {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let (cpu_model, threads, flags) = parse_cpuinfo(&cpuinfo);
    let cores = crate::sys::cpu_cores();

    let mem_total_kb = crate::sys::meminfo_kb("MemTotal");
    let swap_total_kb = crate::sys::meminfo_kb("SwapTotal");

    let mut disks = Vec::new();
    if let Ok(rd) = fs::read_dir("/sys/block") {
        let mut names: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| !n.starts_with("loop") && !n.starts_with("ram") && !n.starts_with("zram"))
            .collect();
        names.sort();
        for name in names {
            let base = format!("/sys/block/{}", name);
            if !Path::new(&base).exists() {
                continue;
            }
            disks.push(DiskInfo {
                size_gb: sectors_to_gb(read_u64(&format!("{}/size", base))),
                rotational: read_u64(&format!("{}/queue/rotational", base)) == 1,
                model: read_trim(&format!("{}/device/model", base)),
                name,
            });
        }
    }

    let virt_flag = flags
        .iter()
        .any(|f| f == "vmx" || f == "svm" || f == "hypervisor");
    let aes = flags.iter().any(|f| f == "aes");
    let hypervisor = crate::sys::EnvInfo::detect();

    VpsInfo {
        virt: hypervisor.virt_type,
        product: read_trim("/sys/class/dmi/id/product_name"),
        vendor: read_trim("/sys/class/dmi/id/sys_vendor"),
        board: read_trim("/sys/class/dmi/id/board_name"),
        cpu_model,
        cores,
        threads,
        aes,
        virt_flags: virt_flag,
        flags,
        mem_total_mb: mem_total_kb / 1024,
        swap_total_mb: swap_total_kb / 1024,
        disks,
        kernel_cmdline: read_trim("/proc/cmdline"),
        timezone: detect_timezone(),
        init: if Path::new("/run/systemd/system").exists() {
            "systemd".into()
        } else {
            "sysv/openrc".into()
        },
        pkg_mgr: hypervisor.pkg_mgr,
        temps: collect_temperatures_from(
            Path::new("/sys/class/hwmon"),
            Path::new("/sys/class/thermal"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoneinfo_symlink_targets_parse() {
        assert_eq!(
            parse_zoneinfo_target("/usr/share/zoneinfo/Asia/Tehran"),
            Some("Asia/Tehran".to_string())
        );
        assert_eq!(
            parse_zoneinfo_target("../usr/share/zoneinfo/UTC"),
            Some("UTC".to_string())
        );
        assert_eq!(parse_zoneinfo_target("/etc/localtime"), None);
    }

    #[test]
    fn temperatures_read_hwmon_then_fall_back_to_thermal_zones() {
        let root = std::env::temp_dir().join(format!(
            "temper-hwmon-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&root);
        let hwmon = root.join("hwmon");
        let thermal = root.join("thermal");
        fs::create_dir_all(hwmon.join("hwmon0")).unwrap();
        fs::write(hwmon.join("hwmon0/name"), "coretemp\n").unwrap();
        fs::write(hwmon.join("hwmon0/temp1_input"), "45000\n").unwrap();
        fs::write(hwmon.join("hwmon0/temp1_label"), "Core 0\n").unwrap();
        fs::write(hwmon.join("hwmon0/temp2_input"), "52000\n").unwrap();
        let rows = collect_temperatures_from(&hwmon, &thermal);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "coretemp (Core 0)");
        assert!((rows[0].1 - 45.0).abs() < f32::EPSILON);
        assert_eq!(rows[1].0, "coretemp");
        assert!((rows[1].1 - 52.0).abs() < f32::EPSILON);

        let empty = root.join("empty");
        fs::create_dir_all(empty.join("hwmon")).unwrap();
        fs::create_dir_all(thermal.join("thermal_zone0")).unwrap();
        fs::write(thermal.join("thermal_zone0/type"), "x86_pkg_temp\n").unwrap();
        fs::write(thermal.join("thermal_zone0/temp"), "40000\n").unwrap();
        let rows = collect_temperatures_from(&empty.join("hwmon"), &thermal);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "x86_pkg_temp");
        assert!((rows[0].1 - 40.0).abs() < f32::EPSILON);
        // Sentinel readings are dropped and the list is capped at 12.
        for i in 0..20 {
            fs::write(
                hwmon.join(format!("hwmon0/temp{}_input", i + 10)),
                if i == 0 { "-273150\n" } else { "30000\n" },
            )
            .unwrap();
        }
        let rows = collect_temperatures_from(&hwmon, &thermal);
        assert_eq!(rows.len(), 12);
        assert!(rows.iter().all(|(_, t)| (-50.0..=150.0).contains(t)));
        assert!(!rows
            .iter()
            .any(|(_, t)| (*t - (-273.15)).abs() < f32::EPSILON));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cpuinfo_parses_model_threads_and_flags() {
        let text = "\
processor\t: 0
model name\t: AMD EPYC 7763
flags\t\t: fpu vme aes vmx

processor\t: 1
model name\t: AMD EPYC 7763
";
        let (model, threads, flags) = parse_cpuinfo(text);
        assert_eq!(model, "AMD EPYC 7763");
        assert_eq!(threads, 2);
        assert!(flags.contains(&"aes".to_string()));
        assert!(flags.contains(&"vmx".to_string()));
    }

    #[test]
    fn sectors_convert_to_gib() {
        assert!((sectors_to_gb(2 * 1024 * 1024) - 1.0).abs() < 0.001);
    }
}
