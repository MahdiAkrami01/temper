// SPDX-License-Identifier: AGPL-3.0-or-later

mod audit;
mod b64;
mod cfgbackup;
mod cleanup;
mod cli;
mod config;
mod containers;
mod cronjobs;
mod dns;
mod fail2ban;
mod firewall;
mod health;
mod kernel;
mod logs;
mod mac;
mod manifest;
mod modules;
mod netcfg;
mod netinfo;
mod packages;
mod pkglist;
mod procs;
mod quick;
mod secaudit;
mod selfupdate;
mod services;
mod sshcfg;
mod ssl;
mod stacks;
mod storage;
mod sync;
mod sys;
mod triage;
mod tui;
mod uistate;
mod uninstall;
mod users;
mod vpn;
mod vpsinfo;

use clap::Parser;
use cli::Cli;
use config::{is_truthy, Settings};
use health::Status;
use modules::ModuleOutcome;
use std::io::{IsTerminal, Write};
use std::path::Path;
use sys::{module_labels, Ctx, Logger, MODULE_ORDER};

fn select_modules(spec: &str, log: Option<&Logger>) -> Vec<String> {
    let raw = spec.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
        return MODULE_ORDER.iter().map(|s| s.to_string()).collect();
    }
    let mut picked: Vec<String> = Vec::new();
    for token in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let token = token.trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        if !MODULE_ORDER.contains(&token.as_str()) {
            if let Some(log) = log {
                log.warn(&format!(
                    "Unknown module in TEMPER_MODULES: '{}' (ignored)",
                    token
                ));
            }
            continue;
        }
        if !picked.contains(&token) {
            picked.push(token);
        }
    }
    modules::valid_selection(&picked)
}

fn persist_state(settings: &mut Settings, dry_run: bool, no_state: bool, log: &Logger) {
    if dry_run {
        log.debug("Not saving config in dry-run mode");
        return;
    }
    if no_state {
        log.debug("Not saving config (--no-state)");
        return;
    }
    match config::save_state(settings, false, false) {
        Ok(()) => log.ok(&format!(
            "Saved config to {}",
            config::default_state_path().display()
        )),
        Err(e) => log.warn(&format!("Could not save the saved config: {}", e)),
    }
}

fn stdout_color() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn print_verification(settings: &Settings, reboot_required: bool, log: &Logger) {
    log.section("Verification & health report");
    let mut report = health::collect(settings);
    if reboot_required {
        if let Some(row) = report
            .rows
            .iter_mut()
            .find(|r| r.check == "Reboot required")
        {
            row.status = Status::Warn;
            row.detail = "yes - reboot manually during a maintenance window".into();
        }
    }
    let color = stdout_color();
    let rendered = health::render_report_rows(&report, color);
    print!("{}", rendered);
    let _ = std::io::stdout().flush();
    if let Some(path) = &log.file {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = f.write_all(health::render_report_rows(&report, false).as_bytes());
        }
    }
}

fn reattach_tty() -> bool {
    let c_path = std::ffi::CString::new("/dev/tty").unwrap();
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDONLY) };
    if fd < 0 {
        return false;
    }
    let rc = unsafe { libc::dup2(fd, 0) };
    if fd != 0 {
        unsafe {
            libc::close(fd);
        }
    }
    rc >= 0
}

fn install_binary(dry_run: bool, log: &Logger) -> std::io::Result<()> {
    let src = std::env::current_exe()?;
    let dest = Path::new("/usr/local/bin/temper");
    if dry_run {
        log.info(&format!(
            "[dry-run] would install {} to {} (mode 0755)",
            src.display(),
            dest.display()
        ));
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let same =
        dest.exists() && std::fs::canonicalize(&src).ok() == std::fs::canonicalize(dest).ok();
    if !same {
        let tmp = dest.with_extension(format!("tmp.{}", std::process::id()));
        std::fs::copy(&src, &tmp)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&tmp, dest)?;
    } else {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = sys::files::selinux_relabel(dest);
    match crate::selfupdate::ensure_usr_bin_symlink(
        dest,
        Path::new(crate::selfupdate::USR_BIN_LINK),
        dry_run,
    ) {
        Ok(true) => log.info(&format!(
            "Linked {} -> {}",
            crate::selfupdate::USR_BIN_LINK,
            dest.display()
        )),
        Ok(false) => log.warn(&format!(
            "{} exists and is not a temper link; `sudo temper` may not resolve",
            crate::selfupdate::USR_BIN_LINK
        )),
        Err(e) => log.warn(&format!(
            "Could not create {}: {}",
            crate::selfupdate::USR_BIN_LINK,
            e
        )),
    }
    log.ok(&format!(
        "Installed {} to {}",
        src.display(),
        dest.display()
    ));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn final_summary(
    log: &Logger,
    selected: &[String],
    outcomes: &[ModuleOutcome],
    backup_initialized: bool,
    backup_root: &Path,
    log_file: Option<&Path>,
    reboot_required: bool,
    ssh_port: &str,
) -> i32 {
    let failed: Vec<String> = outcomes
        .iter()
        .filter(|o| !o.ok)
        .map(|o| o.module.clone())
        .collect();
    log.section("Summary");
    let labels = module_labels();
    let selected_text = if selected.is_empty() {
        "none".to_string()
    } else {
        selected
            .iter()
            .map(|m| {
                labels
                    .get(m.as_str())
                    .map(|l| format!("{} ({})", m, l))
                    .unwrap_or_else(|| m.clone())
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    log.info(&format!("Selected modules: {}", selected_text));
    if backup_initialized {
        log.info(&format!(
            "Backups of modified files: {}",
            backup_root.display()
        ));
    } else {
        log.info("No system files were modified (nothing to back up)");
    }
    if let Some(lf) = log_file {
        log.info(&format!("Full log: {}", lf.display()));
    }
    if reboot_required {
        log.warn("REBOOT REQUIRED: a kernel/glibc update or service restart needs a reboot (not performed automatically)");
    }
    log.warn(&format!(
        "IMPORTANT: keep this session open and verify a NEW SSH login (port {}) in a second terminal before closing it.",
        if ssh_port.is_empty() { "22" } else { ssh_port }
    ));
    if !failed.is_empty() {
        log.error(&format!("Modules with errors: {}", failed.join(" ")));
        return 1;
    }
    log.ok("temper completed successfully");
    0
}

fn real_main() -> i32 {
    sys::http::init_tls();
    let cli = Cli::parse();
    let explicit_env = config::explicit_env_snapshot();
    let early_dry = cli.dry_run
        || std::env::var("TEMPER_DRY_RUN")
            .map(|v| is_truthy(&v))
            .unwrap_or(false);
    let env_probe = sys::EnvInfo::detect();
    if env_probe.os_family == "unknown" && !cli.health && !cli.audit && !cli.install {
        eprintln!(
            "temper: ERROR Unsupported distribution '{}'. Supported: Debian/Ubuntu family and RHEL/Rocky/Alma/Fedora family.",
            if env_probe.os_id.is_empty() {
                "unknown"
            } else {
                &env_probe.os_id
            }
        );
        return 1;
    }

    let mut settings = Settings::default();
    let no_state = cli.no_state;
    let reset_state = cli.reset_state;
    let mut state_loaded = false;
    let mut state_warn: Option<String> = None;
    let mut reset_msg: Option<String> = None;

    if reset_state {
        let path = config::default_state_path();
        if !path.exists() {
            if !early_dry {
                uistate::clear();
            }
            reset_msg = Some(format!("No saved config at {}", path.display()));
        } else if early_dry {
            reset_msg = Some(format!(
                "[dry-run] would delete saved config {}",
                path.display()
            ));
        } else if let Err(e) = config::delete_state(false) {
            eprintln!(
                "temper: ERROR failed to delete saved config {}: {}",
                path.display(),
                e
            );
            return 1;
        } else {
            uistate::clear();
            reset_msg = Some(format!("Deleted saved config {}", path.display()));
        }
    } else if !no_state {
        let state_path = config::default_state_path();
        let existed = state_path.is_file();
        state_loaded = config::load_state(&mut settings, false, false);
        if existed && !state_loaded {
            state_warn = Some(format!(
                "Could not read saved config {}; ignoring it",
                state_path.display()
            ));
        }
    }
    if let Some(payload) = cli
        .config_b64
        .clone()
        .or_else(|| explicit_env.get("TEMPER_CONFIG_B64").cloned())
    {
        match sync::Preset::parse(&payload) {
            Ok(preset) => {
                preset.apply(&mut settings);
            }
            Err(e) => {
                eprintln!("temper: ERROR invalid --config-b64 payload: {}", e);
                return 1;
            }
        }
    }
    config::apply_explicit_env(&mut settings, &explicit_env);
    if no_state {
        // explicit environment still wins even when saved state is ignored
    }

    let config_src = cli.config_source().or_else(|| {
        let env_cfg = explicit_env
            .get("TEMPER_CONFIG_URL")
            .cloned()
            .unwrap_or_default();
        if !env_cfg.trim().is_empty() {
            Some(env_cfg)
        } else if !settings.config_url.trim().is_empty() {
            Some(settings.config_url.clone())
        } else {
            None
        }
    });
    let mut loaded_config_from: Option<String> = None;
    let mut config_set_proxy_url = false;
    if let Some(src) = config_src {
        let proxy = if is_truthy(&settings.proxy_enabled) && !settings.proxy_url.is_empty() {
            Some(settings.proxy_url.as_str())
        } else {
            None
        };
        let text = match config::load_config_source(&src, proxy) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("temper: ERROR Failed to load config from {}: {}", src, e);
                return 1;
            }
        };
        let before_url = settings.proxy_url.clone();
        let mut candidate = settings.clone();
        if let Err(e) = config::parse_config_text(&text, &mut candidate) {
            eprintln!("temper: ERROR Failed to load config from {}: {}", src, e);
            return 1;
        }
        settings = candidate;
        if !settings.proxy_url.trim().is_empty() && settings.proxy_url != before_url {
            settings.proxy_enabled = "1".into();
            config_set_proxy_url = true;
        }
        loaded_config_from = Some(src);
    }
    config::apply_explicit_env(&mut settings, &explicit_env);

    let dry_run = cli.dry_run || settings.flag("dry_run");
    settings.dry_run = if dry_run { "1".into() } else { "0".into() };
    let verbose = cli.verbose || settings.flag("verbose");
    settings.verbose = if verbose { "1".into() } else { "0".into() };
    let mut unattended = cli.unattended;

    if cli.export_json || cli.export_env || cli.export_b64 {
        let selected = select_modules(&settings.modules, None);
        let preset = sync::Preset::from_settings(&settings, &selected, false);
        if cli.export_json {
            println!("{}", preset.to_json());
        }
        if cli.export_env {
            println!("{}", preset.to_env_command());
        }
        if cli.export_b64 {
            println!("{}", preset.to_b64_command());
        }
        return 0;
    }

    // Root is required for anything that can change the system, but this check
    // must run before the file logger creates /tmp/temper.*: a non-root run
    // used to leak an empty temp dir and print a confusing WARN. Read-only
    // reports (--health/--audit/--check-update) stay available to everyone.
    let read_only = cli.health || cli.audit || cli.check_update;
    if !dry_run && !read_only && unsafe { libc::geteuid() } != 0 {
        let current = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "temper".to_string());
        let on_secure_path = Path::new(crate::selfupdate::USR_BIN_LINK).exists()
            || ["/sbin", "/bin", "/usr/sbin", "/usr/bin"]
                .iter()
                .any(|dir| current.starts_with(&format!("{}/", dir)));
        if on_secure_path {
            eprintln!("temper: ERROR must run as root. Try: sudo temper");
        } else {
            eprintln!("temper: ERROR must run as root. Try: sudo {}", current);
        }
        return 1;
    }

    let mut ctx = Ctx::new(settings, unattended, dry_run, verbose);
    ctx.config_set_proxy_url = config_set_proxy_url;
    if let Some(msg) = state_warn {
        ctx.log.warn(&msg);
    }
    if state_loaded {
        ctx.log.info(&format!(
            "Loaded saved config from {}",
            config::default_state_path().display()
        ));
    }
    if let Some(msg) = reset_msg {
        ctx.log.info(&msg);
    }
    if let Some(src) = &loaded_config_from {
        ctx.log.info(&format!("Loaded configuration from {}", src));
    }
    if no_state {
        ctx.log.debug("Saved config disabled for this run");
    }
    if config_set_proxy_url {
        ctx.log
            .debug("Proxy URL supplied by --config; treating proxy as enabled for this run");
    }

    if cli.health {
        let report = health::collect(&ctx.settings);
        print!("{}", health::render_text(&report, stdout_color()));
        let _ = std::io::stdout().flush();
        return 0;
    }

    if cli.audit {
        let report = secaudit::run_audit(&ctx.settings);
        print!("{}", secaudit::render_text(&report, stdout_color()));
        let _ = std::io::stdout().flush();
        return 0;
    }

    let explicit_proxy =
        if ctx.settings.flag("proxy_enabled") && !ctx.settings.proxy_url.trim().is_empty() {
            Some(ctx.settings.proxy_url.clone())
        } else {
            None
        };

    if cli.check_update {
        match crate::selfupdate::check_latest(env!("CARGO_PKG_VERSION"), explicit_proxy.as_deref())
        {
            Ok(Some(latest)) => ctx.log.ok(&format!(
                "Update available: v{} (installed v{})",
                latest,
                env!("CARGO_PKG_VERSION")
            )),
            Ok(None) => ctx.log.ok(&format!(
                "temper v{} is up to date",
                env!("CARGO_PKG_VERSION")
            )),
            Err(e) => ctx
                .log
                .warn(&format!("Could not check for updates (offline?): {}", e)),
        }
        return 0;
    }

    let has_proxy_action = cli.proxy_off || cli.proxy_on.is_some();
    let has_action =
        has_proxy_action || cli.confirm_ssh || cli.uninstall.is_some() || cli.update || cli.cleanup;
    if !unattended && !has_action && !cli.install && !std::io::stdin().is_terminal() {
        if reattach_tty() {
            // stdin now points at the controlling terminal
        } else if dry_run {
            unattended = true;
            ctx.unattended = true;
            ctx.log.warn(
                "stdin is not a TTY and /dev/tty is unavailable; continuing in unattended dry-run mode",
            );
        } else {
            ctx.log
                .error("stdin is not a TTY and /dev/tty is unavailable; re-run with --unattended for non-interactive use");
            return 1;
        }
    }

    if cli.install {
        if let Err(e) = install_binary(dry_run, &ctx.log) {
            ctx.log.error(&format!("Could not install binary: {}", e));
            return 1;
        }
        return 0;
    }

    if cli.update {
        match crate::selfupdate::check_latest(env!("CARGO_PKG_VERSION"), explicit_proxy.as_deref())
        {
            Ok(Some(latest)) => {
                if dry_run {
                    ctx.log.info(&format!(
                        "[dry-run] would update temper v{} to v{}",
                        env!("CARGO_PKG_VERSION"),
                        latest
                    ));
                    return 0;
                }
                match crate::selfupdate::perform_update(
                    &latest,
                    explicit_proxy.as_deref(),
                    &ctx.log,
                ) {
                    Ok(()) => return 0,
                    Err(e) => {
                        ctx.log.error(&format!("Update failed: {}", e));
                        return 1;
                    }
                }
            }
            Ok(None) => {
                ctx.log.ok(&format!(
                    "temper v{} is already up to date",
                    env!("CARGO_PKG_VERSION")
                ));
                return 0;
            }
            Err(e) => {
                ctx.log
                    .error(&format!("Could not check for updates: {}", e));
                return 1;
            }
        }
    }

    if cli.cleanup {
        ctx.log.section("Disk cleanup");
        // `backup_root` is this run's `temper-<timestamp>` snapshot; backups
        // are scanned from the parent directory that holds all of them.
        let backup_base = ctx
            .backup_root
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| ctx.backup_root.clone());
        let plan = crate::cleanup::scan(&backup_base);
        if plan.candidates.is_empty() {
            ctx.log.ok("Nothing to clean — the disk is already tidy");
            return 0;
        }
        for cand in plan.candidates.iter().filter(|c| c.selected) {
            ctx.log.info(&format!(
                "{} {}  {:<17} {} ({})",
                if dry_run { "[dry-run]" } else { "clean" },
                crate::cleanup::format_size(cand.size_bytes),
                cand.category.label(),
                cand.target,
                cand.detail
            ));
        }
        if dry_run {
            ctx.log.info(&format!(
                "[dry-run] would reclaim ~{} across {} item(s); nothing deleted",
                crate::cleanup::format_size(plan.total_bytes()),
                plan.candidates.iter().filter(|c| c.selected).count()
            ));
            return 0;
        }
        match crate::cleanup::apply(&mut ctx, &plan) {
            Ok(n) => {
                ctx.log.ok(&format!(
                    "Cleanup completed: {} action(s), reclaimed ~{}",
                    n,
                    crate::cleanup::format_size(plan.total_bytes())
                ));
                return 0;
            }
            Err(e) => {
                ctx.log.error(&format!("Cleanup failed: {}", e));
                return 1;
            }
        }
    }

    if cli.confirm_ssh {
        if let Err(e) = modules::ssh::confirm_guard(&mut ctx) {
            ctx.log
                .error(&format!("Could not confirm SSH rollback guard: {}", e));
            return 1;
        }
        return 0;
    }

    if let Some(spec) = cli.uninstall.as_deref() {
        let (selected, all_modules) = uninstall::parse_uninstall_spec(spec);
        if selected.is_empty() {
            ctx.log
                .error(&format!("No valid modules in --uninstall '{}'", spec));
            return 1;
        }
        ctx.log.info(&format!(
            "Uninstall modules: {}{}",
            selected.join(", "),
            if cli.purge_packages {
                " (with package removal)"
            } else {
                ""
            }
        ));
        let (outcomes, all_ok) = uninstall::run_uninstall(
            &mut ctx,
            &selected,
            cli.purge_packages,
            all_modules,
            |_, _, _| {},
            |_, _, _| {},
        );
        if !all_ok {
            let failed: Vec<String> = outcomes
                .into_iter()
                .filter(|o| !o.ok)
                .map(|o| o.module)
                .collect();
            if all_modules {
                eprintln!("temper: uninstall failed for: {}", failed.join(", "));
            } else {
                ctx.log.error(&format!(
                    "Uninstall failed for modules: {}",
                    failed.join(", ")
                ));
            }
            return 1;
        }
        if !all_modules {
            ctx.log.ok("Selected modules reverted");
        }
        return 0;
    }

    if has_proxy_action {
        if cli.proxy_off {
            if let Err(e) = modules::proxy::proxy_remove_all(&mut ctx) {
                ctx.log
                    .error(&format!("Could not remove proxy configuration: {}", e));
                return 1;
            }
            ctx.settings.proxy_enabled = "0".into();
            ctx.proxy_disabled_for_run = true;
            persist_state(&mut ctx.settings, dry_run, no_state, &ctx.log);
            ctx.log
                .ok("Proxy is OFF (the URL is still saved for --proxy-on)");
            ctx.log.info(
                "Run this in your current shell to drop the proxy environment:\n  unset http_proxy https_proxy all_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY",
            );
            return 0;
        }
        if let Some(url_arg) = &cli.proxy_on {
            if !url_arg.is_empty() {
                ctx.settings.proxy_url = url_arg.clone();
            }
            if ctx.settings.proxy_url.trim().is_empty() {
                ctx.log.error(&format!(
                    "--proxy-on needs a URL, or a saved TEMPER_PROXY_URL in {}",
                    config::default_state_path().display()
                ));
                return 1;
            }
            if !sys::valid_proxy_url(&ctx.settings.proxy_url) {
                ctx.log
                    .error(&format!("Invalid proxy URL: {}", ctx.settings.proxy_url));
                return 1;
            }
            ctx.settings.proxy_enabled = "1".into();
            ctx.proxy_disabled_for_run = false;
            if let Err(e) = modules::proxy::run(&mut ctx) {
                ctx.log
                    .error(&format!("Could not apply proxy configuration: {}", e));
                return 1;
            }
            ctx.log.ok(&format!(
                "Proxy is ON: {}",
                modules::proxy::proxy_badge_text(&ctx.settings)
            ));
            persist_state(&mut ctx.settings, dry_run, no_state, &ctx.log);
            return 0;
        }
    }

    let os_label = ctx.env.os_label();
    ctx.log.section(&format!(
        "temper {} - {}",
        env!("CARGO_PKG_VERSION"),
        os_label
    ));
    ctx.log.info(&format!(
        "Kernel {} | arch {} ({}) | virt {} | pkg {}",
        sys::kernel_release(),
        ctx.env.arch,
        ctx.env.arch_raw,
        ctx.env.virt_label(),
        if ctx.env.pkg_mgr.is_empty() {
            "unknown"
        } else {
            &ctx.env.pkg_mgr
        }
    ));
    if dry_run {
        ctx.log.warn("DRY-RUN MODE: no system changes will be made");
    }
    if let Some(lf) = ctx.log_file_path() {
        ctx.log.info(&format!("Log file: {}", lf.display()));
    }
    ctx.log.info(&format!(
        "Backups (if any file changes): {}",
        ctx.backup_root.display()
    ));

    if unattended {
        let selected = select_modules(&ctx.settings.modules, Some(&ctx.log));
        ctx.log.info(&format!(
            "Unattended mode: modules = {}",
            if selected.is_empty() {
                "none".to_string()
            } else {
                selected.join(" ")
            }
        ));
        println!("\n{}", modules::plan_summary(&ctx, &selected));
        let (outcomes, all_ok) =
            modules::run_selected(&mut ctx, &selected, |_, _, _| {}, |_, _, _| {});
        if all_ok {
            ctx.settings.last_modules = selected.join(",");
            persist_state(&mut ctx.settings, dry_run, no_state, &ctx.log);
        }
        if dry_run {
            ctx.log.section("Dry-run complete - no changes were made");
            let failed: Vec<String> = outcomes
                .iter()
                .filter(|o| !o.ok)
                .map(|o| o.module.clone())
                .collect();
            if !failed.is_empty() {
                ctx.log.error(&format!(
                    "Dry-run reported errors in modules: {}",
                    failed.join(" ")
                ));
                return 1;
            }
            return 0;
        }
        print_verification(&ctx.settings, ctx.reboot_required, &ctx.log);
        return final_summary(
            &ctx.log,
            &selected,
            &outcomes,
            ctx.backup_initialized,
            &ctx.backup_root,
            ctx.log_file_path().as_deref(),
            ctx.reboot_required,
            &ctx.ssh_port_effective,
        );
    }

    let opts = tui::TuiOptions {
        dry_run,
        verbose,
        no_state,
        state_loaded,
        config_set_proxy_url,
    };
    let outcome = match tui::run_tui(ctx, opts) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("temper: ERROR {}", e);
            return 1;
        }
    };
    let mut exit_code = 0;
    if let Some(last) = &outcome.last_run {
        if last.revert {
            if last.dry_run {
                let log = Logger::new(last.log_file.clone(), verbose, true, None);
                log.section("Dry-run complete - no changes were made");
            } else if last.full_uninstall {
                if !last.all_ok {
                    eprintln!("temper: full uninstall finished with errors");
                    exit_code = 1;
                }
            } else {
                let log = Logger::new(last.log_file.clone(), verbose, true, None);
                log.section("Summary");
                log.info(&format!(
                    "Reverted modules: {}",
                    if last.selected.is_empty() {
                        "none".to_string()
                    } else {
                        last.selected.join(", ")
                    }
                ));
                if let Some(lf) = &last.log_file {
                    log.info(&format!("Full log: {}", lf.display()));
                }
                let failed: Vec<String> = last
                    .outcomes
                    .iter()
                    .filter(|o| !o.ok)
                    .map(|o| o.module.clone())
                    .collect();
                if !failed.is_empty() {
                    log.error(&format!("Modules with errors: {}", failed.join(" ")));
                    exit_code = 1;
                } else {
                    log.ok("Selected modules reverted successfully");
                }
            }
        } else if last.dry_run {
            let log = Logger::new(last.log_file.clone(), verbose, true, None);
            log.section("Dry-run complete - no changes were made");
            let failed: Vec<String> = last
                .outcomes
                .iter()
                .filter(|o| !o.ok)
                .map(|o| o.module.clone())
                .collect();
            if !failed.is_empty() {
                log.error(&format!(
                    "Dry-run reported errors in modules: {}",
                    failed.join(" ")
                ));
                exit_code = 1;
            }
        } else {
            let log = Logger::new(last.log_file.clone(), verbose, true, None);
            print_verification(&last.settings, last.reboot_required, &log);
            exit_code = final_summary(
                &log,
                &last.selected,
                &last.outcomes,
                last.backup_initialized,
                &last.backup_root,
                last.log_file.as_deref(),
                last.reboot_required,
                &last.ssh_port_effective,
            );
        }
    } else if outcome.aborted {
        let log = Logger::new(None, verbose, true, None);
        log.info("Aborted by user - no changes were made");
    }
    for dir in &outcome.temp_dirs {
        let _ = std::fs::remove_dir_all(dir);
    }
    exit_code
}

fn main() {
    let code = real_main();
    std::process::exit(code);
}
