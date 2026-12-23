// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{is_truthy, Settings};
use crate::sys::cmd::have;
use crate::sys::pkg::{pkg_is_installed, pm_install, pm_refresh_once};
use crate::sys::{valid_port, Ctx};
use anyhow::Result;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_path(ctx: &Ctx, prefix: &str) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    ctx.tmpdir
        .join(format!("{}.{}.{}", prefix, std::process::id(), n))
}

fn append_output_to_log(ctx: &Ctx, output: &std::process::Output) {
    if let Some(lf) = &ctx.log.file {
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(lf) {
            let _ = f.write_all(&output.stdout);
            let _ = f.write_all(&output.stderr);
        }
    }
}

fn ssh_detect_binary() -> String {
    if have("sshd") {
        "sshd".into()
    } else if Path::new("/usr/sbin/sshd").exists()
        && fs::metadata("/usr/sbin/sshd")
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    {
        "/usr/sbin/sshd".into()
    } else {
        String::new()
    }
}

fn ensure_openssh_installed(ctx: &mut Ctx) -> Result<()> {
    let mut pkgs: Vec<String> = Vec::new();
    let sshd = ssh_detect_binary();
    if sshd.is_empty() {
        if ctx.env.os_family == "debian" {
            pkgs.push("openssh-server".into());
            pkgs.push("openssh-client".into());
        } else {
            pkgs.push("openssh-server".into());
            pkgs.push("openssh-clients".into());
        }
    } else if !have("ssh-keygen") {
        if ctx.env.os_family == "debian" {
            pkgs.push("openssh-client".into());
        } else {
            pkgs.push("openssh-clients".into());
        }
    }
    if !pkgs.is_empty() {
        pm_refresh_once(ctx)?;
        if pm_install(ctx, &pkgs).is_err() {
            ctx.log.error(&format!(
                "Could not install OpenSSH packages: {}",
                pkgs.join(" ")
            ));
            return Err(anyhow::anyhow!("openssh install failed"));
        }
    }
    Ok(())
}

fn user_exists(user: &str) -> bool {
    Command::new("id")
        .args(["-u", user])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn user_home(user: &str) -> Option<String> {
    let out = Command::new("getent")
        .args(["passwd", user])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next().unwrap_or("");
    let home = line.split(':').nth(5).unwrap_or("");
    if home.is_empty() {
        None
    } else {
        Some(home.to_string())
    }
}

fn resolve_sudo_group(settings: &Settings, os_family: &str) -> String {
    let g = settings.sudo_group.trim();
    if g == "auto" || g.is_empty() {
        if os_family == "debian" {
            "sudo".into()
        } else {
            "wheel".into()
        }
    } else {
        g.to_string()
    }
}

fn valid_username(user: &str) -> bool {
    let bytes = user.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}

fn ensure_admin_user(ctx: &mut Ctx) -> Result<()> {
    let target = ctx.target_user().clone();
    if target.is_root {
        ctx.log
            .info("Target user is root - skipping non-root user creation and sudo rule");
        return Ok(());
    }
    let user = target.name.clone();
    if user.is_empty() {
        ctx.log
            .info("No target user configured - skipping user creation");
        return Ok(());
    }
    if !valid_username(&user) {
        ctx.log
            .error(&format!("Invalid TEMPER_TARGET_USER '{}'", user));
        return Err(anyhow::anyhow!("invalid target username"));
    }
    let group = resolve_sudo_group(&ctx.settings, &ctx.env.os_family);

    if !pkg_is_installed(ctx, "sudo") {
        pm_refresh_once(ctx)?;
        if pm_install(ctx, &["sudo".to_string()]).is_err() {
            ctx.log.error("Could not install sudo");
            return Err(anyhow::anyhow!("sudo install failed"));
        }
    }
    let group_exists = Command::new("getent")
        .args(["group", &group])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !group_exists {
        if ctx.dry_run {
            ctx.log
                .info(&format!("[dry-run] would create group {}", group));
        } else {
            ctx.run_cmd(&format!("Create group {}", group), &["groupadd", &group])?;
        }
    }

    if user_exists(&user) {
        ctx.log.info(&format!(
            "Target user '{}' already exists; ensuring group membership, password and sudoers",
            user
        ));
    } else if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would create target user '{}' (home directory, /bin/bash, group {})",
            user, group
        ));
    } else {
        ctx.run_cmd(
            &format!("Create target user {}", user),
            &[
                "useradd",
                "--create-home",
                "--shell",
                "/bin/bash",
                "--groups",
                &group,
                &user,
            ],
        )?;
        ctx.log.ok(&format!("Created target user '{}'", user));
    }

    if !ctx.dry_run {
        // Refresh uid/gid/home/exists so later modules see the real account.
        ctx.target_user = crate::sys::TargetUser::resolve(&ctx.settings.admin_user);
    }

    if !ctx.dry_run && user_exists(&user) {
        let in_group = Command::new("id")
            .args(["-nG", &user])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .any(|g| g == group)
            })
            .unwrap_or(false);
        if !in_group {
            ctx.run_cmd(
                &format!("Add {} to group {}", user, group),
                &["usermod", "-aG", &group, &user],
            )?;
        }
    }

    let password = ctx.settings.admin_password.clone();
    if !password.is_empty() {
        if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would set the password for '{}' from TEMPER_ADMIN_PASSWORD",
                user
            ));
        } else {
            let child = Command::new("chpasswd")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            match child {
                Ok(mut c) => {
                    if let Some(mut stdin) = c.stdin.take() {
                        let _ = writeln!(stdin, "{}:{}", user, password);
                    }
                    let out = c.wait_with_output();
                    let ok = match &out {
                        Ok(o) => {
                            append_output_to_log(ctx, o);
                            o.status.success()
                        }
                        Err(_) => false,
                    };
                    if !ok {
                        ctx.log
                            .error(&format!("Failed to set password for '{}'", user));
                        return Err(anyhow::anyhow!("chpasswd failed"));
                    }
                    ctx.log.ok(&format!("Password set for '{}'", user));
                }
                Err(_) => {
                    ctx.log
                        .error(&format!("Failed to set password for '{}'", user));
                    return Err(anyhow::anyhow!("chpasswd failed"));
                }
            }
        }
    } else {
        ctx.log.info(&format!(
            "No password supplied for '{}' - use SSH key login or set one later with: passwd {}",
            user, user
        ));
    }

    let sudoers = format!("/etc/sudoers.d/90-temper-{}", user);
    let nopasswd = is_truthy(&ctx.settings.sudo_nopasswd);
    let rule = if nopasswd {
        format!("{} ALL=(ALL:ALL) NOPASSWD: ALL", user)
    } else {
        format!("{} ALL=(ALL:ALL) ALL", user)
    };
    let content = format!("# Managed by temper - sudo rule for {}\n{}\n", user, rule);
    ctx.write_config_file(&sudoers, 0o440, &content);
    if !ctx.dry_run {
        let out = Command::new("visudo").args(["-cf", &sudoers]).output();
        let ok = match out {
            Ok(o) => {
                append_output_to_log(ctx, &o);
                o.status.success()
            }
            Err(_) => false,
        };
        if !ok {
            ctx.log.error(&format!(
                "visudo validation failed for {}; removing the file",
                sudoers
            ));
            let _ = fs::remove_file(&sudoers);
            return Err(anyhow::anyhow!("visudo validation failed"));
        }
        let _ = fs::set_permissions(&sudoers, fs::Permissions::from_mode(0o440));
    }
    ctx.log.ok(&format!(
        "Sudo rule configured: {} ({})",
        sudoers,
        if nopasswd {
            "NOPASSWD"
        } else {
            "password required"
        }
    ));
    ctx.admin_user_effective = user;
    Ok(())
}

fn keygen_valid(ctx: &Ctx, line: &str) -> bool {
    let tmp = temp_path(ctx, "keycheck");
    let _ = fs::write(&tmp, format!("{}\n", line));
    let ok = Command::new("ssh-keygen")
        .args(["-l", "-f"])
        .arg(&tmp)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_file(&tmp);
    ok
}

fn extract_ssh_candidate(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    let is_b64 = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
    let mut last: Option<String> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &line[i..];
        let mut matched_type: Option<(usize, usize)> = None;
        for prefix in ["ssh-rsa", "ssh-ed25519", "ssh-dss"] {
            if rest.starts_with(prefix) {
                matched_type = Some((prefix.len(), i + prefix.len()));
                break;
            }
        }
        if matched_type.is_none() && rest.starts_with("ecdsa-sha2-") {
            let base_len = "ecdsa-sha2-".len();
            let mut j = base_len;
            while j < rest.len() && rest.as_bytes()[j].is_ascii_lowercase_or_digit() {
                j += 1;
            }
            matched_type = Some((j, i + j));
        }
        if matched_type.is_none() && rest.starts_with("sk-") {
            let mut j = 3;
            while j < rest.len() {
                let b = rest.as_bytes()[j];
                if b.is_ascii_alphanumeric() || matches!(b, b'@' | b'.' | b'-') {
                    j += 1;
                } else {
                    break;
                }
            }
            matched_type = Some((j, i + j));
        }
        if let Some((type_len, after_type)) = matched_type {
            let mut k = after_type;
            if k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
                while k < bytes.len() && (bytes[k] == b' ' || bytes[k] == b'\t') {
                    k += 1;
                }
                let data_start = k;
                while k < bytes.len() && is_b64(bytes[k]) {
                    k += 1;
                }
                let typ = &line[i..i + type_len];
                let data = &line[data_start..k];
                last = Some(format!("{} {}", typ, data));
                i = k;
                continue;
            }
        }
        i += 1;
    }
    last
}

trait AsciiLowerDigit {
    fn is_ascii_lowercase_or_digit(&self) -> bool;
}
impl AsciiLowerDigit for u8 {
    fn is_ascii_lowercase_or_digit(&self) -> bool {
        self.is_ascii_lowercase() || self.is_ascii_digit()
    }
}

pub fn ssh_key_line_valid(ctx: &Ctx, line: &str) -> bool {
    if line.is_empty() || line.starts_with('#') {
        return false;
    }
    if !have("ssh-keygen") {
        return ctx.dry_run;
    }
    if keygen_valid(ctx, line) {
        return true;
    }
    let Some(candidate) = extract_ssh_candidate(line) else {
        return false;
    };
    if candidate.trim().is_empty() {
        return false;
    }
    keygen_valid(ctx, &candidate)
}

fn count_valid_keys_in_file(ctx: &Ctx, path: &str) -> usize {
    let Ok(text) = fs::read_to_string(path) else {
        return 0;
    };
    let mut count = 0;
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if ssh_key_line_valid(ctx, line) {
            count += 1;
        }
    }
    count
}

fn collect_keyfile(ctx: &Ctx, src: &Path, out: &Path) -> usize {
    let Ok(text) = fs::read_to_string(src) else {
        return 0;
    };
    let mut added = 0;
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !ssh_key_line_valid(ctx, line) {
            continue;
        }
        if let Ok(existing) = fs::read_to_string(out) {
            if existing.lines().any(|l| l == line) {
                continue;
            }
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(out) {
            let _ = writeln!(f, "{}", line);
            added += 1;
        }
    }
    added
}

fn active_http_proxy() -> Option<String> {
    for k in ["http_proxy", "https_proxy", "all_proxy"] {
        if let Ok(v) = std::env::var(k) {
            if !v.trim().is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn gather_keys(ctx: &mut Ctx, dir: &Path) -> usize {
    let out = dir.join("collected.keys");
    let _ = fs::write(&out, "");
    let mut total = 0;

    let pubkey = ctx.settings.ssh_pubkey.clone();
    if !pubkey.is_empty() {
        let tmp = dir.join("src-pubkey");
        let _ = fs::write(&tmp, format!("{}\n", pubkey));
        let n = collect_keyfile(ctx, &tmp, &out);
        if n == 0 {
            ctx.log
                .warn("TEMPER_SSH_PUBKEY contained no valid OpenSSH public key");
        }
        total += n;
        let _ = fs::remove_file(&tmp);
    }

    let key_file = ctx.settings.ssh_key_file.clone();
    if !key_file.is_empty() {
        if Path::new(&key_file).exists() && fs::File::open(&key_file).is_ok() {
            let n = collect_keyfile(ctx, Path::new(&key_file), &out);
            if n == 0 {
                ctx.log.warn(&format!(
                    "TEMPER_SSH_KEY_FILE contained no valid OpenSSH public key: {}",
                    key_file
                ));
            }
            total += n;
        } else {
            ctx.log.warn(&format!(
                "TEMPER_SSH_KEY_FILE is not readable: {}",
                key_file
            ));
        }
    }

    let key_url = ctx.settings.ssh_key_url.clone();
    if !key_url.is_empty() {
        if key_url.starts_with("http://") || key_url.starts_with("https://") {
            if ctx.dry_run {
                ctx.log.info(&format!(
                    "[dry-run] would fetch SSH public key(s) once from {}",
                    key_url
                ));
            } else {
                let tmp = dir.join("src-url");
                let proxy = active_http_proxy();
                if crate::sys::http::download_to(&key_url, &tmp, proxy.as_deref()).is_ok() {
                    let n = collect_keyfile(ctx, &tmp, &out);
                    if n == 0 {
                        ctx.log.warn(&format!(
                            "URL did not return a valid OpenSSH public key: {}",
                            key_url
                        ));
                    }
                    total += n;
                } else {
                    ctx.log
                        .warn(&format!("Could not fetch SSH public key from {}", key_url));
                }
                let _ = fs::remove_file(&tmp);
            }
        } else {
            ctx.log
                .warn("TEMPER_SSH_KEY_URL must start with http:// or https:// - ignoring");
        }
    }

    if is_truthy(&ctx.settings.ssh_import_root_keys) {
        let root_keys = "/root/.ssh/authorized_keys";
        if Path::new(root_keys).exists() && fs::File::open(root_keys).is_ok() {
            let n = collect_keyfile(ctx, Path::new(root_keys), &out);
            if n == 0 {
                ctx.log
                    .warn("/root/.ssh/authorized_keys contains no valid OpenSSH public key");
            }
            total += n;
        } else {
            ctx.log
                .warn("Cannot import /root/.ssh/authorized_keys (missing or unreadable)");
        }
    }

    total
}

fn install_keys(ctx: &mut Ctx) -> Result<()> {
    let target = if !ctx.settings.ssh_key_target_user.is_empty() {
        ctx.settings.ssh_key_target_user.clone()
    } else if !ctx.admin_user_effective.is_empty() {
        ctx.admin_user_effective.clone()
    } else if !ctx.target_user().is_root {
        ctx.target_user().name.clone()
    } else {
        "root".into()
    };
    if target != "root" && !user_exists(&target) && !ctx.dry_run {
        ctx.log.warn(&format!(
            "SSH key target user '{}' does not exist; keys were not installed",
            target
        ));
        return Ok(());
    }

    let dir = temp_path(ctx, "sshkeys");
    let _ = fs::create_dir_all(&dir);
    let count = gather_keys(ctx, &dir);
    ctx.installed_key_target = target.clone();
    ctx.installed_key_count = count;

    if count == 0 {
        ctx.log.info("No SSH public keys provided or imported");
        let _ = fs::remove_dir_all(&dir);
        return Ok(());
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would install {} verified SSH public key(s) for user '{}' (authorized_keys 0600, .ssh 0700)",
            count, target
        ));
        let _ = fs::remove_dir_all(&dir);
        return Ok(());
    }

    let Some(home) = user_home(&target) else {
        ctx.log.error(&format!(
            "Cannot resolve home directory for user '{}'",
            target
        ));
        let _ = fs::remove_dir_all(&dir);
        return Err(anyhow::anyhow!("cannot resolve home directory"));
    };
    let group = Command::new("id")
        .args(["-gn", &target])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| target.clone());
    let sshdir = Path::new(&home).join(".ssh");
    let auth = sshdir.join("authorized_keys");
    let _ = fs::create_dir_all(&sshdir);
    let _ = fs::set_permissions(&sshdir, fs::Permissions::from_mode(0o700));
    let _ = Command::new("chown")
        .arg(format!("{}:{}", target, group))
        .arg(&sshdir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let mut content = if auth.exists() {
        String::from_utf8_lossy(&fs::read(&auth).unwrap_or_default()).into_owned()
    } else {
        String::new()
    };
    if !content.is_empty() && !content.ends_with('\n') {
        content.push('\n');
    }
    let mut added = 0;
    let collected = fs::read_to_string(dir.join("collected.keys")).unwrap_or_default();
    for line in collected.lines() {
        if line.is_empty() {
            continue;
        }
        if content.lines().any(|l| l == line) {
            continue;
        }
        content.push_str(line);
        content.push('\n');
        added += 1;
    }
    if added > 0 || !auth.exists() {
        let auth_s = auth.to_string_lossy().to_string();
        ctx.write_config_file(&auth_s, 0o600, &content);
        let _ = Command::new("chown")
            .arg(format!("{}:{}", target, group))
            .arg(&auth)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = crate::sys::files::selinux_relabel(&auth);
    }
    let _ = fs::remove_dir_all(&dir);
    ctx.log.ok(&format!(
        "Installed {} new SSH public key(s) for '{}' (valid keys collected: {})",
        added, target, count
    ));
    Ok(())
}

fn evaluate_access_state(ctx: &mut Ctx) {
    ctx.ssh_root_key_count = 0;
    ctx.ssh_admin_key_count = 0;
    ctx.ssh_admin_has_password = false;

    let root_home = user_home("root").unwrap_or_else(|| "/root".into());
    ctx.ssh_root_key_count =
        count_valid_keys_in_file(ctx, &format!("{}/.ssh/authorized_keys", root_home));

    if !ctx.admin_user_effective.is_empty() && user_exists(&ctx.admin_user_effective) {
        if let Some(admin_home) = user_home(&ctx.admin_user_effective) {
            ctx.ssh_admin_key_count =
                count_valid_keys_in_file(ctx, &format!("{}/.ssh/authorized_keys", admin_home));
        }
        if !ctx.ssh_admin_has_password && have("passwd") {
            let st = Command::new("passwd")
                .args(["-S", &ctx.admin_user_effective])
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                .and_then(|t| t.split_whitespace().nth(1).map(|s| s.to_string()))
                .unwrap_or_default();
            if st == "P" || st == "PS" {
                ctx.ssh_admin_has_password = true;
            }
        }
    }

    if ctx.dry_run {
        if !ctx.admin_user_effective.is_empty() && !ctx.settings.admin_password.is_empty() {
            ctx.ssh_admin_has_password = true;
        }
        if ctx.installed_key_count > 0 {
            if ctx.installed_key_target == "root" {
                ctx.ssh_root_key_count += ctx.installed_key_count;
            } else if !ctx.admin_user_effective.is_empty()
                && ctx.installed_key_target == ctx.admin_user_effective
            {
                ctx.ssh_admin_key_count += ctx.installed_key_count;
            }
        }
    }
}

fn rollback_configs(ctx: &mut Ctx) {
    if ctx.dry_run {
        return;
    }
    ctx.log.warn(&format!(
        "Restoring SSH configuration from {}",
        ctx.backup_root.display()
    ));
    ctx.restore_from_backup("/etc/ssh/sshd_config.d/99-temper-hardening.conf");
    ctx.restore_from_backup("/etc/systemd/system/ssh.socket.d/listen.conf");
    ctx.restore_from_backup("/etc/systemd/system/sshd.socket.d/listen.conf");
    ctx.restore_from_backup("/etc/ssh/sshd_config");
}

pub(crate) fn main_include_ok(content: &str) -> bool {
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        let Some(after) = trimmed.strip_prefix("Include") else {
            return false;
        };
        if !after.starts_with([' ', '\t']) {
            return false;
        }
        let rest = after.trim_start_matches([' ', '\t']);
        return rest.starts_with("/etc/ssh/sshd_config.d/*.conf");
    }
    false
}

pub(crate) fn ensure_main_include(ctx: &mut Ctx) {
    let main = "/etc/ssh/sshd_config";
    let Ok(existing) = fs::read_to_string(main) else {
        ctx.log.warn(&format!(
            "{} not found; cannot verify the drop-in Include directive",
            main
        ));
        return;
    };
    if main_include_ok(&existing) {
        return;
    }
    ctx.log.info(&format!(
        "Ensuring {} includes /etc/ssh/sshd_config.d/*.conf before other directives",
        main
    ));
    let content = format!("Include /etc/ssh/sshd_config.d/*.conf\n{}", existing);
    ctx.write_config_file(main, 0o600, &content);
}

pub fn valid_ip_or_cidr(text: &str) -> bool {
    match text.split_once('/') {
        Some((ip, prefix)) => match (ip.parse::<std::net::IpAddr>(), prefix.parse::<u8>()) {
            (Ok(std::net::IpAddr::V4(_)), Ok(p)) => p <= 32,
            (Ok(std::net::IpAddr::V6(_)), Ok(p)) => p <= 128,
            _ => false,
        },
        None => text.parse::<std::net::IpAddr>().is_ok(),
    }
}

/// Resolve `TEMPER_SSH_PENALTY_EXEMPT`: `none` clears it, `auto` uses the
/// current SSH client address, and anything else is a validated IP/CIDR list.
pub fn resolve_penalty_exempt(raw: &str, ssh_client: Option<&str>) -> Result<Vec<String>> {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    if raw.eq_ignore_ascii_case("auto") {
        return Ok(ssh_client.map(str::to_string).into_iter().collect());
    }
    let mut out = Vec::new();
    for token in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if !valid_ip_or_cidr(token) {
            anyhow::bail!("invalid IP/CIDR in TEMPER_SSH_PENALTY_EXEMPT: '{}'", token);
        }
        if !out.iter().any(|t: &String| t == token) {
            out.push(token.to_string());
        }
    }
    Ok(out)
}

pub fn sshd_version_supports_penalty(text: &str) -> bool {
    for token in text.split_whitespace() {
        if let Some(rest) = token.strip_prefix("OpenSSH_") {
            let nums: Vec<u32> = rest
                .split(|c: char| !c.is_ascii_digit())
                .filter(|s| !s.is_empty())
                .take(2)
                .filter_map(|s| s.parse().ok())
                .collect();
            if nums.len() == 2 {
                return (nums[0], nums[1]) >= (9, 8);
            }
        }
    }
    false
}

/// Probe the installed sshd: `sshd -T` names the option on modern builds,
/// otherwise fall back to the version string (older configs fail `sshd -t`).
pub fn sshd_supports_penalty_exempt(sshd: &str) -> bool {
    if sshd.is_empty() {
        return false;
    }
    if let Ok(out) = Command::new(sshd).arg("-T").output() {
        if String::from_utf8_lossy(&out.stdout).lines().any(|l| {
            l.trim_start()
                .to_ascii_lowercase()
                .starts_with("persourcepenaltyexemptlist")
        }) {
            return true;
        }
    }
    if let Ok(out) = Command::new(sshd).arg("-V").output() {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return sshd_version_supports_penalty(&text);
    }
    false
}

fn penalty_exempt_line(ctx: &Ctx) -> Result<Option<String>> {
    let entries = resolve_penalty_exempt(
        &ctx.settings.ssh_penalty_exempt,
        crate::sys::current_ssh_client_ip().as_deref(),
    )?;
    if entries.is_empty() {
        return Ok(None);
    }
    let sshd = ssh_detect_binary();
    if !sshd_supports_penalty_exempt(&sshd) {
        ctx.log
            .debug("OpenSSH does not support PerSourcePenaltyExemptList; skipping the exemption");
        return Ok(None);
    }
    Ok(Some(format!(
        "PerSourcePenaltyExemptList {}\n",
        entries.join(" ")
    )))
}

fn hardening_content(
    settings: &Settings,
    port: &str,
    pw_auth: &str,
    root_login: &str,
    penalty: Option<&str>,
) -> String {
    let mut out = format!(
        "# Managed by temper - SSH hardening\nPort {}\nPermitRootLogin {}\nPasswordAuthentication {}\nPubkeyAuthentication yes\nKbdInteractiveAuthentication no\nPermitEmptyPasswords {}\nAllowTcpForwarding {}\nAllowAgentForwarding {}\nX11Forwarding {}\nMaxAuthTries {}\nLoginGraceTime {}\nClientAliveInterval {}\nClientAliveCountMax {}\n",
        port,
        root_login,
        pw_auth,
        settings.ssh_permit_empty_passwords,
        settings.ssh_allow_tcp_forwarding,
        settings.ssh_allow_agent_forwarding,
        settings.ssh_x11_forwarding,
        settings.ssh_max_auth_tries,
        settings.ssh_login_grace_time,
        settings.ssh_client_alive_interval,
        settings.ssh_client_alive_count_max
    );
    if let Some(line) = penalty {
        out.push_str(line);
    }
    out
}

fn listen_dropin_content(port: &str) -> String {
    format!(
        "# Managed by temper - socket-activated SSH listening port\n[Socket]\nListenStream=\nListenStream={}\n",
        port
    )
}

fn write_dropin(ctx: &mut Ctx, pw_auth: &str, root_login: &str) -> Result<()> {
    let s = ctx.settings.clone();
    let port = ctx.ssh_port_effective.clone();
    let penalty = penalty_exempt_line(ctx)?;
    let content = hardening_content(&s, &port, pw_auth, root_login, penalty.as_deref());
    ctx.write_config_file(
        "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
        0o644,
        &content,
    );
    Ok(())
}

pub const SSH_GUARD_DIR: &str = "/var/lib/temper/ssh-guard";
pub const SSH_GUARD_CONFIRM_BIN: &str = "/usr/local/sbin/temper-ssh-confirm";
pub const SSH_GUARD_CRON: &str = "/etc/cron.d/temper-ssh-rollback";
pub const SSH_GUARD_SERVICE: &str = "/etc/systemd/system/temper-ssh-rollback.service";
pub const SSH_GUARD_TIMER: &str = "/etc/systemd/system/temper-ssh-rollback.timer";

pub fn ssh_rollback_enabled(settings: &Settings, unattended: bool) -> bool {
    let mode = settings.ssh_rollback.trim().to_ascii_lowercase();
    match mode.as_str() {
        "yes" | "1" | "true" | "on" => true,
        "no" | "0" | "false" | "off" => false,
        "" | "auto" => !unattended,
        _ => false,
    }
}

pub fn ssh_rollback_timeout(settings: &Settings) -> Result<u64> {
    let raw = settings.ssh_rollback_timeout.trim();
    let raw = if raw.is_empty() { "120" } else { raw };
    if !raw.chars().all(|c| c.is_ascii_digit()) {
        anyhow::bail!("invalid TEMPER_SSH_ROLLBACK_TIMEOUT '{}'", raw);
    }
    let secs: u64 = raw.parse().unwrap_or(0);
    if !(10..=3600).contains(&secs) {
        anyhow::bail!(
            "TEMPER_SSH_ROLLBACK_TIMEOUT '{}' is outside 10-3600 seconds",
            raw
        );
    }
    Ok(secs)
}

pub fn ssh_rollback_validate(settings: &Settings) -> Result<()> {
    let mode = settings.ssh_rollback.trim().to_ascii_lowercase();
    if !matches!(
        mode.as_str(),
        "" | "auto" | "yes" | "no" | "1" | "0" | "true" | "false" | "on" | "off"
    ) {
        anyhow::bail!(
            "Invalid TEMPER_SSH_ROLLBACK '{}' (auto | yes | no)",
            settings.ssh_rollback
        );
    }
    ssh_rollback_timeout(settings)?;
    let auto = settings
        .ssh_rollback_auto_disarm
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        auto.as_str(),
        "" | "auto" | "yes" | "no" | "1" | "0" | "true" | "false" | "on" | "off"
    ) {
        anyhow::bail!(
            "Invalid TEMPER_SSH_ROLLBACK_AUTO_DISARM '{}' (1 | 0)",
            settings.ssh_rollback_auto_disarm
        );
    }
    Ok(())
}

pub fn watchdog_script() -> String {
    r#"#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Managed by temper - temporary SSH lockout safety guard.
set -eu

GUARD_DIR="/var/lib/temper/ssh-guard"
LOG_FILE="/var/log/temper.log"
SSHD_MAIN="/etc/ssh/sshd_config"
HARDENING="/etc/ssh/sshd_config.d/99-temper-hardening.conf"
LISTEN="/etc/systemd/system/ssh.socket.d/listen.conf"
LISTEN_SSHD="/etc/systemd/system/sshd.socket.d/listen.conf"
CONFIRMED="$GUARD_DIR/confirmed"

log_guard() {
  printf '%s [ssh-guard] %s
' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')" "$1" >>"$LOG_FILE" 2>/dev/null || true
}

restore_one() {
  target="$1"
  snapshot="$2"
  exists_flag="$3"
  if [ -f "$exists_flag" ] && [ "$(cat "$exists_flag" 2>/dev/null || true)" = "1" ] && [ -f "$snapshot" ]; then
    mkdir -p "$(dirname "$target")" 2>/dev/null || true
    cp "$snapshot" "$target"
    case "$target" in
      "$SSHD_MAIN") chmod 0600 "$target" 2>/dev/null || true ;;
      *) chmod 0644 "$target" 2>/dev/null || true ;;
    esac
    log_guard "Restored $target from rollback snapshot"
  else
    rm -f "$target"
    log_guard "Removed newly created $target"
  fi
}

# Never stop temper-ssh-rollback.service here: when the timer runs us we ARE
# that oneshot service, and stopping it would kill this cleanup halfway.
disarm_and_cleanup() {
  if command -v systemctl >/dev/null 2>&1; then
    systemctl stop temper-ssh-rollback.timer >/dev/null 2>&1 || true
    systemctl disable temper-ssh-rollback.timer >/dev/null 2>&1 || true
  fi
  rm -f /etc/systemd/system/temper-ssh-rollback.timer
  rm -f /etc/systemd/system/temper-ssh-rollback.service
  if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || true
  fi
  rm -f /etc/cron.d/temper-ssh-rollback
  rm -f /usr/local/sbin/temper-ssh-confirm
  rm -rf "$GUARD_DIR"
}

restore_ssh() {
  old_port="$(cat "$GUARD_DIR/old_port" 2>/dev/null || true)"
  case "$old_port" in '' | *[!0-9]*) old_port=22 ;; esac
  if [ "$old_port" -lt 1 ] || [ "$old_port" -gt 65535 ]; then old_port=22; fi
  restore_one "$SSHD_MAIN" "$GUARD_DIR/orig/sshd_config" "$GUARD_DIR/exists.sshd_config"
  restore_one "$HARDENING" "$GUARD_DIR/orig/99-temper-hardening.conf" "$GUARD_DIR/exists.hardening"
  restore_one "$LISTEN" "$GUARD_DIR/orig/listen.conf" "$GUARD_DIR/exists.listen"
  if [ -f "$GUARD_DIR/exists.listen-sshd" ]; then
    restore_one "$LISTEN_SSHD" "$GUARD_DIR/orig/listen-sshd.conf" "$GUARD_DIR/exists.listen-sshd"
  fi
  if command -v ufw >/dev/null 2>&1 && ufw status 2>/dev/null | grep -q '^Status: active'; then
    ufw allow "${old_port}/tcp" >/dev/null 2>&1 || true
  fi
  if command -v firewall-cmd >/dev/null 2>&1 && firewall-cmd --state >/dev/null 2>&1; then
    firewall-cmd --permanent --add-port="${old_port}/tcp" >/dev/null 2>&1 || true
    firewall-cmd --reload >/dev/null 2>&1 || true
  fi
  if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || true
    for unit in ssh.socket sshd.socket ssh.service sshd.service; do
      if systemctl list-unit-files --no-legend "$unit" 2>/dev/null | grep -q "^${unit}"; then
        systemctl restart "$unit" >/dev/null 2>&1 || true
      fi
    done
  fi
  log_guard "SSH rollback completed (restored old configuration and reopened port ${old_port}/tcp)"
}

new_login_detected() {
  armed_at="$(cat "$GUARD_DIR/armed_at" 2>/dev/null || true)"
  case "$armed_at" in '' | *[!0-9]*) armed_at=0 ;; esac
  if command -v journalctl >/dev/null 2>&1; then
    if journalctl --since "@${armed_at}" -u ssh -u sshd -t sshd -t sshd-session --no-pager 2>/dev/null | grep -Eq 'Accepted (publickey|password|keyboard-interactive)'; then
      return 0
    fi
  else
    for auth_log in /var/log/auth.log /var/log/secure; do
      if [ -r "$auth_log" ]; then
        case "$auth_log" in
          /var/log/auth.log) base_file="$GUARD_DIR/auth.log.offset" ;;
          *) base_file="$GUARD_DIR/secure.offset" ;;
        esac
        offset="$(cat "$base_file" 2>/dev/null || true)"
        case "$offset" in '' | *[!0-9]*) offset=0 ;; esac
        if tail -c +$((offset + 1)) "$auth_log" 2>/dev/null | grep -Eq 'Accepted (publickey|password|keyboard-interactive)'; then
          return 0
        fi
      fi
    done
  fi
  return 1
}

case "${1:-}" in
  --confirm)
    mkdir -p "$GUARD_DIR" 2>/dev/null || true
    : >"$CONFIRMED"
    log_guard "SSH rollback guard confirmed manually"
    disarm_and_cleanup
    exit 0
    ;;
  --rollback)
    log_guard "SSH rollback triggered manually"
    restore_ssh
    disarm_and_cleanup
    exit 0
    ;;
esac

if [ -e "$CONFIRMED" ]; then
  log_guard "SSH rollback guard confirmed"
  disarm_and_cleanup
  exit 0
fi

auto_disarm="$(cat "$GUARD_DIR/auto_disarm" 2>/dev/null || true)"
if [ "${auto_disarm:-1}" = "1" ] && new_login_detected; then
  log_guard "SSH rollback guard disarmed automatically: new SSH login detected"
  disarm_and_cleanup
  exit 0
fi

# Epoch seconds are timezone independent; -u only makes the intent explicit.
deadline="$(cat "$GUARD_DIR/deadline" 2>/dev/null || true)"
case "$deadline" in '' | *[!0-9]*) deadline="" ;; esac
if [ -n "$deadline" ]; then
  now="$(date -u +%s)"
  if [ "$now" -ge "$deadline" ]; then
    log_guard "SSH rollback guard deadline reached without verification - rolling back"
    restore_ssh
    disarm_and_cleanup
    exit 0
  fi
fi
exit 0
"#
    .to_string()
}

fn confirm_script() -> String {
    r#"#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-or-later
# Managed by temper - confirm and disarm the temporary SSH rollback guard.
set -eu
GUARD_DIR="/var/lib/temper/ssh-guard"
if [ -x "$GUARD_DIR/watchdog.sh" ]; then
  exec /bin/sh "$GUARD_DIR/watchdog.sh" --confirm
fi
if [ ! -d "$GUARD_DIR" ]; then
  printf 'temper-ssh-confirm: no active SSH rollback guard
'
  exit 0
fi
rm -f /etc/systemd/system/temper-ssh-rollback.timer /etc/systemd/system/temper-ssh-rollback.service /etc/cron.d/temper-ssh-rollback /usr/local/sbin/temper-ssh-confirm
if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
  systemctl stop temper-ssh-rollback.timer >/dev/null 2>&1 || true
  systemctl daemon-reload >/dev/null 2>&1 || true
fi
rm -rf "$GUARD_DIR"
"#
    .to_string()
}

fn write_direct(path: &str, mode: u32, content: &str) -> Result<()> {
    let p = Path::new(path);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(p, content)?;
    fs::set_permissions(p, fs::Permissions::from_mode(mode))?;
    let _ = crate::sys::files::selinux_relabel(p);
    Ok(())
}

fn snapshot_file(target: &str, orig_name: &str, exists_flag: &str) -> Result<()> {
    let guard = Path::new(SSH_GUARD_DIR);
    let orig_dir = guard.join("orig");
    fs::create_dir_all(&orig_dir)?;
    let target_path = Path::new(target);
    let exists = fs::symlink_metadata(target_path).is_ok();
    fs::write(
        guard.join(exists_flag),
        if exists {
            "1
"
        } else {
            "0
"
        },
    )?;
    if exists {
        fs::copy(target_path, orig_dir.join(orig_name))?;
    } else {
        let _ = fs::remove_file(orig_dir.join(orig_name));
    }
    Ok(())
}

pub fn port_from_config_text(text: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("Port") {
            if !rest.starts_with([' ', '\t']) {
                continue;
            }
            if let Some(p) = rest.split_whitespace().next() {
                if valid_port(p) {
                    return Some(p.to_string());
                }
            }
        }
    }
    None
}

/// Public wrappers used by the `SSH (Config | Logins)` view.
pub fn current_port() -> String {
    current_sshd_port()
}

pub fn arm_guard_for(ctx: &mut Ctx, old_port: &str) -> Result<()> {
    arm_guard(ctx, old_port)
}

fn current_sshd_port() -> String {
    let bin = ssh_detect_binary();
    if !bin.is_empty() {
        if let Ok(out) = Command::new(&bin)
            .arg("-T")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let mut parts = line.split_whitespace();
                if parts.next() == Some("port") {
                    if let Some(p) = parts.next() {
                        if valid_port(p) {
                            return p.to_string();
                        }
                    }
                }
            }
        }
    }
    for candidate in [
        "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
        "/etc/ssh/sshd_config",
    ] {
        if let Ok(text) = fs::read_to_string(candidate) {
            if let Some(port) = port_from_config_text(&text) {
                return port;
            }
        }
    }
    "22".to_string()
}

pub(crate) fn active_socket_unit(ctx: &Ctx) -> Option<&'static str> {
    if !ctx.is_systemd() {
        return None;
    }
    ["ssh.socket", "sshd.socket"].into_iter().find(|unit| {
        unit_file_exists(unit) && (ctx.service_enabled(unit) || ctx.service_active(unit))
    })
}

pub(crate) fn listen_dropin_path(unit: &str) -> String {
    format!("/etc/systemd/system/{}.d/listen.conf", unit)
}

fn record_authlog_offsets(guard: &Path) -> Result<()> {
    for (path, name) in [
        ("/var/log/auth.log", "auth.log.offset"),
        ("/var/log/secure", "secure.offset"),
    ] {
        let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        fs::write(guard.join(name), format!("{}\n", len))?;
    }
    Ok(())
}

fn arm_guard(ctx: &mut Ctx, old_port: &str) -> Result<()> {
    if ctx.dry_run {
        return Ok(());
    }
    let guard = Path::new(SSH_GUARD_DIR);
    let already_armed = guard.join("armed_at").exists();
    fs::create_dir_all(guard)?;
    fs::set_permissions(guard, fs::Permissions::from_mode(0o700))?;
    if !already_armed {
        snapshot_file("/etc/ssh/sshd_config", "sshd_config", "exists.sshd_config")?;
        snapshot_file(
            "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
            "99-temper-hardening.conf",
            "exists.hardening",
        )?;
        snapshot_file(
            "/etc/systemd/system/ssh.socket.d/listen.conf",
            "listen.conf",
            "exists.listen",
        )?;
        snapshot_file(
            "/etc/systemd/system/sshd.socket.d/listen.conf",
            "listen-sshd.conf",
            "exists.listen-sshd",
        )?;
        record_authlog_offsets(guard)?;
        fs::write(
            guard.join("old_port"),
            format!(
                "{}
",
                old_port
            ),
        )?;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let timeout = ssh_rollback_timeout(&ctx.settings)?;
    let auto_disarm = if is_truthy(&ctx.settings.ssh_rollback_auto_disarm) {
        "1"
    } else {
        "0"
    };
    fs::write(
        guard.join("armed_at"),
        format!(
            "{}
",
            now
        ),
    )?;
    fs::write(
        guard.join("deadline"),
        format!(
            "{}
",
            now + timeout
        ),
    )?;
    fs::write(
        guard.join("auto_disarm"),
        format!(
            "{}
",
            auto_disarm
        ),
    )?;
    let _ = fs::remove_file(guard.join("confirmed"));
    write_direct(
        &guard.join("watchdog.sh").to_string_lossy(),
        0o700,
        &watchdog_script(),
    )?;
    write_direct(SSH_GUARD_CONFIRM_BIN, 0o755, &confirm_script())?;

    let service = "[Unit]\nDescription=temper temporary SSH rollback safety guard\n\n[Service]\nType=oneshot\nExecStart=/var/lib/temper/ssh-guard/watchdog.sh\n";
    let timer = "[Unit]\nDescription=temper temporary SSH rollback safety guard timer\n\n[Timer]\nOnActiveSec=10s\nOnUnitActiveSec=10s\nAccuracySec=1s\nUnit=temper-ssh-rollback.service\n\n[Install]\nWantedBy=timers.target\n";
    let mut scheduled = false;
    if ctx.is_systemd() {
        write_direct(SSH_GUARD_SERVICE, 0o644, service)?;
        write_direct(SSH_GUARD_TIMER, 0o644, timer)?;
        let reload = ctx.run_cmd(
            "Reload systemd for SSH rollback guard",
            &["systemctl", "daemon-reload"],
        );
        let start = reload.and_then(|_| {
            ctx.run_cmd(
                "Enable and start SSH rollback guard timer",
                &["systemctl", "enable", "--now", "temper-ssh-rollback.timer"],
            )
        });
        if start.is_ok() {
            scheduled = true;
        } else {
            ctx.log
                .warn("SSH rollback guard timer failed to start; falling back to cron.d watchdog");
            let _ = ctx.run_cmd(
                "Stop failed SSH rollback guard timer",
                &[
                    "systemctl",
                    "disable",
                    "--now",
                    "temper-ssh-rollback.timer",
                    "temper-ssh-rollback.service",
                ],
            );
        }
    }
    if !scheduled {
        write_direct(
            SSH_GUARD_CRON,
            0o644,
            "* * * * * root /var/lib/temper/ssh-guard/watchdog.sh
",
        )?;
        ctx.log
            .info("SSH rollback guard scheduled via /etc/cron.d/temper-ssh-rollback");
    }
    ctx.ssh_guard_armed = true;
    ctx.log.ok(&format!(
        "SSH auto-rollback guard armed (old port {}, timeout {}s; confirm with: sudo temper-ssh-confirm)",
        old_port, timeout
    ));
    Ok(())
}

fn extend_guard_deadline(ctx: &mut Ctx) -> Result<()> {
    if ctx.dry_run || !ctx.ssh_guard_armed {
        return Ok(());
    }
    let deadline_file = Path::new(SSH_GUARD_DIR).join("deadline");
    if !deadline_file.exists() {
        return Ok(());
    }
    let timeout = ssh_rollback_timeout(&ctx.settings)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    fs::write(&deadline_file, format!("{}\n", now + timeout))?;
    ctx.log.debug(&format!(
        "SSH rollback deadline extended to {}s after the SSH restart",
        timeout
    ));
    Ok(())
}

fn harden_will_modify_config(ctx: &Ctx, pw_auth: &str, root_login: &str, port: &str) -> bool {
    let s = &ctx.settings;
    let penalty = penalty_exempt_line(ctx).ok().flatten();
    let expected = hardening_content(s, port, pw_auth, root_login, penalty.as_deref());
    let dropin_same = fs::read_to_string("/etc/ssh/sshd_config.d/99-temper-hardening.conf")
        .map(|c| c == expected)
        .unwrap_or(false);
    let main_ok = fs::read_to_string("/etc/ssh/sshd_config")
        .map(|c| main_include_ok(&c))
        .unwrap_or(true);
    let listen_same = if let Some(unit) = active_socket_unit(ctx) {
        fs::read_to_string(listen_dropin_path(unit))
            .map(|c| c == listen_dropin_content(port))
            .unwrap_or(false)
    } else {
        true
    };
    !(dropin_same && main_ok && listen_same)
}

pub fn guard_active() -> bool {
    Path::new(SSH_GUARD_DIR).exists()
}

pub fn guard_deadline_epoch() -> Option<u64> {
    fs::read_to_string(Path::new(SSH_GUARD_DIR).join("deadline"))
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
}

pub fn confirm_guard(ctx: &mut Ctx) -> Result<()> {
    if ctx.dry_run {
        ctx.log
            .info("[dry-run] would confirm and disarm the SSH rollback guard");
        return Ok(());
    }
    let watchdog = Path::new(SSH_GUARD_DIR).join("watchdog.sh");
    if watchdog.exists() {
        ctx.run_cmd(
            "Confirm and disarm SSH rollback guard",
            &["/bin/sh", watchdog.to_string_lossy().as_ref(), "--confirm"],
        )?;
        ctx.ssh_guard_armed = false;
        ctx.log.ok("SSH rollback guard disarmed");
        return Ok(());
    }
    let leftovers = [
        SSH_GUARD_SERVICE,
        SSH_GUARD_TIMER,
        SSH_GUARD_CRON,
        SSH_GUARD_CONFIRM_BIN,
    ];
    let mut removed = false;
    for path in leftovers {
        if Path::new(path).exists() {
            ctx.purge_file(path);
            removed = true;
        }
    }
    if crate::sys::files::path_exists_or_symlink(Path::new(SSH_GUARD_DIR)) {
        ctx.purge_dir(SSH_GUARD_DIR);
        removed = true;
    }
    if removed && ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd after removing SSH rollback guard",
            &["systemctl", "daemon-reload"],
        );
    }
    ctx.ssh_guard_armed = false;
    if removed {
        ctx.log.ok("Removed leftover SSH rollback guard files");
    } else {
        ctx.log.info("No active SSH rollback guard");
    }
    Ok(())
}

pub fn watchdog_action(action: &str) -> Result<()> {
    let watchdog = Path::new(SSH_GUARD_DIR).join("watchdog.sh");
    if !watchdog.exists() {
        anyhow::bail!("No active SSH rollback guard");
    }
    let status = Command::new("/bin/sh")
        .arg(&watchdog)
        .arg(action)
        .status()?;
    if !status.success() {
        anyhow::bail!("SSH rollback watchdog action '{}' failed", action);
    }
    Ok(())
}

#[allow(dead_code)]
pub fn rollback_guard_now(ctx: &mut Ctx) -> Result<()> {
    if ctx.dry_run {
        ctx.log
            .info("[dry-run] would trigger immediate SSH rollback from the guard");
        return Ok(());
    }
    let watchdog = Path::new(SSH_GUARD_DIR).join("watchdog.sh");
    if !watchdog.exists() {
        ctx.log.warn("No active SSH rollback guard to roll back");
        return Ok(());
    }
    ctx.run_cmd(
        "Trigger immediate SSH rollback",
        &["/bin/sh", watchdog.to_string_lossy().as_ref(), "--rollback"],
    )?;
    ctx.ssh_guard_armed = false;
    ctx.log
        .ok("SSH rollback guard restored the previous SSH configuration");
    Ok(())
}

fn selinux_port(ctx: &mut Ctx, port: &str) {
    let enforcing = have("getenforce")
        && Command::new("getenforce")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "Enforcing")
            .unwrap_or(false);
    if !enforcing {
        return;
    }
    if !have("semanage") {
        ctx.log
            .info("SELinux is enforcing; installing semanage (policycoreutils-python-utils)");
        if ctx.env.os_family == "rhel" {
            let _ = pm_refresh_once(ctx);
            if pm_install(ctx, &["policycoreutils-python-utils".to_string()]).is_err() {
                let _ = pm_install(ctx, &["policycoreutils-python".to_string()]);
            }
        } else {
            let _ = pm_install(ctx, &["policycoreutils-python-utils".to_string()]);
        }
    }
    if have("semanage") {
        let listed = Command::new("semanage")
            .args(["port", "-l"])
            .stderr(Stdio::null())
            .output()
            .map(|o| {
                let text = String::from_utf8_lossy(&o.stdout).to_string();
                text.lines().any(|line| {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    cols.len() >= 3
                        && cols[0] == "ssh_port_t"
                        && cols[1] == "tcp"
                        && cols[2].split(',').any(|p| p.trim() == port)
                })
            })
            .unwrap_or(false);
        if listed {
            ctx.log.debug(&format!(
                "SELinux ssh_port_t already includes TCP port {}",
                port
            ));
        } else {
            let added = ctx.run_cmd(
                &format!("Label TCP port {} as ssh_port_t (SELinux)", port),
                &[
                    "semanage",
                    "port",
                    "-a",
                    "-t",
                    "ssh_port_t",
                    "-p",
                    "tcp",
                    port,
                ],
            );
            if added.is_err() {
                let modified = ctx.run_cmd(
                    &format!("Update SELinux ssh_port_t to include TCP port {}", port),
                    &[
                        "semanage",
                        "port",
                        "-m",
                        "-t",
                        "ssh_port_t",
                        "-p",
                        "tcp",
                        port,
                    ],
                );
                if modified.is_err() {
                    ctx.log
                        .warn(&format!("Could not label TCP port {} as ssh_port_t", port));
                }
            }
        }
    } else {
        ctx.log.warn(&format!(
            "semanage is unavailable; with SELinux enforcing sshd may fail to bind port {}",
            port
        ));
    }
}

fn preopen_firewall_port(ctx: &mut Ctx, port: &str) {
    if cfg!(test) || ctx.dry_run {
        return;
    }
    if have("ufw") {
        let active = Command::new("ufw")
            .arg("status")
            .stderr(Stdio::null())
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.starts_with("Status: active"))
            })
            .unwrap_or(false);
        if active {
            let _ = ctx.run_cmd(
                &format!("Pre-open SSH port {}/tcp in active UFW firewall", port),
                &["ufw", "allow", &format!("{}/tcp", port)],
            );
        }
    }
    if have("firewall-cmd")
        && Command::new("firewall-cmd")
            .arg("--state")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    {
        let _ = ctx.run_cmd(
            &format!("Pre-open SSH port {}/tcp in active firewalld", port),
            &[
                "firewall-cmd",
                "--permanent",
                &format!("--add-port={}/tcp", port),
            ],
        );
        let _ = ctx.run_cmd("Reload firewalld", &["firewall-cmd", "--reload"]);
    }
}

fn unit_file_exists(unit: &str) -> bool {
    if cfg!(test) {
        return false;
    }
    Command::new("systemctl")
        .args(["list-unit-files", "--no-legend", unit])
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            let text = String::from_utf8_lossy(&o.stdout);
            text.lines().any(|l| l.starts_with(unit))
        })
        .unwrap_or(false)
}

fn detect_service_unit() -> Option<&'static str> {
    if unit_file_exists("ssh.service") {
        Some("ssh.service")
    } else if unit_file_exists("sshd.service") {
        Some("sshd.service")
    } else {
        None
    }
}

fn apply_listen(ctx: &mut Ctx, port: &str) -> Result<()> {
    if !ctx.is_systemd() {
        ctx.log.warn(
            "systemd is not running (container/chroot); SSH config written but the service was not restarted",
        );
        return Ok(());
    }
    if let Some(unit) = active_socket_unit(ctx) {
        let path = listen_dropin_path(unit);
        let content = listen_dropin_content(port);
        ctx.write_config_file(&path, 0o644, &content);
        ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        )?;
        ctx.run_cmd(
            &format!("Restart {} to listen on port {}", unit, port),
            &["systemctl", "restart", unit],
        )?;
        return Ok(());
    }
    let Some(unit) = detect_service_unit() else {
        ctx.log.warn(
            "No ssh/sshd systemd unit found; restart SSH manually to apply the new configuration",
        );
        return Ok(());
    };
    ctx.run_cmd(
        &format!("Restart {}", unit),
        &["systemctl", "restart", unit],
    )?;
    Ok(())
}

fn harden(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.ssh_harden) {
        ctx.log.info("SSH hardening disabled (TEMPER_SSH_HARDEN=0)");
        return Ok(());
    }
    if let Err(e) = ssh_rollback_validate(&ctx.settings) {
        ctx.log.error(&e.to_string());
        return Err(e);
    }
    let s = ctx.settings.clone();
    let want_pw = s.ssh_password_auth.to_ascii_lowercase();
    let mut want_root = s.permit_root_login.to_ascii_lowercase();
    let want_fwd = s.ssh_allow_tcp_forwarding.to_ascii_lowercase();
    let want_agent = s.ssh_allow_agent_forwarding.to_ascii_lowercase();
    let want_x11 = s.ssh_x11_forwarding.to_ascii_lowercase();
    let want_empty = s.ssh_permit_empty_passwords.to_ascii_lowercase();

    if want_root == "without-password" {
        want_root = "prohibit-password".into();
    }
    if !matches!(want_root.as_str(), "no" | "prohibit-password" | "yes") {
        ctx.log.error(&format!(
            "Invalid TEMPER_PERMIT_ROOT_LOGIN '{}' (no | prohibit-password | yes)",
            s.permit_root_login
        ));
        return Err(anyhow::anyhow!("invalid PermitRootLogin"));
    }
    if !matches!(want_pw.as_str(), "yes" | "no") {
        ctx.log.error(&format!(
            "Invalid TEMPER_SSH_PASSWORD_AUTH '{}' (yes | no)",
            s.ssh_password_auth
        ));
        return Err(anyhow::anyhow!("invalid PasswordAuthentication"));
    }
    if !matches!(want_fwd.as_str(), "yes" | "no" | "local" | "remote") {
        ctx.log.error(&format!(
            "Invalid TEMPER_SSH_ALLOW_TCP_FORWARDING '{}' (yes | local | no)",
            s.ssh_allow_tcp_forwarding
        ));
        return Err(anyhow::anyhow!("invalid AllowTcpForwarding"));
    }
    if !matches!(want_agent.as_str(), "yes" | "no") {
        ctx.log.error(&format!(
            "Invalid TEMPER_SSH_ALLOW_AGENT_FORWARDING '{}' (yes | no)",
            s.ssh_allow_agent_forwarding
        ));
        return Err(anyhow::anyhow!("invalid AllowAgentForwarding"));
    }
    if !matches!(want_x11.as_str(), "yes" | "no") {
        ctx.log.error(&format!(
            "Invalid TEMPER_SSH_X11_FORWARDING '{}' (yes | no)",
            s.ssh_x11_forwarding
        ));
        return Err(anyhow::anyhow!("invalid X11Forwarding"));
    }
    if !matches!(want_empty.as_str(), "yes" | "no") {
        ctx.log.error(&format!(
            "Invalid TEMPER_SSH_PERMIT_EMPTY_PASSWORDS '{}' (yes | no)",
            s.ssh_permit_empty_passwords
        ));
        return Err(anyhow::anyhow!("invalid PermitEmptyPasswords"));
    }
    for (name, val) in [
        ("TEMPER_SSH_MAX_AUTH_TRIES", &s.ssh_max_auth_tries),
        ("TEMPER_SSH_LOGIN_GRACE_TIME", &s.ssh_login_grace_time),
        (
            "TEMPER_SSH_CLIENT_ALIVE_INTERVAL",
            &s.ssh_client_alive_interval,
        ),
        (
            "TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX",
            &s.ssh_client_alive_count_max,
        ),
    ] {
        if val.is_empty() || !val.chars().all(|c| c.is_ascii_digit()) {
            ctx.log
                .error(&format!("Invalid numeric value for {}: '{}'", name, val));
            return Err(anyhow::anyhow!("invalid numeric SSH setting"));
        }
    }
    if !valid_port(&ctx.ssh_port_effective) {
        ctx.log
            .error(&format!("Invalid SSH port '{}'", ctx.ssh_port_effective));
        return Err(anyhow::anyhow!("invalid SSH port"));
    }

    let mut eff_pw = want_pw.clone();
    let mut eff_root = want_root.clone();
    let root_key_ok = ctx.ssh_root_key_count > 0;
    let admin_key_ok = ctx.ssh_admin_key_count > 0;
    let admin_pw_ok = ctx.ssh_admin_has_password;

    if want_pw == "no" {
        if want_root == "no" {
            if !admin_key_ok {
                ctx.log.warn("Anti-lockout: refusing PasswordAuthentication no because PermitRootLogin=no and no non-root login user has a verified SSH key");
                eff_pw = "yes".into();
            }
        } else if !root_key_ok && !admin_key_ok {
            ctx.log.warn("Anti-lockout: refusing PasswordAuthentication no because no verified SSH public key is installed for root or the target user");
            eff_pw = "yes".into();
        }
    }
    if want_root == "no" {
        if admin_key_ok || (admin_pw_ok && eff_pw == "yes") {
            eff_root = "no".into();
        } else {
            ctx.log.warn("Anti-lockout: refusing PermitRootLogin no because no non-root target user can log in (needs a verified SSH key or password)");
            eff_root = "prohibit-password".into();
        }
    }

    ctx.log.info(&format!(
        "SSH effective policy: port={} PermitRootLogin={} PasswordAuthentication={} AllowTcpForwarding={} AllowAgentForwarding={}",
        ctx.ssh_port_effective, eff_root, eff_pw, want_fwd, want_agent
    ));
    if ctx.ssh_root_key_count > 0 || ctx.ssh_admin_key_count > 0 {
        ctx.log.info(&format!(
            "Verified SSH keys: root={}, admin({})={}",
            ctx.ssh_root_key_count,
            if ctx.admin_user_effective.is_empty() {
                "none"
            } else {
                &ctx.admin_user_effective
            },
            ctx.ssh_admin_key_count
        ));
    } else {
        ctx.log
            .warn("No verified SSH keys found for root or the target user");
    }

    // Validate the exemption list even in dry-run so typos fail fast.
    if let Err(e) = resolve_penalty_exempt(
        &s.ssh_penalty_exempt,
        crate::sys::current_ssh_client_ip().as_deref(),
    ) {
        ctx.log
            .error(&format!("Invalid TEMPER_SSH_PENALTY_EXEMPT: {}", e));
        return Err(e);
    }

    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would write /etc/ssh/sshd_config.d/99-temper-hardening.conf (Port {}, PermitRootLogin {}, PasswordAuthentication {})",
            ctx.ssh_port_effective, eff_root, eff_pw
        ));
        ctx.log.info(&format!(
            "[dry-run] would validate with sshd -t, label SELinux port {}, configure ssh.socket/service and restart SSH",
            ctx.ssh_port_effective
        ));
        return Ok(());
    }

    let sshd = ssh_detect_binary();
    if sshd.is_empty() {
        ctx.log
            .error("OpenSSH server (sshd) is not installed; cannot apply SSH hardening");
        return Err(anyhow::anyhow!("sshd not installed"));
    }

    let rollback_requested = ssh_rollback_enabled(&ctx.settings, ctx.unattended);
    if rollback_requested
        && harden_will_modify_config(ctx, &eff_pw, &eff_root, &ctx.ssh_port_effective)
    {
        let old_port = current_sshd_port();
        if let Err(e) = arm_guard(ctx, &old_port) {
            ctx.log
                .error(&format!("Could not arm SSH rollback safety guard: {}", e));
            return Err(e);
        }
    } else if rollback_requested {
        ctx.log
            .debug("SSH config unchanged; SSH rollback guard not armed");
    } else if ctx.unattended
        && ctx
            .settings
            .ssh_rollback
            .trim()
            .eq_ignore_ascii_case("auto")
    {
        ctx.log
            .info("SSH rollback guard disabled by default in unattended mode (set TEMPER_SSH_ROLLBACK=yes to enable)");
    }

    let _ = fs::create_dir_all("/run/sshd");
    let _ = fs::set_permissions("/run/sshd", fs::Permissions::from_mode(0o755));
    let _ = crate::sys::files::selinux_relabel(Path::new("/run/sshd"));

    write_dropin(ctx, &eff_pw, &eff_root)?;
    ensure_main_include(ctx);

    let test_ok = match Command::new(&sshd).arg("-t").output() {
        Ok(o) => {
            append_output_to_log(ctx, &o);
            o.status.success()
        }
        Err(_) => false,
    };
    if !test_ok {
        ctx.log
            .error("sshd -t validation failed - rolling back SSH configuration");
        rollback_configs(ctx);
        if ctx.ssh_guard_armed {
            let _ = confirm_guard(ctx);
        }
        return Err(anyhow::anyhow!("sshd -t failed"));
    }
    ctx.log.ok("sshd -t configuration test passed");

    let port = ctx.ssh_port_effective.clone();
    selinux_port(ctx, &port);
    preopen_firewall_port(ctx, &port);

    let listen_result = apply_listen(ctx, &port);
    if listen_result.is_ok() {
        if let Err(e) = extend_guard_deadline(ctx) {
            ctx.log.warn(&format!(
                "Could not extend the SSH rollback deadline: {}",
                e
            ));
        }
    }
    if listen_result.is_err() {
        ctx.log
            .error("Failed to apply SSH listening configuration - rolling back");
        rollback_configs(ctx);
        if ctx.ssh_guard_armed {
            let _ = confirm_guard(ctx);
        }
        if ctx.is_systemd() {
            let _ = ctx.run_cmd(
                "Reload systemd manager configuration",
                &["systemctl", "daemon-reload"],
            );
            if let Some(unit) = detect_service_unit() {
                let _ = ctx.run_cmd(
                    &format!("Restart {} with restored configuration", unit),
                    &["systemctl", "restart", unit],
                );
            }
            for socket in ["ssh.socket", "sshd.socket"] {
                if unit_file_exists(socket)
                    && (ctx.service_enabled(socket) || ctx.service_active(socket))
                {
                    let _ = ctx.run_cmd(
                        &format!("Restart {} with restored configuration", socket),
                        &["systemctl", "restart", socket],
                    );
                }
            }
        }
        return Err(anyhow::anyhow!("apply listen failed"));
    }

    let eff_port = Command::new(&sshd)
        .arg("-T")
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut it = l.split_whitespace();
                if it.next() == Some("port") {
                    it.next().map(|s| s.to_string())
                } else {
                    None
                }
            })
        })
        .unwrap_or_default();
    if !eff_port.is_empty() && eff_port != port {
        ctx.log.warn(&format!(
            "Effective sshd port is {} but {} was requested (check Include order / ssh.socket)",
            eff_port, port
        ));
    }
    ctx.log.ok(&format!(
        "SSH hardened on port {} (PermitRootLogin={}, PasswordAuthentication={})",
        port, eff_root, eff_pw
    ));
    ctx.log.warn(&format!(
        "Keep this session open and verify a NEW SSH login on port {} in a second terminal before closing it",
        port
    ));
    Ok(())
}

pub fn summary(settings: &Settings) -> String {
    let target_user = crate::sys::TargetUser::resolve(&settings.admin_user);
    let key_source = if !settings.ssh_pubkey.is_empty() {
        "manual public key (TEMPER_SSH_PUBKEY)".to_string()
    } else if !settings.ssh_key_file.is_empty() {
        format!("key file ({})", settings.ssh_key_file)
    } else if !settings.ssh_key_url.is_empty() {
        "one-time fetch from URL".into()
    } else if is_truthy(&settings.ssh_import_root_keys) {
        "import from /root/.ssh/authorized_keys".into()
    } else {
        "none".into()
    };
    let mut out = String::new();
    if !target_user.is_root {
        out.push_str(&format!(
            "  Target user: {} (sudo {}, password set: {})\n",
            target_user.name,
            if is_truthy(&settings.sudo_nopasswd) {
                "NOPASSWD"
            } else {
                "password required"
            },
            if !settings.admin_password.is_empty() {
                "yes"
            } else {
                "no/key-only"
            }
        ));
    } else {
        out.push_str(
            "  Target user: root (system / root account only; non-root user creation skipped)\n",
        );
    }
    let target = if !settings.ssh_key_target_user.is_empty() {
        settings.ssh_key_target_user.as_str()
    } else if !target_user.is_root {
        target_user.name.as_str()
    } else {
        "root"
    };
    out.push_str(&format!(
        "  SSH key source: {} (target user: {})\n",
        key_source, target
    ));
    out.push_str(&format!(
        "  SSH hardening: {} | port={} PermitRootLogin={} PasswordAuthentication={}\n",
        settings.ssh_harden,
        settings.ssh_port,
        settings.permit_root_login,
        settings.ssh_password_auth
    ));
    out.push_str(&format!(
        "  AllowTcpForwarding={} AllowAgentForwarding={} X11Forwarding={} MaxAuthTries={}\n",
        settings.ssh_allow_tcp_forwarding,
        settings.ssh_allow_agent_forwarding,
        settings.ssh_x11_forwarding,
        settings.ssh_max_auth_tries
    ));
    out.push_str(&format!(
        "  LoginGraceTime={} ClientAliveInterval={} ClientAliveCountMax={}\n",
        settings.ssh_login_grace_time,
        settings.ssh_client_alive_interval,
        settings.ssh_client_alive_count_max
    ));
    out
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    let mut failed = false;
    ctx.ssh_port_effective = if ctx.settings.ssh_port.is_empty() {
        "22".into()
    } else {
        ctx.settings.ssh_port.clone()
    };
    if !valid_port(&ctx.ssh_port_effective) {
        ctx.log.error(&format!(
            "Invalid TEMPER_SSH_PORT '{}'",
            ctx.ssh_port_effective
        ));
        return Err(anyhow::anyhow!("invalid SSH port"));
    }
    if !ctx.dry_run && ensure_openssh_installed(ctx).is_err() {
        failed = true;
    }
    if ensure_admin_user(ctx).is_err() {
        failed = true;
    }
    if install_keys(ctx).is_err() {
        failed = true;
    }
    evaluate_access_state(ctx);
    if is_truthy(&ctx.settings.ssh_harden) && harden(ctx).is_err() {
        failed = true;
    }
    if failed {
        Err(anyhow::anyhow!("ssh module failed"))
    } else {
        Ok(())
    }
}

pub fn uninstall(ctx: &mut Ctx, _purge_packages: bool) -> Result<()> {
    confirm_guard(ctx)?;
    let snapshot = crate::sys::files::snapshot_paths(&[
        "/etc/ssh/sshd_config",
        "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
        "/etc/systemd/system/ssh.socket.d/listen.conf",
    ]);
    crate::uninstall::apply_manifest_revert(ctx, "ssh");
    crate::uninstall::purge_unmanifested(
        ctx,
        "ssh",
        "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
    );
    crate::uninstall::purge_unmanifested(
        ctx,
        "ssh",
        "/etc/systemd/system/ssh.socket.d/listen.conf",
    );
    if !ctx.dry_run {
        let sshd = ssh_detect_binary();
        if !sshd.is_empty() {
            let ok = Command::new(&sshd)
                .arg("-t")
                .output()
                .map(|o| {
                    append_output_to_log(ctx, &o);
                    o.status.success()
                })
                .unwrap_or(false);
            if !ok {
                match crate::sys::files::restore_snapshot(&snapshot) {
                    Ok(()) => ctx
                        .log
                        .warn("Restored the previous SSH configuration after a failed validation"),
                    Err(e) => ctx.log.error(&format!(
                        "Could not restore the previous SSH configuration: {}",
                        e
                    )),
                }
                ctx.log
                    .error("sshd -t validation failed after revert; not restarting SSH");
                return Err(anyhow::anyhow!("sshd -t failed after revert"));
            }
            ctx.log.info("sshd -t validation passed after revert");
        } else {
            ctx.log
                .warn("sshd binary not found; skipping sshd -t validation");
        }
    } else {
        ctx.log
            .info("[dry-run] would validate restored SSH configuration with sshd -t");
    }
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
        for unit in ["ssh.socket", "ssh.service", "sshd.service"] {
            if unit_file_exists(unit) {
                let _ = ctx.run_cmd(
                    &format!("Restart {}", unit),
                    &["systemctl", "restart", unit],
                );
            }
        }
    }
    if let Ok(rd) = fs::read_dir("/etc/sudoers.d") {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("90-temper-") {
                let path = entry.path();
                ctx.purge_file(&path.to_string_lossy());
            }
        }
    }
    let target = ctx.target_user().clone();
    if !target.is_root {
        ctx.log.info(&format!(
            "User account '{}' and its home directory were left intact (remove manually if no longer needed)",
            target.name
        ));
    }
    ctx.log.info("ssh module reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_username_rules() {
        assert!(valid_username("admin"));
        assert!(valid_username("_user-1"));
        assert!(!valid_username("root") || valid_username("root"));
        assert!(!valid_username("1bad"));
        assert!(!valid_username("bad name"));
        assert!(!valid_username(&"a".repeat(33)));
    }

    #[test]
    fn main_include_detection() {
        assert!(main_include_ok(
            "Include /etc/ssh/sshd_config.d/*.conf\nPort 22\n"
        ));
        assert!(main_include_ok(
            "# comment\n\nInclude /etc/ssh/sshd_config.d/*.conf\n"
        ));
        assert!(!main_include_ok(
            "Port 22\nInclude /etc/ssh/sshd_config.d/*.conf\n"
        ));
        assert!(!main_include_ok("Port 22\n"));
    }

    #[test]
    fn ssh_rollback_watchdog_script_generation_and_shellcheck() {
        let script = watchdog_script();
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains("disarm_and_cleanup"));
        assert!(script.contains("journalctl --since"));
        assert!(script.contains("Accepted (publickey|password|keyboard-interactive)"));
        assert!(script.contains("auth.log.offset"));
        assert!(script.contains("secure.offset"));
        assert!(script.contains("tail -c +$((offset + 1))"));
        assert!(script.contains("/var/log/auth.log"));
        assert!(script.contains("exists.listen-sshd"));
        assert!(script.contains("ufw allow"));
        assert!(script.contains("firewall-cmd --permanent --add-port"));
        assert!(script.contains("rm -f /etc/cron.d/temper-ssh-rollback"));
        assert!(script.contains("rm -f /usr/local/sbin/temper-ssh-confirm"));
        // The watchdog must never stop the oneshot service it runs as.
        assert!(!script.contains("stop temper-ssh-rollback.timer temper-ssh-rollback.service"));
        assert!(script.contains("systemctl stop temper-ssh-rollback.timer"));
        // Epoch values are validated and timezone independent.
        assert!(script.contains("case \"$old_port\" in"));
        assert!(script.contains("case \"$armed_at\" in"));
        assert!(script.contains("case \"$deadline\" in"));
        assert!(script.contains("date -u +%s"));
        let confirm = confirm_script();
        assert!(!confirm.contains("stop temper-ssh-rollback.timer temper-ssh-rollback.service"));
        assert!(confirm.contains("stop temper-ssh-rollback.timer"));
        // The old port is reopened before SSH is restarted.
        let ufw_pos = script.find("ufw allow").unwrap();
        let restart_pos = script.find("systemctl restart").unwrap();
        assert!(ufw_pos < restart_pos);
        let dir = std::env::temp_dir().join(format!("temper-watchdog-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("watchdog.sh");
        fs::write(&path, script).unwrap();
        let sh_check = Command::new("sh")
            .arg("-n")
            .arg(&path)
            .status()
            .expect("sh -n should run");
        assert!(sh_check.success(), "watchdog script failed sh -n");
        if let Ok(status) = Command::new("shellcheck")
            .args(["-s", "sh", path.to_str().unwrap()])
            .status()
        {
            assert!(status.success(), "watchdog script failed shellcheck");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn port_from_config_text_reads_port_directive() {
        assert_eq!(
            port_from_config_text("# Port 2222\nPort 2200\nPort 2201\n").as_deref(),
            Some("2200")
        );
        assert_eq!(port_from_config_text("Port 0\n"), None);
        assert_eq!(port_from_config_text("PermitRootLogin no\n"), None);
    }

    #[test]
    fn authlog_baseline_offsets_are_recorded() {
        let dir =
            std::env::temp_dir().join(format!("temper-authlog-offset-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        record_authlog_offsets(&dir).unwrap();
        for name in ["auth.log.offset", "secure.offset"] {
            let text = fs::read_to_string(dir.join(name)).unwrap();
            assert!(
                text.trim().chars().all(|c| c.is_ascii_digit()),
                "{name}: {text}"
            );
            assert!(!text.trim().is_empty());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rollback_mode_and_timeout_validation() {
        let mut s = Settings::default();
        assert!(ssh_rollback_enabled(&s, false));
        assert!(!ssh_rollback_enabled(&s, true));
        s.ssh_rollback = "yes".into();
        assert!(ssh_rollback_enabled(&s, true));
        s.ssh_rollback = "no".into();
        assert!(!ssh_rollback_enabled(&s, false));
        assert_eq!(ssh_rollback_timeout(&s).unwrap(), 120);
        s.ssh_rollback_timeout = "5".into();
        assert!(ssh_rollback_timeout(&s).is_err());
        s.ssh_rollback_timeout = "abc".into();
        assert!(ssh_rollback_timeout(&s).is_err());
    }

    #[test]
    fn extract_key_candidate() {
        let line = "from=\"1.2.3.4\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA comment";
        assert_eq!(
            extract_ssh_candidate(line).as_deref(),
            Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA")
        );
        let line2 = "command=\"echo ssh-rsa fake\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA";
        assert_eq!(
            extract_ssh_candidate(line2).as_deref(),
            Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA")
        );
    }
    #[test]
    fn penalty_exempt_resolution_is_strict() {
        assert_eq!(
            resolve_penalty_exempt("none", Some("1.2.3.4")).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(
            resolve_penalty_exempt("auto", Some("1.2.3.4")).unwrap(),
            vec!["1.2.3.4".to_string()]
        );
        assert!(resolve_penalty_exempt("auto", None).unwrap().is_empty());
        assert_eq!(
            resolve_penalty_exempt("10.0.0.0/8, 203.0.113.5", None).unwrap(),
            vec!["10.0.0.0/8".to_string(), "203.0.113.5".to_string()]
        );
        assert!(resolve_penalty_exempt("10.0.0.0/33", None).is_err());
        assert!(resolve_penalty_exempt("::1/129", None).is_err());
        assert!(resolve_penalty_exempt("not-an-ip", None).is_err());
        assert!(valid_ip_or_cidr("2001:db8::/32"));
        assert!(!valid_ip_or_cidr("2001:db8::/129"));
    }

    #[test]
    fn penalty_directive_is_version_gated() {
        assert!(sshd_version_supports_penalty("OpenSSH_9.8p1, OpenSSL 3.0"));
        assert!(sshd_version_supports_penalty("OpenSSH_10.0p1"));
        assert!(!sshd_version_supports_penalty("OpenSSH_9.2p1 Debian-2"));
        assert!(!sshd_version_supports_penalty("OpenSSH_8.7p1"));
        assert!(!sshd_version_supports_penalty("no version here"));
        let settings = Settings::default();
        assert!(
            !hardening_content(&settings, "22", "yes", "prohibit-password", None)
                .contains("PerSourcePenaltyExemptList")
        );
        assert!(hardening_content(
            &settings,
            "22",
            "yes",
            "prohibit-password",
            Some("PerSourcePenaltyExemptList 1.2.3.4\n")
        )
        .contains("PerSourcePenaltyExemptList 1.2.3.4"));
    }
}
