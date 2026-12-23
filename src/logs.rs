// SPDX-License-Identifier: AGPL-3.0-or-later

//! Structured parsing for SSH login records and on-demand system log reads.

use crate::sys::cmd::have;
use anyhow::Result;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginEvent {
    pub accepted: bool,
    pub user: String,
    pub source_ip: String,
    pub method: String,
    pub time: String,
}

/// Parse one syslog/journal line into a login event. Handles both `sshd` and
/// the Debian 13 / OpenSSH 9.8+ `sshd-session` prefixes.
pub fn parse_login_line(line: &str) -> Option<LoginEvent> {
    let (accepted, marker) = if let Some(idx) = line.find("Accepted ") {
        (true, idx + "Accepted ".len())
    } else {
        let idx = line.find("Failed ")?;
        (false, idx + "Failed ".len())
    };
    let method = line[marker..]
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    let after_for = line.split(" for ").nth(1)?;
    let mut user_part = after_for;
    if let Some(rest) = user_part.strip_prefix("invalid user ") {
        user_part = rest;
    }
    let user = user_part
        .split(" from ")
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let after_from = after_for.split(" from ").nth(1)?;
    let source_ip = after_from
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if user.is_empty() || source_ip.is_empty() {
        return None;
    }
    // Byte slicing here would panic when a multibyte UTF-8 character crosses
    // the 15-byte boundary; `get` returns None instead and we fall back.
    let time = if let Some(prefix) = line.get(..15) {
        prefix.trim().to_string()
    } else {
        line.split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ")
    };
    Some(LoginEvent {
        accepted,
        user,
        source_ip,
        method,
        time,
    })
}

pub fn parse_login_log(text: &str) -> Vec<LoginEvent> {
    text.lines().filter_map(parse_login_line).collect()
}

fn run(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn tail(path: &str, lines: usize) -> String {
    let text = fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

/// Read recent SSH login records from journald, falling back to the classic
/// auth log files on systems without a persistent journal.
pub fn read_ssh_logs() -> Vec<LoginEvent> {
    let mut text = run(
        "journalctl",
        &[
            "-u",
            "ssh",
            "-u",
            "sshd",
            "-u",
            "sshd-session",
            "--no-pager",
            "-n",
            "600",
            "-o",
            "short",
        ],
    );
    if text.trim().is_empty() {
        text = tail("/var/log/auth.log", 600);
    }
    if text.trim().is_empty() {
        text = tail("/var/log/secure", 600);
    }
    let mut rows = parse_login_log(&text);
    rows.reverse(); // newest first
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogPriority {
    Crit,
    Error,
    Warn,
    Notice,
    Info,
    Debug,
}

impl LogPriority {
    pub fn from_priority(value: &str) -> Self {
        match value.trim().parse::<u8>().unwrap_or(6) {
            0..=2 => LogPriority::Crit,
            3 => LogPriority::Error,
            4 => LogPriority::Warn,
            5 => LogPriority::Notice,
            6 => LogPriority::Info,
            _ => LogPriority::Debug,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            LogPriority::Crit => "Crit",
            LogPriority::Error => "Error",
            LogPriority::Warn => "Warn",
            LogPriority::Notice => "Notice",
            LogPriority::Info => "Info",
            LogPriority::Debug => "Debug",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub timestamp: String,
    pub priority: LogPriority,
    pub service: String,
    pub message: String,
}

fn journal_timestamp(micros: i64) -> String {
    use chrono::TimeZone;
    let secs = micros.div_euclid(1_000_000);
    chrono::Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn journal_message(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(items) => {
            let bytes: Vec<u8> = items
                .iter()
                .filter_map(|v| v.as_u64().map(|n| n as u8))
                .collect();
            Some(String::from_utf8_lossy(&bytes).to_string())
        }
        _ => None,
    }
}

/// Parse one `journalctl -o json` line. Returns None for anything that is not
/// a journal record so callers can fall back to plain text.
pub fn parse_journal_json(line: &str) -> Option<LogEntry> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let message = journal_message(value.get("MESSAGE")?)?;
    let priority = LogPriority::from_priority(
        &value
            .get("PRIORITY")
            .map(|p| match p {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default(),
    );
    let service = value
        .get("_SYSTEMD_UNIT")
        .or_else(|| value.get("SYSLOG_IDENTIFIER"))
        .or_else(|| value.get("CONTAINER_NAME"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    let timestamp = value
        .get("__REALTIME_TIMESTAMP")
        .and_then(|t| match t {
            serde_json::Value::String(s) => s.parse::<i64>().ok(),
            serde_json::Value::Number(n) => n.as_i64(),
            _ => None,
        })
        .map(journal_timestamp)
        .unwrap_or_default();
    Some(LogEntry {
        timestamp,
        priority,
        service,
        message,
    })
}

pub fn parse_plain_entry(line: &str) -> LogEntry {
    let priority = if severity_matches(line, SeverityFilter::Error) {
        LogPriority::Error
    } else if severity_matches(line, SeverityFilter::Warn) {
        LogPriority::Warn
    } else {
        LogPriority::Info
    };
    LogEntry {
        timestamp: String::new(),
        priority,
        service: String::new(),
        message: line.to_string(),
    }
}

pub fn entries_from_lines(lines: &[String]) -> Vec<LogEntry> {
    lines
        .iter()
        .map(|line| parse_journal_json(line).unwrap_or_else(|| parse_plain_entry(line)))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeverityFilter {
    All,
    Warn,
    Error,
}

impl SeverityFilter {
    pub fn label(self) -> &'static str {
        match self {
            SeverityFilter::All => "All",
            SeverityFilter::Warn => "Warn+",
            SeverityFilter::Error => "Error+",
        }
    }
    pub fn next(self) -> Self {
        match self {
            SeverityFilter::All => SeverityFilter::Warn,
            SeverityFilter::Warn => SeverityFilter::Error,
            SeverityFilter::Error => SeverityFilter::All,
        }
    }
    pub fn priority(self) -> Option<&'static str> {
        match self {
            SeverityFilter::All => None,
            SeverityFilter::Warn => Some("4"),
            SeverityFilter::Error => Some("3"),
        }
    }
}

/// True when a free-form line looks at least as severe as `filter`.
pub fn severity_matches(line: &str, filter: SeverityFilter) -> bool {
    let lower = line.to_ascii_lowercase();
    let is_err = ["error", "fail", "panic", "crit", "emerg", "alert"]
        .iter()
        .any(|needle| lower.contains(needle));
    let is_warn = is_err || lower.contains("warn");
    match filter {
        SeverityFilter::All => true,
        SeverityFilter::Warn => is_warn,
        SeverityFilter::Error => is_err,
    }
}

pub fn filter_lines(lines: Vec<String>, severity: SeverityFilter, search: &str) -> Vec<String> {
    let query = search.trim().to_ascii_lowercase();
    lines
        .into_iter()
        .filter(|line| severity_matches(line, severity))
        .filter(|line| query.is_empty() || line.to_ascii_lowercase().contains(&query))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogCategory {
    Priority,
    Service,
    Container,
    System,
}

impl LogCategory {
    pub fn label(self) -> &'static str {
        match self {
            LogCategory::Priority => "PRIORITY",
            LogCategory::Service => "SERVICES",
            LogCategory::Container => "CONTAINERS",
            LogCategory::System => "SYSTEM",
        }
    }
    fn order(self) -> u8 {
        match self {
            LogCategory::Priority => 0,
            LogCategory::Service => 1,
            LogCategory::Container => 2,
            LogCategory::System => 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogTarget {
    Journal { units: Vec<String>, kernel: bool },
    Files(Vec<String>),
    Container { runtime: String, name: String },
}

/// One selectable log source in the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSource {
    pub id: String,
    pub title: String,
    pub category: LogCategory,
    pub target: LogTarget,
    pub failed: bool,
    pub detail: String,
}

impl LogSource {
    pub fn is_journal(&self) -> bool {
        matches!(self.target, LogTarget::Journal { .. })
    }
}

fn source(
    id: &str,
    title: impl Into<String>,
    category: LogCategory,
    target: LogTarget,
) -> LogSource {
    LogSource {
        id: id.to_string(),
        title: title.into(),
        category,
        target,
        failed: false,
        detail: String::new(),
    }
}

fn priority_sources() -> Vec<LogSource> {
    vec![
        source(
            "ssh-auth",
            "SSH & Auth",
            LogCategory::Priority,
            LogTarget::Journal {
                units: vec!["ssh".into(), "sshd".into(), "sshd-session".into()],
                kernel: false,
            },
        ),
        source(
            "kernel",
            "Kernel & OOM",
            LogCategory::Priority,
            LogTarget::Journal {
                units: Vec::new(),
                kernel: true,
            },
        ),
        source(
            "firewall",
            "Firewall & Fail2ban",
            LogCategory::Priority,
            LogTarget::Journal {
                units: vec!["ufw".into(), "firewalld".into(), "fail2ban".into()],
                kernel: false,
            },
        ),
        source(
            "temper-audit",
            "temper & Audit",
            LogCategory::Priority,
            LogTarget::Files(vec![
                "/var/log/temper.log".into(),
                "/var/lib/temper/audit.jsonl".into(),
            ]),
        ),
    ]
}

const COMMON_SERVICES: &[&str] = &[
    "nginx",
    "caddy",
    "apache2",
    "httpd",
    "postgresql",
    "mariadb",
    "mysqld",
    "redis",
    "redis-server",
    "docker",
    "podman",
    "cron",
    "crond",
];

fn service_rank(unit: &str, failed: bool) -> usize {
    if failed {
        return 0;
    }
    if let Some(pos) = COMMON_SERVICES
        .iter()
        .position(|common| unit.contains(common))
    {
        return 1 + pos;
    }
    100
}

fn service_sources() -> Vec<LogSource> {
    let out = Command::new("systemctl")
        .args(["list-units", "--type=service", "--no-legend", "--no-pager"])
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows: Vec<(usize, String, String, String)> = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let unit = cols[0].to_string();
        let active = cols[2].to_string();
        let sub = cols[3].to_string();
        let failed = active == "failed";
        rows.push((service_rank(&unit, failed), unit, active, sub));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter()
        .map(|(_, unit, active, sub)| LogSource {
            id: format!("unit:{}", unit),
            title: unit.clone(),
            category: LogCategory::Service,
            target: LogTarget::Journal {
                units: vec![unit],
                kernel: false,
            },
            failed: active == "failed",
            detail: format!("{} {}", active, sub),
        })
        .collect()
}

fn container_sources() -> Vec<LogSource> {
    let mut out = Vec::new();
    let docker_shim = crate::containers::docker_is_podman_shim();
    for runtime in ["docker", "podman"] {
        if runtime == "docker" && docker_shim {
            continue;
        }
        if !have(runtime) {
            continue;
        }
        let Ok(res) = Command::new(runtime)
            .args(["ps", "--format", "{{.Names}}"])
            .output()
        else {
            continue;
        };
        if !res.status.success() {
            continue;
        }
        for name in String::from_utf8_lossy(&res.stdout).lines() {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            out.push(source(
                &format!("{}:{}", runtime, name),
                format!("{}: {}", runtime, name),
                LogCategory::Container,
                LogTarget::Container {
                    runtime: runtime.to_string(),
                    name: name.to_string(),
                },
            ));
        }
    }
    out
}

/// Keep the browser's category order stable and testable.
pub fn ordered_sources(
    priority: Vec<LogSource>,
    services: Vec<LogSource>,
    containers: Vec<LogSource>,
    system: Option<LogSource>,
) -> Vec<LogSource> {
    let mut all = Vec::new();
    for group in [priority, services, containers] {
        all.extend(group);
    }
    if let Some(system) = system {
        all.push(system);
    }
    all.sort_by_key(|s| s.category.order());
    all
}

/// Discover every source. Runs subprocesses, so the TUI calls it on a worker.
pub fn discover_sources() -> Vec<LogSource> {
    let system = source(
        "journal-all",
        "System Journal (all)",
        LogCategory::System,
        LogTarget::Journal {
            units: Vec::new(),
            kernel: false,
        },
    );
    ordered_sources(
        priority_sources(),
        service_sources(),
        container_sources(),
        Some(system),
    )
}

fn read_file_tail(path: &str, lines: usize) -> Vec<String> {
    let text = fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].iter().map(|s| s.to_string()).collect()
}

fn run_lines(program: &str, args: &[&str]) -> Vec<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn journal_args(
    units: &[String],
    kernel: bool,
    follow: bool,
    severity: SeverityFilter,
) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if follow {
        args.extend(["-f".into(), "-n".into(), "100".into()]);
    } else {
        args.extend(["-n".into(), "300".into()]);
    }
    args.extend(["--no-pager".into(), "-o".into(), "json".into()]);
    if kernel {
        args.push("-k".into());
    }
    for unit in units {
        args.push("-u".into());
        args.push(unit.clone());
    }
    if let Some(prio) = severity.priority() {
        args.push("-p".into());
        args.push(prio.to_string());
    }
    args
}

pub fn read_source(source: &LogSource, severity: SeverityFilter) -> Vec<String> {
    let mut lines = match &source.target {
        LogTarget::Journal { units, kernel } => {
            let args = journal_args(units, *kernel, false, severity);
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let mut out = run_lines("journalctl", &refs);
            if out.is_empty() && source.id == "ssh-auth" {
                out = read_file_tail("/var/log/auth.log", 300);
                if out.is_empty() {
                    out = read_file_tail("/var/log/secure", 300);
                }
            }
            out
        }
        LogTarget::Files(paths) => {
            let mut out = Vec::new();
            for path in paths {
                for line in read_file_tail(path, 300) {
                    if paths.len() > 1 {
                        out.push(format!("{}: {}", path, line));
                    } else {
                        out.push(line);
                    }
                }
            }
            filter_lines(out, severity, "")
        }
        LogTarget::Container { runtime, name } => {
            let out = run_lines(runtime, &["logs", "--tail", "200", name]);
            filter_lines(out, severity, "")
        }
    };
    if lines.is_empty() {
        lines.push("(no log entries available)".to_string());
    }
    lines
}

/// RAII owner of a streaming log child. Drop kills AND waits, so no
/// `journalctl -f`, `tail -F` or `docker logs -f` can survive the app.
pub struct LiveFollowGuard {
    child: std::sync::Arc<std::sync::Mutex<Child>>,
    reader: Option<JoinHandle<()>>,
}

impl LiveFollowGuard {
    pub fn spawn(mut command: Command) -> Result<(Self, mpsc::Receiver<String>)> {
        command
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        let mut child = command.spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("child has no stdout"))?;
        let child = std::sync::Arc::new(std::sync::Mutex::new(child));
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(std::result::Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok((
            Self {
                child,
                reader: Some(reader),
            },
            rx,
        ))
    }
}

impl Drop for LiveFollowGuard {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub fn start_live(
    source: &LogSource,
    severity: SeverityFilter,
) -> Result<(LiveFollowGuard, mpsc::Receiver<String>)> {
    let command = match &source.target {
        LogTarget::Journal { units, kernel } => {
            let args = journal_args(units, *kernel, true, severity);
            let mut cmd = Command::new("journalctl");
            cmd.args(args);
            cmd
        }
        LogTarget::Files(paths) => {
            let mut cmd = Command::new("tail");
            cmd.args(["-n", "100", "-F"]);
            cmd.args(paths);
            cmd
        }
        LogTarget::Container { runtime, name } => {
            let mut cmd = Command::new(runtime);
            cmd.args(["logs", "-f", "--tail", "100", name]);
            cmd
        }
    };
    LiveFollowGuard::spawn(command)
}

#[allow(dead_code)]
pub fn filter_login<'a>(
    rows: &'a [LoginEvent],
    query: &str,
    only_failed: bool,
) -> Vec<&'a LoginEvent> {
    let q = query.trim().to_ascii_lowercase();
    rows.iter()
        .filter(|r| !only_failed || !r.accepted)
        .filter(|r| {
            q.is_empty()
                || r.user.to_ascii_lowercase().contains(&q)
                || r.source_ip.contains(&q)
                || r.method.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_accepted_and_failed_for_sshd_and_sshd_session() {
        let accepted = "Jan  2 10:00:00 host sshd-session[99]: Accepted publickey for root from 203.0.113.5 port 5555 ssh2: RSA SHA256:abc";
        let ev = parse_login_line(accepted).unwrap();
        assert!(ev.accepted);
        assert_eq!(ev.user, "root");
        assert_eq!(ev.source_ip, "203.0.113.5");
        assert_eq!(ev.method, "publickey");

        let failed = "Jan  2 10:00:01 host sshd[42]: Failed password for invalid user admin from 198.51.100.7 port 4444 ssh2";
        let ev = parse_login_line(failed).unwrap();
        assert!(!ev.accepted);
        assert_eq!(ev.user, "admin");
        assert_eq!(ev.source_ip, "198.51.100.7");
        assert_eq!(ev.method, "password");

        let failed2 = "Jan  2 10:00:02 host sshd-session[7]: Failed publickey for deploy from 2001:db8::1 port 22 ssh2";
        let ev = parse_login_line(failed2).unwrap();
        assert_eq!(ev.user, "deploy");
        assert_eq!(ev.source_ip, "2001:db8::1");
    }

    #[test]
    fn non_login_lines_are_ignored() {
        assert!(parse_login_line("Jan 1 host systemd[1]: Started session.").is_none());
        assert!(parse_login_line("Accepted garbage").is_none());
    }

    #[test]
    fn multibyte_prefix_never_panics() {
        // A hostile or unusual log line with a wide character inside the first
        // 15 bytes used to panic on a non-char-boundary slice.
        let line = "🅰🅱 Accepted publickey for root from 203.0.113.5 port 1 ssh2";
        let ev = parse_login_line(line).expect("login still parsed");
        assert_eq!(ev.user, "root");
        assert_eq!(ev.source_ip, "203.0.113.5");
        assert!(!ev.time.is_empty());
    }

    #[test]
    fn login_filter_works() {
        let rows = vec![
            LoginEvent {
                accepted: true,
                user: "root".into(),
                source_ip: "1.1.1.1".into(),
                method: "publickey".into(),
                time: "t".into(),
            },
            LoginEvent {
                accepted: false,
                user: "admin".into(),
                source_ip: "2.2.2.2".into(),
                method: "password".into(),
                time: "t".into(),
            },
        ];
        assert_eq!(filter_login(&rows, "", true).len(), 1);
        assert_eq!(filter_login(&rows, "root", false).len(), 1);
        assert_eq!(filter_login(&rows, "2.2.2", false)[0].user, "admin");
    }
    fn test_source(id: &str, category: LogCategory) -> LogSource {
        source(
            id,
            id.to_uppercase(),
            category,
            LogTarget::Journal {
                units: Vec::new(),
                kernel: false,
            },
        )
    }

    #[test]
    fn priority_sources_are_pinned_above_services_and_containers() {
        let ordered = ordered_sources(
            vec![test_source("auth", LogCategory::Priority)],
            vec![test_source("nginx", LogCategory::Service)],
            vec![test_source("docker:web", LogCategory::Container)],
            Some(test_source("journal", LogCategory::System)),
        );
        let ids: Vec<&str> = ordered.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["auth", "nginx", "docker:web", "journal"]);
    }

    #[test]
    fn severity_and_search_filters_narrow_lines() {
        let lines = vec![
            "all good".to_string(),
            "warning here".to_string(),
            "ERROR boom".to_string(),
        ];
        assert_eq!(
            filter_lines(lines.clone(), SeverityFilter::All, "").len(),
            3
        );
        assert_eq!(
            filter_lines(lines.clone(), SeverityFilter::Warn, "").len(),
            2
        );
        assert_eq!(
            filter_lines(lines.clone(), SeverityFilter::Error, "").len(),
            1
        );
        assert_eq!(
            filter_lines(lines, SeverityFilter::All, "boom"),
            vec!["ERROR boom".to_string()]
        );
    }

    #[test]
    fn live_follow_guard_kills_and_reaps_the_child() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("temper-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("pid");
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            &format!("echo $$ > '{}'; exec sleep 30", pidfile.display()),
        ]);
        let (guard, _rx) = LiveFollowGuard::spawn(cmd).unwrap();
        let mut pid = None;
        for _ in 0..200 {
            if let Ok(text) = fs::read_to_string(&pidfile) {
                if let Ok(p) = text.trim().parse::<u32>() {
                    pid = Some(p);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = pid.expect("child pid");
        let proc_path = format!("/proc/{}", pid);
        assert!(Path::new(&proc_path).exists());
        drop(guard);
        assert!(
            !Path::new(&proc_path).exists(),
            "child {} must be killed and reaped, not left as a zombie",
            pid
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_follow_forwards_output_lines() {
        use std::time::Duration;
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf 'one\\ntwo\\n'; exec sleep 30"]);
        let (guard, rx) = LiveFollowGuard::spawn(cmd).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "one");
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), "two");
        drop(guard);
    }
    #[test]
    fn journal_json_parses_priority_service_and_messages() {
        let line = r#"{"__REALTIME_TIMESTAMP":"1700000000000000","PRIORITY":"3","_SYSTEMD_UNIT":"nginx.service","MESSAGE":"boom"}"#;
        let entry = parse_journal_json(line).unwrap();
        assert_eq!(entry.priority, LogPriority::Error);
        assert_eq!(entry.service, "nginx.service");
        assert_eq!(entry.message, "boom");
        assert_eq!(entry.timestamp.len(), 19);
        let bytes = r#"{"PRIORITY":"6","MESSAGE":[104,105],"SYSLOG_IDENTIFIER":"x"}"#;
        let entry = parse_journal_json(bytes).unwrap();
        assert_eq!(entry.message, "hi");
        assert_eq!(entry.service, "x");
        assert!(parse_journal_json("plain line").is_none());
    }

    #[test]
    fn priority_mapping_covers_zero_to_seven() {
        let labels: Vec<&str> = (0..=7)
            .map(|p| LogPriority::from_priority(&p.to_string()).label())
            .collect();
        assert_eq!(
            labels,
            vec!["Crit", "Crit", "Crit", "Error", "Warn", "Notice", "Info", "Debug"]
        );
    }
}
