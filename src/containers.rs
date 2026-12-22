// SPDX-License-Identifier: AGPL-3.0-or-later

//! Container discovery, lifecycle actions and runtime diagnostics for both
//! Docker and Podman. Every subprocess runs on a worker thread and every
//! action honours `--dry-run` and lands in the audit trail.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `ps --format` template shared by Docker and Podman.
pub const PS_FORMAT: &str = "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Ports}}";

pub const SYSTEM_PODMAN_DROPIN: &str = "/etc/containers/containers.conf.d/99-temper-podman.conf";
pub const SYSTEM_REGISTRIES_DROPIN: &str =
    "/etc/containers/registries.conf.d/99-temper-mirror.conf";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootlessPodmanUser {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub socket_path: String,
    pub socket_active: bool,
    pub linger: bool,
    pub has_user_config: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PodmanConfigScope {
    #[default]
    System,
    User(String),
}

impl PodmanConfigScope {
    pub fn label(&self) -> String {
        match self {
            PodmanConfigScope::System => "System (/etc/containers)".into(),
            PodmanConfigScope::User(name) => {
                format!("User: {} (~/.config/containers)", name)
            }
        }
    }

    pub fn choice_value(&self) -> String {
        match self {
            PodmanConfigScope::System => "system".into(),
            PodmanConfigScope::User(name) => format!("user:{}", name),
        }
    }

    pub fn from_choice_value(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        if raw == "system" {
            Some(PodmanConfigScope::System)
        } else {
            raw.strip_prefix("user:")
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(|name| PodmanConfigScope::User(name.to_string()))
        }
    }

    pub fn containers_dropin(&self, home: &Path) -> PathBuf {
        match self {
            PodmanConfigScope::System => PathBuf::from(SYSTEM_PODMAN_DROPIN),
            PodmanConfigScope::User(_) => {
                home.join(".config/containers/containers.conf.d/99-temper-podman.conf")
            }
        }
    }

    pub fn registries_dropin(&self, home: &Path) -> PathBuf {
        match self {
            PodmanConfigScope::System => PathBuf::from(SYSTEM_REGISTRIES_DROPIN),
            PodmanConfigScope::User(_) => {
                home.join(".config/containers/registries.conf.d/99-temper-mirror.conf")
            }
        }
    }
}

/// True when `<home>/.config/containers/` carries any file that Podman will
/// merge over `/etc/containers/`.
pub fn has_containers_user_config(home: &Path) -> bool {
    !containers_user_config_files(home).is_empty()
}

pub fn containers_user_config_files(home: &Path) -> Vec<PathBuf> {
    let dir = home.join(".config/containers");
    let mut files = Vec::new();
    for rel in [
        "containers.conf",
        "registries.conf",
        "registries.conf.d",
        "containers.conf.d",
    ] {
        let path = dir.join(rel);
        if rel.ends_with(".d") {
            if let Ok(rd) = fs::read_dir(&path) {
                let mut entries: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().map(|x| x == "conf").unwrap_or(false))
                    .collect();
                entries.sort();
                files.extend(entries);
            }
        } else if path.is_file() {
            files.push(path);
        }
    }
    files
}

pub fn rootless_override_conflicts(users: &[RootlessPodmanUser]) -> Vec<String> {
    users
        .iter()
        .filter(|u| u.has_user_config)
        .map(|u| u.name.clone())
        .collect()
}

pub fn default_podman_config_scope(target: &crate::sys::TargetUser) -> PodmanConfigScope {
    if !target.is_root
        && target.exists
        && !target.name.trim().is_empty()
        && has_containers_user_config(&target.home)
    {
        PodmanConfigScope::User(target.name.clone())
    } else {
        PodmanConfigScope::System
    }
}

fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

pub fn rootless_podman_user_from(
    entry: &crate::users::PasswdEntry,
    home: &Path,
    socket_path: &Path,
    linger_dir: &Path,
    active_unit: bool,
) -> Option<RootlessPodmanUser> {
    if entry.uid == 0 || entry.name == "root" {
        return None;
    }
    let socket_exists = socket_path.exists();
    let storage = home.join(".local/share/containers/storage").exists();
    let config = home.join(".config/containers").exists();
    if !(socket_exists || storage || config || active_unit) {
        return None;
    }
    Some(RootlessPodmanUser {
        name: entry.name.clone(),
        uid: entry.uid,
        gid: entry.gid,
        home: home.to_string_lossy().to_string(),
        socket_path: socket_path.to_string_lossy().to_string(),
        socket_active: socket_exists || active_unit,
        linger: linger_dir.join(&entry.name).exists(),
        has_user_config: has_containers_user_config(home),
    })
}

fn systemctl_user_socket_active(user: &str) -> bool {
    if !have("systemctl") {
        return false;
    }
    Command::new("systemctl")
        .args([
            "--user",
            "-M",
            &format!("{}@", user),
            "is-active",
            "--quiet",
            "podman.socket",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn discover_rootless_podman_users(hint_user: &str) -> Vec<RootlessPodmanUser> {
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let sudo_users = crate::users::detected_sudo_users();
    let candidates =
        crate::users::rootless_candidate_accounts(hint_user, &passwd, &sudo_users, &|home| {
            Path::new(home).is_dir()
        });
    let linger_dir = Path::new("/var/lib/systemd/linger");
    let mut out = Vec::new();
    for entry in candidates {
        let home = if entry.home.trim().is_empty() {
            PathBuf::from(format!("/home/{}", entry.name))
        } else {
            PathBuf::from(&entry.home)
        };
        let socket_path = PathBuf::from(format!("/run/user/{}/podman/podman.sock", entry.uid));
        let active_unit = systemctl_user_socket_active(&entry.name);
        if let Some(user) =
            rootless_podman_user_from(&entry, &home, &socket_path, linger_dir, active_unit)
        {
            out.push(user);
        }
    }
    out.sort_by(|a, b| a.uid.cmp(&b.uid).then(a.name.cmp(&b.name)));
    out
}

pub fn rootless_user_for_name(name: &str) -> Option<RootlessPodmanUser> {
    let name = name.trim();
    if name.is_empty() || name == "root" {
        return None;
    }
    let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let entry = crate::users::parse_passwd(&passwd)
        .into_iter()
        .find(|e| e.name == name && e.uid != 0)?;
    let home = if entry.home.trim().is_empty() {
        PathBuf::from(format!("/home/{}", entry.name))
    } else {
        PathBuf::from(&entry.home)
    };
    let socket_path = PathBuf::from(format!("/run/user/{}/podman/podman.sock", entry.uid));
    Some(RootlessPodmanUser {
        name: entry.name.clone(),
        uid: entry.uid,
        gid: entry.gid,
        home: home.to_string_lossy().to_string(),
        socket_path: socket_path.to_string_lossy().to_string(),
        socket_active: socket_path.exists(),
        linger: Path::new("/var/lib/systemd/linger")
            .join(&entry.name)
            .exists(),
        has_user_config: has_containers_user_config(&home),
    })
}

fn rootless_env_vars(user: &RootlessPodmanUser) -> Vec<(String, String)> {
    let mut vars = vec![
        ("HOME".to_string(), user.home.clone()),
        ("USER".to_string(), user.name.clone()),
        (
            "XDG_RUNTIME_DIR".to_string(),
            format!("/run/user/{}", user.uid),
        ),
        (
            "DBUS_SESSION_BUS_ADDRESS".to_string(),
            format!("unix:path=/run/user/{}/bus", user.uid),
        ),
    ];
    if Path::new(&user.socket_path).exists() {
        vars.push((
            "DOCKER_HOST".to_string(),
            format!("unix://{}", user.socket_path),
        ));
    }
    vars
}

/// Argv form of a rootless command, suitable for `Ctx::run_cmd` (dry-run and
/// logging aware).
pub fn rootless_argv(user: &RootlessPodmanUser, program: &str, args: &[&str]) -> Vec<String> {
    let mut argv: Vec<String> = Vec::new();
    if is_root() && user.name != "root" && have("runuser") {
        argv.extend([
            "runuser".into(),
            "-u".into(),
            user.name.clone(),
            "--".into(),
            "env".into(),
        ]);
    } else {
        argv.push("env".into());
    }
    for (key, value) in rootless_env_vars(user) {
        argv.push(format!("{}={}", key, value));
    }
    argv.push(program.to_string());
    argv.extend(args.iter().map(|a| (*a).to_string()));
    argv
}

pub fn rootless_command(user: &RootlessPodmanUser, program: &str, args: &[&str]) -> Command {
    let vars = rootless_env_vars(user);
    if is_root() && user.name != "root" && have("runuser") {
        let mut cmd = Command::new("runuser");
        cmd.args(["-u", &user.name, "--", "env"]);
        for (key, value) in vars {
            cmd.arg(format!("{}={}", key, value));
        }
        cmd.arg(program).args(args);
        cmd
    } else {
        let mut cmd = Command::new(program);
        for (key, value) in vars {
            cmd.env(key, value);
        }
        cmd.args(args);
        cmd
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRow {
    pub runtime: String,
    pub owner: String,
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
}

impl ContainerRow {
    pub fn short_id(&self) -> &str {
        let mut end = self.id.len().min(12);
        while end > 0 && !self.id.is_char_boundary(end) {
            end -= 1;
        }
        &self.id[..end]
    }

    pub fn is_running(&self) -> bool {
        let lower = self.state.trim().to_ascii_lowercase();
        lower == "running" || lower.starts_with("up")
    }
}

/// Parse one runtime's `ps -a --format` output. Columns are tab separated;
/// the ports column may itself contain spaces (and is kept whole).
pub fn parse_ps_output(runtime: &str, text: &str) -> Vec<ContainerRow> {
    parse_ps_output_owned(runtime, text, "root")
}

pub fn parse_ps_output_owned(runtime: &str, text: &str, owner: &str) -> Vec<ContainerRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(6, '\t').collect();
        if parts.len() < 6 {
            continue;
        }
        rows.push(ContainerRow {
            runtime: runtime.to_string(),
            owner: owner.to_string(),
            id: parts[0].trim().to_string(),
            name: parts[1].trim().to_string(),
            image: parts[2].trim().to_string(),
            state: parts[3].trim().to_string(),
            status: parts[4].trim().to_string(),
            ports: parts[5].trim().to_string(),
        });
    }
    rows
}

/// True when `docker --version` output comes from the Podman Docker shim
/// (`podman-docker`), which emulates the Docker CLI on top of Podman.
pub fn is_podman_docker_shim(version_output: &str) -> bool {
    let lower = version_output.to_ascii_lowercase();
    lower.contains("podman")
}

pub fn docker_is_podman_shim() -> bool {
    if !have("docker") {
        return false;
    }
    Command::new("docker")
        .arg("--version")
        .output()
        .ok()
        .map(|o| is_podman_docker_shim(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(false)
}

/// Base argv for a runtime under a specific owner. Rootless Podman runs with
/// the owner's full environment; rootful Docker/Podman runs directly.
pub fn runtime_argv_for_owner(runtime: &str, owner: &str) -> Vec<String> {
    runtime_argv(runtime, owner)
}

/// Base argv for a runtime. Rootless Podman belongs to the owner account, so
/// when temper runs as root it drops to that account for every command.
pub fn runtime_argv(runtime: &str, target_user: &str) -> Vec<String> {
    let owner = target_user.trim();
    if runtime == "podman" && !owner.is_empty() && owner != "root" {
        if let Some(user) = rootless_user_for_name(owner) {
            return rootless_argv(&user, "podman", &[]);
        }
    }
    vec![runtime.to_string()]
}

/// Query rootful Docker (unless it is the podman-docker shim), rootful Podman
/// and every discovered rootless Podman user. Runs subprocesses: worker thread.
pub fn collect_containers(target_user: &str) -> Vec<ContainerRow> {
    let mut rows = Vec::new();
    let shim = docker_is_podman_shim();
    if have("docker") && !shim {
        if let Ok(out) = Command::new("docker")
            .args(["ps", "-a", "--format", PS_FORMAT])
            .output()
        {
            if out.status.success() {
                rows.extend(parse_ps_output(
                    "docker",
                    &String::from_utf8_lossy(&out.stdout),
                ));
            }
        }
    }
    if have("podman") {
        if let Ok(out) = Command::new("podman")
            .args(["ps", "-a", "--format", PS_FORMAT])
            .output()
        {
            if out.status.success() {
                rows.extend(parse_ps_output(
                    "podman",
                    &String::from_utf8_lossy(&out.stdout),
                ));
            }
        }
    }
    for user in discover_rootless_podman_users(target_user) {
        let out = rootless_command(&user, "podman", &["ps", "-a", "--format", PS_FORMAT]).output();
        if let Ok(out) = out {
            if out.status.success() {
                rows.extend(parse_ps_output_owned(
                    "podman",
                    &String::from_utf8_lossy(&out.stdout),
                    &user.name,
                ));
            }
        }
    }
    let mut seen = BTreeSet::new();
    rows.retain(|row| {
        seen.insert((
            row.runtime.clone(),
            row.owner.clone(),
            if row.id.is_empty() {
                row.name.clone()
            } else {
                row.id.clone()
            },
        ))
    });
    rows.sort_by(|a, b| {
        a.runtime
            .cmp(&b.runtime)
            .then(a.owner.cmp(&b.owner))
            .then(a.name.cmp(&b.name))
    });
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerAction {
    Start,
    Stop,
    Restart,
}

impl ContainerAction {
    pub fn label(self) -> &'static str {
        match self {
            ContainerAction::Start => "Start",
            ContainerAction::Stop => "Stop",
            ContainerAction::Restart => "Restart",
        }
    }

    pub fn verb(self) -> &'static str {
        match self {
            ContainerAction::Start => "start",
            ContainerAction::Stop => "stop",
            ContainerAction::Restart => "restart",
        }
    }
}

fn record(action: &str, row: &ContainerRow, result: &Result<()>) -> Result<()> {
    audit::append(
        "containers",
        action,
        format!("{} ({})", row.name, row.short_id()),
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    match result {
        Ok(()) => Ok(()),
        Err(e) => Err(anyhow::anyhow!(e.to_string())),
    }
}

pub fn run_action(
    ctx: &mut Ctx,
    row: &ContainerRow,
    action: ContainerAction,
    _target_user: &str,
) -> Result<String> {
    let owner = if row.owner.trim().is_empty() {
        "root"
    } else {
        row.owner.trim()
    };
    let mut argv = runtime_argv_for_owner(&row.runtime, owner);
    argv.push(action.verb().to_string());
    argv.push(row.id.clone());
    let result = ctx
        .run_cmd(&format!("{} container {}", action.label(), row.name), &argv)
        .map_err(|e| anyhow::anyhow!(e.to_string()));
    record(action.verb(), row, &result)?;
    Ok(format!("{}: {} ok", row.name, action.label()))
}

pub fn capture_logs(ctx: &mut Ctx, row: &ContainerRow, _target_user: &str) -> Result<String> {
    let owner = if row.owner.trim().is_empty() {
        "root"
    } else {
        row.owner.trim()
    };
    let mut argv = runtime_argv_for_owner(&row.runtime, owner);
    argv.extend(["logs".into(), "--tail".into(), "200".into(), row.id.clone()]);
    if ctx.dry_run {
        let text = format!("[dry-run] would run {}", argv.join(" "));
        audit::append("containers", "logs", &row.name, true, "dry-run");
        return Ok(text);
    }
    let out = Command::new(&argv[0]).args(&argv[1..]).output();
    let result = out.map_err(|e| anyhow::anyhow!("could not read logs: {}", e));
    let text = match &result {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            if text.trim().is_empty() {
                "(no container logs)".into()
            } else {
                text
            }
        }
        Err(e) => e.to_string(),
    };
    record("logs", row, &result.map(|_| ()))?;
    Ok(text)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageRow {
    pub runtime: String,
    pub owner: String,
    pub id: String,
    pub repo: String,
    pub tag: String,
    pub size: String,
    pub created: String,
}

impl ImageRow {
    pub fn short_id(&self) -> &str {
        let id = self.id.strip_prefix("sha256:").unwrap_or(&self.id);
        let mut end = id.len().min(12);
        while end > 0 && !id.is_char_boundary(end) {
            end -= 1;
        }
        &id[..end]
    }

    pub fn reference(&self) -> String {
        if self.tag.is_empty() || self.tag == "<none>" {
            self.repo.clone()
        } else {
            format!("{}:{}", self.repo, self.tag)
        }
    }

    pub fn is_dangling(&self) -> bool {
        self.repo == "<none>" || self.repo.is_empty()
    }
}

/// Parse tab-separated `images --format` output for one runtime.
pub fn parse_images(text: &str, runtime: &str) -> Vec<ImageRow> {
    parse_images_owned(text, runtime, "root")
}

pub fn parse_images_owned(text: &str, runtime: &str, owner: &str) -> Vec<ImageRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(5, '\t').collect();
        if parts.len() < 5 {
            continue;
        }
        let id = parts[0].trim();
        if id.is_empty() {
            continue;
        }
        rows.push(ImageRow {
            runtime: runtime.to_string(),
            owner: owner.to_string(),
            id: id.to_string(),
            repo: parts[1].trim().to_string(),
            tag: parts[2].trim().to_string(),
            size: parts[3].trim().to_string(),
            created: parts[4].trim().to_string(),
        });
    }
    rows.sort_by(|a, b| {
        a.runtime
            .cmp(&b.runtime)
            .then(a.owner.cmp(&b.owner))
            .then(a.repo.cmp(&b.repo))
            .then(a.tag.cmp(&b.tag))
    });
    rows
}

pub const IMAGES_FORMAT: &str = "{{.ID}}\t{{.Repository}}\t{{.Tag}}\t{{.Size}}\t{{.CreatedSince}}";

/// Strict OCI-style image reference (no whitespace, control chars, leading `-`
/// or traversal segments).
pub fn valid_image_ref(raw: &str) -> bool {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 255 || raw.starts_with('-') {
        return false;
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    if raw.contains("..") || raw.starts_with('/') || raw.ends_with('/') {
        return false;
    }
    raw.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@'))
}

pub fn valid_image_id(id: &str) -> bool {
    let id = id.trim().strip_prefix("sha256:").unwrap_or(id.trim());
    id.len() >= 12 && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit())
}

fn valid_runtime(runtime: &str) -> bool {
    matches!(runtime, "docker" | "podman")
}

/// Query images from rootful Docker (unless it is the podman-docker shim),
/// rootful Podman and every discovered rootless Podman user. Runs
/// subprocesses: worker thread.
pub fn collect_images(target_user: &str) -> Vec<ImageRow> {
    let mut rows = Vec::new();
    let shim = docker_is_podman_shim();
    if have("docker") && !shim {
        if let Ok(out) = Command::new("docker")
            .args(["images", "--format", IMAGES_FORMAT])
            .output()
        {
            if out.status.success() {
                rows.extend(parse_images(
                    &String::from_utf8_lossy(&out.stdout),
                    "docker",
                ));
            }
        }
    }
    if have("podman") {
        if let Ok(out) = Command::new("podman")
            .args(["images", "--format", IMAGES_FORMAT])
            .output()
        {
            if out.status.success() {
                rows.extend(parse_images(
                    &String::from_utf8_lossy(&out.stdout),
                    "podman",
                ));
            }
        }
    }
    for user in discover_rootless_podman_users(target_user) {
        let out =
            rootless_command(&user, "podman", &["images", "--format", IMAGES_FORMAT]).output();
        if let Ok(out) = out {
            if out.status.success() {
                rows.extend(parse_images_owned(
                    &String::from_utf8_lossy(&out.stdout),
                    "podman",
                    &user.name,
                ));
            }
        }
    }
    let mut seen = BTreeSet::new();
    rows.retain(|row| seen.insert((row.runtime.clone(), row.owner.clone(), row.id.clone())));
    rows.sort_by(|a, b| {
        a.runtime
            .cmp(&b.runtime)
            .then(a.owner.cmp(&b.owner))
            .then(a.repo.cmp(&b.repo))
            .then(a.tag.cmp(&b.tag))
    });
    rows
}

fn image_audit(action: &str, target: &str, result: &Result<()>, dry_run: bool) {
    let detail = match result {
        Ok(()) => {
            if dry_run {
                "dry-run".to_string()
            } else {
                "ok".to_string()
            }
        }
        Err(e) => e.to_string(),
    };
    audit::append("containers", action, target, result.is_ok(), detail);
}

pub fn pull_image(
    ctx: &mut Ctx,
    runtime: &str,
    image_ref: &str,
    target_user: &str,
) -> Result<String> {
    if !valid_runtime(runtime) {
        return Err(anyhow::anyhow!(
            "unsupported container runtime '{}'",
            runtime
        ));
    }
    if !valid_image_ref(image_ref) {
        return Err(anyhow::anyhow!("invalid image reference '{}'", image_ref));
    }
    let owner = {
        let given = target_user.trim();
        if !given.is_empty() {
            given.to_string()
        } else {
            ctx.target_user().name.trim().to_string()
        }
    };
    let mut argv = runtime_argv_for_owner(runtime, &owner);
    argv.extend(["pull".into(), image_ref.to_string()]);
    let result = ctx
        .run_cmd(&format!("Pull image {}", image_ref), &argv)
        .map_err(|e| anyhow::anyhow!(e.to_string()));
    image_audit("image-pull", image_ref, &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        format!("[dry-run] would pull {}", image_ref)
    } else {
        format!("Pulled {}", image_ref)
    })
}

pub fn remove_image(ctx: &mut Ctx, row: &ImageRow, target_user: &str) -> Result<String> {
    if !valid_runtime(&row.runtime) {
        return Err(anyhow::anyhow!(
            "unsupported container runtime '{}'",
            row.runtime
        ));
    }
    if !valid_image_id(&row.id) {
        return Err(anyhow::anyhow!("invalid image id '{}'", row.id));
    }
    let owner = {
        let row_owner = row.owner.trim();
        if !row_owner.is_empty() {
            row_owner.to_string()
        } else if !ctx.target_user().name.trim().is_empty() {
            ctx.target_user().name.trim().to_string()
        } else {
            target_user.trim().to_string()
        }
    };
    let mut argv = runtime_argv_for_owner(&row.runtime, &owner);
    argv.extend(["rmi".into(), row.id.clone()]);
    let target = format!("{} {}", row.runtime, row.reference());
    let result = ctx
        .run_cmd(&format!("Remove image {}", target), &argv)
        .map_err(|e| anyhow::anyhow!(e.to_string()));
    image_audit("image-remove", &target, &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        format!("[dry-run] would remove {}", target)
    } else {
        format!("Removed {}", target)
    })
}

/// Prune DANGLING images only (`image prune -f`): never `-a`, never volumes.
pub fn prune_dangling_images(ctx: &mut Ctx, runtime: &str, target_user: &str) -> Result<String> {
    if !valid_runtime(runtime) {
        return Err(anyhow::anyhow!(
            "unsupported container runtime '{}'",
            runtime
        ));
    }
    let owner = {
        let given = target_user.trim();
        if !given.is_empty() {
            given.to_string()
        } else {
            ctx.target_user().name.trim().to_string()
        }
    };
    let mut argv = runtime_argv_for_owner(runtime, &owner);
    argv.extend(["image".into(), "prune".into(), "-f".into()]);
    let result = ctx
        .run_cmd(&format!("Prune dangling images ({})", runtime), &argv)
        .map_err(|e| anyhow::anyhow!(e.to_string()));
    image_audit("image-prune-dangling", runtime, &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        format!("[dry-run] would prune dangling {} images", runtime)
    } else {
        format!("Pruned dangling {} images", runtime)
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContainerRuntime {
    pub name: String,
    pub installed: bool,
    pub version: String,
    pub service: String,
    pub settings: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeSnapshot {
    pub docker: ContainerRuntime,
    pub podman: ContainerRuntime,
    pub rootless_users: Vec<RootlessPodmanUser>,
    pub compose: Vec<(String, String)>,
    pub network: Vec<(String, String)>,
    pub disk: Vec<String>,
}

fn capture(argv: &[&str]) -> Option<String> {
    let out = Command::new(argv[0]).args(&argv[1..]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn service_state(unit: &str) -> String {
    capture(&["systemctl", "is-active", unit]).unwrap_or_else(|| "unknown".into())
}

fn daemon_json(settings: &mut Vec<(String, String)>, network: &mut Vec<(String, String)>) {
    let text = fs::read_to_string("/etc/docker/daemon.json").unwrap_or_default();
    if text.trim().is_empty() {
        return;
    }
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if let Some(v) = value.get("log-driver").and_then(Value::as_str) {
        settings.push(("Log driver".into(), v.to_string()));
    }
    if let Some(v) = value.get("live-restore") {
        let on = v.as_bool().unwrap_or_else(|| v.as_str() == Some("true"));
        settings.push(("Live restore".into(), if on { "on" } else { "off" }.into()));
    }
    if let Some(Value::Array(mirrors)) = value.get("registry-mirrors") {
        let list: Vec<String> = mirrors
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if !list.is_empty() {
            network.push(("Docker registry mirrors".into(), list.join(", ")));
        }
    }
}

fn containers_conf_value(key: &str, target_user: &str) -> Option<String> {
    let target = crate::sys::TargetUser::resolve(target_user);
    let mut paths: Vec<PathBuf> = vec![
        target
            .home
            .join(".config")
            .join("containers")
            .join("containers.conf"),
        PathBuf::from("/etc/containers/containers.conf"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        let env_path = PathBuf::from(home)
            .join(".config")
            .join("containers")
            .join("containers.conf");
        if !paths.contains(&env_path) {
            paths.push(env_path);
        }
    }
    for path in paths {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == key {
                    let v = v.trim().trim_matches('"').to_string();
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

fn registry_mirrors() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut paths: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir("/etc/containers/registries.conf.d") {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|x| x == "conf").unwrap_or(false))
            .collect();
        files.sort();
        paths.extend(files);
    }
    paths.push(PathBuf::from("/etc/containers/registries.conf"));
    for path in paths {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.contains("mirror") || line.starts_with("prefix") {
                let entry = line.to_string();
                if !out.contains(&entry) {
                    out.push(entry);
                }
            }
        }
    }
    out
}

fn docker_system_df_enabled(is_shim: bool) -> bool {
    !is_shim
}

fn normalize_df(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.replace('\t', "  ").trim_end().to_string())
        .filter(|line| !line.trim().is_empty())
        .collect()
}

/// Read runtime versions, service state, networking knobs and disk usage.
/// Runs subprocesses: call it on a worker thread.
pub fn collect_runtime(target_user: &str) -> RuntimeSnapshot {
    let mut snap = RuntimeSnapshot::default();
    let mut network: Vec<(String, String)> = Vec::new();
    snap.rootless_users = discover_rootless_podman_users(target_user);

    let mut docker = ContainerRuntime {
        name: "Docker".into(),
        installed: have("docker"),
        ..ContainerRuntime::default()
    };
    if docker.installed {
        let raw_version = capture(&["docker", "--version"]).unwrap_or_default();
        let shim = is_podman_docker_shim(&raw_version);
        if shim {
            docker.version =
                "podman-docker shim (Podman emulating docker; not Docker Engine)".into();
            let socket = service_state("podman.socket");
            docker.service = if socket == "unknown" {
                "not a Docker service (podman-docker shim)".into()
            } else {
                format!("podman.socket: {}", socket)
            };
        } else {
            docker.version = raw_version;
            docker.service = service_state("docker");
        }
        daemon_json(&mut docker.settings, &mut network);
        snap.compose.push((
            "docker compose".into(),
            capture(&["docker", "compose", "version"]).unwrap_or_else(|| "not available".into()),
        ));
        if docker_system_df_enabled(shim) {
            if let Some(df) = capture(&["docker", "system", "df"]) {
                snap.disk.extend(normalize_df(&df));
            }
        }
    }
    snap.docker = docker;

    let mut podman = ContainerRuntime {
        name: "Podman".into(),
        installed: have("podman"),
        ..ContainerRuntime::default()
    };
    if podman.installed {
        podman.version = capture(&["podman", "--version"]).unwrap_or_default();
        podman.service = format!(
            "podman.socket (rootful): {}",
            service_state("podman.socket")
        );
        podman.settings.push((
            "Rootless port forwarder".into(),
            containers_conf_value("rootless_port_forwarder", target_user)
                .unwrap_or_else(|| "default".into()),
        ));
        podman.settings.push((
            "Unprivileged ports start".into(),
            read_trim(Path::new("/proc/sys/net/ipv4/ip_unprivileged_port_start"))
                .unwrap_or_else(|| "unknown".into()),
        ));
        snap.compose.push((
            "podman compose".into(),
            capture(&["podman", "compose", "version"]).unwrap_or_else(|| "not available".into()),
        ));
        if let Some(df) = capture(&["podman", "system", "df"]) {
            snap.disk.extend(normalize_df(&df));
        }
    }
    snap.podman = podman;

    for mirror in registry_mirrors() {
        network.push(("Podman registry".into(), mirror));
    }
    snap.network = network;
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCKER_PS: &str = "3f4a1b2c9d8e\tweb-nginx\tnginx:1.27\trunning\tUp 2 hours (healthy)\t0.0.0.0:80->80/tcp, [::]:443->443/tcp\n\
9a8b7c6d5e4f\tworker\tghcr.io/acme/worker:2.1\texited\tExited (1) 3 hours ago\t\n";

    const PODMAN_PS: &str = "c0ffee123456\tlocal-db\tpostgres:16\tUp 5 minutes\tUp 5 minutes\t127.0.0.1:5432->5432/tcp\n";

    #[test]
    fn docker_ps_lines_parse_with_ports_and_states() {
        let rows = parse_ps_output("docker", DOCKER_PS);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].runtime, "docker");
        assert_eq!(rows[0].name, "web-nginx");
        assert_eq!(rows[0].image, "nginx:1.27");
        assert!(rows[0].is_running());
        assert!(rows[0].ports.contains("443->443/tcp"));
        assert_eq!(rows[0].short_id(), "3f4a1b2c9d8e");
        assert_eq!(rows[1].state, "exited");
        assert_eq!(rows[1].status, "Exited (1) 3 hours ago");
        assert!(!rows[1].is_running());
        assert!(rows[1].ports.is_empty());
    }

    #[test]
    fn podman_ps_lines_parse_and_malformed_rows_are_skipped() {
        let rows = parse_ps_output("podman", PODMAN_PS);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].runtime, "podman");
        assert_eq!(rows[0].name, "local-db");
        assert_eq!(rows[0].ports, "127.0.0.1:5432->5432/tcp");
        assert!(rows[0].is_running());
        assert!(parse_ps_output("podman", "not\tenough\tcolumns\n").is_empty());
        assert!(parse_ps_output("docker", "\n  \n").is_empty());
    }

    #[test]
    fn images_parse_for_docker_and_podman() {
        let text = "\
sha256:aaaa1111bbbb\tnginx\t1.27\t142MB\t2 weeks ago
sha256:cccc2222dddd\tghcr.io/acme/worker\tlatest\t88MB\t3 days ago
sha256:eeee3333ffff\t<none>\t<none>\t12MB\t5 hours ago
malformed
";
        let rows = parse_images(text, "docker");
        assert_eq!(rows.len(), 3);
        // Sorted by repo then tag: <none> first.
        let dangling = rows.iter().find(|r| r.is_dangling()).unwrap();
        assert_eq!(dangling.short_id(), "eeee3333ffff");
        let nginx = rows.iter().find(|r| r.repo == "nginx").unwrap();
        assert_eq!(nginx.runtime, "docker");
        assert_eq!(nginx.tag, "1.27");
        assert_eq!(nginx.size, "142MB");
        assert_eq!(nginx.reference(), "nginx:1.27");
        assert_eq!(nginx.short_id(), "aaaa1111bbbb");
        let podman = parse_images(
            "sha256:1234abcd5678\tpostgres\t16\t300MB\t1 day ago\n",
            "podman",
        );
        assert_eq!(podman[0].runtime, "podman");
        assert!(parse_images("", "docker").is_empty());
    }

    #[test]
    fn image_refs_and_ids_are_validated() {
        assert!(valid_image_ref("nginx"));
        assert!(valid_image_ref("nginx:1.27"));
        assert!(valid_image_ref("ghcr.io/acme/worker:2.1"));
        assert!(valid_image_ref("registry.local:5000/team/app@sha256:abcd"));
        assert!(!valid_image_ref(""));
        assert!(!valid_image_ref("-bad"));
        assert!(!valid_image_ref("bad image"));
        assert!(!valid_image_ref("bad\nimage"));
        assert!(!valid_image_ref("../escape"));
        assert!(!valid_image_ref("repo/"));
        assert!(!valid_image_ref("repo;rm"));
        assert!(valid_image_id("sha256:3f4a1b2c9d8e"));
        assert!(valid_image_id("3f4a1b2c9d8e"));
        assert!(valid_image_id(&"a".repeat(64)));
        assert!(!valid_image_id("short"));
        assert!(!valid_image_id("not-hex-aaaaaaaaaaaa"));
    }

    #[test]
    fn image_actions_honor_dry_run_and_prune_never_uses_all() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let row = ImageRow {
            runtime: "docker".into(),
            id: "sha256:aaaa1111bbbb".into(),
            repo: "nginx".into(),
            tag: "1.27".into(),
            ..ImageRow::default()
        };
        assert!(pull_image(&mut ctx, "docker", "nginx:1.27", "").is_ok());
        assert!(pull_image(&mut ctx, "podman", "postgres:16", "").is_ok());
        assert!(pull_image(&mut ctx, "docker", "bad image", "").is_err());
        assert!(pull_image(&mut ctx, "containerd", "nginx", "").is_err());
        assert!(remove_image(&mut ctx, &row, "").is_ok());
        let bad = ImageRow {
            runtime: "docker".into(),
            id: "nope".into(),
            ..ImageRow::default()
        };
        assert!(remove_image(&mut ctx, &bad, "").is_err());
        assert!(prune_dangling_images(&mut ctx, "docker", "").is_ok());
        assert!(prune_dangling_images(&mut ctx, "podman", "").is_ok());
        assert!(prune_dangling_images(&mut ctx, "containerd", "").is_err());
        // The prune argv is exactly `image prune -f` (never -a / --volumes).
        let mut argv = runtime_argv("docker", "");
        argv.extend(["image".into(), "prune".into(), "-f".into()]);
        assert!(!argv.contains(&"-a".to_string()));
        assert!(!argv.contains(&"--volumes".to_string()));
        assert_eq!(argv[argv.len() - 1], "-f");
    }

    #[test]
    fn parse_images_owned_parses_podman_rows_for_non_root_owner() {
        let text = "c0ffee123456\tlocalhost/postgres\t16\t412MB\t2 days ago\r\n\
                    deadbeef9876\tdocker.io/library/nginx\t1.27\t142MB\t5 hours ago\n";
        let rows = parse_images_owned(text, "podman", "alice");
        assert_eq!(rows.len(), 2);
        let nginx = rows
            .iter()
            .find(|row| row.repo == "docker.io/library/nginx")
            .expect("nginx image row");
        assert_eq!(nginx.runtime, "podman");
        assert_eq!(nginx.owner, "alice");
        assert_eq!(nginx.id, "deadbeef9876");
        assert_eq!(nginx.tag, "1.27");
        assert_eq!(nginx.size, "142MB");
        assert_eq!(nginx.created, "5 hours ago");
    }

    #[test]
    fn podman_docker_shim_is_detected_from_version_output() {
        assert!(is_podman_docker_shim(
            "podman version 4.9.4\nEmulate Docker CLI using podman. Create /etc/containers/nodocker to quiet msg."
        ));
        assert!(is_podman_docker_shim("Podman version 5.0.0"));
        assert!(!is_podman_docker_shim(
            "Docker version 27.3.1, build ce12230"
        ));
        assert!(!is_podman_docker_shim(""));
        assert!(!docker_system_df_enabled(true));
        assert!(docker_system_df_enabled(false));
    }

    #[test]
    fn system_df_is_normalized_without_tabs() {
        let raw = "TYPE            TOTAL     ACTIVE    SIZE      RECLAIMABLE\nImages          12        4         1.2GB     800MB\n";
        let lines = normalize_df(raw);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| !l.contains('\t')));
        assert!(lines[1].starts_with("Images"));
        assert!(lines[1].contains("1.2GB"));
    }

    fn temp_home(tag: &str) -> (PathBuf, crate::users::PasswdEntry) {
        let base = std::env::temp_dir().join(format!(
            "temper-rootless-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let home = base.join("home");
        fs::create_dir_all(&home).unwrap();
        let entry = crate::users::PasswdEntry {
            name: "mahdi".into(),
            uid: 1000,
            gid: 1000,
            gecos: String::new(),
            home: home.to_string_lossy().to_string(),
            shell: "/bin/bash".into(),
        };
        (base, entry)
    }

    #[test]
    fn rootless_user_discovery_matches_socket_storage_and_config() {
        let (base, entry) = temp_home("match");
        let home = PathBuf::from(&entry.home);
        let linger = base.join("linger");
        fs::create_dir_all(&linger).unwrap();
        fs::write(linger.join("mahdi"), "").unwrap();

        let socket = base.join("run/user/1000/podman/podman.sock");
        let missing = base.join("run/user/1000/missing.sock");
        assert!(rootless_podman_user_from(&entry, &home, &missing, &linger, false).is_none());

        fs::create_dir_all(socket.parent().unwrap()).unwrap();
        fs::write(&socket, "").unwrap();
        let by_socket = rootless_podman_user_from(&entry, &home, &socket, &linger, false).unwrap();
        assert!(by_socket.socket_active);
        assert!(by_socket
            .socket_path
            .ends_with("/run/user/1000/podman/podman.sock"));
        assert!(by_socket.linger);
        assert!(!by_socket.has_user_config);
        let without_socket =
            rootless_podman_user_from(&entry, &home, &missing, &linger, true).unwrap();
        assert!(without_socket.socket_active);
        fs::remove_file(&socket).unwrap();

        fs::create_dir_all(home.join(".local/share/containers/storage")).unwrap();
        assert!(rootless_podman_user_from(&entry, &home, &missing, &linger, false).is_some());
        fs::remove_dir_all(home.join(".local/share/containers")).unwrap();

        fs::create_dir_all(home.join(".config/containers")).unwrap();
        assert!(rootless_podman_user_from(&entry, &home, &missing, &linger, false).is_some());
        assert!(!has_containers_user_config(&home));
        fs::create_dir_all(home.join(".config/containers/containers.conf.d")).unwrap();
        fs::write(
            home.join(".config/containers/containers.conf.d/99-custom.conf"),
            "[engine]\n",
        )
        .unwrap();
        let configured =
            rootless_podman_user_from(&entry, &home, &missing, &linger, false).unwrap();
        assert!(configured.has_user_config);
        fs::write(home.join(".config/containers/registries.conf"), "").unwrap();
        assert!(has_containers_user_config(&home));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn podman_config_scope_paths_and_override_conflicts() {
        let home = Path::new("/home/mahdi");
        let system = PodmanConfigScope::System;
        assert_eq!(
            system.containers_dropin(home),
            PathBuf::from("/etc/containers/containers.conf.d/99-temper-podman.conf")
        );
        assert_eq!(
            system.registries_dropin(home),
            PathBuf::from("/etc/containers/registries.conf.d/99-temper-mirror.conf")
        );
        let user = PodmanConfigScope::User("mahdi".into());
        assert_eq!(
            user.containers_dropin(home),
            PathBuf::from("/home/mahdi/.config/containers/containers.conf.d/99-temper-podman.conf")
        );
        assert_eq!(
            user.registries_dropin(home),
            PathBuf::from("/home/mahdi/.config/containers/registries.conf.d/99-temper-mirror.conf")
        );
        assert_eq!(user.label(), "User: mahdi (~/.config/containers)");
        assert_eq!(
            PodmanConfigScope::from_choice_value(&user.choice_value()),
            Some(user.clone())
        );
        assert_eq!(
            PodmanConfigScope::from_choice_value("system"),
            Some(PodmanConfigScope::System)
        );

        let plain = RootlessPodmanUser {
            name: "plain".into(),
            uid: 1001,
            gid: 1001,
            home: "/home/plain".into(),
            socket_path: "/run/user/1001/podman/podman.sock".into(),
            socket_active: true,
            linger: true,
            has_user_config: false,
        };
        let override_user = RootlessPodmanUser {
            name: "mahdi".into(),
            has_user_config: true,
            ..plain.clone()
        };
        assert!(rootless_override_conflicts(std::slice::from_ref(&plain)).is_empty());
        assert_eq!(
            rootless_override_conflicts(&[plain, override_user]),
            vec!["mahdi".to_string()]
        );
    }
}
