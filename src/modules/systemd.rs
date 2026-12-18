// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::sys::Ctx;
use anyhow::Result;

fn valid_value(v: &str) -> bool {
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '+' | '-'))
}

fn validate_settings(ctx: &mut Ctx) -> bool {
    let s = ctx.settings.clone();
    let mut ok = true;
    let storage = s.journald_storage.to_ascii_lowercase();
    if !matches!(storage.as_str(), "persistent" | "volatile" | "auto") {
        ctx.log.error(&format!(
            "Invalid TEMPER_JOURNALD_STORAGE '{}' (persistent | volatile | auto)",
            s.journald_storage
        ));
        ok = false;
    }
    let compress = s.journald_compress.to_ascii_lowercase();
    if !matches!(compress.as_str(), "yes" | "no") {
        ctx.log.error(&format!(
            "Invalid TEMPER_JOURNALD_COMPRESS '{}' (yes | no)",
            s.journald_compress
        ));
        ok = false;
    }
    for (name, val) in [
        ("TEMPER_JOURNALD_SYSTEM_MAX_USE", &s.journald_system_max_use),
        (
            "TEMPER_JOURNALD_RUNTIME_MAX_USE",
            &s.journald_runtime_max_use,
        ),
        ("TEMPER_JOURNALD_MAX_RETENTION", &s.journald_max_retention),
        (
            "TEMPER_JOURNALD_RATE_LIMIT_INTERVAL",
            &s.journald_rate_limit_interval,
        ),
        (
            "TEMPER_JOURNALD_RATE_LIMIT_BURST",
            &s.journald_rate_limit_burst,
        ),
        ("TEMPER_STOP_TIMEOUT", &s.stop_timeout),
    ] {
        if !valid_value(val) {
            ctx.log
                .error(&format!("Invalid value for {}: '{}'", name, val));
            ok = false;
        }
    }
    for (name, val) in [
        ("TEMPER_SYSTEM_NOFILE", &s.system_nofile),
        ("TEMPER_USER_NOFILE", &s.user_nofile),
        ("TEMPER_LIMITS_NOFILE", &s.limits_nofile),
    ] {
        if val.is_empty() || !val.chars().all(|c| c.is_ascii_digit()) {
            ctx.log
                .error(&format!("Invalid numeric value for {}: '{}'", name, val));
            ok = false;
        }
    }
    ok
}

pub fn summary(settings: &crate::config::Settings) -> String {
    format!(
        "  journald: storage={} SystemMaxUse={} RuntimeMaxUse={} MaxRetentionSec={} Compress={}\n  journald rate limit: {} / burst {}\n  manager: DefaultTimeoutStopSec={}, DefaultLimitNOFILE={} (user {})\n  security limits: nofile={}\n",
        settings.journald_storage,
        settings.journald_system_max_use,
        settings.journald_runtime_max_use,
        settings.journald_max_retention,
        settings.journald_compress,
        settings.journald_rate_limit_interval,
        settings.journald_rate_limit_burst,
        settings.stop_timeout,
        settings.system_nofile,
        settings.user_nofile,
        settings.limits_nofile
    )
}

fn write_all(ctx: &mut Ctx) -> Result<()> {
    let mut any_changed = false;
    let s = ctx.settings.clone();

    let journald = format!(
        "# Managed by temper - journald configuration\n[Journal]\nStorage={}\nSystemMaxUse={}\nRuntimeMaxUse={}\nMaxRetentionSec={}\nCompress={}\nRateLimitIntervalSec={}\nRateLimitBurst={}\n",
        s.journald_storage,
        s.journald_system_max_use,
        s.journald_runtime_max_use,
        s.journald_max_retention,
        s.journald_compress,
        s.journald_rate_limit_interval,
        s.journald_rate_limit_burst
    );
    let changed = ctx.write_config_file(
        "/etc/systemd/journald.conf.d/99-temper.conf",
        0o644,
        &journald,
    );
    if changed {
        any_changed = true;
        if ctx.is_systemd() && !ctx.dry_run {
            let _ = ctx.run_cmd(
                "Restart systemd-journald to apply drop-in",
                &["systemctl", "restart", "systemd-journald"],
            );
        }
    } else {
        ctx.log
            .debug("journald drop-in unchanged; not restarting systemd-journald");
    }

    let system_conf = format!(
        "# Managed by temper - systemd manager configuration\n[Manager]\nDefaultTimeoutStopSec={}\nDefaultLimitNOFILE={}\n",
        s.stop_timeout, s.system_nofile
    );
    if ctx.write_config_file(
        "/etc/systemd/system.conf.d/99-temper.conf",
        0o644,
        &system_conf,
    ) {
        any_changed = true;
    }

    let user_conf = format!(
        "# Managed by temper - systemd user manager configuration\n[Manager]\nDefaultTimeoutStopSec={}\nDefaultLimitNOFILE={}\n",
        s.stop_timeout, s.user_nofile
    );
    if ctx.write_config_file("/etc/systemd/user.conf.d/99-temper.conf", 0o644, &user_conf) {
        any_changed = true;
    }

    let limits = format!(
        "# Managed by temper - security limits\n* soft nofile {}\n* hard nofile {}\nroot soft nofile {}\nroot hard nofile {}\n",
        s.limits_nofile, s.limits_nofile, s.limits_nofile, s.limits_nofile
    );
    if ctx.write_config_file("/etc/security/limits.d/99-temper.conf", 0o644, &limits) {
        any_changed = true;
    }

    if any_changed && ctx.is_systemd() && !ctx.dry_run {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
    }
    if any_changed {
        ctx.log.info(
            "system.conf.d / user.conf.d manager limits take full effect after daemon-reexec or reboot",
        );
    }
    Ok(())
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.systemd) {
        ctx.log.info("systemd settings disabled (TEMPER_SYSTEMD=0)");
        return Ok(());
    }
    if !validate_settings(ctx) {
        return Err(anyhow::anyhow!("invalid systemd settings"));
    }
    write_all(ctx)?;
    ctx.log.ok("Systemd and logging settings applied");
    Ok(())
}

pub fn uninstall(ctx: &mut Ctx, _purge_packages: bool) -> Result<()> {
    crate::uninstall::apply_manifest_revert(ctx, "systemd");
    for path in [
        "/etc/systemd/journald.conf.d/99-temper.conf",
        "/etc/systemd/system.conf.d/99-temper.conf",
        "/etc/systemd/user.conf.d/99-temper.conf",
        "/etc/security/limits.d/99-temper.conf",
    ] {
        crate::uninstall::purge_unmanifested(ctx, "systemd", path);
    }
    if ctx.is_systemd() {
        if ctx.service_active("systemd-journald") {
            let _ = ctx.run_cmd(
                "Restart systemd-journald after reverting its drop-in",
                &["systemctl", "restart", "systemd-journald"],
            );
        }
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
    }
    ctx.log.info("systemd module reverted");
    Ok(())
}
