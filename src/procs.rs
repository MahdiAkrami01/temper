// SPDX-License-Identifier: AGPL-3.0-or-later

//! Process table parsed directly from `/proc` (no `ps` subprocess).

use std::collections::HashMap;
use std::fs;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct ProcInfo {
    pub pid: u32,
    pub user: String,
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub rss_kb: u64,
    pub command: String,
    #[allow(dead_code)]
    pub state: char,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ProcStat {
    pub state: char,
    pub utime: u64,
    pub stime: u64,
}

/// Parse one `/proc/<pid>/stat` line, tolerating spaces and parentheses in the
/// process name by splitting after the final `)`.
pub fn parse_stat_line(line: &str) -> Option<ProcStat> {
    let close = line.rfind(')')?;
    let rest = line.get(close + 1..)?.trim_start();
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.len() < 13 {
        return None;
    }
    Some(ProcStat {
        state: fields[0].chars().next().unwrap_or('?'),
        utime: fields[11].parse().ok()?,
        stime: fields[12].parse().ok()?,
    })
}

fn clk_tck() -> f64 {
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 {
        v as f64
    } else {
        100.0
    }
}

fn users() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string("/etc/passwd") {
        for line in text.lines() {
            let cols: Vec<&str> = line.split(':').collect();
            if cols.len() >= 3 {
                if let Ok(uid) = cols[2].parse::<u32>() {
                    map.insert(uid, cols[0].to_string());
                }
            }
        }
    }
    map
}

fn read_stat(pid: u32) -> Option<ProcStat> {
    fs::read_to_string(format!("/proc/{}/stat", pid))
        .ok()
        .and_then(|t| parse_stat_line(&t))
}

fn read_status(pid: u32) -> (String, u64, u64) {
    let text = fs::read_to_string(format!("/proc/{}/status", pid)).unwrap_or_default();
    let mut name = String::new();
    let mut uid = 0u64;
    let mut rss_kb = 0u64;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Name:") {
            name = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("Uid:") {
            uid = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        }
    }
    (name, uid, rss_kb)
}

fn read_cmdline(pid: u32) -> String {
    fs::read(format!("/proc/{}/cmdline", pid))
        .ok()
        .map(|bytes| {
            let mut s = String::new();
            for part in bytes.split(|b| *b == 0) {
                if part.is_empty() {
                    continue;
                }
                if !s.is_empty() {
                    s.push(' ');
                }
                s.push_str(&String::from_utf8_lossy(part));
            }
            s
        })
        .unwrap_or_default()
}

fn total_mem_kb() -> u64 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("MemTotal:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(1)
}

/// Collect a live process table. Sampling twice 200 ms apart yields a real
/// instantaneous CPU percentage; this is intended to run on a worker thread.
pub fn list_processes() -> Vec<ProcInfo> {
    let hz = clk_tck();
    let mut pids: Vec<u32> = Vec::new();
    if let Ok(rd) = fs::read_dir("/proc") {
        for entry in rd.flatten() {
            if let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse().ok()) {
                pids.push(pid);
            }
        }
    }
    pids.sort_unstable();

    let first: HashMap<u32, ProcStat> = pids
        .iter()
        .filter_map(|pid| read_stat(*pid).map(|s| (*pid, s)))
        .collect();

    std::thread::sleep(Duration::from_millis(200));

    let users = users();
    let mem_total = total_mem_kb();
    let mut out = Vec::new();
    for pid in pids {
        let Some(second) = read_stat(pid) else {
            continue;
        };
        let (name, uid, rss_kb) = read_status(pid);
        let cmd = read_cmdline(pid);
        let display = if !cmd.is_empty() {
            cmd
        } else if !name.is_empty() {
            format!("[{}]", name)
        } else {
            String::from("?")
        };
        let cpu_pct = first
            .get(&pid)
            .map(|p| {
                let delta =
                    (second.utime + second.stime).saturating_sub(p.utime.saturating_add(p.stime));
                (delta as f64 / hz / 0.2 * 100.0) as f32
            })
            .unwrap_or(0.0);
        out.push(ProcInfo {
            pid,
            user: users
                .get(&(uid as u32))
                .cloned()
                .unwrap_or_else(|| uid.to_string()),
            cpu_pct,
            mem_pct: if mem_total > 0 {
                (rss_kb as f32 / mem_total as f32 * 100.0).min(100.0)
            } else {
                0.0
            },
            rss_kb,
            command: display,
            state: second.state,
        });
    }
    out.sort_by(|a, b| {
        b.cpu_pct
            .partial_cmp(&a.cpu_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.mem_pct
                    .partial_cmp(&a.mem_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    out
}

#[allow(dead_code)]
/// Hard guard before signalling a process from the UI.
pub fn guard_kill(pid: u32, command: &str) -> Result<(), String> {
    if pid == 0 {
        return Err("no process is attached to this port".into());
    }
    if pid == 1 {
        return Err("refusing to signal PID 1 (init)".into());
    }
    if pid == std::process::id() {
        return Err("refusing to signal the temper process itself".into());
    }
    let lower = command.to_ascii_lowercase();
    if lower.contains("sshd") {
        return Err("refusing to signal sshd: it can lock you out of the server".into());
    }
    Ok(())
}

pub fn send_signal(pid: u32, sig: i32) -> std::io::Result<()> {
    if pid <= 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to signal pid 1",
        ));
    }
    if pid == std::process::id() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to signal temper's own process",
        ));
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub fn format_rss(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1}G", kb as f64 / (1024.0 * 1024.0))
    } else if kb >= 1024 {
        format!("{:.0}M", kb as f64 / 1024.0)
    } else {
        format!("{}K", kb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_line_tolerates_spaces_in_comm() {
        let line = "1234 (weird process name) S 1 1234 1234 0 -1 4194560 100 0 0 0 55 66 0 0 20 0 1 0 1000 0 0";
        let stat = parse_stat_line(line).unwrap();
        assert_eq!(stat.state, 'S');
        assert_eq!(stat.utime, 55);
        assert_eq!(stat.stime, 66);
    }

    #[test]
    fn rss_formatting() {
        assert_eq!(format_rss(512), "512K");
        assert_eq!(format_rss(2048), "2M");
        assert_eq!(format_rss(2 * 1024 * 1024), "2.0G");
    }

    #[test]
    fn signal_guard_refuses_pid_one_and_self() {
        assert!(send_signal(0, 0).is_err());
        assert!(send_signal(1, 0).is_err());
        // Signal 0 only checks for existence; our own pid is still refused
        // before any syscall so temper can never kill itself from its UI.
        assert!(send_signal(std::process::id(), 0).is_err());
    }
    #[test]
    fn kill_guard_refuses_init_self_and_sshd() {
        assert!(guard_kill(1, "systemd").is_err());
        assert!(guard_kill(std::process::id(), "temper").is_err());
        assert!(guard_kill(42, "sshd-session").is_err());
        assert!(guard_kill(42, "nginx").is_ok());
    }
}
