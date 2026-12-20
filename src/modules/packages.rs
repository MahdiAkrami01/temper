// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{is_truthy, Settings};
use crate::sys::http;
use crate::sys::pkg::{
    pkg_install_missing, pkg_install_optional, pkg_is_installed, pm_install, pm_refresh_once,
};
use crate::sys::{sh_single_quote, Ctx};
use anyhow::{anyhow, bail, Result};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const LSD_CONFIG_CANONICAL: &str = "/etc/lsd/config.yaml";
pub const LSD_CONFIG_CONTENT: &str = include_str!("templates/lsd-config.yaml");
pub const ALIASES_CONTENT: &str = include_str!("templates/aliases.sh");

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let d = h.finalize();
    d.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Essential and optional package lists for the batch install. `lsd` is
/// excluded from both because `install_lsd()` owns its native-or-GitHub
/// installation (a missing native package must not fail the whole batch).
pub fn essential_package_lists(settings: &Settings) -> (Vec<String>, Vec<String>) {
    let mut required: Vec<String> = Vec::new();
    let mut optional: Vec<String> = Vec::new();
    for item in crate::pkglist::parse_selected(&settings.packages) {
        if item == "lsd" {
            continue;
        }
        if item == "btop" {
            optional.push(item);
        } else {
            required.push(item);
        }
    }
    for item in settings.extra_packages.replace(',', " ").split_whitespace() {
        let item = item.trim();
        if item.is_empty() || item == "lsd" {
            continue;
        }
        required.push(item.to_string());
    }
    (required, optional)
}

fn install_essentials(ctx: &mut Ctx) -> Result<()> {
    if pm_refresh_once(ctx).is_err() {
        return Err(anyhow!("package metadata refresh failed"));
    }
    let (required, optional) = essential_package_lists(&ctx.settings);
    if !required.is_empty() && pkg_install_missing(ctx, &required).is_err() {
        ctx.log
            .warn("Batch install failed; retrying packages individually");
        for item in &required {
            let mapped = crate::sys::pkg::map_package_name(&ctx.env.os_family, item);
            if pkg_is_installed(ctx, &mapped) {
                continue;
            }
            if pm_install(ctx, std::slice::from_ref(&mapped)).is_ok() {
                ctx.log.ok(&format!("Installed package: {}", mapped));
            } else {
                ctx.log.warn(&format!(
                    "Could not install required package: {} (continuing)",
                    mapped
                ));
            }
        }
    }
    if !optional.is_empty() {
        let _ = pkg_install_optional(ctx, &optional);
    }
    ctx.log.ok("Essential package installation complete");
    Ok(())
}

fn lsd_supports_shared_config(ctx: &Ctx) -> bool {
    let tmp = ctx.tmpdir.join(format!("lsdcheck.{}", std::process::id()));
    let _ = fs::write(&tmp, LSD_CONFIG_CONTENT);
    let ok = Command::new("lsd")
        .arg("--config-file")
        .arg(&tmp)
        .arg("--color=never")
        .arg("-l")
        .arg("/")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&tmp);
    ok
}

fn find_file_named(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().and_then(|s| s.to_str()) == Some(name) {
                return Some(p);
            }
        }
    }
    None
}

fn install_lsd_from_github(ctx: &mut Ctx, tag: &str) -> Result<()> {
    let arch_name = match ctx.env.arch.as_str() {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        other => {
            ctx.log.error(&format!(
                "Unsupported architecture for lsd release binary: {}",
                other
            ));
            bail!("unsupported arch");
        }
    };
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would download the official lsd release binary ({}) and verify its SHA-256 digest",
            arch_name
        ));
        return Ok(());
    }
    let mut tag = tag.trim().to_string();
    if tag.is_empty() || tag == "latest" {
        tag = http::resolve_latest_tag("lsd-rs/lsd", None).inspect_err(|_| {
            ctx.log
                .error("Could not resolve the latest lsd release tag");
        })?;
    }
    let asset = format!("lsd-{}-{}-unknown-linux-gnu.tar.gz", tag, arch_name);
    let release_url = format!(
        "https://github.com/lsd-rs/lsd/releases/download/{}/{}",
        tag, asset
    );
    let api_url = format!(
        "https://api.github.com/repos/lsd-rs/lsd/releases/tags/{}",
        tag
    );
    let tmpdir = ctx.tmpdir.join(format!("lsd.{}", std::process::id()));
    let _ = fs::create_dir_all(&tmpdir);
    let tarball_bytes = match http::download_bytes(&release_url, None) {
        Ok(b) => b,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmpdir);
            return Err(e);
        }
    };
    let api_body = match http::get_text(&api_url, None) {
        Ok(s) => s,
        Err(e) => {
            ctx.log
                .error("Could not fetch lsd release metadata for checksum verification");
            let _ = fs::remove_dir_all(&tmpdir);
            return Err(e);
        }
    };
    let json: serde_json::Value =
        serde_json::from_str(&api_body).unwrap_or(serde_json::Value::Null);
    let digest = json
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|item| item.get("name").and_then(|n| n.as_str()) == Some(asset.as_str()))
                .and_then(|item| item.get("digest").and_then(|d| d.as_str()))
        })
        .unwrap_or("")
        .to_string();
    let expected = digest.strip_prefix("sha256:").unwrap_or("");
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        ctx.log.error(&format!(
            "No SHA-256 digest published for {}; refusing unverified install",
            asset
        ));
        let _ = fs::remove_dir_all(&tmpdir);
        bail!("missing sha256 digest");
    }
    let actual = sha256_hex(&tarball_bytes);
    if !expected.eq_ignore_ascii_case(&actual) {
        ctx.log.error(&format!(
            "Checksum mismatch for {} (expected {}, got {})",
            asset, expected, actual
        ));
        let _ = fs::remove_dir_all(&tmpdir);
        bail!("checksum mismatch");
    }
    ctx.log
        .ok(&format!("Verified lsd {} SHA-256 checksum", tag));
    let archive_path = tmpdir.join(&asset);
    fs::write(&archive_path, &tarball_bytes)?;
    let file = fs::File::open(&archive_path)?;
    let mut ar = tar::Archive::new(GzDecoder::new(file));
    if ar.unpack(&tmpdir).is_err() {
        ctx.log.error(&format!("Failed to extract {}", asset));
        let _ = fs::remove_dir_all(&tmpdir);
        bail!("extract failed");
    }
    let expected_bin = tmpdir
        .join(format!("lsd-{}-{}-unknown-linux-gnu", tag, arch_name))
        .join("lsd");
    let bin = if expected_bin.is_file() {
        Some(expected_bin)
    } else {
        find_file_named(&tmpdir, "lsd")
    };
    let Some(bin) = bin else {
        ctx.log
            .error(&format!("lsd binary not found inside {}", asset));
        let _ = fs::remove_dir_all(&tmpdir);
        bail!("lsd binary missing");
    };
    let dest = Path::new("/usr/local/bin/lsd");
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let lsd_existed = dest.exists();
    fs::copy(&bin, dest)?;
    crate::sys::files::set_mode(dest, 0o755)?;
    if !lsd_existed {
        ctx.record_created_path("/usr/local/bin/lsd");
    }
    let _ = crate::sys::files::selinux_relabel(dest);
    let _ = fs::remove_dir_all(&tmpdir);
    ctx.log
        .ok(&format!("Installed lsd {} to /usr/local/bin/lsd", tag));
    Ok(())
}

/// lsd is requested through the package checklist, with the legacy
/// TEMPER_INSTALL_LSD flag still honoured for older configs/presets.
fn lsd_requested(ctx: &Ctx) -> bool {
    let selected = crate::pkglist::parse_selected(&ctx.settings.packages);
    let in_extra = ctx
        .settings
        .extra_packages
        .split(|c: char| c == ',' || c.is_whitespace())
        .any(|token| token.trim() == "lsd");
    selected.contains("lsd") || in_extra || is_truthy(&ctx.settings.install_lsd)
}

fn install_lsd(ctx: &mut Ctx) -> Result<()> {
    if crate::sys::cmd::have("lsd") {
        let ver = Command::new("lsd")
            .arg("--version")
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_default();
        ctx.log.ok(&format!("lsd already installed: {}", ver));
        return Ok(());
    }
    if ctx.dry_run {
        ctx.log.info(
            "[dry-run] would install lsd (native package if available, otherwise verified official GitHub release binary)",
        );
        return Ok(());
    }
    ctx.log.info("Installing lsd");
    let native = pm_refresh_once(ctx).is_ok()
        && pm_install(ctx, &["lsd".to_string()]).is_ok()
        && crate::sys::cmd::have("lsd");
    if native {
        if lsd_supports_shared_config(ctx) {
            ctx.log.ok("Installed lsd from native repositories");
            return Ok(());
        }
        let ver = Command::new("lsd")
            .arg("--version")
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_default();
        ctx.log.warn(&format!(
            "Native lsd ({}) cannot parse the shared config; installing the official release binary in /usr/local/bin instead",
            ver
        ));
    } else {
        ctx.log.warn(
            "lsd is not available from native repositories; falling back to official GitHub release",
        );
    }
    let version = ctx.settings.lsd_version.clone();
    install_lsd_from_github(ctx, &version)
}

fn lchown(path: &Path, user: &str) {
    let Ok(cuser) = std::ffi::CString::new(user) else {
        return;
    };
    let pwd = unsafe { libc::getpwnam(cuser.as_ptr()) };
    if pwd.is_null() {
        return;
    }
    let uid = unsafe { (*pwd).pw_uid };
    let gid = unsafe { (*pwd).pw_gid };
    if let Ok(cpath) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) {
        unsafe {
            libc::lchown(cpath.as_ptr(), uid, gid);
        }
    }
}

fn lsd_ensure_user_symlink(ctx: &mut Ctx, user: &str, home: &str) {
    let cfgdir = format!("{}/.config", home);
    let dir = format!("{}/lsd", cfgdir);
    let link = format!("{}/config.yaml", dir);
    let canonical = LSD_CONFIG_CANONICAL;
    let link_path = Path::new(&link);
    if let Ok(target) = fs::read_link(link_path) {
        if target == Path::new(canonical) {
            if !ctx.dry_run {
                lchown(link_path, user);
            }
            return;
        }
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would link {} -> {} (owner {})",
            link, canonical, user
        ));
        return;
    }
    if Path::new(&link).exists() || fs::symlink_metadata(&link).is_ok() {
        ctx.backup_file(&link);
        let _ = fs::remove_file(&link);
    }
    let _ = fs::create_dir_all(&dir);
    lchown(Path::new(&cfgdir), user);
    lchown(Path::new(&dir), user);
    let _ = crate::sys::files::symlink_force(Path::new(canonical), Path::new(&link));
    ctx.record_created_path(&link);
    lchown(Path::new(&link), user);
    ctx.log
        .debug(&format!("Linked {} -> {} ({})", link, canonical, user));
}

fn deploy_lsd_config(ctx: &mut Ctx) {
    let target = if ctx.settings.lsd_config_path.trim().is_empty() {
        LSD_CONFIG_CANONICAL.to_string()
    } else {
        ctx.settings.lsd_config_path.clone()
    };
    let canonical = LSD_CONFIG_CANONICAL;
    ctx.write_config_file(canonical, 0o644, LSD_CONFIG_CONTENT);
    ctx.write_config_file("/etc/xdg/lsd/config.yaml", 0o644, LSD_CONFIG_CONTENT);
    if target != canonical && target != "/etc/xdg/lsd/config.yaml" {
        ctx.write_config_file(&target, 0o644, LSD_CONFIG_CONTENT);
    }
    lsd_ensure_user_symlink(ctx, "root", "/root");

    let skel_link = "/etc/skel/.config/lsd/config.yaml";
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would link {} -> {}",
            skel_link, canonical
        ));
    } else {
        if Path::new(skel_link).exists() || fs::symlink_metadata(skel_link).is_ok() {
            ctx.backup_file(skel_link);
            let _ = fs::remove_file(skel_link);
        }
        let _ = fs::create_dir_all("/etc/skel/.config/lsd");
        let _ = crate::sys::files::symlink_force(Path::new(canonical), Path::new(skel_link));
        ctx.record_created_path(skel_link);
    }

    if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
        for line in passwd.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() < 7 {
                continue;
            }
            let (name, uid, home, shell) = (fields[0], fields[2], fields[5], fields[6]);
            if name == "root" || home.is_empty() || !Path::new(home).is_dir() {
                continue;
            }
            if shell.is_empty()
                || shell.ends_with("/nologin")
                || shell.ends_with("/false")
                || shell.ends_with("/sync")
                || shell.ends_with("/shutdown")
                || shell.ends_with("/halt")
            {
                continue;
            }
            if uid.parse::<u32>().map(|u| u >= 1000).unwrap_or(false) {
                lsd_ensure_user_symlink(ctx, name, home);
            }
        }
    }

    if !ctx.dry_run && crate::sys::cmd::have("lsd") {
        let out = Command::new("lsd")
            .args(["--config-file", canonical, "--color=never", "-l", "/"])
            .output();
        match out {
            Ok(o) if o.status.success() => {
                ctx.log
                    .ok(&format!("Verified lsd reads {} without errors", canonical));
            }
            Ok(o) => {
                let first = String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                ctx.log.warn(&format!(
                    "lsd reported an issue while reading {}: {}",
                    canonical, first
                ));
            }
            Err(_) => {}
        }
    }
}

fn deploy_global_aliases(ctx: &mut Ctx) {
    let path = ctx.settings.aliases_file.clone();
    ctx.write_config_file(&path, 0o644, ALIASES_CONTENT);
}

fn deploy_zsh_alias_hook(ctx: &mut Ctx) {
    let aliases = ctx.settings.aliases_file.clone();
    for rc_file in ["/etc/zsh/zshrc", "/etc/zshrc"] {
        let p = Path::new(rc_file);
        if !p.is_file() {
            continue;
        }
        let existing = fs::read_to_string(p).unwrap_or_default();
        if existing
            .lines()
            .any(|l| l.starts_with("# >>> temper aliases >>>"))
        {
            ctx.log
                .debug(&format!("zsh alias hook already present in {}", rc_file));
            continue;
        }
        if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would add aliases source hook to {}",
                rc_file
            ));
            continue;
        }
        let mut out = existing;
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!(
            "\n# >>> temper aliases >>>\nif [ -r {} ]; then\n    . {}\nfi\n# <<< temper aliases <<<\n",
            sh_single_quote(&aliases),
            sh_single_quote(&aliases)
        ));
        ctx.write_config_file(rc_file, 0o644, &out);
        ctx.log
            .info(&format!("Added global aliases hook to {}", rc_file));
    }
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    let mut failed: Option<anyhow::Error> = None;
    if let Err(e) = install_essentials(ctx) {
        failed = Some(e);
    }
    if lsd_requested(ctx) {
        match install_lsd(ctx) {
            Ok(()) => {
                if crate::sys::cmd::have("lsd") && is_truthy(&ctx.settings.lsd_custom_config) {
                    deploy_lsd_config(ctx);
                } else {
                    ctx.log.info(
                        "lsd custom config disabled (TEMPER_LSD_CUSTOM_CONFIG=0) or lsd not installed; skipping",
                    );
                }
            }
            Err(e) => {
                ctx.log
                    .warn("lsd installation failed; skipping lsd configuration");
                if failed.is_none() {
                    failed = Some(e);
                }
            }
        }
    }
    if is_truthy(&ctx.settings.install_aliases) {
        deploy_global_aliases(ctx);
        deploy_zsh_alias_hook(ctx);
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

pub fn summary(ctx: &Ctx) -> String {
    let s = &ctx.settings;
    let mut out = format!("Essentials: {}\n", s.packages);
    if !s.extra_packages.trim().is_empty() {
        out.push_str(&format!("Extra packages: {}\n", s.extra_packages));
    }
    let lsd_on =
        crate::pkglist::parse_selected(&s.packages).contains("lsd") || is_truthy(&s.install_lsd);
    out.push_str(&format!(
        "lsd: {} (custom config {}; global config {})\nGlobal aliases: {} ({})",
        lsd_on, s.lsd_custom_config, LSD_CONFIG_CANONICAL, s.install_aliases, s.aliases_file
    ));
    out
}

fn strip_temper_alias_block(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "# >>> temper aliases >>>" {
            inside = true;
            continue;
        }
        if inside {
            if trimmed == "# <<< temper aliases <<<" {
                inside = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn remove_lsd_symlink(ctx: &mut Ctx, path: &str) {
    let p = Path::new(path);
    if let Ok(target) = fs::read_link(p) {
        if target == Path::new(LSD_CONFIG_CANONICAL) {
            ctx.purge_file(path);
        }
    }
}

pub fn uninstall(ctx: &mut Ctx, purge_packages: bool) -> Result<()> {
    crate::uninstall::apply_manifest_revert_with(ctx, "packages", &["/usr/local/bin/lsd"]);
    let aliases = {
        let a = ctx.settings.aliases_file.trim();
        if a.is_empty() {
            "/etc/profile.d/aliases.sh".to_string()
        } else {
            a.to_string()
        }
    };
    crate::uninstall::purge_unmanifested(ctx, "packages", &aliases);
    crate::uninstall::purge_unmanifested(ctx, "packages", "/etc/profile.d/aliases.sh");
    for rc in ["/etc/zsh/zshrc", "/etc/zshrc"] {
        if let Ok(existing) = fs::read_to_string(rc) {
            if existing.contains("# >>> temper aliases >>>") {
                let stripped = strip_temper_alias_block(&existing);
                if stripped != existing {
                    ctx.purge_write_file(rc, 0o644, &stripped);
                }
            }
        }
    }
    crate::uninstall::purge_unmanifested(ctx, "packages", LSD_CONFIG_CANONICAL);
    crate::uninstall::purge_unmanifested(ctx, "packages", "/etc/xdg/lsd/config.yaml");
    let custom = ctx.settings.lsd_config_path.trim().to_string();
    if !custom.is_empty() && custom != LSD_CONFIG_CANONICAL && custom != "/etc/xdg/lsd/config.yaml"
    {
        crate::uninstall::purge_unmanifested(ctx, "packages", &custom);
    }
    remove_lsd_symlink(ctx, "/root/.config/lsd/config.yaml");
    remove_lsd_symlink(ctx, "/etc/skel/.config/lsd/config.yaml");
    if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
        for line in passwd.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() < 7 {
                continue;
            }
            let (uid, home) = (fields[2], fields[5]);
            if uid.parse::<u32>().map(|u| u >= 1000).unwrap_or(false) && !home.is_empty() {
                remove_lsd_symlink(ctx, &format!("{}/.config/lsd/config.yaml", home));
            }
        }
    }
    if purge_packages {
        ctx.purge_file("/usr/local/bin/lsd");
        if let Some(entry) = ctx.manifest_entry("packages") {
            if !entry.packages.is_empty() {
                crate::sys::pkg::pm_remove(ctx, &entry.packages)?;
            }
        }
    }
    ctx.log.info("packages module reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn essential_package_lists_exclude_lsd() {
        let settings = Settings {
            packages: "curl,lsd,btop,jq".into(),
            extra_packages: "tmux lsd".into(),
            ..Default::default()
        };
        let (required, optional) = essential_package_lists(&settings);
        assert!(!required.iter().any(|p| p == "lsd"), "{:?}", required);
        assert!(required.contains(&"curl".to_string()));
        assert!(required.contains(&"jq".to_string()));
        assert!(required.contains(&"tmux".to_string()));
        assert_eq!(optional, vec!["btop".to_string()]);
        // lsd still installs through install_lsd when selected.
        let ctx = Ctx::new(settings, false, true, false);
        assert!(lsd_requested(&ctx));
        let no_lsd = Settings::default();
        assert!(!lsd_requested(&Ctx::new(no_lsd, false, true, false)));
    }

    #[test]
    fn aliases_are_root_and_no_sudo_safe() {
        assert!(ALIASES_CONTENT
            .contains("if [ \"$(id -u)\" -ne 0 ] && command -v sudo >/dev/null 2>&1; then"));
        assert!(ALIASES_CONTENT.contains("_temper_sudo=\"\""));
        assert!(ALIASES_CONTENT.contains("_temper_sudo=\"sudo \""));
        assert!(ALIASES_CONTENT.contains("alias l='ls -l'"));
        assert!(ALIASES_CONTENT.contains("alias ports=\"${_temper_sudo}"));
        assert!(ALIASES_CONTENT.contains("unset _temper_sudo"));
        assert!(LSD_CONFIG_CONTENT.contains("icons:"));
    }
}
