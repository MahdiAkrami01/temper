// SPDX-License-Identifier: AGPL-3.0-or-later

//! Compose stack discovery and safe lifecycle actions.

use crate::audit;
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
                status: status_word(row.get("Status").and_then(Value::as_str).unwrap_or("")),
                services: Vec::new(),
            })
        })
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

fn runtime_available(runtime: &str) -> bool {
    have(runtime)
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

fn stack_details(stack: &mut Stack) {
    let argv = compose_argv(&stack.runtime, &stack.compose_file);
    let out = Command::new(&argv[0])
        .args(&argv[1..])
        .args(["ps", "--format", "json"])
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

fn unique_dir(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// Discover stacks from compose listings plus common directories. Runs
/// subprocesses, so the TUI calls it on a worker thread.
pub fn discover_stacks(target_user: &str) -> Vec<Stack> {
    let mut stacks: Vec<Stack> = Vec::new();
    for runtime in ["docker", "podman"] {
        if !runtime_available(runtime) {
            continue;
        }
        let out = Command::new(runtime)
            .args(["compose", "ls", "--all", "--format", "json"])
            .output();
        if let Ok(out) = out {
            if out.status.success() {
                stacks.extend(parse_compose_ls(
                    &String::from_utf8_lossy(&out.stdout),
                    runtime,
                ));
            }
        }
    }
    let mut roots = vec![
        PathBuf::from("/opt/stacks"),
        PathBuf::from("/srv"),
        PathBuf::from("/opt/docker"),
        PathBuf::from("/root/stacks"),
    ];
    let target = crate::sys::TargetUser::resolve(target_user);
    if !target.is_root && !target.name.trim().is_empty() {
        let home_stacks = target.home.join("stacks");
        if !roots.contains(&home_stacks) {
            roots.push(home_stacks);
        }
    }
    let mut found: Vec<PathBuf> = Vec::new();
    for root in roots {
        scan_dir(&root, 2, &mut found);
    }
    let default_runtime = if runtime_available("docker") {
        "docker"
    } else {
        "podman"
    };
    for file in found {
        let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
        if stacks
            .iter()
            .any(|s| unique_dir(&s.dir) == unique_dir(&dir))
        {
            continue;
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "stack".into());
        stacks.push(Stack {
            env_exists: dir.join(".env").is_file(),
            name,
            compose_file: file,
            runtime: default_runtime.to_string(),
            status: "stopped".into(),
            services: Vec::new(),
            dir,
        });
    }
    // Deduplicate by canonical directory, keeping the richer listing entry.
    let mut seen = BTreeSet::new();
    stacks.retain(|s| seen.insert(unique_dir(&s.dir)));
    for stack in &mut stacks {
        stack.env_exists = stack.dir.join(".env").is_file();
        stack_details(stack);
    }
    stacks.sort_by(|a, b| a.name.cmp(&b.name));
    stacks
}

pub fn run_action(ctx: &mut Ctx, stack: &Stack, action: StackAction) -> Result<String> {
    let mut argv = compose_argv(&stack.runtime, &stack.compose_file);
    argv.extend(action.args().iter().map(|a| a.to_string()));
    let desc = format!("{} stack {}", action.label(), stack.name);
    let result = if stack.runtime == "podman" && !ctx.target_user().is_root {
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        ctx.run_as_target_user(&desc, &refs)
    } else {
        ctx.run_cmd(&desc, &argv)
    };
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
    let mut argv = compose_argv(&stack.runtime, &stack.compose_file);
    argv.extend(
        ["logs", "--tail", "200", "--no-color"]
            .iter()
            .map(|a| a.to_string()),
    );
    if ctx.dry_run {
        return Ok(format!("[dry-run] would run {}", argv.join(" ")));
    }
    let out = Command::new(&argv[0]).args(&argv[1..]).output()?;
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
/// ownership preserved, then rename. Contents are never logged.
pub fn write_env_atomic(path: &Path, content: &str) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".env.tmp.{}", std::process::id()));
    fs::write(&tmp, content)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    if let Ok(meta) = fs::metadata(path) {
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
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would write {} (mode 0600) from the editor",
            path.display()
        ));
        return Ok(());
    }
    write_env_atomic(&path, content)?;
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
        assert_eq!(stacks[0].status, "running");
        assert_eq!(stacks[1].dir, PathBuf::from("/srv/db"));
        assert!(parse_compose_ls("not json", "docker").is_empty());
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
