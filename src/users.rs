// SPDX-License-Identifier: AGPL-3.0-or-later

//! Account discovery and safe user management.
//!
//! Every mutation goes through `Ctx` so `--dry-run` and the manifest/audit
//! trail keep working, and passwords only ever travel over stdin.

use crate::audit;
use crate::b64;
use crate::sys::{cmd::have, Ctx};
use anyhow::{anyhow, bail, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswdEntry {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupEntry {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

pub fn parse_passwd(text: &str) -> Vec<PasswdEntry> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            Some(PasswdEntry {
                name: f[0].to_string(),
                uid: f[2].parse().ok()?,
                gid: f[3].parse().ok()?,
                gecos: f[4].to_string(),
                home: f[5].to_string(),
                shell: f[6].to_string(),
            })
        })
        .collect()
}

pub fn parse_group(text: &str) -> Vec<GroupEntry> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() < 4 {
                return None;
            }
            Some(GroupEntry {
                name: f[0].to_string(),
                gid: f[2].parse().ok()?,
                members: f[3]
                    .split(',')
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_string)
                    .collect(),
            })
        })
        .collect()
}

pub fn groups_for(user: &str, primary_gid: u32, groups: &[GroupEntry]) -> Vec<String> {
    let mut out: Vec<String> = groups
        .iter()
        .filter(|g| g.gid == primary_gid || g.members.iter().any(|m| m == user))
        .map(|g| g.name.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshKey {
    pub raw: String,
    pub kind: String,
    pub comment: String,
    pub fingerprint: String,
}

pub fn valid_key_type(kind: &str) -> bool {
    kind == "ssh-ed25519"
        || kind == "ssh-rsa"
        || kind.starts_with("ecdsa-sha2-")
        || kind.starts_with("sk-")
}

/// SHA256 fingerprint of the decoded key blob, OpenSSH style (`SHA256:...`).
pub fn key_fingerprint(blob_b64: &str) -> Option<String> {
    let raw = b64::decode(blob_b64).ok()?;
    if raw.is_empty() {
        return None;
    }
    let digest = Sha256::digest(&raw);
    Some(format!("SHA256:{}", b64::encode_nopad(&digest)))
}

pub fn parse_authorized_key(line: &str) -> Option<SshKey> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut parts = line.split_whitespace();
    let kind = parts.next()?;
    if !valid_key_type(kind) {
        return None;
    }
    let blob = parts.next()?;
    let comment = parts.collect::<Vec<_>>().join(" ");
    let fingerprint = key_fingerprint(blob)?;
    Some(SshKey {
        raw: line.to_string(),
        kind: kind.to_string(),
        comment,
        fingerprint,
    })
}

pub fn same_key(a: &SshKey, b: &SshKey) -> bool {
    a.kind == b.kind && a.fingerprint == b.fingerprint
}

/// Append a key unless the same key material is already present. Returns the
/// new file text and whether anything changed.
pub fn merge_authorized_key(existing: &str, key: &SshKey) -> (String, bool) {
    if existing
        .lines()
        .filter_map(parse_authorized_key)
        .any(|k| same_key(&k, key))
    {
        return (existing.to_string(), false);
    }
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&key.raw);
    out.push('\n');
    (out, true)
}

/// Remove a key by key material (fingerprint), falling back to an exact
/// trimmed line match for non-key content.
pub fn remove_authorized_key(existing: &str, raw: &str) -> (String, bool) {
    let target = parse_authorized_key(raw);
    let mut removed = false;
    let kept: Vec<&str> = existing
        .lines()
        .filter(|line| {
            let hit = match (parse_authorized_key(line), target.as_ref()) {
                (Some(k), Some(t)) => same_key(&k, t),
                _ => !line.trim().is_empty() && line.trim() == raw.trim(),
            };
            if hit {
                removed = true;
            }
            !hit
        })
        .collect();
    let out = if kept.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept.join("\n"))
    };
    (out, removed)
}

pub fn validate_public_key(text: &str) -> Result<SshKey> {
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| anyhow!("empty SSH public key"))?;
    parse_authorized_key(first).ok_or_else(|| {
        anyhow!("invalid SSH public key (expected ssh-ed25519, ssh-rsa, ecdsa-sha2-* or sk-*)")
    })
}

pub fn valid_username(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return false;
    }
    name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SudoPolicy {
    #[default]
    None,
    Password,
    Nopasswd,
}

impl SudoPolicy {
    pub fn label(self) -> &'static str {
        match self {
            SudoPolicy::None => "None",
            SudoPolicy::Password => "Password sudo",
            SudoPolicy::Nopasswd => "NOPASSWD sudo",
        }
    }
}

pub fn sudoers_content(user: &str, policy: SudoPolicy) -> String {
    match policy {
        SudoPolicy::None => String::new(),
        SudoPolicy::Password => format!("{} ALL=(ALL:ALL) ALL\n", user),
        SudoPolicy::Nopasswd => format!("{} ALL=(ALL:ALL) NOPASSWD: ALL\n", user),
    }
}

pub fn sudoers_file(user: &str) -> PathBuf {
    PathBuf::from(format!("/etc/sudoers.d/90-temper-{}", user))
}

#[derive(Debug, Clone)]
pub struct UserAccount {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
    pub groups: Vec<String>,
    pub locked: bool,
    pub sudo: SudoPolicy,
    pub keys: Vec<SshKey>,
    pub is_root: bool,
    pub is_current: bool,
    pub linger: bool,
    pub sessions: Vec<String>,
}

/// Parse `loginctl list-sessions --no-legend` (`SESSION UID USER SEAT TTY
/// REMOTE`) or `who` (`USER TTY DATE TIME (DISPLAY)`), returning
/// `(user, detail)` pairs.
pub fn parse_sessions_output(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("SESSION") {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 2 {
            continue;
        }
        if cols[1].chars().all(|c| c.is_ascii_digit()) && cols.len() >= 3 {
            out.push((cols[2].to_string(), cols[3..].join(" ")));
        } else {
            out.push((cols[0].to_string(), cols[1..].join(" ")));
        }
    }
    out
}

fn collect_sessions() -> Vec<(String, String)> {
    let text = Command::new("loginctl")
        .args(["list-sessions", "--no-legend"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .or_else(|| {
            Command::new("who")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        })
        .unwrap_or_default();
    parse_sessions_output(&text)
}

pub fn set_linger(ctx: &mut Ctx, user: &str, enable: bool) -> Result<()> {
    if !valid_username(user) {
        bail!("invalid username '{}'", user);
    }
    let verb = if enable {
        "enable-linger"
    } else {
        "disable-linger"
    };
    let result = ctx.run_cmd(&format!("{} for {}", verb, user), &["loginctl", verb, user]);
    audit::append(
        "users",
        verb,
        user,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result
}

pub fn current_user() -> String {
    std::env::var("SUDO_USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("USER").ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "root".to_string())
}

fn parse_proc_environ_sudo_user(bytes: &[u8]) -> Option<String> {
    for entry in bytes.split(|b| *b == 0) {
        if let Some(value) = entry.strip_prefix(b"SUDO_USER=") {
            let value = String::from_utf8_lossy(value).trim().to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn proc_ppid(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{}/stat", pid)).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Every `SUDO_USER` visible from the environment or ancestor `/proc` entries.
pub fn detected_sudo_users() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(value) = std::env::var("SUDO_USER") {
        let value = value.trim().to_string();
        if !value.is_empty() {
            out.push(value);
        }
    }
    let mut pid = std::process::id();
    for _ in 0..8 {
        let Some(ppid) = proc_ppid(pid) else {
            break;
        };
        if ppid <= 1 {
            break;
        }
        if let Ok(bytes) = fs::read(format!("/proc/{}/environ", ppid)) {
            if let Some(value) = parse_proc_environ_sudo_user(&bytes) {
                if !out.iter().any(|existing| existing == &value) {
                    out.push(value);
                }
            }
        }
        pid = ppid;
    }
    out
}

/// Candidate non-root accounts that may host rootless Podman state: the
/// supplied hint, `SUDO_USER`/ancestor users, and every regular human account
/// (`uid >= 1000`, `uid != 65534`) with an existing home directory.
pub fn rootless_candidate_accounts(
    hint_user: &str,
    passwd_text: &str,
    sudo_users: &[String],
    home_exists: &dyn Fn(&str) -> bool,
) -> Vec<PasswdEntry> {
    let entries = parse_passwd(passwd_text);
    let mut out: Vec<PasswdEntry> = Vec::new();
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut push = |entry: &PasswdEntry| {
        if entry.uid == 0 || entry.name == "root" {
            return;
        }
        if seen.insert(entry.name.clone()) {
            out.push(entry.clone());
        }
    };
    let hint = hint_user.trim();
    if !hint.is_empty() {
        if let Some(entry) = entries.iter().find(|e| e.name == hint) {
            push(entry);
        }
    }
    for sudo in sudo_users {
        let name = sudo.trim();
        if !name.is_empty() {
            if let Some(entry) = entries.iter().find(|e| e.name == name) {
                push(entry);
            }
        }
    }
    for entry in &entries {
        if entry.uid >= 1000
            && entry.uid != 65534
            && !entry.home.trim().is_empty()
            && home_exists(&entry.home)
        {
            push(entry);
        }
    }
    out
}

pub fn parse_shadow_locked(text: &str, user: &str) -> Option<bool> {
    text.lines().find_map(|line| {
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 2 || f[0] != user {
            return None;
        }
        Some(f[1].starts_with('!') || f[1].starts_with('*'))
    })
}

fn passwd_status_locked(user: &str) -> Option<bool> {
    let out = Command::new("passwd").args(["-S", user]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let status = text.split_whitespace().nth(1)?;
    Some(matches!(status, "L" | "LK" | "locked"))
}

fn read_keys(home: &str) -> Vec<SshKey> {
    let path = Path::new(home).join(".ssh/authorized_keys");
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(parse_authorized_key)
        .collect()
}

fn sudo_policy_from(file: Option<&str>, admin_group: bool) -> SudoPolicy {
    match file {
        Some(text) if text.contains("NOPASSWD") => SudoPolicy::Nopasswd,
        Some(_) => SudoPolicy::Password,
        None if admin_group => SudoPolicy::Password,
        None => SudoPolicy::None,
    }
}

fn detect_sudo(user: &str, groups: &[String]) -> SudoPolicy {
    let file = fs::read_to_string(sudoers_file(user)).ok();
    let admin_group = groups.iter().any(|g| g == "sudo" || g == "wheel");
    sudo_policy_from(file.as_deref(), admin_group)
}

/// Read every account from the local system. This does I/O and must run on a
/// background thread from the TUI.
pub fn collect_accounts(show_system: bool) -> Vec<UserAccount> {
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let group_text = fs::read_to_string("/etc/group").unwrap_or_default();
    let groups = parse_group(&group_text);
    let shadow = fs::read_to_string("/etc/shadow").ok();
    let current = current_user();
    let sessions = collect_sessions();
    let linger_dir = Path::new("/var/lib/systemd/linger");
    let mut out = Vec::new();
    for entry in parse_passwd(&passwd) {
        if matches!(entry.name.as_str(), "nobody" | "nfsnobody") {
            continue;
        }
        let is_root = entry.uid == 0;
        if !is_root && !show_system && entry.uid < 1000 {
            continue;
        }
        let locked = shadow
            .as_deref()
            .and_then(|s| parse_shadow_locked(s, &entry.name))
            .or_else(|| passwd_status_locked(&entry.name))
            .unwrap_or(false);
        let user_groups = groups_for(&entry.name, entry.gid, &groups);
        out.push(UserAccount {
            linger: linger_dir.join(&entry.name).exists(),
            sessions: sessions
                .iter()
                .filter(|(user, _)| *user == entry.name)
                .map(|(_, detail)| detail.clone())
                .collect(),
            locked,
            sudo: detect_sudo(&entry.name, &user_groups),
            keys: read_keys(&entry.home),
            groups: user_groups,
            is_root,
            is_current: entry.name == current,
            shell: entry.shell,
            home: entry.home,
            gecos: entry.gecos,
            gid: entry.gid,
            uid: entry.uid,
            name: entry.name,
        });
    }
    out.sort_by_key(|u| (u.uid, u.name.clone()));
    out
}

pub fn shell_choices() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(text) = fs::read_to_string("/etc/shells") {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if Path::new(line).is_file() && !out.iter().any(|s| s == line) {
                out.push(line.to_string());
            }
        }
    }
    let nologin = "/usr/sbin/nologin";
    if Path::new(nologin).exists() && !out.iter().any(|s| s == nologin) {
        out.push(nologin.to_string());
    }
    if out.is_empty() {
        out.push("/bin/sh".to_string());
    }
    out
}

pub fn valid_shell(shell: &str) -> bool {
    shell_choices().iter().any(|s| s == shell)
}

fn lookup(user: &str) -> Option<PasswdEntry> {
    parse_passwd(&fs::read_to_string("/etc/passwd").unwrap_or_default())
        .into_iter()
        .find(|e| e.name == user)
}

pub fn create_user(
    ctx: &mut Ctx,
    name: &str,
    shell: Option<&str>,
    groups: &[String],
    key: Option<&str>,
) -> Result<()> {
    if !valid_username(name) {
        bail!("invalid username '{}'", name);
    }
    if lookup(name).is_some() {
        bail!("user '{}' already exists", name);
    }
    if let Some(shell) = shell {
        if !valid_shell(shell) {
            bail!("shell '{}' is not listed in /etc/shells", shell);
        }
    }
    if let Some(key) = key {
        validate_public_key(key)?;
    }
    let mut args: Vec<String> = vec!["useradd".into(), "-m".into()];
    if let Some(shell) = shell {
        args.push("-s".into());
        args.push(shell.to_string());
    }
    if !groups.is_empty() {
        args.push("-G".into());
        args.push(groups.join(","));
    }
    args.push(name.to_string());
    let result = ctx.run_cmd(&format!("Create user {}", name), &args);
    audit::append(
        "users",
        "create-user",
        name,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "created".into()),
    );
    result?;
    if let Some(key) = key {
        add_ssh_key(ctx, name, key)?;
    }
    Ok(())
}

pub fn change_password(ctx: &mut Ctx, user: &str, password: &str) -> Result<()> {
    crate::quick::validate_password_input(user, password)?;
    if ctx.dry_run {
        ctx.log
            .info(&format!("[dry-run] would change the password for {}", user));
        return Ok(());
    }
    let mut child = Command::new("chpasswd")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("could not run chpasswd: {}", e))?;
    if let Some(stdin) = child.stdin.as_mut() {
        writeln!(stdin, "{}:{}", user, password)?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| anyhow!("chpasswd failed: {}", e))?;
    let ok = out.status.success();
    audit::append(
        "users",
        "change-password",
        user,
        ok,
        if ok {
            "changed".to_string()
        } else {
            String::from_utf8_lossy(&out.stderr).trim().to_string()
        },
    );
    if !ok {
        bail!(
            "chpasswd failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn guard_protected(user: &str, force: bool, verb: &str) -> Result<()> {
    if force {
        return Ok(());
    }
    if user == "root" {
        bail!("refusing to {} root without explicit confirmation", verb);
    }
    if user == current_user() {
        bail!(
            "refusing to {} the currently logged-in user '{}'",
            verb,
            user
        );
    }
    Ok(())
}

pub fn set_locked(ctx: &mut Ctx, user: &str, locked: bool, force: bool) -> Result<()> {
    guard_protected(user, force, if locked { "lock" } else { "unlock" })?;
    if lookup(user).is_none() {
        bail!("unknown user '{}'", user);
    }
    let flag = if locked { "-L" } else { "-U" };
    let result = ctx.run_cmd(
        &format!(
            "{} account {}",
            if locked { "Lock" } else { "Unlock" },
            user
        ),
        &["usermod", flag, user],
    );
    audit::append(
        "users",
        if locked { "lock-user" } else { "unlock-user" },
        user,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result
}

pub fn set_shell(ctx: &mut Ctx, user: &str, shell: &str) -> Result<()> {
    if !valid_shell(shell) {
        bail!("shell '{}' is not available", shell);
    }
    let result = ctx.run_cmd(
        &format!("Set shell for {} to {}", user, shell),
        &["usermod", "-s", shell, user],
    );
    audit::append(
        "users",
        "set-shell",
        format!("{}:{}", user, shell),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result
}

pub fn set_groups(ctx: &mut Ctx, user: &str, groups: &[String]) -> Result<()> {
    let known = parse_group(&fs::read_to_string("/etc/group").unwrap_or_default());
    for g in groups {
        if !known.iter().any(|e| &e.name == g) {
            bail!("unknown group '{}'", g);
        }
    }
    let list = groups.join(",");
    let result = ctx.run_cmd(
        &format!("Set groups for {} to {}", user, list),
        &["usermod", "-G", &list, user],
    );
    audit::append(
        "users",
        "set-groups",
        format!("{}:{}", user, list),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result
}

pub fn set_sudo_policy(ctx: &mut Ctx, user: &str, policy: SudoPolicy) -> Result<()> {
    let path = sudoers_file(user);
    let path_str = path.to_string_lossy().to_string();
    if policy == SudoPolicy::None {
        if path.exists() {
            ctx.remove_file(&path_str);
        }
        let groups = lookup(user)
            .map(|e| {
                groups_for(
                    user,
                    e.gid,
                    &parse_group(&fs::read_to_string("/etc/group").unwrap_or_default()),
                )
            })
            .unwrap_or_default();
        if groups.iter().any(|g| g == "sudo" || g == "wheel") {
            ctx.log.warn(&format!(
                "{} is still in the sudo/wheel group; group membership grants sudo too",
                user
            ));
        }
        audit::append("users", "sudo-policy", user, true, "removed".to_string());
        return Ok(());
    }
    let content = sudoers_content(user, policy);
    let tmp = if ctx.dry_run {
        ctx.tmpdir.join(format!("90-temper-{}.tmp", user))
    } else {
        PathBuf::from(format!(
            "/etc/sudoers.d/.90-temper-{}.tmp{}",
            user,
            std::process::id()
        ))
    };
    fs::write(&tmp, content.as_bytes())?;
    if have("visudo") {
        let out = Command::new("visudo").arg("-cf").arg(&tmp).output()?;
        if !out.status.success() {
            let _ = fs::remove_file(&tmp);
            bail!(
                "visudo rejected the sudo policy: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    } else if !ctx.dry_run {
        let _ = fs::remove_file(&tmp);
        bail!("visudo is not available; refusing to write an unvalidated sudoers file");
    }
    if ctx.dry_run {
        let _ = fs::remove_file(&tmp);
        ctx.log.info(&format!(
            "[dry-run] would write {} (mode 0440, root:root): {}",
            path_str,
            policy.label()
        ));
        return Ok(());
    }
    let _ = fs::remove_file(&tmp);
    ctx.write_config_file(&path_str, 0o440, &content);
    let _ = Command::new("chown")
        .args(["root:root", &path_str])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = crate::sys::files::selinux_relabel(&path);
    audit::append(
        "users",
        "sudo-policy",
        user,
        true,
        policy.label().to_string(),
    );
    Ok(())
}

fn ssh_paths(user: &str) -> (PathBuf, PathBuf, u32, u32) {
    let entry = lookup(user);
    let home = entry
        .as_ref()
        .map(|e| PathBuf::from(&e.home))
        .unwrap_or_else(|| PathBuf::from(format!("/home/{}", user)));
    let uid = entry.as_ref().map(|e| e.uid).unwrap_or(1000);
    let gid = entry.as_ref().map(|e| e.gid).unwrap_or(1000);
    let ssh = home.join(".ssh");
    (ssh.clone(), ssh.join("authorized_keys"), uid, gid)
}

fn chown(path: &Path, uid: u32, gid: u32) {
    let _ = Command::new("chown")
        .arg(format!("{}:{}", uid, gid))
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn add_ssh_key(ctx: &mut Ctx, user: &str, key_text: &str) -> Result<()> {
    let key = validate_public_key(key_text)?;
    let (sshdir, auth, uid, gid) = ssh_paths(user);
    let existing = fs::read_to_string(&auth).unwrap_or_default();
    let (content, changed) = merge_authorized_key(&existing, &key);
    if !changed {
        ctx.log.info(&format!("Key already present for {}", user));
        return Ok(());
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would add {} key {} to {}",
            key.kind,
            key.fingerprint,
            auth.display()
        ));
        return Ok(());
    }
    fs::create_dir_all(&sshdir)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&sshdir, fs::Permissions::from_mode(0o700))?;
    chown(&sshdir, uid, gid);
    ctx.write_config_file(auth.to_string_lossy().as_ref(), 0o600, &content);
    chown(&auth, uid, gid);
    let _ = crate::sys::files::selinux_relabel(&auth);
    audit::append("users", "add-ssh-key", user, true, key.fingerprint);
    Ok(())
}

pub fn remove_ssh_key(ctx: &mut Ctx, user: &str, raw: &str) -> Result<()> {
    let (_, auth, uid, gid) = ssh_paths(user);
    let existing = fs::read_to_string(&auth).unwrap_or_default();
    let (content, removed) = remove_authorized_key(&existing, raw);
    if !removed {
        return Ok(());
    }
    ctx.write_config_file(auth.to_string_lossy().as_ref(), 0o600, &content);
    if !ctx.dry_run {
        chown(&auth, uid, gid);
        let _ = crate::sys::files::selinux_relabel(&auth);
    }
    audit::append("users", "remove-ssh-key", user, true, "removed".to_string());
    Ok(())
}

pub fn delete_user(ctx: &mut Ctx, user: &str, remove_home: bool) -> Result<()> {
    let Some(entry) = lookup(user) else {
        bail!("unknown user '{}'", user);
    };
    if entry.uid == 0 || user == "root" {
        bail!("refusing to delete root (UID 0)");
    }
    if user == current_user() {
        bail!("refusing to delete the currently logged-in user '{}'", user);
    }
    let mut args = vec!["userdel".to_string()];
    if remove_home {
        args.push("-r".into());
    }
    args.push(user.to_string());
    let result = ctx.run_cmd(&format!("Delete user {}", user), &args);
    audit::append(
        "users",
        "delete-user",
        format!("{} (home: {})", user, remove_home),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "deleted".into()),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;

    fn test_ctx() -> Ctx {
        Ctx::new(Settings::default(), false, true, false)
    }

    #[test]
    fn username_validation_follows_the_documented_pattern() {
        for ok in ["root", "deploy", "app_1", "_svc", "a-b"] {
            assert!(valid_username(ok), "{ok}");
        }
        for bad in ["", "Root", "1app", "app!", "a b", &"x".repeat(33)] {
            assert!(!valid_username(bad), "{bad}");
        }
    }

    #[test]
    fn passwd_and_group_parsing() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\n# comment\ndeploy:x:1000:1000:Deploy:/home/deploy:/bin/bash\nbroken\n";
        let rows = parse_passwd(passwd);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].uid, 0);
        assert_eq!(rows[1].home, "/home/deploy");
        let groups = parse_group("root:x:0:\nsudo:x:27:deploy\nwheel:x:10:deploy\nusers:x:1000:\n");
        assert_eq!(
            groups_for("deploy", 1000, &groups),
            vec!["sudo", "users", "wheel"]
        );
    }

    #[test]
    fn authorized_key_parsing_and_fingerprint() {
        let raw = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl deploy@host";
        let key = parse_authorized_key(raw).unwrap();
        assert_eq!(key.kind, "ssh-ed25519");
        assert_eq!(key.comment, "deploy@host");
        assert!(key.fingerprint.starts_with("SHA256:"));
        assert!(!key.fingerprint.contains('='));
        assert!(parse_authorized_key("not a key").is_none());
        assert!(validate_public_key("ssh-rsa !!! bad").is_err());
    }

    #[test]
    fn key_fingerprints_use_the_standard_alphabet() {
        let raw = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl deploy@host";
        let fp = parse_authorized_key(raw).unwrap().fingerprint;
        assert!(fp.starts_with("SHA256:"));
        assert!(!fp.contains('-'), "{fp}");
        assert!(!fp.contains('_'), "{fp}");
        assert!(!fp.contains('='), "{fp}");
    }

    #[test]
    fn commented_keys_merge_and_remove_by_material() {
        let key_line = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl deploy@host";
        let key = parse_authorized_key(key_line).unwrap();
        assert_eq!(key.raw, key_line);
        assert_eq!(key.comment, "deploy@host");
        let (merged, changed) = merge_authorized_key("# keep me\n", &key);
        assert!(changed);
        assert!(merged.contains(key_line));
        assert!(merged.contains("# keep me"));
        // Same key material with a different comment is not duplicated.
        let other_comment = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl another@host";
        let (again, changed) =
            merge_authorized_key(&merged, &parse_authorized_key(other_comment).unwrap());
        assert!(!changed);
        assert_eq!(again, merged);
        // Removing with the commented line removes the stored key.
        let (removed, hit) = remove_authorized_key(&merged, key_line);
        assert!(hit);
        assert!(!removed.contains("AAAAC3NzaC1lZDI1NTE5"));
        assert!(removed.contains("# keep me"));
    }

    #[test]
    fn sudo_detection_covers_group_membership() {
        assert_eq!(sudo_policy_from(None, false), SudoPolicy::None);
        assert_eq!(sudo_policy_from(None, true), SudoPolicy::Password);
        assert_eq!(
            sudo_policy_from(Some("u ALL=(ALL) ALL\n"), false),
            SudoPolicy::Password
        );
        assert_eq!(
            sudo_policy_from(Some("u ALL=(ALL) NOPASSWD: ALL\n"), false),
            SudoPolicy::Nopasswd
        );
    }

    #[test]
    fn sudoers_content_is_exact() {
        assert_eq!(sudoers_content("u", SudoPolicy::None), "");
        assert_eq!(
            sudoers_content("u", SudoPolicy::Password),
            "u ALL=(ALL:ALL) ALL\n"
        );
        assert_eq!(
            sudoers_content("u", SudoPolicy::Nopasswd),
            "u ALL=(ALL:ALL) NOPASSWD: ALL\n"
        );
    }

    #[test]
    fn shadow_lock_status_parses() {
        let text = "root:$6$x:1:2:3:4:5:6:7\ndeploy:!$6$y:1:2:3:4:5:6:7\nsvc:*:1:2:3:4:5:6:7\n";
        assert_eq!(parse_shadow_locked(text, "root"), Some(false));
        assert_eq!(parse_shadow_locked(text, "deploy"), Some(true));
        assert_eq!(parse_shadow_locked(text, "svc"), Some(true));
        assert_eq!(parse_shadow_locked(text, "missing"), None);
    }

    #[test]
    fn delete_guards_refuse_root_and_the_current_user() {
        let mut ctx = test_ctx();
        assert!(delete_user(&mut ctx, "root", false).is_err());
        let me = current_user();
        if me != "root" {
            assert!(delete_user(&mut ctx, &me, false).is_err());
        }
    }

    #[test]
    fn sessions_parse_loginctl_and_who_output() {
        let loginctl = "2 1000 mahdi seat0 tty2 -\n3 0 root - tty1 -\n";
        assert_eq!(
            parse_sessions_output(loginctl),
            vec![
                ("mahdi".to_string(), "seat0 tty2 -".to_string()),
                ("root".to_string(), "- tty1 -".to_string())
            ]
        );
        let who = "mahdi    tty2         2026-12-20 10:00 (:0)\n";
        let parsed = parse_sessions_output(who);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "mahdi");
        assert!(parsed[0].1.contains("tty2"));
        assert!(parse_sessions_output("").is_empty());
    }

    #[test]
    fn set_linger_validates_and_honors_dry_run() {
        let mut ctx = test_ctx();
        assert!(set_linger(&mut ctx, "root", true).is_ok());
        assert!(set_linger(&mut ctx, "root", false).is_ok());
        assert!(set_linger(&mut ctx, "bad user", true).is_err());
        assert!(set_linger(&mut ctx, "user;rm", false).is_err());
    }

    #[test]
    fn password_validation_rejects_control_characters_before_any_run() {
        let mut ctx = test_ctx();
        assert!(change_password(&mut ctx, "root", "abc\ndef").is_err());
        assert!(change_password(&mut ctx, "root", "short").is_err());
        // Valid input in dry-run only logs.
        assert!(change_password(&mut ctx, "root", "goodpassword").is_ok());
    }
}
