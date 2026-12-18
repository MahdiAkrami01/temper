// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::Ctx;
use anyhow::Result;

pub fn map_package_name(family: &str, pkg: &str) -> String {
    if family == "debian" {
        match pkg {
            "mtr" => "mtr-tiny",
            "bind-utils" => "dnsutils",
            "iproute" => "iproute2",
            "gnupg2" => "gnupg",
            "procps-ng" => "procps",
            other => other,
        }
        .to_string()
    } else {
        match pkg {
            "mtr-tiny" => "mtr",
            "dnsutils" => "bind-utils",
            "iproute2" => "iproute",
            "gnupg" => "gnupg2",
            "procps" => "procps-ng",
            other => other,
        }
        .to_string()
    }
}

pub fn pkg_is_installed(ctx: &Ctx, pkg: &str) -> bool {
    if pkg == "curl" && crate::sys::cmd::have("curl") {
        return true;
    }
    match ctx.env.pkg_mgr.as_str() {
        "apt" => std::process::Command::new("dpkg-query")
            .args(["-W", "-f=${Status}\n", pkg])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "install ok installed")
            .unwrap_or(false),
        "dnf" => std::process::Command::new("rpm")
            .args(["-q", pkg])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false),
        _ => false,
    }
}

pub fn pm_refresh(ctx: &mut Ctx) -> Result<()> {
    match ctx.env.pkg_mgr.as_str() {
        "apt" => ctx.run_cmd_env(
            "Refresh APT package index",
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &["apt-get", "update", "-qq"],
        ),
        "dnf" => ctx.run_cmd("Refresh DNF package metadata", &["dnf", "-q", "makecache"]),
        _ => {
            ctx.log.error("No supported package manager found");
            anyhow::bail!("No supported package manager found")
        }
    }
}

pub fn pm_refresh_force(ctx: &mut Ctx) -> Result<()> {
    ctx.pm_refreshed = false;
    pm_refresh(ctx)
}

pub fn pm_refresh_once(ctx: &mut Ctx) -> Result<()> {
    if ctx.pm_refreshed {
        return Ok(());
    }
    pm_refresh(ctx)?;
    ctx.pm_refreshed = true;
    Ok(())
}

#[allow(dead_code)]
pub fn pm_mark_refreshed(ctx: &mut Ctx) {
    ctx.pm_refreshed = true;
}

pub fn pm_install(ctx: &mut Ctx, packages: &[String]) -> Result<()> {
    pm_install_with(ctx, packages, false)
}

pub fn pm_install_no_recommends(ctx: &mut Ctx, packages: &[String]) -> Result<()> {
    pm_install_with(ctx, packages, true)
}

fn pm_install_with(ctx: &mut Ctx, packages: &[String], no_recommends: bool) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let newly: Vec<String> = packages
        .iter()
        .filter(|p| !pkg_is_installed(ctx, p))
        .cloned()
        .collect();
    let joined = packages.join(" ");
    let result = match ctx.env.pkg_mgr.as_str() {
        "apt" => {
            let mut args: Vec<String> = vec!["apt-get".into(), "install".into(), "-y".into()];
            if no_recommends {
                args.push("--no-install-recommends".into());
            }
            args.push("-o".into());
            args.push("Dpkg::Options::=--force-confdef".into());
            args.push("-o".into());
            args.push("Dpkg::Options::=--force-confold".into());
            args.extend(packages.iter().cloned());
            let desc = if no_recommends {
                format!("Install packages (no recommends): {}", joined)
            } else {
                format!("Install packages: {}", joined)
            };
            ctx.run_cmd_env(&desc, &[("DEBIAN_FRONTEND", "noninteractive")], &args)
        }
        "dnf" => {
            let mut args: Vec<String> = vec!["dnf".into(), "install".into(), "-y".into()];
            if no_recommends {
                args.push("--setopt=install_weak_deps=False".into());
            }
            args.extend(packages.iter().cloned());
            let desc = if no_recommends {
                format!("Install packages (weak deps off): {}", joined)
            } else {
                format!("Install packages: {}", joined)
            };
            ctx.run_cmd(&desc, &args)
        }
        _ => {
            ctx.log.error("No supported package manager found");
            anyhow::bail!("No supported package manager found")
        }
    };
    if result.is_ok() && !ctx.dry_run {
        for package in newly {
            ctx.record_package(&package);
        }
    }
    result
}

pub fn pm_remove(ctx: &mut Ctx, packages: &[String]) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let joined = packages.join(" ");
    match ctx.env.pkg_mgr.as_str() {
        "apt" => ctx.run_cmd_env(
            &format!("Remove packages: {}", joined),
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &{
                let mut args: Vec<String> = vec!["apt-get".into(), "remove".into(), "-y".into()];
                args.extend(packages.iter().cloned());
                args
            },
        ),
        "dnf" => {
            let mut args: Vec<String> = vec!["dnf".into(), "remove".into(), "-y".into()];
            args.extend(packages.iter().cloned());
            ctx.run_cmd(&format!("Remove packages: {}", joined), &args)
        }
        _ => {
            ctx.log.error("No supported package manager found");
            anyhow::bail!("No supported package manager found")
        }
    }
}

pub fn pkg_install_missing(ctx: &mut Ctx, packages: &[String]) -> Result<()> {
    let mut missing: Vec<String> = Vec::new();
    for p in packages {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        let mapped = map_package_name(&ctx.env.os_family, p);
        if !pkg_is_installed(ctx, &mapped) && !missing.contains(&mapped) {
            missing.push(mapped);
        }
    }
    if missing.is_empty() {
        ctx.log
            .debug("All requested packages are already installed");
        return Ok(());
    }
    match pm_install(ctx, &missing) {
        Ok(()) => Ok(()),
        Err(_) if missing.len() > 1 => {
            ctx.log
                .warn("Batch package install failed; retrying packages individually");
            let mut any_err: Option<anyhow::Error> = None;
            for pkg in &missing {
                if pkg_is_installed(ctx, pkg) {
                    continue;
                }
                if let Err(e) = pm_install(ctx, std::slice::from_ref(pkg)) {
                    ctx.log.error(&format!("Package install failed: {}", pkg));
                    any_err.get_or_insert(e);
                }
            }
            match any_err {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
        Err(e) => Err(e),
    }
}

pub fn pkg_install_optional(ctx: &mut Ctx, packages: &[String]) -> Result<()> {
    for p in packages {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        let mapped = map_package_name(&ctx.env.os_family, p);
        if pkg_is_installed(ctx, &mapped) {
            continue;
        }
        match pm_install(ctx, std::slice::from_ref(&mapped)) {
            Ok(()) => ctx
                .log
                .ok(&format!("Installed optional package: {}", mapped)),
            Err(_) => ctx.log.warn(&format!(
                "Optional package not available: {} (continuing)",
                mapped
            )),
        }
    }
    Ok(())
}
