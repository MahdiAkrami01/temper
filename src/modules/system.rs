// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::sys::pkg::{pkg_is_installed, pm_install, pm_refresh_once};
use crate::sys::{cmd, files, Ctx};
use anyhow::{bail, Result};
use std::path::Path;
use std::process::Command;

fn valid_timezone(tz: &str) -> bool {
    !tz.is_empty()
        && tz
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-' | '/'))
}

fn valid_locale(loc: &str) -> bool {
    let mut parts = loc.splitn(2, '.');
    let lang = parts.next().unwrap_or("");
    let charset = parts.next();
    if lang.is_empty() || !lang.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    if let Some(cs) = charset {
        if cs.is_empty() || !cs.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return false;
        }
    }
    true
}

pub fn run_updates(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.update) {
        ctx.log.info("Package updates disabled (TEMPER_UPDATE=0)");
        return Ok(());
    }
    match ctx.env.pkg_mgr.as_str() {
        "apt" => {
            ctx.run_cmd_env(
                "Refresh APT package index",
                &[("DEBIAN_FRONTEND", "noninteractive")],
                &["apt-get", "update"],
            )?;
            ctx.pm_refreshed = true;
            let apt_env = [("DEBIAN_FRONTEND", "noninteractive")];
            let opts = [
                "-o",
                "Dpkg::Options::=--force-confdef",
                "-o",
                "Dpkg::Options::=--force-confold",
            ];
            if is_truthy(&ctx.settings.distro_upgrade) {
                let mut args = vec!["apt-get", "-y"];
                args.extend(opts);
                args.push("full-upgrade");
                ctx.run_cmd_env(
                    "Run APT full-upgrade (in-release distro sync)",
                    &apt_env,
                    &args,
                )?;
            } else {
                let mut args = vec!["apt-get", "-y"];
                args.extend(opts);
                args.push("upgrade");
                ctx.run_cmd_env("Apply APT package upgrades", &apt_env, &args)?;
            }
            if is_truthy(&ctx.settings.cleanup) {
                ctx.run_cmd_env(
                    "Remove orphaned APT packages",
                    &apt_env,
                    &["apt-get", "-y", "autoremove"],
                )?;
                ctx.run_cmd_env(
                    "Clean APT package cache",
                    &apt_env,
                    &["apt-get", "-y", "autoclean"],
                )?;
            }
        }
        "dnf" => {
            if is_truthy(&ctx.settings.distro_upgrade) {
                ctx.run_cmd(
                    "Synchronize DNF distribution packages (distro-sync)",
                    &["dnf", "-y", "distro-sync"],
                )?;
            } else {
                ctx.run_cmd("Apply DNF package upgrades", &["dnf", "-y", "upgrade"])?;
            }
            if is_truthy(&ctx.settings.cleanup) {
                ctx.run_cmd("Remove orphaned DNF packages", &["dnf", "-y", "autoremove"])?;
                ctx.run_cmd("Clean DNF package cache", &["dnf", "-y", "clean", "all"])?;
            }
        }
        _ => {
            ctx.log.error("No supported package manager found");
            bail!("No supported package manager found");
        }
    }
    Ok(())
}

fn major_release_hint(ctx: &Ctx) {
    let pretty = if ctx.env.os_pretty_name.is_empty() {
        format!("{} {}", ctx.env.os_id, ctx.env.os_version_id)
    } else {
        ctx.env.os_pretty_name.clone()
    };
    ctx.log.info(&format!(
        "Current OS: {} (family={})",
        pretty, ctx.env.os_family
    ));
    ctx.log.info(
        "Major-release upgrades are never automated; only in-release updates are applied safely.",
    );
    if ctx.env.os_family == "debian" && cmd::have("do-release-upgrade") {
        ctx.log
            .info("Ubuntu's do-release-upgrade is available - run it manually after reviewing release notes");
    }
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

fn reboot_required_from(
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

fn check_reboot_required(ctx: &mut Ctx) {
    let family = ctx.env.os_family.clone();
    let need = reboot_required_from(
        &family,
        |path| Path::new(path).exists(),
        || command_exit_code("needs-restarting", &["-r"]),
        cmd::have("dnf"),
        || command_exit_code("dnf", &["needs-restarting", "-r"]),
    );
    if need {
        ctx.reboot_required = true;
        ctx.log.warn(
            "A reboot is required to finish kernel/glibc updates (never rebooted automatically)",
        );
    } else {
        ctx.log.info("No reboot required after updates");
    }
}

fn set_timezone(ctx: &mut Ctx) -> Result<()> {
    let tz = ctx.settings.timezone.trim().to_string();
    if tz.is_empty() {
        ctx.log
            .info("Timezone unchanged (TEMPER_TIMEZONE is empty)");
        return Ok(());
    }
    if !valid_timezone(&tz) {
        ctx.log.error(&format!("Invalid timezone name '{}'", tz));
        bail!("invalid timezone");
    }
    if ctx.is_systemd() && cmd::have("timedatectl") {
        let cur = Command::new("timedatectl")
            .args(["show", "-p", "Timezone", "--value"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if cur == tz {
            ctx.log.debug(&format!("Timezone already set to {}", tz));
            return Ok(());
        }
        let zones = Command::new("timedatectl")
            .arg("list-timezones")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        if !zones.lines().any(|l| l.trim() == tz) {
            ctx.log.error(&format!("Unknown timezone '{}'", tz));
            bail!("unknown timezone");
        }
        ctx.run_cmd(
            &format!("Set timezone to {}", tz),
            &["timedatectl", "set-timezone", &tz],
        )?;
        return Ok(());
    }
    let zonefile = format!("/usr/share/zoneinfo/{}", tz);
    if !Path::new(&zonefile).exists() {
        if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would install tzdata and link /etc/localtime -> {}",
                zonefile
            ));
            return Ok(());
        }
        if !pkg_is_installed(ctx, "tzdata") {
            pm_refresh_once(ctx)?;
            if pm_install(ctx, &["tzdata".to_string()]).is_err() {
                ctx.log.error(&format!(
                    "Cannot set timezone '{}': tzdata is not installed",
                    tz
                ));
                bail!("tzdata install failed");
            }
        }
        if !Path::new(&zonefile).exists() {
            ctx.log.error(&format!(
                "Unknown timezone '{}': {} not found",
                tz, zonefile
            ));
            bail!("unknown timezone");
        }
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would link /etc/localtime -> {}",
            zonefile
        ));
        return Ok(());
    }
    let localtime_existed =
        Path::new("/etc/localtime").exists() || std::fs::symlink_metadata("/etc/localtime").is_ok();
    ctx.backup_file("/etc/localtime");
    let localtime_backup = ctx
        .backup_root
        .join("etc/localtime")
        .to_string_lossy()
        .to_string();
    let _ = files::symlink_force(Path::new(&zonefile), Path::new("/etc/localtime"));
    if localtime_existed {
        ctx.record_modified_path("/etc/localtime", &localtime_backup);
    } else {
        ctx.record_created_path("/etc/localtime");
    }
    ctx.write_config_file("/etc/timezone", 0o644, &format!("{}\n", tz));
    ctx.log
        .ok(&format!("Timezone set to {} (non-systemd fallback)", tz));
    Ok(())
}

fn enable_first_unit(ctx: &mut Ctx, names: &[&str]) -> bool {
    for u in names {
        let unit = format!("{}.service", u);
        let out = Command::new("systemctl")
            .args(["list-unit-files", "--no-legend", &unit])
            .output();
        if let Ok(o) = out {
            let text = String::from_utf8_lossy(&o.stdout);
            if text.lines().any(|l| l.starts_with(&unit)) {
                let _ = ctx.service_enable_now(&unit);
                return true;
            }
        }
    }
    false
}

fn setup_ntp(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.ntp) {
        ctx.log.info("NTP configuration disabled (TEMPER_NTP=0)");
        return Ok(());
    }
    if !ctx.is_systemd() {
        ctx.log
            .warn("systemd is not running; cannot manage the NTP service");
        return Ok(());
    }
    let mut found = false;
    if pkg_is_installed(ctx, "chrony") || cmd::have("chronyd") {
        found = enable_first_unit(ctx, &["chronyd", "chrony"]);
    }
    if !found {
        found = enable_first_unit(ctx, &["systemd-timesyncd"]);
    }
    if !found {
        ctx.log.info("No NTP daemon found; installing chrony");
        if pm_install(ctx, &["chrony".to_string()]).is_ok() {
            found = enable_first_unit(ctx, &["chronyd", "chrony"]);
        }
    }
    if !found {
        ctx.log.warn("Could not enable an NTP daemon");
        bail!("Could not enable an NTP daemon");
    }
    if cmd::have("timedatectl")
        && ctx
            .run_cmd(
                "Enable systemd NTP synchronization",
                &["timedatectl", "set-ntp", "true"],
            )
            .is_err()
    {
        ctx.log
            .warn("timedatectl set-ntp true failed; NTP daemon was enabled directly");
    }
    ctx.log.ok("Time synchronization enabled");
    Ok(())
}

fn set_hostname(ctx: &mut Ctx) -> Result<()> {
    let h = ctx.settings.hostname.trim().to_string();
    if h.is_empty() {
        ctx.log
            .info("Hostname unchanged (TEMPER_HOSTNAME is empty)");
        return Ok(());
    }
    if !crate::sys::valid_hostname(&h) {
        ctx.log.error(&format!(
            "Invalid hostname '{}' (letters, digits and hyphens only)",
            h
        ));
        bail!("invalid hostname");
    }
    let cur = Command::new("hostname")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if cur == h {
        ctx.log.debug(&format!("Hostname already set to {}", h));
    } else if ctx.is_systemd() && cmd::have("hostnamectl") {
        ctx.run_cmd(
            &format!("Set hostname to {}", h),
            &["hostnamectl", "set-hostname", &h],
        )?;
    } else {
        ctx.write_config_file("/etc/hostname", 0o644, &format!("{}\n", h));
        if ctx.dry_run {
            ctx.log
                .info(&format!("[dry-run] would set runtime hostname to {}", h));
        } else {
            ctx.run_cmd(&format!("Set runtime hostname to {}", h), &["hostname", &h])?;
        }
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would ensure 127.0.1.1 {} in /etc/hosts",
            h
        ));
        return Ok(());
    }
    let path = Path::new("/etc/hosts");
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut out = String::new();
    let mut done = false;
    if existing.is_empty() {
        out.push_str("127.0.0.1\tlocalhost\n");
    } else {
        for line in existing.lines() {
            let trimmed = line.trim_start();
            if !done && trimmed.starts_with("127.0.1.1") {
                let rest = trimmed.trim_start_matches("127.0.1.1");
                if rest.starts_with(char::is_whitespace) {
                    out.push_str(&format!("127.0.1.1\t{}\n", h));
                    done = true;
                    continue;
                }
            }
            out.push_str(line);
            out.push('\n');
        }
    }
    if !done {
        out.push_str(&format!("127.0.1.1\t{}\n", h));
    }
    ctx.write_config_file("/etc/hosts", 0o644, &out);
    ctx.log
        .info(&format!("Ensured /etc/hosts maps 127.0.1.1 to {}", h));
    Ok(())
}

fn locale_installed(lang: &str, charset_norm: &str) -> bool {
    let out = Command::new("locale").arg("-a").output();
    let Ok(o) = out else { return false };
    let prefix = format!(
        "{}.{}",
        lang.to_ascii_lowercase(),
        charset_norm.to_ascii_lowercase()
    );
    String::from_utf8_lossy(&o.stdout).lines().any(|line| {
        let l = line.trim().to_ascii_lowercase();
        l == prefix || l.starts_with(&format!("{}@", prefix))
    })
}

fn update_locale_gen(ctx: &mut Ctx, lang: &str, charset: &str) -> Result<()> {
    let path = Path::new("/etc/locale.gen");
    if !path.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(path)?;
    let needle = format!(
        "{} {}",
        lang.to_ascii_lowercase(),
        charset.to_ascii_lowercase()
    );
    let mut out = String::new();
    let mut done = false;
    for raw in existing.lines() {
        if !done {
            let mut line = raw.trim_start();
            if let Some(rest) = line.strip_prefix('#') {
                line = rest.trim_start();
            }
            let lower = line.to_ascii_lowercase();
            let matches = lower.starts_with(&needle)
                && lower[needle.len()..]
                    .chars()
                    .next()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(true);
            if matches {
                out.push_str(line);
                out.push('\n');
                done = true;
                continue;
            }
        }
        out.push_str(raw);
        out.push('\n');
    }
    if !done {
        out.push_str(&format!("{} {}\n", lang, charset));
    }
    ctx.write_config_file("/etc/locale.gen", 0o644, &out);
    Ok(())
}

fn set_locale(ctx: &mut Ctx) -> Result<()> {
    let loc = ctx.settings.locale.trim().to_string();
    if loc.is_empty() {
        ctx.log.info("Locale unchanged (TEMPER_LOCALE is empty)");
        return Ok(());
    }
    if !valid_locale(&loc) {
        ctx.log.error(&format!("Invalid locale '{}'", loc));
        bail!("invalid locale");
    }
    let (lang, charset) = match loc.split_once('.') {
        Some((l, c)) => (l.to_string(), c.to_string()),
        None => (loc.clone(), "UTF-8".to_string()),
    };
    let norm = format!("{}.{}", lang, charset);
    let charset_norm = charset.replace('-', "");
    let present = locale_installed(&lang, &charset_norm);
    if ctx.env.os_family == "debian" {
        if !cmd::have("locale-gen") && pm_install(ctx, &["locales".to_string()]).is_err() {
            ctx.log
                .warn("Could not install locales; skipping locale setup");
            bail!("locales install failed");
        }
        if Path::new("/etc/locale.gen").exists() {
            update_locale_gen(ctx, &lang, &charset)?;
        }
        if !present {
            ctx.run_cmd(&format!("Generate locale {}", norm), &["locale-gen", &norm])?;
        }
        ctx.write_config_file(
            "/etc/default/locale",
            0o644,
            &format!("# Managed by temper - system locale\nLANG={}\n", norm),
        );
    } else {
        if !present {
            if cmd::have("localedef") {
                if ctx
                    .run_cmd(
                        &format!("Generate locale {}", norm),
                        &["localedef", "-i", &lang, "-f", &charset, &norm],
                    )
                    .is_err()
                {
                    ctx.log
                        .warn(&format!("localedef failed for {}; continuing", norm));
                }
            } else {
                ctx.log
                    .warn(&format!("localedef not found; cannot generate {}", norm));
            }
        }
        ctx.write_config_file(
            "/etc/locale.conf",
            0o644,
            &format!("# Managed by temper - system locale\nLANG={}\n", norm),
        );
    }
    ctx.log.ok(&format!("Locale configured: {}", norm));
    Ok(())
}

fn qemu_agent(ctx: &mut Ctx) -> Result<()> {
    let mode = ctx.settings.qemu_agent.to_ascii_lowercase();
    match mode.as_str() {
        "no" | "0" | "false" | "off" => {
            ctx.log.info("QEMU guest agent disabled");
            return Ok(());
        }
        "yes" | "1" | "true" | "on" => {}
        "auto" | "" => {
            if !ctx.env.is_kvm {
                ctx.log
                    .info("KVM/QEMU not detected; skipping qemu-guest-agent");
                return Ok(());
            }
        }
        _ => {
            ctx.log.warn(&format!(
                "Unknown TEMPER_QEMU_AGENT value '{}'",
                ctx.settings.qemu_agent
            ));
            bail!("unknown qemu agent mode");
        }
    }
    if !pkg_is_installed(ctx, "qemu-guest-agent")
        && pm_install(ctx, &["qemu-guest-agent".to_string()]).is_err()
    {
        ctx.log.warn("Could not install qemu-guest-agent");
        bail!("qemu-guest-agent install failed");
    }
    if ctx.is_systemd() {
        let listed = Command::new("systemctl")
            .args(["list-unit-files", "--no-legend", "qemu-guest-agent.service"])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.starts_with("qemu-guest-agent.service"))
            })
            .unwrap_or(false);
        if listed {
            let state = Command::new("systemctl")
                .args(["is-enabled", "qemu-guest-agent.service"])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            match state.as_str() {
                "static" | "indirect" => {
                    ctx.run_cmd(
                        &format!(
                            "Start qemu-guest-agent.service ({} unit, no enable needed)",
                            state
                        ),
                        &["systemctl", "start", "qemu-guest-agent.service"],
                    )?;
                }
                _ => {
                    ctx.service_enable_now("qemu-guest-agent.service")?;
                }
            }
        } else {
            ctx.log.debug("qemu-guest-agent.service unit not available");
        }
    }
    if Path::new("/dev/virtio-ports/org.qemu.guest_agent.0").exists() {
        ctx.log
            .ok("QEMU guest agent installed; virtio-serial channel detected");
    } else {
        ctx.log.info(
            "QEMU guest agent installed (virtio-serial channel not visible in this environment)",
        );
    }
    Ok(())
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    let mut failed: Option<anyhow::Error> = None;
    let track = |r: Result<()>, failed: &mut Option<anyhow::Error>| {
        if let Err(e) = r {
            if failed.is_none() {
                *failed = Some(e);
            }
        }
    };
    track(run_updates(ctx), &mut failed);
    major_release_hint(ctx);
    check_reboot_required(ctx);
    track(set_timezone(ctx), &mut failed);
    track(setup_ntp(ctx), &mut failed);
    track(set_hostname(ctx), &mut failed);
    track(set_locale(ctx), &mut failed);
    track(qemu_agent(ctx), &mut failed);
    match failed {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

pub fn summary(ctx: &Ctx) -> String {
    let s = &ctx.settings;
    format!(
        "Updates: {} | distro-upgrade: {} | cleanup: {}\nTimezone: {} | NTP: {} | locale: {}\nHostname: {}\nQEMU guest agent: {} (detected virt: {})",
        s.update,
        s.distro_upgrade,
        s.cleanup,
        if s.timezone.is_empty() { "<unchanged>" } else { &s.timezone },
        s.ntp,
        if s.locale.is_empty() { "<unchanged>" } else { &s.locale },
        if s.hostname.is_empty() { "<unchanged>" } else { &s.hostname },
        s.qemu_agent,
        ctx.env.virt_label()
    )
}

pub fn uninstall(ctx: &mut Ctx, _purge_packages: bool) -> Result<()> {
    crate::uninstall::apply_manifest_revert(ctx, "system");
    ctx.log.info(
        "System module reverted (backed-up hosts, locale and timezone files restored; OS packages were not downgraded)",
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_restarting_exit_code_one_only_means_reboot_required() {
        assert!(needs_restarting_exit_reboots(Some(1)));
        assert!(!needs_restarting_exit_reboots(Some(0)));
        assert!(!needs_restarting_exit_reboots(Some(2)));
        assert!(!needs_restarting_exit_reboots(None));
    }

    #[test]
    fn reboot_detection_matches_health_and_dashboard() {
        let no_markers = |_: &str| false;
        // Both reboot-required marker locations are honoured on any family.
        assert!(reboot_required_from(
            "debian",
            |path| path == "/run/reboot-required",
            || None,
            false,
            || None
        ));
        assert!(reboot_required_from(
            "debian",
            |path| path == "/var/run/reboot-required",
            || None,
            false,
            || None
        ));
        // needs-restarting/dnf only apply to rhel and only exit code 1.
        assert!(reboot_required_from(
            "rhel",
            no_markers,
            || Some(1),
            false,
            || None
        ));
        assert!(!reboot_required_from(
            "rhel",
            no_markers,
            || Some(0),
            false,
            || None
        ));
        assert!(reboot_required_from(
            "rhel",
            no_markers,
            || None,
            true,
            || Some(1)
        ));
        assert!(!reboot_required_from(
            "debian",
            no_markers,
            || Some(1),
            true,
            || Some(1)
        ));
        assert!(!reboot_required_from(
            "rhel",
            no_markers,
            || Some(2),
            true,
            || Some(2)
        ));
    }
}
