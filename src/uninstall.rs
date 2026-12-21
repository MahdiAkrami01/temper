// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::modules::{
    containers, memory, packages, proxy, security, ssh, system, systemd, tuned, ModuleOutcome,
};
use crate::sys::pkg::pm_remove;
use crate::sys::{Ctx, MODULE_ORDER};
use anyhow::Result;
use std::fs;
use std::path::Path;
use std::time::Instant;

/// Remove the `/usr/bin/temper` compatibility link, but only when it is a
/// symlink pointing at the installed binary. A regular file or an unrelated
/// link is left untouched.
pub fn remove_usr_bin_symlink(install_path: &Path, usr_bin_link: &Path, dry_run: bool) {
    let Ok(meta) = fs::symlink_metadata(usr_bin_link) else {
        return;
    };
    if !meta.file_type().is_symlink() {
        return;
    }
    let Ok(target) = fs::read_link(usr_bin_link) else {
        return;
    };
    let points_here = target == install_path
        || matches!(
            (fs::canonicalize(&target), fs::canonicalize(install_path)),
            (Ok(a), Ok(b)) if a == b
        );
    if points_here && !dry_run {
        let _ = fs::remove_file(usr_bin_link);
    }
}

pub fn manifest_handled(ctx: &Ctx, module: &str, path: &str) -> bool {
    ctx.manifest_entry(module)
        .map(|e| e.created.iter().any(|p| p == path) || e.modified.iter().any(|m| m.path == path))
        .unwrap_or(false)
}

/// Remove a known temper-managed path only when the manifest did not already
/// restore or delete it. Without this, a pre-existing file that the manifest
/// restored would be purged again by the no-manifest fallback.
pub fn purge_unmanifested(ctx: &mut Ctx, module: &str, path: &str) {
    if manifest_handled(ctx, module, path) {
        return;
    }
    ctx.purge_file(path);
}

pub fn apply_manifest_revert(ctx: &mut Ctx, module: &str) -> usize {
    apply_manifest_revert_with(ctx, module, &[])
}

pub fn apply_manifest_revert_with(ctx: &mut Ctx, module: &str, skip: &[&str]) -> usize {
    let Some(entry) = ctx.manifest_entry(module) else {
        return 0;
    };
    let mut touched = 0usize;
    for modified in entry.modified {
        if skip.contains(&modified.path.as_str()) {
            continue;
        }
        if modified.backup.is_empty() {
            ctx.log.warn(&format!(
                "Manifest has no backup for {}; leaving it in place",
                modified.path
            ));
            continue;
        }
        if ctx.restore_backup_file(&modified.backup, &modified.path) {
            touched += 1;
        } else {
            ctx.log.warn(&format!(
                "Backup {} for {} is missing; leaving it in place",
                modified.backup, modified.path
            ));
        }
    }
    for created in entry.created {
        if skip.contains(&created.as_str()) {
            continue;
        }
        if crate::sys::files::path_exists_or_symlink(Path::new(&created)) {
            ctx.purge_file(&created);
            touched += 1;
        }
    }
    touched
}

pub fn module_uninstall(ctx: &mut Ctx, module: &str, purge_packages: bool) -> Result<()> {
    match module {
        "proxy" => proxy::uninstall(ctx, purge_packages),
        "system" => system::uninstall(ctx, purge_packages),
        "packages" => packages::uninstall(ctx, purge_packages),
        "memory" => memory::uninstall(ctx, purge_packages),
        "tuned" => tuned::uninstall(ctx, purge_packages),
        "systemd" => systemd::uninstall(ctx, purge_packages),
        "ssh" => ssh::uninstall(ctx, purge_packages),
        "security" => security::uninstall(ctx, purge_packages),
        "containers" => containers::uninstall(ctx, purge_packages),
        other => anyhow::bail!("Unknown module: {}", other),
    }
}

pub fn parse_uninstall_spec(spec: &str) -> (Vec<String>, bool) {
    let raw = spec.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
        return (MODULE_ORDER.iter().map(|s| s.to_string()).collect(), true);
    }
    let mut picked: Vec<String> = Vec::new();
    for token in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let t = token.trim().to_ascii_lowercase();
        if t.is_empty() {
            continue;
        }
        if MODULE_ORDER.contains(&t.as_str()) && !picked.contains(&t) {
            picked.push(t);
        }
    }
    let ordered = MODULE_ORDER
        .iter()
        .filter(|m| picked.iter().any(|p| p == **m))
        .map(|m| m.to_string())
        .collect::<Vec<_>>();
    let all = ordered.len() == MODULE_ORDER.len();
    (ordered, all)
}

pub fn run_uninstall(
    ctx: &mut Ctx,
    modules: &[String],
    purge_packages: bool,
    remove_temper: bool,
    mut on_start: impl FnMut(usize, usize, &str),
    mut on_finish: impl FnMut(usize, bool, u128),
) -> (Vec<ModuleOutcome>, bool) {
    let total = modules.len();
    let mut outcomes = Vec::new();
    ctx.current_module = None;
    for (idx, module) in modules.iter().enumerate() {
        on_start(idx + 1, total, module);
        ctx.log.section(&format!(
            "[{}/{}] revert {}: {}",
            idx + 1,
            total,
            module,
            crate::modules::label(module)
        ));
        let started = Instant::now();
        let result = module_uninstall(ctx, module, purge_packages);
        let ms = started.elapsed().as_millis();
        let ok = result.is_ok();
        let error = result.err().map(|e| e.to_string());
        if ok {
            ctx.log
                .ok(&format!("Module '{}' reverted in {}s", module, ms / 1000));
        } else {
            let msg = error.clone().unwrap_or_else(|| "failed".into());
            ctx.log.error(&format!(
                "Revert '{}' failed after {}s: {}",
                module,
                ms / 1000,
                msg
            ));
        }
        on_finish(idx + 1, ok, ms);
        outcomes.push(ModuleOutcome {
            module: module.clone(),
            ok,
            elapsed_ms: ms,
            error,
        });
    }
    for module in modules {
        if outcomes.iter().any(|o| o.module == *module && o.ok) {
            ctx.manifest.remove_module(module);
        }
    }
    if ctx.dry_run {
        if remove_temper {
            ctx.log.info(
                "[dry-run] would remove /etc/temper/, /usr/local/bin/temper, /usr/bin/temper and /var/log/temper.log",
            );
        }
        let all_ok = outcomes.iter().all(|o| o.ok);
        return (outcomes, all_ok);
    }
    let manifest_path = crate::manifest::manifest_path();
    if let Err(e) = ctx.manifest.save_to(&manifest_path) {
        ctx.log.warn(&format!("Could not update manifest: {}", e));
    }
    if remove_temper {
        if let Err(e) = fs::remove_dir_all("/etc/temper") {
            if e.kind() != std::io::ErrorKind::NotFound {
                ctx.log
                    .warn(&format!("Could not remove /etc/temper/: {}", e));
            }
        } else {
            ctx.log.info("Removed /etc/temper/");
        }
        remove_usr_bin_symlink(
            Path::new(crate::selfupdate::INSTALL_PATH),
            Path::new(crate::selfupdate::USR_BIN_LINK),
            ctx.dry_run,
        );
        ctx.purge_file("/usr/local/bin/temper");
        let _ = fs::remove_dir("/var/lib/temper");
        let log_file = ctx.log.file.clone();
        ctx.log.ok("temper uninstalled");
        if let Some(path) = log_file {
            let _ = fs::remove_file(path);
        }
        ctx.log.file = None;
    }
    let all_ok = outcomes.iter().all(|o| o.ok);
    (outcomes, all_ok)
}

#[allow(dead_code)]
pub fn remove_packages_for_module(ctx: &mut Ctx, module: &str) -> Result<()> {
    let Some(entry) = ctx.manifest_entry(module) else {
        return Ok(());
    };
    if entry.packages.is_empty() {
        return Ok(());
    }
    pm_remove(ctx, &entry.packages)
}

pub fn module_has_state(module: &str) -> bool {
    let manifest = crate::manifest::Manifest::load();
    if manifest.entry(module).is_some() {
        return true;
    }
    let known: &[&str] = match module {
        "proxy" => &[
            "/etc/apt/apt.conf.d/99proxy",
            "/etc/profile.d/99-temper-proxy.sh",
            "/etc/systemd/system/docker.service.d/http-proxy.conf",
            "/etc/containers/containers.conf.d/99-temper-proxy.conf",
        ],
        "memory" => &[
            "/etc/systemd/zram-generator.conf",
            "/etc/default/zramswap",
            "/etc/modules-load.d/temper-zram.conf",
            "/etc/systemd/system/temper-zram.service",
        ],
        "tuned" => &[
            "/etc/tuned/profiles/temper/tuned.conf",
            "/etc/tuned/temper/tuned.conf",
            "/etc/modules-load.d/temper-bbr.conf",
        ],
        "systemd" => &[
            "/etc/systemd/journald.conf.d/99-temper.conf",
            "/etc/systemd/system.conf.d/99-temper.conf",
            "/etc/systemd/user.conf.d/99-temper.conf",
            "/etc/security/limits.d/99-temper.conf",
        ],
        "packages" => &[
            "/etc/profile.d/aliases.sh",
            "/etc/lsd/config.yaml",
            "/etc/xdg/lsd/config.yaml",
        ],
        "ssh" => &[
            "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
            "/etc/systemd/system/ssh.socket.d/listen.conf",
            "/var/lib/temper/ssh-guard",
        ],
        "security" => &[
            "/etc/fail2ban/jail.d/99-temper.local",
            "/etc/apt/apt.conf.d/52-temper-unattended-upgrades",
            "/usr/local/sbin/temper-docker-firewall.sh",
            "/etc/systemd/system/temper-docker-firewall.service",
        ],
        "containers" => &[
            "/etc/containers/nodocker",
            "/etc/tmpfiles.d/temper-podman-docker.conf",
            "/etc/profile.d/99-temper-podman-docker.sh",
            "/usr/local/bin/docker-compose",
            "/usr/libexec/docker/cli-plugins/docker-compose",
        ],
        "system" => &[],
        _ => &[],
    };
    known
        .iter()
        .any(|path| crate::sys::files::path_exists_or_symlink(Path::new(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usr_bin_symlink_is_only_removed_when_it_points_at_the_install() {
        let dir =
            std::env::temp_dir().join(format!("temper-uninstall-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let install = dir.join("temper");
        fs::write(&install, b"binary").unwrap();

        // Symlink to the installed binary: removed.
        let link = dir.join("temper-link");
        std::os::unix::fs::symlink(&install, &link).unwrap();
        remove_usr_bin_symlink(&install, &link, false);
        assert!(!link.exists() && fs::symlink_metadata(&link).is_err());

        // Unrelated symlink: kept.
        let other = dir.join("other");
        fs::write(&other, b"other").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        remove_usr_bin_symlink(&install, &link, false);
        assert_eq!(fs::read_link(&link).unwrap(), other);

        // Regular file: kept even at the same path.
        fs::remove_file(&link).unwrap();
        fs::write(&link, b"regular").unwrap();
        remove_usr_bin_symlink(&install, &link, false);
        assert_eq!(fs::read(&link).unwrap(), b"regular");

        // Dry run: nothing removed.
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&install, &link).unwrap();
        remove_usr_bin_symlink(&install, &link, true);
        assert!(fs::symlink_metadata(&link).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }
}
