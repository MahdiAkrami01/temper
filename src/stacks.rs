// SPDX-License-Identifier: AGPL-3.0-or-later

//! Compose stack discovery and safe lifecycle actions.

use crate::audit;
use crate::containers::{
    discover_rootless_podman_users, is_podman_docker_shim, rootless_argv, rootless_command,
    rootless_user_for_name, RootlessPodmanUser,
};
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const COMPOSE_FILES: &[&str] = &[
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    pub name: String,
    pub dir: PathBuf,
    pub compose_file: PathBuf,
    pub runtime: String,
    pub owner: String,
    pub status: String,
    pub services: Vec<String>,
    pub env_exists: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackAction {
    Up,
    Stop,
    Restart,
    Pull,
    Down,
    Logs,
}

impl StackAction {
    pub fn label(self) -> &'static str {
        match self {
            StackAction::Up => "Up",
            StackAction::Stop => "Stop",
            StackAction::Restart => "Restart",
            StackAction::Pull => "Pull",
            StackAction::Down => "Down (keep volumes)",
            StackAction::Logs => "Logs",
        }
    }

    /// Arguments passed to the compose CLI. `down` deliberately never gets
    /// `-v`/`--volumes`: named volumes must survive.
    pub fn args(self) -> &'static [&'static str] {
        match self {
            StackAction::Up => &["up", "-d"],
            StackAction::Stop => &["stop"],
            StackAction::Restart => &["restart"],
            StackAction::Pull => &["pull"],
            StackAction::Down => &["down"],
            StackAction::Logs => &["logs", "--tail", "200", "--no-color"],
        }
    }
}

fn status_word(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return "unknown".into();
    }
    if raw.contains("running") && raw.contains("exited") {
        return "partial".into();
    }
    raw.split('(').next().unwrap_or(raw).trim().to_string()
}

/// Parse `compose ls --all --format json`.
pub fn parse_compose_ls(text: &str, runtime: &str) -> Vec<Stack> {
    parse_compose_ls_owned(text, runtime, "root")
}

pub fn parse_compose_ls_owned(text: &str, runtime: &str, owner: &str) -> Vec<Stack> {
    let Ok(value) = serde_json::from_str::<Value>(text.trim()) else {
        return Vec::new();
    };
    let rows = match value {
        Value::Array(rows) => rows,
        Value::Object(_) => vec![value],
        _ => return Vec::new(),
    };
    rows.into_iter()
        .filter_map(|row| {
            let name = row.get("Name").and_then(Value::as_str)?.to_string();
            let files = row.get("ConfigFiles").and_then(Value::as_str).unwrap_or("");
            let compose_file = PathBuf::from(files.split(',').next().unwrap_or("").trim());
            let dir = compose_file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            Some(Stack {
                env_exists: dir.join(".env").is_file(),
                name,
                dir,
                compose_file,
                runtime: runtime.to_string(),
                owner: owner.to_string(),
                status: status_word(row.get("Status").and_then(Value::as_str).unwrap_or("")),
                services: Vec::new(),
            })
        })
        .collect()
}

/// Parse the plain table printed by `compose ls --all` when JSON is not
/// supported (`NAME STATUS CONFIG FILES`).
pub fn parse_compose_ls_text(text: &str, runtime: &str, owner: &str) -> Vec<Stack> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 || cols[0].eq_ignore_ascii_case("NAME") {
            continue;
        }
        let files = cols[cols.len() - 1];
        if !(files.contains('/') || files.ends_with(".yaml") || files.ends_with(".yml")) {
            continue;
        }
        let compose_file = PathBuf::from(files.split(',').next().unwrap_or("").trim());
        if compose_file.as_os_str().is_empty() {
            continue;
        }
        let dir = compose_file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        out.push(Stack {
            env_exists: dir.join(".env").is_file(),
            name: cols[0].to_string(),
            dir,
            compose_file,
            runtime: runtime.to_string(),
            owner: owner.to_string(),
            status: status_word(&cols[1..cols.len() - 1].join(" ")),
            services: Vec::new(),
        });
    }
    out
}

fn row_labels(row: &Value) -> Vec<(String, String)> {
    match row.get("Labels") {
        Some(Value::Object(map)) => map
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .filter_map(|pair| pair.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|item| item.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Recover compose stacks from `podman ps -a --format json` labels so stacks
/// in arbitrary directories are not missed when `compose ls` is incomplete.
pub fn parse_podman_ps_labels(text: &str, runtime: &str, owner: &str) -> Vec<Stack> {
    let mut rows: Vec<Value> = Vec::new();
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text.trim()) {
        rows = items;
    } else {
        for line in text.lines() {
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                rows.push(value);
            }
        }
    }
    let mut out = Vec::new();
    for row in rows {
        let labels = row_labels(&row);
        let find = |key: &str| -> Option<String> {
            labels
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let working_dir = find("com.docker.compose.project.working_dir");
        let config_files = find("com.docker.compose.project.config_files");
        let compose_file = if let Some(files) = config_files {
            let first = files.split(',').next().unwrap_or("").trim();
            if first.is_empty() {
                continue;
            }
            let path = PathBuf::from(first);
            if path.is_absolute() {
                path
            } else if let Some(dir) = &working_dir {
                PathBuf::from(dir).join(path)
            } else {
                path
            }
        } else if let Some(dir) = &working_dir {
            let dir = PathBuf::from(dir);
            match find_compose_file(&dir) {
                Some(file) => file,
                None => continue,
            }
        } else {
            continue;
        };
        let dir = compose_file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let name = find("com.docker.compose.project").unwrap_or_else(|| {
            dir.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "stack".into())
        });
        let state = row
            .get("State")
            .or_else(|| row.get("Status"))
            .and_then(Value::as_str)
            .unwrap_or("");
        out.push(Stack {
            env_exists: dir.join(".env").is_file(),
            name,
            dir,
            compose_file,
            runtime: runtime.to_string(),
            owner: owner.to_string(),
            status: status_word(state),
            services: Vec::new(),
        });
    }
    out
}

fn compose_key(stack: &Stack) -> PathBuf {
    fs::canonicalize(&stack.compose_file).unwrap_or_else(|_| stack.compose_file.clone())
}

/// Deduplicate stacks by canonical compose file path, keeping the first
/// (richest listing) entry.
pub fn dedupe_stacks(stacks: Vec<Stack>) -> Vec<Stack> {
    let mut seen = BTreeSet::new();
    stacks
        .into_iter()
        .filter(|stack| seen.insert(compose_key(stack)))
        .collect()
}

fn find_compose_file(dir: &Path) -> Option<PathBuf> {
    COMPOSE_FILES
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

fn scan_dir(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 || !root.is_dir() {
        return;
    }
    if let Some(file) = find_compose_file(root) {
        out.push(file);
        return;
    }
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_dir(&path, depth - 1, out);
        }
    }
}

/// Prefer docker compose, then podman compose, then the official compose binary.
pub fn compose_argv(runtime: &str, compose_file: &Path) -> Vec<String> {
    let file = compose_file.to_string_lossy().to_string();
    if runtime == "podman" {
        if have("podman") {
            return vec!["podman".into(), "compose".into(), "-f".into(), file];
        }
        if have("docker-compose") {
            return vec!["docker-compose".into(), "-f".into(), file];
        }
        return vec!["podman".into(), "compose".into(), "-f".into(), file];
    }
    if have("docker") {
        vec!["docker".into(), "compose".into(), "-f".into(), file]
    } else if have("docker-compose") {
        vec!["docker-compose".into(), "-f".into(), file]
    } else {
        vec!["docker".into(), "compose".into(), "-f".into(), file]
    }
}

fn parse_ps_json(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_service = |value: &Value| {
        if let Some(service) = value.get("Service").and_then(Value::as_str) {
            let state = value.get("State").and_then(Value::as_str).unwrap_or("");
            out.push(format!("{} ({})", service, state));
        }
    };
    if let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(text.trim()) {
        for row in rows {
            push_service(&row);
        }
        return out;
    }
    for line in text.lines() {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            push_service(&value);
        }
    }
    out
}

fn compose_command_for(runtime: &str, owner: &str, compose_file: &Path, args: &[&str]) -> Command {
    let owner = owner.trim();
    if runtime == "podman" && !owner.is_empty() && owner != "root" {
        if let Some(user) = rootless_user_for_name(owner) {
            let file = compose_file.to_string_lossy().to_string();
            let mut full: Vec<String> = vec!["compose".into(), "-f".into(), file];
            full.extend(args.iter().map(|a| (*a).to_string()));
            let refs: Vec<&str> = full.iter().map(String::as_str).collect();
            return rootless_command(&user, "podman", &refs);
        }
    }
    let argv = compose_argv(runtime, compose_file);
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.args(args);
    cmd
}

fn compose_argv_for_stack(stack: &Stack, args: &[&str]) -> Vec<String> {
    let owner = stack.owner.trim();
    if stack.runtime == "podman" && !owner.is_empty() && owner != "root" {
        if let Some(user) = rootless_user_for_name(owner) {
            let file = stack.compose_file.to_string_lossy().to_string();
            let mut full: Vec<String> = vec!["compose".into(), "-f".into(), file];
            full.extend(args.iter().map(|a| (*a).to_string()));
            let refs: Vec<&str> = full.iter().map(String::as_str).collect();
            return rootless_argv(&user, "podman", &refs);
        }
    }
    let mut argv = compose_argv(&stack.runtime, &stack.compose_file);
    argv.extend(args.iter().map(|a| (*a).to_string()));
    argv
}

fn stack_details(stack: &mut Stack) {
    let out = compose_command_for(
        &stack.runtime,
        &stack.owner,
        &stack.compose_file,
        &["ps", "--format", "json"],
    )
    .output();
    if let Ok(out) = out {
        if out.status.success() {
            let services = parse_ps_json(&String::from_utf8_lossy(&out.stdout));
            if !services.is_empty() {
                stack.services = services;
                if stack.status == "unknown" || stack.status == "stopped" {
                    stack.status = "running".into();
                }
            }
        }
    }
}

fn query_compose_ls(user: Option<&RootlessPodmanUser>, runtime: &str, owner: &str) -> Vec<Stack> {
    let run = |args: &[&str]| -> Option<String> {
        let out = if let Some(user) = user {
            rootless_command(user, "podman", args).output().ok()?
        } else {
            Command::new(runtime).args(args).output().ok()?
        };
        if out.status.success() {
            Some(String::from_utf8_lossy(&out.stdout).to_string())
        } else {
            None
        }
    };
    if let Some(text) = run(&["compose", "ls", "--all", "--format", "json"]) {
        let parsed = if owner == "root" {
            parse_compose_ls(&text, runtime)
        } else {
            parse_compose_ls_owned(&text, runtime, owner)
        };
        if !parsed.is_empty() {
            return parsed;
        }
    }
    if let Some(text) = run(&["compose", "ls", "--all"]) {
        return parse_compose_ls_text(&text, runtime, owner);
    }
    Vec::new()
}

fn push_scan_stack(out: &mut Vec<Stack>, file: PathBuf, runtime: &str, owner: &str) {
    let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "stack".into());
    out.push(Stack {
        env_exists: dir.join(".env").is_file(),
        name,
        dir,
        compose_file: file,
        runtime: runtime.to_string(),
        owner: owner.to_string(),
        status: "stopped".into(),
        services: Vec::new(),
    });
}

/// Discover stacks from rootful Docker/Podman, every discovered rootless
/// Podman user, compose listings, `podman ps` labels and common directories.
/// Runs subprocesses, so the TUI calls it on a worker thread.
pub fn discover_stacks(target_user: &str) -> Vec<Stack> {
    let mut stacks: Vec<Stack> = Vec::new();
    let docker_available = have("docker");
    let docker_shim = docker_available
        && Command::new("docker")
            .arg("--version")
            .output()
            .ok()
            .map(|o| is_podman_docker_shim(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or(false);
    let rootful_docker = docker_available && !docker_shim;
    if rootful_docker {
        stacks.extend(query_compose_ls(None, "docker", "root"));
    }
    if have("podman") {
        stacks.extend(query_compose_ls(None, "podman", "root"));
    }

    let default_runtime = if rootful_docker { "docker" } else { "podman" };
    let root_roots = vec![
        PathBuf::from("/opt/stacks"),
        PathBuf::from("/srv"),
        PathBuf::from("/opt/docker"),
        PathBuf::from("/root/stacks"),
    ];
    let mut found: Vec<PathBuf> = Vec::new();
    for root in &root_roots {
        scan_dir(root, 2, &mut found);
    }
    let mut scanned: Vec<Stack> = Vec::new();
    for file in found {
        push_scan_stack(&mut scanned, file, default_runtime, "root");
    }

    let rootless_users = discover_rootless_podman_users(target_user);
    let target = crate::sys::TargetUser::resolve(target_user);
    if !target.is_root
        && !target.name.trim().is_empty()
        && !rootless_users.iter().any(|u| u.name == target.name)
    {
        let home_stacks = target.home.join("stacks");
        let mut user_found = Vec::new();
        scan_dir(&home_stacks, 2, &mut user_found);
        for file in user_found {
            push_scan_stack(&mut scanned, file, "podman", &target.name);
        }
    }
    for user in &rootless_users {
        let home = PathBuf::from(&user.home);
        let mut user_found = Vec::new();
        for sub in ["apps", "stacks", "compose", "docker"] {
            scan_dir(&home.join(sub), 3, &mut user_found);
        }
        for file in user_found {
            push_scan_stack(&mut scanned, file, "podman", &user.name);
        }
        stacks.extend(query_compose_ls(Some(user), "podman", &user.name));
        if let Ok(out) =
            rootless_command(user, "podman", &["ps", "-a", "--format", "json"]).output()
        {
            if out.status.success() {
                stacks.extend(parse_podman_ps_labels(
                    &String::from_utf8_lossy(&out.stdout),
                    "podman",
                    &user.name,
                ));
            }
        }
    }
    stacks.extend(scanned);
    let mut stacks = dedupe_stacks(stacks);
    for stack in &mut stacks {
        stack.env_exists = stack.dir.join(".env").is_file();
        stack_details(stack);
    }
    stacks.sort_by(|a, b| a.name.cmp(&b.name).then(a.owner.cmp(&b.owner)));
    stacks
}

pub fn run_action(ctx: &mut Ctx, stack: &Stack, action: StackAction) -> Result<String> {
    let argv = compose_argv_for_stack(stack, action.args());
    let desc = format!("{} stack {}", action.label(), stack.name);
    let result = ctx.run_cmd(&desc, &argv);
    audit::append(
        "stacks",
        format!("{:?}", action).to_ascii_lowercase(),
        &stack.name,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result.map(|_| format!("{}: {} ok", stack.name, action.label()))
}

pub fn capture_logs(ctx: &mut Ctx, stack: &Stack) -> Result<String> {
    let log_args = ["logs", "--tail", "200", "--no-color"];
    let argv = compose_argv_for_stack(stack, &log_args);
    if ctx.dry_run {
        return Ok(format!("[dry-run] would run {}", argv.join(" ")));
    }
    let out = compose_command_for(&stack.runtime, &stack.owner, &stack.compose_file, &log_args)
        .output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    if text.trim().is_empty() {
        text = "(no stack logs)".into();
    }
    Ok(text)
}

pub fn read_env(stack: &Stack) -> String {
    fs::read_to_string(stack.dir.join(".env")).unwrap_or_default()
}

/// Atomic `.env` write: temp file in the same directory, mode 0600, original
/// ownership preserved (or the supplied stack owner), then rename. Contents
/// are never logged.
pub fn write_env_atomic(path: &Path, content: &str) -> Result<()> {
    write_env_atomic_owned(path, content, None)
}

fn write_env_atomic_owned(path: &Path, content: &str, owner: Option<(u32, u32)>) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".env.tmp.{}", std::process::id()));
    fs::write(&tmp, content)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    if let Some((uid, gid)) = owner {
        let c_path = std::ffi::CString::new(tmp.to_string_lossy().as_bytes())?;
        unsafe {
            libc::chown(c_path.as_ptr(), uid, gid);
        }
    } else if let Ok(meta) = fs::metadata(path) {
        use std::os::unix::fs::MetadataExt;
        let c_path = std::ffi::CString::new(tmp.to_string_lossy().as_bytes())?;
        unsafe {
            libc::chown(c_path.as_ptr(), meta.uid(), meta.gid());
        }
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn write_env(ctx: &mut Ctx, stack: &Stack, content: &str) -> Result<()> {
    let path = stack.dir.join(".env");
    let owner = if stack.owner.trim().is_empty() || stack.owner.trim() == "root" {
        None
    } else {
        rootless_user_for_name(&stack.owner).map(|u| (u.uid, u.gid))
    };
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would write {} (mode 0600{}) from the editor",
            path.display(),
            owner
                .map(|(uid, gid)| format!(", owner {}:{}", uid, gid))
                .unwrap_or_default()
        ));
        return Ok(());
    }
    if let Some(owner) = owner {
        write_env_atomic_owned(&path, content, Some(owner))?;
    } else {
        write_env_atomic(&path, content)?;
    }
    ctx.log.ok(&format!("Updated {}", path.display()));
    audit::append("stacks", "edit-env", &stack.name, true, "updated");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_ls_json_is_parsed() {
        let text = r#"[{"Name":"web","Status":"running(2)","ConfigFiles":"/opt/stacks/web/compose.yaml"},{"Name":"db","Status":"exited(1)","ConfigFiles":"/srv/db/docker-compose.yml"}]"#;
        let stacks = parse_compose_ls(text, "docker");
        assert_eq!(stacks.len(), 2);
        assert_eq!(stacks[0].name, "web");
        assert_eq!(stacks[0].owner, "root");
        assert_eq!(stacks[0].status, "running");
        assert_eq!(stacks[1].dir, PathBuf::from("/srv/db"));
        assert!(parse_compose_ls("not json", "docker").is_empty());
    }

    #[test]
    fn podman_compose_ls_json_and_text_fallback_tag_owner_and_dedupe() {
        let json = r#"[
            {"Name":"haproxy","Status":"running(1)","ConfigFiles":"/home/mahdi/apps/haproxy/compose.yaml"},
            {"Name":"sniproxy","Status":"exited(0)","ConfigFiles":"/home/mahdi/apps/sniproxy/compose.yaml"},
            {"Name":"xray","Status":"running(2)","ConfigFiles":"/home/mahdi/apps/xray/compose.yaml"}
        ]"#;
        let parsed = parse_compose_ls_owned(json, "podman", "mahdi");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].owner, "mahdi");
        assert_eq!(parsed[0].runtime, "podman");
        assert_eq!(
            parsed[0].compose_file,
            PathBuf::from("/home/mahdi/apps/haproxy/compose.yaml")
        );
        assert_eq!(parsed[0].status, "running");
        assert_eq!(parsed[1].status, "exited");
        assert_eq!(parsed[2].dir, PathBuf::from("/home/mahdi/apps/xray"));

        let text = "\
NAME       STATUS       CONFIG FILES
haproxy    running(1)   /home/mahdi/apps/haproxy/compose.yaml
sniproxy   exited(0)    /home/mahdi/apps/sniproxy/compose.yaml
xray       running(1)   /home/mahdi/apps/xray/compose.yaml
";
        let fallback = parse_compose_ls_text(text, "podman", "mahdi");
        assert_eq!(fallback.len(), 3);
        assert_eq!(fallback[0].name, "haproxy");
        assert_eq!(fallback[0].owner, "mahdi");
        assert_eq!(fallback[0].status, "running");
        assert_eq!(
            fallback[1].compose_file,
            PathBuf::from("/home/mahdi/apps/sniproxy/compose.yaml")
        );
        assert_eq!(fallback[2].dir, PathBuf::from("/home/mahdi/apps/xray"));

        let labels = r#"[
            {"Names":["haproxy"],"State":"running","Labels":{"com.docker.compose.project":"haproxy","com.docker.compose.project.config_files":"/home/mahdi/apps/haproxy/compose.yaml"}},
            {"Names":["xray"],"State":"running","Labels":{"com.docker.compose.project":"xray","com.docker.compose.project.config_files":"/home/mahdi/apps/xray/compose.yaml"}}
        ]"#;
        let from_labels = parse_podman_ps_labels(labels, "podman", "mahdi");
        assert_eq!(from_labels.len(), 2);
        assert_eq!(from_labels[0].owner, "mahdi");
        assert_eq!(from_labels[0].name, "haproxy");
        assert_eq!(from_labels[1].name, "xray");

        let mut combined = parsed;
        combined.extend(fallback);
        combined.extend(from_labels);
        let deduped = dedupe_stacks(combined);
        assert_eq!(deduped.len(), 3);
        let names: BTreeSet<String> = deduped.iter().map(|s| s.name.clone()).collect();
        assert_eq!(
            names,
            ["haproxy", "sniproxy", "xray"]
                .into_iter()
                .map(str::to_string)
                .collect()
        );
    }

    #[test]
    fn compose_file_discovery_prefers_known_names() {
        let dir = std::env::temp_dir().join(format!("temper-stack-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("web")).unwrap();
        fs::write(dir.join("web/compose.yaml"), "services: {}\n").unwrap();
        let mut out = Vec::new();
        scan_dir(&dir, 2, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].ends_with("web/compose.yaml"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn down_never_removes_volumes() {
        for action in [
            StackAction::Up,
            StackAction::Stop,
            StackAction::Restart,
            StackAction::Pull,
            StackAction::Down,
            StackAction::Logs,
        ] {
            let args = action.args();
            assert!(!args.contains(&"-v"), "{:?}", action);
            assert!(!args.contains(&"--volumes"), "{:?}", action);
        }
        assert_eq!(StackAction::Down.args(), &["down"]);
    }

    #[test]
    fn env_write_is_atomic_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("temper-stack-env-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".env");
        fs::write(&path, "OLD=1\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        write_env_atomic(&path, "SECRET=value\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "SECRET=value\n");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!dir
            .join(format!(".env.tmp.{}", std::process::id()))
            .exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
