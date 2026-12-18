// SPDX-License-Identifier: AGPL-3.0-or-later

//! Structured parsing for SSH login records and on-demand system log reads.

use std::fs;
use std::process::Command;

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
pub enum SeverityFilter {
    All,
    Err,
    Warn,
    Info,
}

impl SeverityFilter {
    pub fn label(self) -> &'static str {
        match self {
            SeverityFilter::All => "All",
            SeverityFilter::Err => "Err (0-3)",
            SeverityFilter::Warn => "Warn+ (0-4)",
            SeverityFilter::Info => "Info+ (0-6)",
        }
    }
    pub fn next(self) -> Self {
        match self {
            SeverityFilter::All => SeverityFilter::Err,
            SeverityFilter::Err => SeverityFilter::Warn,
            SeverityFilter::Warn => SeverityFilter::Info,
            SeverityFilter::Info => SeverityFilter::All,
        }
    }
    pub fn priority(self) -> Option<&'static str> {
        match self {
            SeverityFilter::All => None,
            SeverityFilter::Err => Some("3"),
            SeverityFilter::Warn => Some("4"),
            SeverityFilter::Info => Some("6"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogSource {
    Journal,
    Kernel,
    Ssh,
    Fail2ban,
    Firewall,
    Temper,
    Audit,
    #[allow(dead_code)]
    Unit(String),
}

impl LogSource {
    pub fn label(&self) -> String {
        match self {
            LogSource::Journal => "System Journal".to_string(),
            LogSource::Kernel => "Kernel".to_string(),
            LogSource::Ssh => "SSH logins".to_string(),
            LogSource::Fail2ban => "Fail2ban".to_string(),
            LogSource::Firewall => "Firewall".to_string(),
            LogSource::Temper => "temper.log".to_string(),
            LogSource::Audit => "Audit trail".to_string(),
            LogSource::Unit(u) => format!("unit: {}", u),
        }
    }
}

pub fn log_sources() -> Vec<LogSource> {
    vec![
        LogSource::Journal,
        LogSource::Kernel,
        LogSource::Ssh,
        LogSource::Fail2ban,
        LogSource::Firewall,
        LogSource::Temper,
        LogSource::Audit,
    ]
}

pub fn read_system_log(source: &LogSource, severity: SeverityFilter) -> Vec<String> {
    let prio = severity.priority();
    let text = match source {
        LogSource::Temper => tail("/var/log/temper.log", 500),
        LogSource::Ssh => {
            let mut out: Vec<String> = Vec::new();
            for r in read_ssh_logs() {
                out.push(format!(
                    "{}  {}  user={}  from={}  method={}",
                    r.time,
                    if r.accepted { "ACCEPTED" } else { "FAILED  " },
                    r.user,
                    r.source_ip,
                    r.method
                ));
            }
            if out.is_empty() {
                out.push("(no SSH login records found)".to_string());
            }
            out.join("\n")
        }
        LogSource::Audit => {
            let mut out: Vec<String> = Vec::new();
            for r in crate::audit::read(500) {
                out.push(format!(
                    "{}  [{}]  {}  {}  {}  ({})",
                    r.timestamp, r.category, r.action, r.target, r.status, r.detail
                ));
            }
            if out.is_empty() {
                out.push("(audit trail is empty)".to_string());
            }
            out.join("\n")
        }
        LogSource::Kernel => {
            let mut args = vec!["-k", "--no-pager", "-n", "500", "-o", "short"];
            if let Some(p) = prio {
                args.push("-p");
                args.push(p);
            }
            run("journalctl", &args)
        }
        LogSource::Fail2ban => {
            let mut args = vec!["-u", "fail2ban", "--no-pager", "-n", "500", "-o", "short"];
            if let Some(p) = prio {
                args.push("-p");
                args.push(p);
            }
            run("journalctl", &args)
        }
        LogSource::Firewall => {
            let mut args = vec![
                "-u",
                "ufw",
                "-u",
                "firewalld",
                "--no-pager",
                "-n",
                "500",
                "-o",
                "short",
            ];
            if let Some(p) = prio {
                args.push("-p");
                args.push(p);
            }
            run("journalctl", &args)
        }
        LogSource::Unit(unit) => {
            let mut args = vec![
                "-u",
                unit.as_str(),
                "--no-pager",
                "-n",
                "500",
                "-o",
                "short",
            ];
            if let Some(p) = prio {
                args.push("-p");
                args.push(p);
            }
            run("journalctl", &args)
        }
        LogSource::Journal => {
            let mut args = vec!["--no-pager", "-n", "500", "-o", "short"];
            if let Some(p) = prio {
                args.push("-p");
                args.push(p);
            }
            run("journalctl", &args)
        }
    };
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if lines.is_empty() {
        lines.push("(no log entries available)".to_string());
    }
    lines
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
}
