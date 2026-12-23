// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::sys::pkg::{pm_install, pm_refresh_once};
use crate::sys::{has_disk_swap, is_zram_active, ram_total_mb, zram_device_exists, Ctx};
use anyhow::{bail, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

fn generator_present() -> bool {
    let paths = [
        "/usr/lib/systemd/system-generators/zram-generator",
        "/usr/libexec/systemd/system-generators/zram-generator",
    ];
    if paths.iter().any(|p| {
        fs::metadata(p)
            .map(|m| {
                m.is_file()
                    && (std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0)
            })
            .unwrap_or(false)
    }) {
        return true;
    }
    crate::sys::cmd::have("zram-generator")
}

pub fn zram_size_valid(input: &str) -> bool {
    let s = input.trim();
    if s.is_empty() {
        return false;
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let positive_divisor = |n: &str| {
        !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
            && n.parse::<u64>().map(|v| v > 0).unwrap_or(false)
    };
    if compact == "ram" {
        return true;
    }
    if let Some(rest) = compact.strip_prefix("ram/") {
        return positive_divisor(rest);
    }
    if let Some(inner) = compact
        .strip_prefix("min(")
        .and_then(|x| x.strip_suffix(')'))
    {
        if let Some((left, right)) = inner.split_once(',') {
            let left_ok = left == "ram"
                || left
                    .strip_prefix("ram/")
                    .map(positive_divisor)
                    .unwrap_or(false);
            let right_ok = !right.is_empty() && right.chars().all(|c| c.is_ascii_digit());
            return left_ok && right_ok;
        }
    }
    false
}

pub fn zram_size_mb(spec: &str, ram_mb: u64) -> u64 {
    let compact: String = spec.chars().filter(|c| !c.is_whitespace()).collect();
    let mut n: u64;
    if compact.chars().all(|c| c.is_ascii_digit()) && !compact.is_empty() {
        return compact.parse().unwrap_or(0);
    } else if let Some(inner) = compact
        .strip_prefix("min(")
        .and_then(|x| x.strip_suffix(')'))
    {
        if let Some((left, cap_s)) = inner.split_once(',') {
            let div = left
                .strip_prefix("ram/")
                .and_then(|d| d.parse::<u64>().ok())
                .unwrap_or(1);
            let cap = cap_s.parse::<u64>().unwrap_or(4096);
            let d = if div == 0 { 1 } else { div };
            n = ram_mb / d;
            if n > cap {
                n = cap;
            }
        } else {
            n = (ram_mb / 2).min(4096);
        }
    } else if let Some(rest) = compact.strip_prefix("ram/") {
        let div = rest.parse::<u64>().unwrap_or(2);
        let d = if div == 0 { 1 } else { div };
        n = ram_mb / d;
    } else if compact == "ram" {
        n = ram_mb;
    } else {
        n = (ram_mb / 2).min(4096);
    }
    if n < 16 {
        n = 16;
    }
    n
}

fn validate_settings(ctx: &Ctx) -> bool {
    let s = &ctx.settings;
    let mut ok = true;
    if !zram_size_valid(&s.zram_size) {
        ctx.log.error(&format!(
            "Invalid TEMPER_ZRAM_SIZE '{}' (use MiB, 'ram', 'ram / N' or 'min(ram / N, M)')",
            s.zram_size
        ));
        ok = false;
    }
    let algo = s.zram_algo.to_ascii_lowercase();
    if !matches!(
        algo.as_str(),
        "zstd" | "lz4" | "lzo" | "lzo-rle" | "lz4hc" | "deflate" | "842"
    ) {
        ctx.log.error(&format!(
            "Unsupported TEMPER_ZRAM_ALGO '{}' (suggested: zstd, lz4, lzo-rle)",
            s.zram_algo
        ));
        ok = false;
    }
    if !crate::sys::valid_port(&s.zram_priority) {
        ctx.log.error(&format!(
            "Invalid TEMPER_ZRAM_PRIORITY '{}'",
            s.zram_priority
        ));
        ok = false;
    }
    ok
}

fn pick_algorithm(wanted: &str, available: &[String]) -> (String, bool) {
    if available.is_empty() || available.iter().any(|a| a == wanted) {
        return (wanted.to_string(), false);
    }
    for candidate in ["lz4", "lzo-rle", "lzo"] {
        if available.iter().any(|a| a == candidate) {
            return (candidate.to_string(), true);
        }
    }
    (wanted.to_string(), true)
}

fn resolve_algorithm(ctx: &mut Ctx) -> String {
    let wanted = ctx.settings.zram_algo.to_ascii_lowercase();
    if !ctx.dry_run {
        let _ = Command::new("modprobe")
            .arg("zram")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    if let Ok(text) = fs::read_to_string("/sys/block/zram0/comp_algorithm") {
        let algos: Vec<String> = text
            .split_whitespace()
            .map(|a| a.replace(['[', ']'], ""))
            .collect();
        let (picked, changed) = pick_algorithm(&wanted, &algos);
        if changed {
            if algos.iter().any(|a| a == &picked) {
                ctx.log.warn(&format!(
                    "Kernel zram does not support '{}' compression (available: {}); falling back to '{}'",
                    wanted,
                    algos.join(" "),
                    picked
                ));
            } else {
                ctx.log.warn(&format!(
                    "Kernel zram supports none of {}/lz4/lzo-rle/lzo (available: {}); keeping '{}'",
                    wanted,
                    algos.join(" "),
                    wanted
                ));
            }
        }
        return picked;
    }
    wanted
}

fn install_generator(ctx: &mut Ctx) -> bool {
    if generator_present() {
        return true;
    }
    let pkg = if ctx.env.os_family == "rhel" {
        "zram-generator"
    } else {
        "systemd-zram-generator"
    };
    if pm_refresh_once(ctx).is_err() {
        return false;
    }
    pm_install(ctx, &[pkg.to_string()]).is_ok() && generator_present()
}

fn write_generator_config(ctx: &mut Ctx, algo: &str) {
    let content = format!(
        "# Managed by temper - zram-generator configuration\n[zram0]\nzram-size = {}\ncompression-algorithm = {}\nswap-priority = {}\n",
        ctx.settings.zram_size, algo, ctx.settings.zram_priority
    );
    ctx.write_config_file("/etc/systemd/zram-generator.conf", 0o644, &content);
}

fn show_failure_reason(ctx: &mut Ctx) {
    if !crate::sys::cmd::have("journalctl") {
        return;
    }
    ctx.log
        .error("Last journal lines for systemd-zram-setup@zram0.service:");
    if let Ok(o) = Command::new("journalctl")
        .args([
            "-u",
            "systemd-zram-setup@zram0.service",
            "-n",
            "5",
            "--no-pager",
        ])
        .output()
    {
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            if !line.is_empty() {
                ctx.log.error(&format!("  {}", line));
            }
        }
    }
}

fn setup_generator(ctx: &mut Ctx, algo: &str) -> Result<()> {
    write_generator_config(ctx, algo);
    let changed = ctx.write_changed;
    if !ctx.is_systemd() {
        ctx.log.warn(
            "systemd is not running; zram-generator config written but zram0 was not started",
        );
        return Ok(());
    }
    ctx.run_cmd(
        "Reload systemd manager configuration",
        &["systemctl", "daemon-reload"],
    )?;
    if changed && (is_zram_active() || zram_device_exists()) {
        ctx.log
            .info("Reconfiguring zram0 live: stopping the old swap first");
        let _ = ctx.run_cmd(
            "Stop zram0 swap units",
            &[
                "systemctl",
                "stop",
                "dev-zram0.swap",
                "systemd-zram-setup@zram0.service",
            ],
        );
        if is_zram_active() {
            let _ = ctx.run_cmd("Turn off zram0 swap", &["swapoff", "/dev/zram0"]);
        }
        if Path::new("/sys/block/zram0/reset").exists()
            && !ctx.dry_run
            && fs::write("/sys/block/zram0/reset", "1\n").is_err()
        {
            ctx.log.warn(
                "Could not reset /sys/block/zram0; the new configuration applies on next reboot",
            );
        }
    }
    if !changed && is_zram_active() {
        ctx.log
            .debug("zram0 is already active with the configured settings");
        return Ok(());
    }
    if let Err(e) = ctx.run_cmd(
        "Start dev-zram0.swap (format zram0 and enable swap)",
        &["systemctl", "start", "dev-zram0.swap"],
    ) {
        ctx.log.error("dev-zram0.swap failed to start");
        show_failure_reason(ctx);
        return Err(e);
    }
    Ok(())
}

fn install_zram_tools(ctx: &mut Ctx) -> bool {
    let present = crate::sys::cmd::have("zramctl")
        && Path::new("/usr/sbin/zramswap").exists()
        && Path::new("/etc/default/zramswap").exists();
    if present {
        return true;
    }
    if ctx.env.os_family != "debian" {
        return false;
    }
    if pm_refresh_once(ctx).is_err() {
        return false;
    }
    if pm_install(ctx, &["zram-tools".to_string()]).is_err() {
        return false;
    }
    Path::new("/etc/default/zramswap").exists()
}

fn zram_tools_config(algo: &str, spec: &str, ram_mb: u64, priority: &str) -> String {
    let size_mb = zram_size_mb(spec, ram_mb);
    format!(
        "# Managed by temper - zram-tools configuration\nALGO={}\nSIZE={}\nPRIORITY={}\n",
        algo, size_mb, priority
    )
}

fn setup_zram_tools(ctx: &mut Ctx, algo: &str) -> Result<()> {
    let spec = ctx.settings.zram_size.clone();
    let content = zram_tools_config(algo, &spec, ram_total_mb(), &ctx.settings.zram_priority);
    ctx.write_config_file("/etc/default/zramswap", 0o644, &content);
    let changed = ctx.write_changed;
    if !ctx.is_systemd() {
        ctx.log
            .warn("systemd is not running; zram-tools config written but zramswap was not started");
        return Ok(());
    }
    ctx.run_cmd(
        "Reload systemd manager configuration",
        &["systemctl", "daemon-reload"],
    )?;
    if ctx.dry_run {
        ctx.log
            .info("[dry-run] would enable and start zramswap.service");
        return Ok(());
    }
    if ctx.service_active("zramswap.service") {
        if changed
            && ctx
                .run_cmd(
                    "Restart zramswap.service",
                    &["systemctl", "restart", "zramswap.service"],
                )
                .is_err()
        {
            ctx.log
                .warn("zramswap could not be restarted live; new settings apply on next reboot");
        }
    } else {
        ctx.run_cmd(
            "Enable and start zramswap.service",
            &["systemctl", "enable", "--now", "zramswap.service"],
        )?;
    }
    Ok(())
}

fn setup_native_unit(ctx: &mut Ctx, algo: &str) -> Result<()> {
    let ram_mb = ram_total_mb();
    let size_mb = zram_size_mb(&ctx.settings.zram_size, ram_mb);
    let size_bytes = size_mb * 1024 * 1024;
    let prio = ctx.settings.zram_priority.clone();
    ctx.write_config_file(
        "/etc/modules-load.d/temper-zram.conf",
        0o644,
        "# Managed by temper - load zram module at boot\nzram\n",
    );
    let script = format!(
        "#!/bin/sh\n# Managed by temper - native zram0 setup (zram-generator/zram-tools unavailable)\nset -eu\nZRAM_DEV=\"/dev/zram0\"\nif swapon --show=NAME --noheadings 2>/dev/null | grep -Fxq \"$ZRAM_DEV\"; then\n  exit 0\nfi\nmodprobe zram\nif [ -e /sys/block/zram0/reset ]; then\n  echo 1 > /sys/block/zram0/reset 2>/dev/null || true\nfi\nif [ -e /sys/block/zram0/comp_algorithm ]; then\n  echo \"{}\" > /sys/block/zram0/comp_algorithm 2>/dev/null || true\nfi\necho \"{}\" > /sys/block/zram0/disksize\nmkswap \"$ZRAM_DEV\" >/dev/null\nswapon -p \"{}\" \"$ZRAM_DEV\"\n",
        algo, size_bytes, prio
    );
    ctx.write_config_file("/usr/local/sbin/temper-zram-setup", 0o755, &script);
    let unit = "# Managed by temper - native zram0 swap service\n[Unit]\nDescription=temper ZRAM swap setup\nAfter=local-fs.target\nBefore=swap.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart=/usr/local/sbin/temper-zram-setup\n\n[Install]\nWantedBy=multi-user.target\n";
    ctx.write_config_file("/etc/systemd/system/temper-zram.service", 0o644, unit);
    if !ctx.is_systemd() {
        ctx.log
            .warn("systemd is not running; native zram unit written but not started");
        return Ok(());
    }
    ctx.run_cmd(
        "Reload systemd manager configuration",
        &["systemctl", "daemon-reload"],
    )?;
    if ctx.dry_run {
        ctx.log
            .info("[dry-run] would enable and start temper-zram.service");
        return Ok(());
    }
    if ctx.service_active("temper-zram.service") {
        ctx.log.debug("temper-zram.service already active");
    } else {
        ctx.run_cmd(
            "Enable and start temper-zram.service",
            &["systemctl", "enable", "--now", "temper-zram.service"],
        )?;
    }
    Ok(())
}

pub fn setup_zram(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.zram) {
        ctx.log.info("ZRAM disabled (TEMPER_ZRAM=0)");
        return Ok(());
    }
    if !validate_settings(ctx) {
        bail!("invalid ZRAM settings");
    }
    let algo = resolve_algorithm(ctx);
    let mut method = ctx.settings.zram_method.to_ascii_lowercase();
    if method.is_empty() {
        method = "auto".into();
    }
    if !matches!(
        method.as_str(),
        "auto" | "generator" | "zram-tools" | "unit"
    ) {
        ctx.log.error(&format!(
            "Invalid TEMPER_ZRAM_METHOD '{}' (auto | generator | zram-tools | unit)",
            ctx.settings.zram_method
        ));
        bail!("invalid zram method");
    }
    if ctx.dry_run {
        match method.as_str() {
            "auto" => ctx.log.info(&format!(
                "[dry-run] would prefer zram-generator, falling back to zram-tools or a native systemd zram unit; config: size={}, algo={}, prio={}",
                ctx.settings.zram_size, ctx.settings.zram_algo, ctx.settings.zram_priority
            )),
            "generator" => ctx.log.info("[dry-run] would install zram-generator and write /etc/systemd/zram-generator.conf"),
            "zram-tools" => ctx.log.info("[dry-run] would install zram-tools and write /etc/default/zramswap"),
            "unit" => ctx.log.info("[dry-run] would install native temper-zram.service"),
            _ => {}
        }
        return Ok(());
    }
    match method.as_str() {
        "generator" => {
            if !install_generator(ctx) {
                ctx.log
                    .error("zram-generator package is not available on this system");
                bail!("zram-generator unavailable");
            }
            setup_generator(ctx, &algo)?;
            ctx.log.ok(&format!(
                "ZRAM configured with zram-generator ({}, {})",
                ctx.settings.zram_size, algo
            ));
        }
        "zram-tools" => {
            if !install_zram_tools(ctx) {
                ctx.log.error("zram-tools is not available on this system");
                bail!("zram-tools unavailable");
            }
            setup_zram_tools(ctx, &algo)?;
            ctx.log
                .ok(&format!("ZRAM configured with zram-tools ({})", algo));
        }
        "unit" => {
            setup_native_unit(ctx, &algo)?;
            ctx.log.ok("ZRAM configured with native systemd unit");
        }
        "auto" => {
            if install_generator(ctx) {
                setup_generator(ctx, &algo)?;
                ctx.log.ok(&format!(
                    "ZRAM configured with zram-generator ({}, {})",
                    ctx.settings.zram_size, algo
                ));
            } else if install_zram_tools(ctx) {
                ctx.log
                    .warn("zram-generator unavailable; using zram-tools fallback");
                setup_zram_tools(ctx, &algo)?;
                ctx.log
                    .ok(&format!("ZRAM configured with zram-tools ({})", algo));
            } else {
                ctx.log.warn(
                    "zram-generator and zram-tools unavailable; using native systemd zram unit",
                );
                setup_native_unit(ctx, &algo)?;
                ctx.log.ok("ZRAM configured with native systemd unit");
            }
        }
        _ => {}
    }
    if is_zram_active() {
        ctx.log.ok("zram swap is active");
    } else if zram_device_exists() {
        ctx.log.warn(
            "zram0 device exists but is not active as swap yet (check: systemctl status systemd-zram-setup@zram0.service)",
        );
    } else {
        ctx.log
            .warn("zram0 is not active yet; a reboot or service start may be required");
    }
    let _ = has_disk_swap();
    Ok(())
}

fn parse_zram_swap_devices(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.trim().to_string())
        .filter(|l| l.starts_with("/dev/zram"))
        .collect()
}

fn active_zram_swap_devices() -> Vec<String> {
    Command::new("swapon")
        .args(["--show=NAME", "--noheadings"])
        .output()
        .map(|o| parse_zram_swap_devices(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn remove_managed_zram_configs(ctx: &mut Ctx) {
    for path in [
        "/etc/systemd/zram-generator.conf",
        "/etc/default/zramswap",
        "/etc/modules-load.d/temper-zram.conf",
        "/usr/local/sbin/temper-zram-setup",
        "/etc/systemd/system/temper-zram.service",
    ] {
        if let Ok(text) = fs::read_to_string(path) {
            if text.contains("Managed by temper") {
                ctx.remove_file(path);
            }
        }
    }
}

/// Safely turn ZRAM off: flip off active `/dev/zram*` swap devices,
/// stop/disable the managed zram services when present and remove only
/// temper-managed zram configuration files.
pub fn disable_zram(ctx: &mut Ctx) -> Result<()> {
    if ctx.dry_run {
        ctx.log.info(
            "[dry-run] would disable active /dev/zram* swap devices, stop/disable temper-zram.service and systemd-zram-setup@zram0.service if present, and remove temper-managed zram configs",
        );
        return Ok(());
    }
    if ctx.is_systemd() {
        if systemd_unit_present("dev-zram0.swap") {
            let _ = ctx.run_cmd(
                "Stop dev-zram0.swap",
                &["systemctl", "stop", "dev-zram0.swap"],
            );
        }
        if systemd_unit_present("temper-zram.service") {
            let _ = ctx.run_cmd(
                "Stop and disable temper-zram.service",
                &["systemctl", "disable", "--now", "temper-zram.service"],
            );
        }
        if systemd_unit_present("systemd-zram-setup@zram0.service") {
            let _ = ctx.run_cmd(
                "Stop systemd-zram-setup@zram0.service",
                &["systemctl", "stop", "systemd-zram-setup@zram0.service"],
            );
        }
    }
    let mut devices = active_zram_swap_devices();
    if devices.is_empty() && crate::sys::is_zram_active() {
        devices.push("/dev/zram0".to_string());
    }
    for dev in devices {
        let _ = ctx.run_cmd(&format!("Disable ZRAM swap {}", dev), &["swapoff", &dev]);
    }
    remove_managed_zram_configs(ctx);
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
    }
    ctx.log.ok("ZRAM disabled");
    Ok(())
}

pub fn fstab_swap_entry_managed(existing: &str, path: &str, prio: &str) -> bool {
    let needle = format!("pri={}", prio);
    existing.lines().any(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        fields.len() >= 4 && fields[0] == path && fields[3].split(',').any(|opt| opt == needle)
    })
}

fn size_to_mb(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(n) = s.strip_suffix('G') {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return n.parse::<u64>().ok().map(|v| v * 1024);
        }
    } else if let Some(n) = s.strip_suffix('M') {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return n.parse::<u64>().ok();
        }
    } else if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        return s.parse::<u64>().ok();
    }
    None
}

fn persist_fstab(ctx: &mut Ctx, path: &str, prio: &str) {
    let fstab = Path::new("/etc/fstab");
    if !fstab.is_file() {
        return;
    }
    let existing = fs::read_to_string(fstab).unwrap_or_default();
    let line = format!("{} none swap sw,pri={} 0 0", path, prio);
    let mut out = String::new();
    let mut done = false;
    for raw in existing.lines() {
        let first = raw.split_whitespace().next().unwrap_or("");
        if first == path {
            if !done {
                out.push_str(&line);
                out.push('\n');
                done = true;
            }
            continue;
        }
        out.push_str(raw);
        out.push('\n');
    }
    if !done {
        out.push_str(&line);
        out.push('\n');
    }
    ctx.write_config_file("/etc/fstab", 0o644, &out);
}

fn setup_swapfile(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.swapfile) {
        ctx.log
            .info("Fallback disk swapfile disabled (TEMPER_SWAPFILE=0)");
        return Ok(());
    }
    let path = ctx.settings.swapfile_path.clone();
    let size = ctx.settings.swapfile_size.clone();
    let prio = ctx.settings.swapfile_priority.clone();
    if !path.starts_with('/')
        || path == "/"
        || !path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    {
        ctx.log
            .error(&format!("Invalid TEMPER_SWAPFILE_PATH '{}'", path));
        bail!("invalid swapfile path");
    }
    let Some(mb) = size_to_mb(&size) else {
        ctx.log.error(&format!(
            "Invalid TEMPER_SWAPFILE_SIZE '{}' (use e.g. 2G, 512M or a MiB number)",
            size
        ));
        bail!("invalid swapfile size");
    };
    if mb < 64 {
        ctx.log.error(&format!(
            "TEMPER_SWAPFILE_SIZE is too small ({}); use at least 64M",
            size
        ));
        bail!("swapfile too small");
    }
    if !crate::sys::valid_port(&prio) {
        ctx.log
            .error(&format!("Invalid TEMPER_SWAPFILE_PRIORITY '{}'", prio));
        bail!("invalid swapfile priority");
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would create/enable {} swapfile at {} (priority {}) and persist it in /etc/fstab",
            size, path, prio
        ));
        return Ok(());
    }
    let active = Command::new("swapon")
        .args(["--show=NAME", "--noheadings"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == path)
        })
        .unwrap_or(false);
    if active {
        ctx.log
            .debug(&format!("Swapfile {} is already active", path));
    } else {
        let swapfile_existed = Path::new(&path).is_file();
        if !swapfile_existed {
            let mut allocated = false;
            if crate::sys::cmd::have("fallocate") {
                let ok = Command::new("fallocate")
                    .args(["-l", &size, &path])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if ok {
                    ctx.log
                        .info(&format!("Allocated {} swapfile at {}", size, path));
                    allocated = true;
                }
            }
            if !allocated {
                let _ = fs::remove_file(&path);
                let of_arg = format!("of={}", path);
                let count_arg = mb.to_string();
                if let Err(e) = ctx.run_cmd(
                    &format!("Create {} swapfile at {}", size, path),
                    &[
                        "dd",
                        "if=/dev/zero",
                        &of_arg,
                        "bs=1M",
                        &format!("count={}", count_arg),
                        "status=none",
                    ],
                ) {
                    let _ = fs::remove_file(&path);
                    return Err(e);
                }
            }
        }
        let _ = crate::sys::files::set_mode(Path::new(&path), 0o600);
        if !swapfile_existed {
            ctx.record_created_path(&path);
        }
        ctx.run_cmd(&format!("Format swapfile {}", path), &["mkswap", &path])?;
        let args = swapon_args(&prio, &path);
        ctx.run_cmd(
            &format!("Activate swapfile {} (priority {})", path, prio),
            &args,
        )?;
        ctx.log
            .ok(&format!("Swapfile {} activated (priority {})", path, prio));
    }
    persist_fstab(ctx, &path, &prio);
    Ok(())
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    let r1 = setup_zram(ctx);
    let r2 = setup_swapfile(ctx);
    match (r1, r2) {
        (Err(e), _) => Err(e),
        (_, Err(e)) => Err(e),
        _ => Ok(()),
    }
}

pub fn summary(ctx: &Ctx) -> String {
    let s = &ctx.settings;
    let mut out = format!(
        "ZRAM: {} (size={}, algo={}, priority={}, method={})\n",
        s.zram, s.zram_size, s.zram_algo, s.zram_priority, s.zram_method
    );
    if is_truthy(&s.swapfile) {
        out.push_str(&format!(
            "Emergency disk swapfile: yes ({} at {}, priority {})",
            s.swapfile_size, s.swapfile_path, s.swapfile_priority
        ));
    } else {
        out.push_str("Emergency disk swapfile: no");
    }
    out
}

pub fn swapon_args(prio: &str, path: &str) -> Vec<String> {
    vec![
        "swapon".to_string(),
        "-p".to_string(),
        prio.to_string(),
        path.to_string(),
    ]
}

fn remove_fstab_entry(ctx: &mut Ctx, path: &str) {
    let Ok(existing) = fs::read_to_string("/etc/fstab") else {
        return;
    };
    let mut out = String::new();
    let mut changed = false;
    for line in existing.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        if first == path {
            changed = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if changed {
        ctx.purge_write_file("/etc/fstab", 0o644, &out);
    }
}

fn swap_device_active(path: &str) -> bool {
    Command::new("swapon")
        .args(["--show=NAME", "--noheadings"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == path)
        })
        .unwrap_or(false)
}

fn systemd_unit_present(unit: &str) -> bool {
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

pub fn uninstall(ctx: &mut Ctx, purge_packages: bool) -> Result<()> {
    let _ = purge_packages;
    let swap_path = ctx.settings.swapfile_path.trim().to_string();
    let manifest = ctx.manifest_entry("memory");
    let swap_created_by_temper = manifest
        .as_ref()
        .map(|m| m.created.iter().any(|p| p == &swap_path))
        .unwrap_or(false);
    let fstab = fs::read_to_string("/etc/fstab").unwrap_or_default();
    let fallback_swap = manifest.is_none()
        && !swap_path.is_empty()
        && swap_path != "/"
        && is_truthy(&ctx.settings.swapfile)
        && fstab_swap_entry_managed(&fstab, &swap_path, &ctx.settings.swapfile_priority);

    if crate::sys::is_zram_active() || crate::sys::zram_device_exists() {
        if ctx.is_systemd() {
            for unit in [
                "dev-zram0.swap",
                "systemd-zram-setup@zram0.service",
                "zramswap.service",
                "temper-zram.service",
            ] {
                if unit.starts_with("dev-zram0") || systemd_unit_present(unit) {
                    let _ = ctx.run_cmd(&format!("Stop {}", unit), &["systemctl", "stop", unit]);
                }
            }
        }
        if crate::sys::is_zram_active() {
            let _ = ctx.run_cmd("Turn off ZRAM swap", &["swapoff", "/dev/zram0"]);
        }
    }

    if (swap_created_by_temper || fallback_swap)
        && !swap_path.is_empty()
        && swap_path != "/"
        && swap_device_active(&swap_path)
    {
        let _ = ctx.run_cmd(
            &format!("Turn off swapfile {}", swap_path),
            &["swapoff", &swap_path],
        );
    }

    crate::uninstall::apply_manifest_revert(ctx, "memory");
    for path in [
        "/etc/systemd/zram-generator.conf",
        "/etc/default/zramswap",
        "/etc/modules-load.d/temper-zram.conf",
        "/usr/local/sbin/temper-zram-setup",
        "/etc/systemd/system/temper-zram.service",
    ] {
        crate::uninstall::purge_unmanifested(ctx, "memory", path);
    }
    if ctx.is_systemd() {
        if systemd_unit_present("zramswap.service") {
            let _ = ctx.run_cmd(
                "Disable zramswap.service",
                &["systemctl", "disable", "zramswap.service"],
            );
        }
        if systemd_unit_present("temper-zram.service") {
            let _ = ctx.run_cmd(
                "Disable temper-zram.service",
                &["systemctl", "disable", "temper-zram.service"],
            );
        }
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
    }
    if (swap_created_by_temper || fallback_swap) && !swap_path.is_empty() && swap_path != "/" {
        remove_fstab_entry(ctx, &swap_path);
        ctx.purge_file(&swap_path);
    }
    ctx.log.info("memory module reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fstab_swap_entry_requires_temper_priority() {
        let fstab = "# comment\nuuid=abc / ext4 defaults 0 1\n/swapfile none swap sw,pri=10 0 0\n";
        assert!(fstab_swap_entry_managed(fstab, "/swapfile", "10"));
        assert!(!fstab_swap_entry_managed(fstab, "/swapfile", "5"));
        assert!(!fstab_swap_entry_managed(fstab, "/other", "10"));
        assert!(!fstab_swap_entry_managed("", "/swapfile", "10"));
    }

    #[test]
    fn swapon_arguments_are_separate_tokens() {
        let args = swapon_args("10", "/swapfile");
        assert_eq!(args, vec!["swapon", "-p", "10", "/swapfile"]);
        assert!(!args.iter().any(|a| a.contains(' ')));
    }

    #[test]
    fn zram_size_formula_and_minimum() {
        assert_eq!(zram_size_mb("4096", 8192), 4096);
        assert_eq!(zram_size_mb("ram", 2048), 2048);
        assert_eq!(zram_size_mb("ram / 4", 8192), 2048);
        assert_eq!(zram_size_mb("min(ram / 2, 4096)", 16000), 4096);
        assert_eq!(zram_size_mb("min(ram / 2, 4096)", 4096), 2048);
        assert_eq!(zram_size_mb("min(ram / 2, 4096)", 8), 16);
        assert!(zram_size_valid("min(ram / 2, 4096)"));
        assert!(zram_size_valid("ram / 3"));
        assert!(!zram_size_valid("min(ram / 2)"));
        assert!(!zram_size_valid("bogus"));
        // A zero divisor must be rejected and must never divide by zero.
        assert!(!zram_size_valid("ram / 0"));
        assert!(!zram_size_valid("ram/0"));
        assert!(!zram_size_valid("min(ram / 0, 4096)"));
        assert!(zram_size_mb("ram / 0", 8192) >= 16);
        assert!(zram_size_mb("min(ram / 0, 4096)", 8192) >= 16);
    }

    #[test]
    fn zram_tools_config_writes_computed_size_not_percent() {
        let content = zram_tools_config("zstd", "ram / 4", 8192, "100");
        assert!(content.contains("ALGO=zstd\n"), "{content}");
        assert!(content.contains("SIZE=2048\n"), "{content}");
        assert!(content.contains("PRIORITY=100\n"), "{content}");
        assert!(!content.contains("PERCENT=50"), "{content}");
        let capped = zram_tools_config("lz4", "min(ram / 2, 4096)", 16384, "10");
        assert!(capped.contains("SIZE=4096\n"), "{capped}");
    }

    #[test]
    fn zram_algorithm_fallback_order() {
        let avail = vec!["lzo".to_string(), "lzo-rle".to_string()];
        assert_eq!(
            pick_algorithm("zstd", &avail),
            ("lzo-rle".to_string(), true)
        );
        let avail2 = vec!["lz4".to_string(), "lzo-rle".to_string()];
        assert_eq!(pick_algorithm("zstd", &avail2), ("lz4".to_string(), true));
        let avail3 = vec!["lzo".to_string()];
        assert_eq!(pick_algorithm("zstd", &avail3), ("lzo".to_string(), true));
        let avail4 = vec!["zstd".to_string(), "lz4".to_string()];
        assert_eq!(pick_algorithm("zstd", &avail4), ("zstd".to_string(), false));
        assert_eq!(pick_algorithm("zstd", &[]), ("zstd".to_string(), false));
        let _ = zram_size_valid;
    }

    #[test]
    fn zram_swap_devices_parse_only_zram_devices() {
        let text = "/dev/zram0\n/dev/zram1\n/swapfile\n /dev/zram2 \n";
        assert_eq!(
            parse_zram_swap_devices(text),
            vec!["/dev/zram0", "/dev/zram1", "/dev/zram2"]
        );
        assert!(parse_zram_swap_devices("/swapfile\n").is_empty());
    }

    #[test]
    fn disable_zram_dry_run_is_safe_and_logs_intent() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        disable_zram(&mut ctx).expect("dry-run disable_zram should succeed");
        let log = fs::read_to_string(ctx.log_file_path().expect("dry-run context has a log file"))
            .unwrap_or_default();
        assert!(
            log.contains("[dry-run] would disable active /dev/zram* swap devices"),
            "{log}"
        );
        assert!(log.contains("temper-zram.service"), "{log}");
        assert!(log.contains("systemd-zram-setup@zram0.service"), "{log}");
        assert!(
            log.contains("would write /etc/systemd/zram-generator.conf")
                || log.contains("remove temper-managed zram configs"),
            "{log}"
        );
    }
}
