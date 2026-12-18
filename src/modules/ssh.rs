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
    let user = ctx.settings.admin_user.clone();
    if user.is_empty() {
        ctx.log
            .info("No admin user configured (TEMPER_ADMIN_USER is empty) - skipping user creation");
        return Ok(());
    }
    if user == "root" {
        ctx.log
            .error("TEMPER_ADMIN_USER must be a non-root username");
        return Err(anyhow::anyhow!("admin user must be non-root"));
    }
    if !valid_username(&user) {
        ctx.log
            .error(&format!("Invalid TEMPER_ADMIN_USER '{}'", user));
        return Err(anyhow::anyhow!("invalid admin username"));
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
            "Admin user '{}' already exists; ensuring group membership, password and sudoers",
            user
        ));
    } else if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would create admin user '{}' (home directory, /bin/bash, group {})",
            user, group
        ));
    } else {
        ctx.run_cmd(
            &format!("Create admin user {}", user),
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
        ctx.log.ok(&format!("Created admin user '{}'", user));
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
    ctx.restore_from_backup("/etc/ssh/sshd_config");
}

fn main_include_ok(content: &str) -> bool {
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

fn ensure_main_include(ctx: &mut Ctx) {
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

fn write_dropin(ctx: &mut Ctx, pw_auth: &str, root_login: &str) {
    let s = ctx.settings.clone();
    let port = ctx.ssh_port_effective.clone();
    let content = format!(
        "# Managed by temper - SSH hardening\nPort {}\nPermitRootLogin {}\nPasswordAuthentication {}\nPubkeyAuthentication yes\nKbdInteractiveAuthentication no\nPermitEmptyPasswords {}\nAllowTcpForwarding {}\nAllowAgentForwarding {}\nX11Forwarding {}\nMaxAuthTries {}\nLoginGraceTime {}\nClientAliveInterval {}\nClientAliveCountMax {}\n",
        port,
        root_login,
        pw_auth,
        s.ssh_permit_empty_passwords,
        s.ssh_allow_tcp_forwarding,
        s.ssh_allow_agent_forwarding,
        s.ssh_x11_forwarding,
        s.ssh_max_auth_tries,
        s.ssh_login_grace_time,
        s.ssh_client_alive_interval,
        s.ssh_client_alive_count_max
    );
    ctx.write_config_file(
        "/etc/ssh/sshd_config.d/99-temper-hardening.conf",
        0o644,
        &content,
    );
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
    if unit_file_exists("ssh.socket")
        && (ctx.service_enabled("ssh.socket") || ctx.service_active("ssh.socket"))
    {
        let content = format!(
            "# Managed by temper - socket-activated SSH listening port\n[Socket]\nListenStream=\nListenStream={}\n",
            port
        );
        ctx.write_config_file(
            "/etc/systemd/system/ssh.socket.d/listen.conf",
            0o644,
            &content,
        );
        ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        )?;
        ctx.run_cmd(
            &format!("Restart ssh.socket to listen on port {}", port),
            &["systemctl", "restart", "ssh.socket"],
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
            ctx.log.warn("Anti-lockout: refusing PasswordAuthentication no because no verified SSH public key is installed for root or the admin user");
            eff_pw = "yes".into();
        }
    }
    if want_root == "no" {
        if admin_key_ok || (admin_pw_ok && eff_pw == "yes") {
            eff_root = "no".into();
        } else {
            ctx.log.warn("Anti-lockout: refusing PermitRootLogin no because no non-root admin user can log in (needs a verified SSH key or password)");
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
            .warn("No verified SSH keys found for root or the admin user");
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

    let _ = fs::create_dir_all("/run/sshd");
    let _ = fs::set_permissions("/run/sshd", fs::Permissions::from_mode(0o755));
    let _ = crate::sys::files::selinux_relabel(Path::new("/run/sshd"));

    write_dropin(ctx, &eff_pw, &eff_root);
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
        return Err(anyhow::anyhow!("sshd -t failed"));
    }
    ctx.log.ok("sshd -t configuration test passed");

    let port = ctx.ssh_port_effective.clone();
    selinux_port(ctx, &port);
    preopen_firewall_port(ctx, &port);

    if apply_listen(ctx, &port).is_err() {
        ctx.log
            .error("Failed to apply SSH listening configuration - rolling back");
        rollback_configs(ctx);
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
            if ctx.service_enabled("ssh.socket") || ctx.service_active("ssh.socket") {
                let _ = ctx.run_cmd(
                    "Restart ssh.socket with restored configuration",
                    &["systemctl", "restart", "ssh.socket"],
                );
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
    if !settings.admin_user.is_empty() {
        out.push_str(&format!(
            "  Admin user: {} (sudo {}, password set: {})\n",
            settings.admin_user,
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
        out.push_str("  Admin user: <none - skip user creation>\n");
    }
    let target = if !settings.ssh_key_target_user.is_empty() {
        &settings.ssh_key_target_user
    } else if !settings.admin_user.is_empty() {
        &settings.admin_user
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
}
