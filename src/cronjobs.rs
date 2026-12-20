// SPDX-License-Identifier: AGPL-3.0-or-later
#![allow(dead_code)]

//! Cron discovery, human-readable schedule descriptions, managed CRUD under
//! `/etc/cron.d/temper-<slug>` and systemd timer inspection/actions.

use crate::audit;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronEntry {
    pub line_no: usize,
    pub schedule: String,
    pub command: String,
    pub enabled: bool,
    pub raw: String,
    pub source: String,
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn weekday_name(field: &str) -> Option<String> {
    let n: usize = field.parse().ok()?;
    WEEKDAYS.get(n % 7).map(|s| s.to_string())
}

fn month_name(field: &str) -> Option<String> {
    let n: usize = field.parse().ok()?;
    if n == 0 {
        return None;
    }
    MONTHS.get(n - 1).map(|s| s.to_string())
}

fn hhmm(hour: &str, minute: &str) -> Option<String> {
    let h: u32 = hour.parse().ok()?;
    let m: u32 = minute.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(format!("{:02}:{:02}", h, m))
}

/// Turn a five-field cron schedule into a short English description.
pub fn humanize(schedule: &str) -> String {
    let schedule = schedule.trim();
    match schedule {
        "@reboot" => return "At reboot".to_string(),
        "@yearly" | "@annually" => return "Once a year".to_string(),
        "@monthly" => return "Once a month".to_string(),
        "@weekly" => return "Once a week".to_string(),
        "@daily" | "@midnight" => return "Every day at 00:00".to_string(),
        "@hourly" => return "Every hour".to_string(),
        _ => {}
    }
    let fields: Vec<&str> = schedule.split_whitespace().collect();
    if fields.len() != 5 {
        return schedule.to_string();
    }
    let (minute, hour, dom, month, dow) = (fields[0], fields[1], fields[2], fields[3], fields[4]);

    if let Some(step) = minute.strip_prefix("*/") {
        if hour == "*" && dom == "*" && month == "*" && dow == "*" {
            return format!("Every {} minutes", step);
        }
    }
    if minute == "*" && hour == "*" && dom == "*" && month == "*" && dow == "*" {
        return "Every minute".to_string();
    }
    if minute == "0" {
        if let Some(step) = hour.strip_prefix("*/") {
            if dom == "*" && month == "*" && dow == "*" {
                return format!("Every {} hours", step);
            }
        }
        if hour == "*" && dom == "*" && month == "*" && dow == "*" {
            return "Every hour".to_string();
        }
    }
    let Some(time) = hhmm(hour, minute) else {
        return schedule.to_string();
    };
    let only = |a: &str, b: &str| a == "*" && b == "*";
    if dow != "*" && dom == "*" && month == "*" {
        if let Some(day) = weekday_name(dow) {
            return format!("Every week on {} at {}", day, time);
        }
        return schedule.to_string();
    }
    if dom != "*" && dow == "*" && month == "*" {
        if let Ok(day) = dom.parse::<u32>() {
            let suffix = match day {
                1 | 21 | 31 => "st",
                2 | 22 => "nd",
                3 | 23 => "rd",
                _ => "th",
            };
            return format!("Monthly on the {}{} at {}", day, suffix, time);
        }
        return schedule.to_string();
    }
    if only(dow, dom) && month == "*" {
        return format!("Every day at {}", time);
    }
    if month != "*" {
        if let Some(month) = month_name(month) {
            return format!("In {} at {}", month, time);
        }
    }
    schedule.to_string()
}

fn parse_line(line: &str, line_no: usize, source: &str) -> Option<CronEntry> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (enabled, body) = if let Some(rest) = trimmed.strip_prefix('#') {
        (false, rest.trim())
    } else {
        (true, trimmed)
    };
    if body.starts_with('=') || body.contains("=/") {
        return None;
    }
    if body.starts_with('@') {
        let mut parts = body.splitn(2, char::is_whitespace);
        let schedule = parts.next()?.to_string();
        let command = parts.next().unwrap_or("").trim().to_string();
        if command.is_empty() {
            return None;
        }
        return Some(CronEntry {
            line_no,
            schedule,
            command,
            enabled,
            raw: line.to_string(),
            source: source.to_string(),
        });
    }
    let fields: Vec<&str> = body.split_whitespace().collect();
    if fields.len() < 6 {
        return None;
    }
    // System crontabs (`/etc/crontab`, `/etc/cron.d/*`) name the user between
    // the schedule and the command.
    let system = source.starts_with("/etc/cron");
    let (schedule, command) = if system && fields.len() >= 7 {
        (fields[..5].join(" "), fields[6..].join(" "))
    } else {
        (fields[..5].join(" "), fields[5..].join(" "))
    };
    Some(CronEntry {
        line_no,
        schedule,
        command,
        enabled,
        raw: line.to_string(),
        source: source.to_string(),
    })
}

pub fn parse_crontab(text: &str, source: &str) -> Vec<CronEntry> {
    text.lines()
        .enumerate()
        .filter_map(|(i, line)| parse_line(line, i + 1, source))
        .collect()
}

/// Flip the comment marker on one line, leaving everything else untouched.
pub fn toggle_line(line: &str) -> String {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix('#') {
        rest.trim_start().to_string()
    } else if trimmed.is_empty() {
        line.to_string()
    } else {
        format!("# {}", trimmed)
    }
}

pub fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

/// User crontab plus the system crontab and every drop-in under `/etc/cron.d`.
pub fn collect() -> Vec<CronEntry> {
    let mut out = Vec::new();
    let user = Command::new("crontab")
        .arg("-l")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    out.extend(parse_crontab(&user, "user crontab"));
    if let Ok(text) = fs::read_to_string("/etc/crontab") {
        out.extend(parse_crontab(&text, "/etc/crontab"));
    }
    if let Ok(rd) = fs::read_dir("/etc/cron.d") {
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            if path.is_file() {
                if let Ok(text) = fs::read_to_string(&path) {
                    out.extend(parse_crontab(&text, &path.to_string_lossy()));
                }
            }
        }
    }
    out
}

/// One temper-managed schedule stored in `/etc/cron.d/temper-<slug>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ManagedCron {
    pub slug: String,
    pub path: String,
    pub schedule: String,
    pub user: String,
    pub command: String,
    pub enabled: bool,
}

/// One row of `systemctl list-timers --all --no-pager --no-legend`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TimerRow {
    pub unit: String,
    pub next: String,
    pub left: String,
    pub last: String,
    pub passed: String,
    pub activates: String,
    pub active: bool,
    pub enabled: bool,
}

const MANAGED_HEADER: &str = "# Managed by temper";
const RESERVED_SLUGS: &[&str] = &["ssh-rollback"];

/// Slugs are lowercase `[a-z0-9_-]+`, no dots, so they can never escape
/// `/etc/cron.d/` or collide with dotted filenames.
pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 48
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

pub fn managed_path(slug: &str) -> String {
    format!("/etc/cron.d/temper-{}", slug)
}

/// Validate a schedule: five fields or one supported macro, with no control
/// characters or newlines.
pub fn validate_schedule(expr: &str) -> Result<()> {
    let expr = expr.trim();
    if expr.is_empty() {
        anyhow::bail!("schedule is empty");
    }
    if expr.chars().any(|c| c.is_control()) {
        anyhow::bail!("schedule contains control characters");
    }
    if expr.starts_with('@') {
        if matches!(
            expr,
            "@reboot" | "@hourly" | "@daily" | "@weekly" | "@monthly" | "@yearly"
        ) {
            return Ok(());
        }
        anyhow::bail!(
            "unsupported macro '{}' (use @reboot|@hourly|@daily|@weekly|@monthly|@yearly)",
            expr
        );
    }
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        anyhow::bail!("schedule must have five fields or a supported @macro");
    }
    for field in fields {
        if !field
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '*' | '/' | ',' | '-' | '?'))
        {
            anyhow::bail!("invalid character in schedule field '{}'", field);
        }
    }
    Ok(())
}

fn passwd_has_user(passwd: &str, user: &str) -> bool {
    passwd
        .lines()
        .any(|line| line.split(':').next() == Some(user))
}

/// Validate a job line against the current `/etc/passwd` contents.
pub fn validate_job(schedule: &str, user: &str, command: &str, passwd: &str) -> Result<()> {
    validate_schedule(schedule)?;
    let user = user.trim();
    if user.is_empty()
        || user.chars().any(|c| c.is_whitespace() || c.is_control())
        || user.contains('/')
        || !passwd_has_user(passwd, user)
    {
        anyhow::bail!("user '{}' does not exist", user);
    }
    let command = command.trim();
    if command.is_empty() {
        anyhow::bail!("command is empty");
    }
    if command
        .chars()
        .any(|c| c == '\n' || c == '\r' || c.is_control())
    {
        anyhow::bail!("command contains control characters");
    }
    Ok(())
}

/// Parse the `<schedule> | <user> | <command>` modal format.
pub fn parse_job_input(text: &str) -> Result<(String, String, String)> {
    let parts: Vec<&str> = text.splitn(3, '|').collect();
    if parts.len() != 3 {
        anyhow::bail!("expected: <schedule> | <user> | <command>");
    }
    Ok((
        parts[0].trim().to_string(),
        parts[1].trim().to_string(),
        parts[2].trim().to_string(),
    ))
}

/// Derive a unique, dot-free slug from a command name.
pub fn slug_for_command(existing: &[String], command: &str) -> String {
    let first = command
        .split_whitespace()
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let mut base: String = first
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == '-')
        .take(24)
        .collect();
    if base.is_empty() {
        base = "job".into();
    }
    if !valid_slug(&base) {
        base = "job".into();
    }
    if !existing.iter().any(|s| s == &base) && !RESERVED_SLUGS.contains(&base.as_str()) {
        return base;
    }
    for n in 2..10_000 {
        let candidate = format!("{}-{}", base, n);
        if !existing.iter().any(|s| s == &candidate) {
            return candidate;
        }
    }
    base
}

fn parse_job_body(body: &str) -> Option<(String, String, String)> {
    let body = body.trim();
    if body.is_empty() || body.starts_with(MANAGED_HEADER) {
        return None;
    }
    let (schedule, user, command) = if body.starts_with('@') {
        let mut parts = body.splitn(3, char::is_whitespace);
        let schedule = parts.next()?.to_string();
        let user = parts.next()?.trim().to_string();
        let command = parts.next()?.trim().to_string();
        (schedule, user, command)
    } else {
        let fields: Vec<&str> = body.split_whitespace().collect();
        if fields.len() < 7 {
            return None;
        }
        (
            fields[..5].join(" "),
            fields[5].to_string(),
            fields[6..].join(" "),
        )
    };
    if schedule.is_empty() || user.is_empty() || command.is_empty() {
        return None;
    }
    Some((schedule, user, command))
}

/// Parse a managed file using its `<schedule> <user> <command>` job line
/// (enabled or `#`-commented).
pub fn parse_managed(slug: &str, path: &str, text: &str) -> Option<ManagedCron> {
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with(MANAGED_HEADER) {
            continue;
        }
        let (enabled, body) = if let Some(rest) = trimmed.strip_prefix('#') {
            (false, rest.trim())
        } else {
            (true, trimmed)
        };
        let Some((schedule, user, command)) = parse_job_body(body) else {
            continue;
        };
        return Some(ManagedCron {
            slug: slug.to_string(),
            path: path.to_string(),
            schedule,
            user,
            command,
            enabled,
        });
    }
    None
}

pub fn render_managed(job: &ManagedCron) -> String {
    let prefix = if job.enabled { "" } else { "# " };
    format!(
        "{} — job {}\n{}{} {} {}\n",
        MANAGED_HEADER, job.slug, prefix, job.schedule, job.user, job.command
    )
}

/// Toggle the leading `#` marker on the managed job line, keeping the header.
pub fn toggle_managed_text(text: &str) -> String {
    let trailing = text.ends_with('\n');
    let mut out: Vec<String> = Vec::new();
    let mut toggled = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !toggled && !trimmed.starts_with(MANAGED_HEADER) {
            let (commented, body) = if let Some(rest) = trimmed.strip_prefix('#') {
                (true, rest.trim())
            } else {
                (false, trimmed)
            };
            if parse_job_body(body).is_some() {
                if commented {
                    out.push(body.to_string());
                } else {
                    out.push(format!("# {}", body));
                }
                toggled = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    let mut rendered = out.join("\n");
    if trailing || text.is_empty() {
        rendered.push('\n');
    }
    rendered
}

/// Read all managed files under `/etc/cron.d/temper-<slug>` (excluding the
/// internal SSH rollback guard file).
pub fn collect_managed() -> Vec<ManagedCron> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir("/etc/cron.d") {
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(slug) = name.strip_prefix("temper-") else {
                continue;
            };
            if !valid_slug(slug) || RESERVED_SLUGS.contains(&slug) {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if let Some(job) = parse_managed(slug, &path.to_string_lossy(), &text) {
                    out.push(job);
                }
            }
        }
    }
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

/// Write or update a managed cron file (mode 0644), honouring `--dry-run` and
/// recording the action in the audit trail.
pub fn save_managed(ctx: &mut Ctx, job: &ManagedCron) -> Result<String> {
    if !valid_slug(&job.slug) {
        anyhow::bail!("invalid job slug '{}'", job.slug);
    }
    let path = if job.path.is_empty() {
        managed_path(&job.slug)
    } else {
        job.path.clone()
    };
    let content = render_managed(job);
    ctx.write_config_file(&path, 0o644, &content);
    let detail = if ctx.dry_run { "dry-run" } else { "ok" };
    audit::append("cron", "save", &job.slug, true, detail);
    Ok(format!(
        "{} {}",
        if ctx.dry_run {
            "[dry-run] would save"
        } else {
            "Saved"
        },
        path
    ))
}

pub fn delete_managed(ctx: &mut Ctx, slug: &str) -> Result<String> {
    if !valid_slug(slug) {
        anyhow::bail!("invalid job slug '{}'", slug);
    }
    let path = managed_path(slug);
    ctx.remove_file(&path);
    let detail = if ctx.dry_run { "dry-run" } else { "ok" };
    audit::append("cron", "delete", slug, true, detail);
    Ok(format!(
        "{} {}",
        if ctx.dry_run {
            "[dry-run] would delete"
        } else {
            "Deleted"
        },
        path
    ))
}

/// Execute a cron command immediately. Root jobs run through `sh -c`, other
/// users through `su -s /bin/sh <user> -c <command>`.
pub fn run_job_now(ctx: &mut Ctx, schedule: &str, user: &str, command: &str) -> Result<String> {
    if command.trim().is_empty()
        || command
            .chars()
            .any(|c| c == '\n' || c == '\r' || c.is_control())
    {
        anyhow::bail!("invalid command");
    }
    let target = format!("{} ({})", user, schedule);
    if ctx.dry_run {
        audit::append("cron", "run", &target, true, "dry-run");
        return Ok(format!("[dry-run] would run: {}", command));
    }
    let output = if user == "root" {
        Command::new("sh").args(["-c", command]).output()
    } else {
        Command::new("su")
            .args(["-s", "/bin/sh", user, "-c", command])
            .output()
    };
    match output {
        Ok(out) => {
            let rc = out.status.code().unwrap_or(-1);
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let snippet = combined
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("(no output)");
            let snippet: String = snippet.chars().take(200).collect();
            audit::append(
                "cron",
                "run",
                &target,
                rc == 0,
                format!("rc={} {}", rc, snippet),
            );
            Ok(format!("rc={} {}", rc, snippet))
        }
        Err(e) => {
            audit::append("cron", "run", &target, false, e.to_string());
            Err(anyhow!("could not run command: {}", e))
        }
    }
}

fn is_date_token(token: &str) -> bool {
    token.len() == 10
        && token.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn is_date_block_start(tokens: &[&str], i: usize) -> bool {
    tokens
        .get(i)
        .map(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphabetic()))
        .unwrap_or(false)
        && tokens.get(i + 1).map(|t| is_date_token(t)).unwrap_or(false)
}

/// Pure parser for `systemctl list-timers --all --no-pager --no-legend`.
/// Columns are `NEXT  LEFT  LAST  PASSED  UNIT  ACTIVATES`, where timestamps
/// span several whitespace-separated tokens (`Sun 2025-01-05 00:00:00 UTC`).
pub fn parse_timers(text: &str) -> Vec<TimerRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some(unit_idx) = tokens.iter().position(|t| t.ends_with(".timer")) else {
            continue;
        };
        if unit_idx == 0 {
            continue;
        }
        let activates = tokens.get(unit_idx + 1).copied().unwrap_or("").to_string();
        let prefix = &tokens[..unit_idx];
        let mut pos = 0usize;
        let next = if prefix.get(pos) == Some(&"n/a") {
            pos += 1;
            "n/a".to_string()
        } else if is_date_block_start(prefix, pos) && pos + 4 <= prefix.len() {
            let value = prefix[pos..pos + 4].join(" ");
            pos += 4;
            value
        } else {
            let mut value = Vec::new();
            while pos < prefix.len() && !is_date_block_start(prefix, pos) && prefix[pos] != "n/a" {
                value.push(prefix[pos]);
                pos += 1;
            }
            if value.is_empty() {
                "n/a".to_string()
            } else {
                value.join(" ")
            }
        };
        let last_start = (pos..prefix.len()).find(|k| is_date_block_start(prefix, *k));
        let (left, last, passed) = if let Some(k) = last_start {
            let left_tokens = &prefix[pos..k];
            let left = if left_tokens.is_empty() {
                "n/a".to_string()
            } else {
                left_tokens.join(" ")
            };
            let last_end = (k + 4).min(prefix.len());
            let last = prefix[k..last_end].join(" ");
            let passed = if last_end < prefix.len() {
                prefix[last_end..].join(" ")
            } else {
                "n/a".to_string()
            };
            (left, last, passed)
        } else {
            let remaining = &prefix[pos..];
            if !remaining.is_empty() && remaining.iter().all(|t| *t == "n/a") {
                ("n/a".to_string(), "n/a".to_string(), "n/a".to_string())
            } else if let Some(na) = remaining.iter().position(|t| *t == "n/a") {
                let left = if na == 0 {
                    "n/a".to_string()
                } else {
                    remaining[..na].join(" ")
                };
                let passed_tokens = &remaining[na + 1..];
                let passed = if passed_tokens.is_empty() {
                    "n/a".to_string()
                } else {
                    passed_tokens.join(" ")
                };
                (left, "n/a".to_string(), passed)
            } else {
                let left = if remaining.is_empty() {
                    "n/a".to_string()
                } else {
                    remaining.join(" ")
                };
                (left, "n/a".to_string(), "n/a".to_string())
            }
        };
        out.push(TimerRow {
            unit: tokens[unit_idx].to_string(),
            next,
            left,
            last,
            passed,
            activates,
            active: false,
            enabled: false,
        });
    }
    out
}

fn systemctl_quiet(args: &[&str]) -> bool {
    Command::new("systemctl")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Query timers and their active/enabled state. Runs subprocesses: call on a
/// worker thread.
pub fn collect_timers() -> Vec<TimerRow> {
    let text = Command::new("systemctl")
        .args(["list-timers", "--all", "--no-pager", "--no-legend"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let mut rows = parse_timers(&text);
    for row in &mut rows {
        if !crate::services::valid_unit(&row.unit) {
            continue;
        }
        row.active = systemctl_quiet(&["is-active", "--quiet", &row.unit]);
        row.enabled = systemctl_quiet(&["is-enabled", "--quiet", &row.unit]);
    }
    rows
}

/// Run one validated systemctl verb against a timer (or its activated unit).
pub fn timer_action(ctx: &mut Ctx, unit: &str, verb: &str) -> Result<String> {
    if !matches!(verb, "start" | "stop" | "enable" | "disable") {
        anyhow::bail!("unsupported timer action '{}'", verb);
    }
    if !crate::services::valid_unit(unit) {
        anyhow::bail!("invalid unit name '{}'", unit);
    }
    let result = ctx.run_cmd(
        &format!("systemctl {} {}", verb, unit),
        &["systemctl", verb, unit],
    );
    audit::append(
        "cron",
        format!("timer-{}", verb),
        unit,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result.map(|_| format!("systemctl {} {} ok", verb, unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanizes_common_schedules() {
        assert_eq!(humanize("* * * * *"), "Every minute");
        assert_eq!(humanize("*/5 * * * *"), "Every 5 minutes");
        assert_eq!(humanize("0 * * * *"), "Every hour");
        assert_eq!(humanize("30 2 * * *"), "Every day at 02:30");
        assert_eq!(humanize("0 3 * * 1"), "Every week on Monday at 03:00");
        assert_eq!(humanize("15 4 1 * *"), "Monthly on the 1st at 04:15");
        assert_eq!(humanize("30 4 1 6 *"), "In June at 04:30");
        assert_eq!(humanize("@daily"), "Every day at 00:00");
        assert_eq!(humanize("@reboot"), "At reboot");
        assert_eq!(humanize("nonsense"), "nonsense");
    }

    #[test]
    fn parses_user_and_system_tabs() {
        let user = "# 0 3 * * * /usr/bin/backup\n*/10 * * * * /usr/bin/ping\n";
        let rows = parse_crontab(user, "user crontab");
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].enabled);
        assert_eq!(rows[0].command, "/usr/bin/backup");
        assert!(rows[1].enabled);
        assert_eq!(rows[1].schedule, "*/10 * * * *");

        let system = "0 4 * * * root /usr/local/bin/job --flag\n";
        let rows = parse_crontab(system, "/etc/crontab");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].schedule, "0 4 * * *");
        assert_eq!(rows[0].command, "/usr/local/bin/job --flag");
    }

    #[test]
    fn toggle_roundtrips() {
        let line = "0 3 * * * /usr/bin/backup";
        let disabled = toggle_line(line);
        assert_eq!(disabled, "# 0 3 * * * /usr/bin/backup");
        assert_eq!(toggle_line(&disabled), line);
        assert_eq!(toggle_line("   "), "   ");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        assert!(parse_crontab("PATH=/usr/bin\nSHELL=/bin/sh\n# comment only\n", "user").is_empty());
    }

    #[test]
    fn managed_schedules_and_slugs_are_validated() {
        assert!(validate_schedule("*/5 * * * *").is_ok());
        assert!(validate_schedule("@reboot").is_ok());
        assert!(validate_schedule("@yearly").is_ok());
        assert!(validate_schedule("@sometimes").is_err());
        assert!(validate_schedule("0 3 * *").is_err());
        assert!(validate_schedule("0 3 * * *\nrm -rf /").is_err());
        assert!(validate_schedule("0 3 * * *;id").is_err());

        assert!(valid_slug("backup-daily"));
        assert!(valid_slug("db_dump"));
        assert!(!valid_slug("bad.slug"));
        assert!(!valid_slug("Bad"));
        assert!(!valid_slug(""));
        assert!(!valid_slug("../etc"));

        let passwd =
            "root:x:0:0:root:/root:/bin/bash\nwww:x:33:33:www:/var/www:/usr/sbin/nologin\n";
        assert!(validate_job("0 3 * * *", "root", "/usr/local/bin/backup", passwd).is_ok());
        assert!(validate_job("0 3 * * *", "ghost", "/bin/true", passwd).is_err());
        assert!(validate_job("0 3 * * *", "root", "", passwd).is_err());
        assert!(validate_job("0 3 * * *", "root", "echo hi\nid", passwd).is_err());
        let (s, u, c) = parse_job_input("0 3 * * * | root | /usr/bin/backup --daily").unwrap();
        assert_eq!(
            (s.as_str(), u.as_str(), c.as_str()),
            ("0 3 * * *", "root", "/usr/bin/backup --daily")
        );
        assert!(parse_job_input("missing pipes").is_err());
        let slug = slug_for_command(&["backup".into()], "/usr/local/bin/backup --daily");
        assert_eq!(slug, "backup-2");
        assert!(valid_slug(&slug));
    }

    #[test]
    fn managed_render_parse_and_toggle_comment_roundtrip() {
        let job = ManagedCron {
            slug: "backup".into(),
            path: managed_path("backup"),
            schedule: "0 3 * * *".into(),
            user: "root".into(),
            command: "/usr/local/bin/backup --daily".into(),
            enabled: true,
        };
        let text = render_managed(&job);
        assert!(text.contains("0 3 * * * root /usr/local/bin/backup --daily"));
        let parsed = parse_managed("backup", &managed_path("backup"), &text).unwrap();
        assert_eq!(parsed, job);
        let disabled = toggle_managed_text(&text);
        assert!(disabled.contains("# 0 3 * * * root /usr/local/bin/backup --daily"));
        assert!(disabled.contains(MANAGED_HEADER));
        let reparsed = parse_managed("backup", &managed_path("backup"), &disabled).unwrap();
        assert!(!reparsed.enabled);
        assert_eq!(reparsed.schedule, "0 3 * * *");
        let reenabled = toggle_managed_text(&disabled);
        assert!(reenabled.contains("\n0 3 * * * root /usr/local/bin/backup --daily"));
    }

    #[test]
    fn timers_parse_dates_macros_and_n_a_rows() {
        let text = "\
Sun 2026-12-20 13:40:00 +0330 4min 36s Sun 2026-12-20 13:30:10 +0330 5min ago apt-daily.timer apt-daily.service
Sun 2026-12-20 13:58:40 +0330 23min Sun 2026-12-20 10:28:32 +0330 3h 6min ago fstrim.timer fstrim.service
n/a n/a Wed 2025-01-01 00:00:00 UTC 1h ago logrotate.timer logrotate.service
n/a n/a n/a n/a noop.timer noop.service
";
        let rows = parse_timers(text);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].unit, "apt-daily.timer");
        assert_eq!(rows[0].next, "Sun 2026-12-20 13:40:00 +0330");
        assert_eq!(rows[0].left, "4min 36s");
        assert_eq!(rows[0].last, "Sun 2026-12-20 13:30:10 +0330");
        assert_eq!(rows[0].passed, "5min ago");
        assert_eq!(rows[0].activates, "apt-daily.service");
        assert_eq!(rows[1].unit, "fstrim.timer");
        assert_eq!(rows[1].left, "23min");
        assert_eq!(rows[1].last, "Sun 2026-12-20 10:28:32 +0330");
        assert_eq!(rows[1].passed, "3h 6min ago");
        assert_eq!(rows[2].unit, "logrotate.timer");
        assert_eq!(rows[2].next, "n/a");
        assert_eq!(rows[2].left, "n/a");
        assert_eq!(rows[2].last, "Wed 2025-01-01 00:00:00 UTC");
        assert_eq!(rows[2].passed, "1h ago");
        assert_eq!(rows[3].unit, "noop.timer");
        assert_eq!(rows[3].next, "n/a");
        assert_eq!(rows[3].left, "n/a");
        assert_eq!(rows[3].last, "n/a");
        assert_eq!(rows[3].passed, "n/a");
        assert_eq!(rows[3].activates, "noop.service");
        assert!(parse_timers("garbage without unit\n").is_empty());
    }
}
