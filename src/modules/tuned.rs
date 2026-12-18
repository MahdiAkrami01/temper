// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::sys::cmd::have;
use crate::sys::pkg::{pkg_is_installed, pm_install, pm_refresh_once};
use crate::sys::{has_disk_swap, is_zram_active, zram_device_exists, Ctx};
use anyhow::Result;
use std::fs;
use std::path::Path;
use std::time::Duration;

pub fn version_ge(have_v: &str, need: &str) -> bool {
    let a: Vec<u64> = have_v.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let b: Vec<u64> = need.split('.').map(|s| s.parse().unwrap_or(0)).collect();
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x > y {
            return true;
        }
        if x < y {
            return false;
        }
    }
    true
}

fn extract_version(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                let mut dots = 0;
                while i < bytes.len() && bytes[i] == b'.' && dots < 1 {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    dots += 1;
                }
                if dots == 1 && i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    if i < bytes.len() && bytes[i].is_ascii_digit() {
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
                return text[start..i].to_string();
            }
            i = start;
        }
        i += 1;
    }
    String::new()
}

fn tuned_profile_available(name: &str) -> bool {
    let paths = [
        format!("/usr/lib/tuned/profiles/{}/tuned.conf", name),
        format!("/etc/tuned/profiles/{}/tuned.conf", name),
        format!("/usr/lib/tuned/{}/tuned.conf", name),
        format!("/etc/tuned/{}/tuned.conf", name),
        format!("/usr/share/tuned/profiles/{}/tuned.conf", name),
    ];
    if paths.iter().any(|p| Path::new(p).is_file()) {
        return true;
    }
    if have("tuned-adm") {
        if let Ok(out) = std::process::Command::new("tuned-adm")
            .arg("list")
            .stderr(std::process::Stdio::null())
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if line.split_whitespace().any(|tok| tok == name) {
                    return true;
                }
            }
        }
    }
    false
}

fn tuned_version() -> String {
    let mut ver = String::new();
    if have("tuned-adm") {
        if let Ok(out) = std::process::Command::new("tuned-adm")
            .arg("--version")
            .stderr(std::process::Stdio::null())
            .output()
        {
            ver = extract_version(&String::from_utf8_lossy(&out.stdout));
        }
    }
    if ver.is_empty() && have("tuned") {
        if let Ok(out) = std::process::Command::new("tuned")
            .arg("--version")
            .stderr(std::process::Stdio::null())
            .output()
        {
            ver = extract_version(&String::from_utf8_lossy(&out.stdout));
        }
    }
    ver
}

fn select_profile_base(
    etc_profiles: bool,
    usrlib_profiles: bool,
    ver: &str,
    threshold: &str,
) -> &'static str {
    if etc_profiles || usrlib_profiles || (!ver.is_empty() && version_ge(ver, threshold)) {
        "/etc/tuned/profiles"
    } else {
        "/etc/tuned"
    }
}

pub fn tuned_profile_base_dir() -> String {
    let ver = if Path::new("/etc/tuned/profiles").is_dir()
        || Path::new("/usr/lib/tuned/profiles").is_dir()
    {
        String::new()
    } else {
        tuned_version()
    };
    select_profile_base(
        Path::new("/etc/tuned/profiles").is_dir(),
        Path::new("/usr/lib/tuned/profiles").is_dir(),
        &ver,
        "2.23",
    )
    .to_string()
}

fn tuned_cleanup_stale_profile(ctx: &mut Ctx, base: &str) {
    if base != "/etc/tuned/profiles" {
        return;
    }
    let stale = format!("/etc/tuned/{}/tuned.conf", ctx.settings.tuned_profile);
    if !Path::new(&stale).is_file() {
        return;
    }
    let managed = fs::read_to_string(&stale)
        .ok()
        .and_then(|t| t.lines().next().map(|l| l.contains("Managed by temper")))
        .unwrap_or(false);
    if managed {
        ctx.log.debug(&format!(
            "Removing stale tuned profile from the old path: {}",
            stale
        ));
        ctx.remove_file(&stale);
        if !ctx.dry_run {
            let dir = Path::new(&stale).parent();
            if let Some(dir) = dir {
                let _ = fs::remove_dir(dir);
            }
        }
    } else {
        ctx.log.debug(&format!(
            "Old tuned profile exists at {} but was not written by temper; leaving it alone",
            stale
        ));
    }
}

fn resolve_base_profile(ctx: &mut Ctx) -> String {
    let mut base = ctx.settings.tuned_base_profile.clone();
    if base.is_empty() || base == "auto" {
        base = if ctx.env.is_vm || ctx.env.is_kvm {
            "virtual-guest".into()
        } else {
            "throughput-performance".into()
        };
    }
    if ctx.dry_run && !have("tuned-adm") {
        return base;
    }
    if tuned_profile_available(&base) {
        return base;
    }
    for fb in ["virtual-guest", "throughput-performance", "balanced"] {
        if tuned_profile_available(fb) {
            ctx.log.warn(&format!(
                "tuned base profile '{}' not found; using '{}'",
                base, fb
            ));
            return fb.into();
        }
    }
    ctx.log.warn(&format!(
        "No standard tuned base profile found; keeping '{}'",
        base
    ));
    base
}

fn bbr_available(ctx: &mut Ctx) -> bool {
    let available_path = "/proc/sys/net/ipv4/tcp_available_congestion_control";
    let check_available = || {
        fs::read_to_string(available_path)
            .map(|t| t.split_whitespace().any(|w| w == "bbr"))
            .unwrap_or(false)
    };
    if check_available() {
        return true;
    }
    if Path::new("/sys/module/tcp_bbr").is_dir() {
        return true;
    }
    if !have("modprobe") {
        return false;
    }
    if ctx.dry_run {
        return std::process::Command::new("modprobe")
            .args(["-n", "tcp_bbr"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    }
    let _ = std::process::Command::new("modprobe")
        .arg("tcp_bbr")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if Path::new("/sys/module/tcp_bbr").is_dir() {
        return true;
    }
    check_available()
}

fn valid_profile_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn validate_settings(ctx: &mut Ctx) -> bool {
    let s = ctx.settings.clone();
    let mut ok = true;
    if !valid_profile_name(&s.tuned_profile) {
        ctx.log.error(&format!(
            "Invalid TEMPER_TUNED_PROFILE '{}'",
            s.tuned_profile
        ));
        ok = false;
    }
    if !s.tuned_base_profile.is_empty() && !valid_profile_name(&s.tuned_base_profile) {
        ctx.log.error(&format!(
            "Invalid TEMPER_TUNED_BASE_PROFILE '{}'",
            s.tuned_base_profile
        ));
        ok = false;
    }
    let numeric = [
        ("TEMPER_SOMAXCONN", &s.somaxconn),
        ("TEMPER_NETDEV_MAX_BACKLOG", &s.netdev_max_backlog),
        ("TEMPER_TCP_MAX_SYN_BACKLOG", &s.tcp_max_syn_backlog),
        ("TEMPER_TCP_FASTOPEN", &s.tcp_fastopen),
        ("TEMPER_TCP_TW_REUSE", &s.tcp_tw_reuse),
        ("TEMPER_RP_FILTER", &s.rp_filter),
        ("TEMPER_INOTIFY_WATCHES", &s.inotify_watches),
        ("TEMPER_INOTIFY_INSTANCES", &s.inotify_instances),
        ("TEMPER_FILE_MAX", &s.file_max),
        ("TEMPER_SWAPPINESS_ZRAM", &s.swappiness_zram),
        ("TEMPER_SWAPPINESS_DISK", &s.swappiness_disk),
        ("TEMPER_VFS_CACHE_PRESSURE", &s.vfs_cache_pressure),
        ("TEMPER_DIRTY_BACKGROUND_RATIO", &s.dirty_background_ratio),
        ("TEMPER_DIRTY_RATIO", &s.dirty_ratio),
    ];
    for (name, val) in numeric {
        if val.is_empty() || !val.chars().all(|c| c.is_ascii_digit()) {
            ctx.log
                .error(&format!("Invalid numeric value for {}: '{}'", name, val));
            ok = false;
        }
    }
    ok
}

pub fn build_profile_content(
    settings: &crate::config::Settings,
    base: &str,
    bbr: u8,
    swappiness: &str,
    zram: u8,
) -> String {
    let mut out = String::new();
    out.push_str("# Managed by temper - custom tuned profile\n");
    out.push_str("# BBR/FQ and sysctls live here so tuned owns them (no conflicting sysctl.d).\n");
    out.push_str("[main]\n");
    out.push_str("summary=temper production profile (network throughput, containers, inotify)\n");
    out.push_str(&format!("include={}\n", base));
    out.push_str("\n[sysctl]\n");
    if bbr == 1 {
        out.push_str("net.core.default_qdisc = fq\n");
        out.push_str("net.ipv4.tcp_congestion_control = bbr\n");
    }
    out.push_str(&format!("net.core.somaxconn = {}\n", settings.somaxconn));
    out.push_str(&format!(
        "net.core.netdev_max_backlog = {}\n",
        settings.netdev_max_backlog
    ));
    out.push_str(&format!(
        "net.ipv4.tcp_max_syn_backlog = {}\n",
        settings.tcp_max_syn_backlog
    ));
    out.push_str(&format!(
        "net.ipv4.tcp_fastopen = {}\n",
        settings.tcp_fastopen
    ));
    out.push_str(&format!(
        "net.ipv4.tcp_tw_reuse = {}\n",
        settings.tcp_tw_reuse
    ));
    out.push_str(&format!(
        "net.ipv4.conf.all.rp_filter = {}\n",
        settings.rp_filter
    ));
    out.push_str(&format!(
        "net.ipv4.conf.default.rp_filter = {}\n",
        settings.rp_filter
    ));
    out.push_str(&format!(
        "fs.inotify.max_user_watches = {}\n",
        settings.inotify_watches
    ));
    out.push_str(&format!(
        "fs.inotify.max_user_instances = {}\n",
        settings.inotify_instances
    ));
    out.push_str(&format!("fs.file-max = {}\n", settings.file_max));
    out.push_str(&format!("vm.swappiness = {}\n", swappiness));
    out.push_str(&format!(
        "vm.vfs_cache_pressure = {}\n",
        settings.vfs_cache_pressure
    ));
    if zram == 1 {
        out.push_str("vm.page-cluster = 0\n");
        out.push_str("vm.watermark_boost_factor = 0\n");
        out.push_str("vm.watermark_scale_factor = 125\n");
    }
    out.push_str(&format!(
        "vm.dirty_background_ratio = {}\n",
        settings.dirty_background_ratio
    ));
    out.push_str(&format!("vm.dirty_ratio = {}\n", settings.dirty_ratio));
    out
}

fn write_profile(ctx: &mut Ctx, base: &str, bbr: u8, swappiness: &str, zram: u8) {
    let base_dir = tuned_profile_base_dir();
    tuned_cleanup_stale_profile(ctx, &base_dir);
    let profile = ctx.settings.tuned_profile.clone();
    let path = format!("{}/{}/tuned.conf", base_dir, profile);
    let content = build_profile_content(&ctx.settings, base, bbr, swappiness, zram);
    ctx.write_config_file(&path, 0o644, &content);
}

fn apply_profile(ctx: &mut Ctx, profile: &str) -> Result<()> {
    if !ctx.is_systemd() {
        ctx.log.warn(
            "systemd is not running (container/chroot); tuned profile written but not activated",
        );
        return Ok(());
    }
    ctx.run_cmd(
        "Enable and start tuned",
        &["systemctl", "enable", "--now", "tuned"],
    )?;
    let mut ok = false;
    for attempt in 1..=6 {
        let _ = attempt;
        let out = std::process::Command::new("tuned-adm")
            .args(["profile", profile])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                ok = true;
                break;
            }
            Ok(o) => {
                if let Some(lf) = &ctx.log.file {
                    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(lf) {
                        use std::io::Write;
                        let _ = f.write_all(&o.stdout);
                        let _ = f.write_all(&o.stderr);
                    }
                }
            }
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    if !ok {
        ctx.log.error(&format!(
            "tuned-adm profile {} failed after retries (see {})",
            profile,
            ctx.log
                .file
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ));
        anyhow::bail!("tuned-adm profile failed");
    }
    let active = std::process::Command::new("tuned-adm")
        .arg("active")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.trim()
                    .strip_prefix("Current active profile:")
                    .map(|v| v.trim().to_string())
            })
        })
        .unwrap_or_default();
    if !active.is_empty() {
        ctx.log.ok(&format!("Activated tuned profile: {}", active));
    } else {
        ctx.log.ok(&format!("Activated tuned profile: {}", profile));
    }
    Ok(())
}

pub fn summary(settings: &crate::config::Settings, virt: &str) -> String {
    format!(
        "  tuned profile: {} (base: {} -> detected: {})\n  TCP BBR + FQ: {} | somaxconn={} netdev_max_backlog={} tcp_max_syn_backlog={}\n  inotify watches={} instances={} file-max={} rp_filter={}\n  swappiness: zram-only={}, with disk swap={}\n",
        settings.tuned_profile,
        settings.tuned_base_profile,
        virt,
        settings.bbr,
        settings.somaxconn,
        settings.netdev_max_backlog,
        settings.tcp_max_syn_backlog,
        settings.inotify_watches,
        settings.inotify_instances,
        settings.file_max,
        settings.rp_filter,
        settings.swappiness_zram,
        settings.swappiness_disk
    )
}

pub fn run(ctx: &mut Ctx, selected_memory: bool) -> Result<()> {
    if !is_truthy(&ctx.settings.tuned) {
        ctx.log
            .info("tuned configuration disabled (TEMPER_TUNED=0)");
        return Ok(());
    }
    if !validate_settings(ctx) {
        return Err(anyhow::anyhow!("invalid tuned settings"));
    }

    if !pkg_is_installed(ctx, "tuned") {
        if pm_refresh_once(ctx).is_err() {
            ctx.log
                .error("Could not refresh package metadata to install tuned");
            return Err(anyhow::anyhow!("package refresh failed"));
        }
        if pm_install(ctx, &["tuned".to_string()]).is_err() {
            ctx.log.error("Could not install tuned");
            return Err(anyhow::anyhow!("tuned install failed"));
        }
    }

    let base = resolve_base_profile(ctx);
    let mut bbr_ok: u8 = 0;
    if is_truthy(&ctx.settings.bbr) {
        if bbr_available(ctx) {
            bbr_ok = 1;
            ctx.write_config_file(
                "/etc/modules-load.d/temper-bbr.conf",
                0o644,
                "# Managed by temper - load TCP BBR congestion control at boot\ntcp_bbr\n",
            );
        } else {
            ctx.log.warn(
                "tcp_bbr module is not available on this kernel; BBR/FQ omitted from the tuned profile",
            );
        }
    }

    let zram_flag: u8 = if is_zram_active()
        || zram_device_exists()
        || (ctx.dry_run && selected_memory && is_truthy(&ctx.settings.zram))
    {
        1
    } else {
        0
    };
    let swappiness = if zram_flag == 1 {
        if has_disk_swap() || is_truthy(&ctx.settings.swapfile) {
            ctx.log.info(&format!(
                "ZRAM + disk swap detected: using vm.swappiness={}",
                ctx.settings.swappiness_disk
            ));
            ctx.settings.swappiness_disk.clone()
        } else {
            ctx.log.info(&format!(
                "ZRAM-only swap detected: using vm.swappiness={}",
                ctx.settings.swappiness_zram
            ));
            ctx.settings.swappiness_zram.clone()
        }
    } else {
        ctx.log.info(&format!(
            "No ZRAM detected: using vm.swappiness={}",
            ctx.settings.swappiness_disk
        ));
        ctx.settings.swappiness_disk.clone()
    };

    write_profile(ctx, &base, bbr_ok, &swappiness, zram_flag);
    ctx.log.ok(&format!(
        "Wrote {}/{}/tuned.conf (base={}, bbr={}, zram={}, swappiness={})",
        tuned_profile_base_dir(),
        ctx.settings.tuned_profile,
        base,
        bbr_ok,
        zram_flag,
        swappiness
    ));

    if ctx.write_changed && ctx.is_systemd() && ctx.service_active("tuned") {
        let _ = ctx.run_cmd(
            "Restart tuned to pick up the updated profile",
            &["systemctl", "restart", "tuned"],
        );
    }

    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would enable tuned and activate profile '{}'",
            ctx.settings.tuned_profile
        ));
        return Ok(());
    }
    apply_profile(ctx, &ctx.settings.tuned_profile.clone())
}

pub fn uninstall(ctx: &mut Ctx, _purge_packages: bool) -> Result<()> {
    crate::uninstall::apply_manifest_revert(ctx, "tuned");
    let profile = {
        let p = ctx.settings.tuned_profile.trim();
        if p.is_empty() {
            "temper".to_string()
        } else {
            p.to_string()
        }
    };
    let mut names = vec![profile];
    if !names.iter().any(|n| n == "temper") {
        names.push("temper".to_string());
    }
    for name in names {
        for dir in [
            format!("/etc/tuned/profiles/{}", name),
            format!("/etc/tuned/{}", name),
        ] {
            let conf = format!("{}/tuned.conf", dir);
            if crate::uninstall::manifest_handled(ctx, "tuned", &conf) {
                continue;
            }
            ctx.purge_dir(&dir);
        }
    }
    crate::uninstall::purge_unmanifested(ctx, "tuned", "/etc/modules-load.d/temper-bbr.conf");
    if have("tuned-adm") {
        if ctx.dry_run {
            ctx.log
                .info("[dry-run] would switch tuned to auto_profile (or balanced if unavailable)");
        } else if ctx
            .run_cmd(
                "Switch tuned to auto_profile",
                &["tuned-adm", "profile", "auto_profile"],
            )
            .is_err()
        {
            let _ = ctx.run_cmd(
                "Switch tuned to balanced",
                &["tuned-adm", "profile", "balanced"],
            );
        }
    }
    ctx.log.info("tuned module reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuned_base_dir_selection() {
        assert_eq!(
            select_profile_base(false, false, "2.22.1", "2.23"),
            "/etc/tuned"
        );
        assert_eq!(
            select_profile_base(false, false, "2.23", "2.23"),
            "/etc/tuned/profiles"
        );
        assert_eq!(
            select_profile_base(false, false, "2.24.0", "2.23"),
            "/etc/tuned/profiles"
        );
        assert_eq!(
            select_profile_base(true, false, "", "2.23"),
            "/etc/tuned/profiles"
        );
        assert_eq!(
            select_profile_base(false, true, "", "2.23"),
            "/etc/tuned/profiles"
        );
    }

    #[test]
    fn profile_content_includes_bbr_and_zram_only_when_set() {
        let s = crate::config::Settings::default();
        let c = build_profile_content(&s, "virtual-guest", 1, "180", 1);
        assert!(c.contains("net.ipv4.tcp_congestion_control = bbr"));
        assert!(c.contains("vm.swappiness = 180"));
        assert!(c.contains("vm.page-cluster = 0"));
        let c2 = build_profile_content(&s, "balanced", 0, "60", 0);
        assert!(!c2.contains("tcp_congestion_control"));
        assert!(!c2.contains("vm.page-cluster"));
        assert!(c2.contains("vm.swappiness = 60"));
    }
}
