// SPDX-License-Identifier: AGPL-3.0-or-later
#![allow(dead_code)]

//! Cron discovery, human-readable schedule descriptions and enable/disable
//! toggling. Everything is read-only except `toggle_line`, which flips the
//! leading comment marker on a single line.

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
}
