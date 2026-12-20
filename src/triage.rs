// SPDX-License-Identifier: AGPL-3.0-or-later

//! Incident & bottleneck triage: CPU pressure, inode exhaustion, OOM history
//! and TCP socket states. Everything here does I/O and runs on a worker thread.

use std::collections::BTreeMap;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    pub fn parse_proc_stat(text: &str) -> Option<Self> {
        let line = text.lines().find(|l| l.starts_with("cpu "))?;
        let vals: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|v| v.parse().ok())
            .collect();
        if vals.len() < 8 {
            return None;
        }
        Some(Self {
            user: vals[0],
            nice: vals[1],
            system: vals[2],
            idle: vals[3],
            iowait: vals[4],
            irq: vals[5],
            softirq: vals[6],
            steal: vals[7],
        })
    }

    fn total(self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuSample {
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub steal: f32,
    pub idle: f32,
}

pub fn cpu_delta(prev: CpuTimes, cur: CpuTimes) -> CpuSample {
    let total = cur.total().saturating_sub(prev.total());
    if total == 0 {
        return CpuSample::default();
    }
    let pct = |before: u64, after: u64| -> f32 {
        (after.saturating_sub(before) as f64 * 100.0 / total as f64) as f32
    };
    CpuSample {
        user: pct(prev.user + prev.nice, cur.user + cur.nice),
        system: pct(
            prev.system + prev.irq + prev.softirq,
            cur.system + cur.irq + cur.softirq,
        ),
        iowait: pct(prev.iowait, cur.iowait),
        steal: pct(prev.steal, cur.steal),
        idle: pct(prev.idle, cur.idle),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Crit,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Ok => "OK",
            Level::Warn => "WARN",
            Level::Crit => "CRIT",
        }
    }
}

pub fn cpu_level(sample: CpuSample) -> (Level, Vec<String>) {
    let mut level = Level::Ok;
    let mut notes = Vec::new();
    if sample.steal >= 20.0 {
        level = Level::Crit;
        notes.push(format!(
            "CPU steal {:.0}%: noisy VPS neighbour",
            sample.steal
        ));
    } else if sample.steal >= 10.0 {
        if level == Level::Ok {
            level = Level::Warn;
        }
        notes.push(format!("CPU steal {:.0}%", sample.steal));
    }
    if sample.iowait >= 30.0 {
        level = Level::Crit;
        notes.push(format!("I/O wait {:.0}%: disk bottleneck", sample.iowait));
    } else if sample.iowait >= 15.0 {
        if level == Level::Ok {
            level = Level::Warn;
        }
        notes.push(format!("I/O wait {:.0}%", sample.iowait));
    }
    (level, notes)
}

#[derive(Debug, Clone, PartialEq)]
pub struct InodeRow {
    pub mount: String,
    pub fs_type: String,
    pub used: u64,
    pub total: u64,
    pub pct: f32,
}

const PSEUDO_FS: &[&str] = &[
    "tmpfs",
    "proc",
    "sysfs",
    "devtmpfs",
    "squashfs",
    "overlay",
    "devpts",
    "cgroup",
    "cgroup2",
    "securityfs",
    "pstore",
    "bpf",
    "debugfs",
    "tracefs",
    "mqueue",
    "hugetlbfs",
    "configfs",
    "fusectl",
    "autofs",
    "ramfs",
];

pub fn inode_level(pct: f32) -> Level {
    if pct >= 90.0 {
        Level::Crit
    } else if pct >= 80.0 {
        Level::Warn
    } else {
        Level::Ok
    }
}

pub fn parse_df_inodes(text: &str) -> Vec<InodeRow> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 7 {
            continue;
        }
        let fs_type = cols[1];
        if PSEUDO_FS.contains(&fs_type) {
            continue;
        }
        let used: u64 = cols[3].parse().unwrap_or(0);
        let total: u64 = cols[2].parse().unwrap_or(0);
        if total == 0 {
            continue;
        }
        let pct = cols[5].trim_end_matches('%').parse().unwrap_or(0.0);
        out.push(InodeRow {
            mount: cols[6..].join(" "),
            fs_type: fs_type.to_string(),
            used,
            total,
            pct,
        });
    }
    out.sort_by(|a, b| {
        b.pct
            .partial_cmp(&a.pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OomEvent {
    pub timestamp: String,
    pub victim: String,
    pub message: String,
}

pub fn oom_events(text: &str) -> Vec<OomEvent> {
    let mut out = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if !(lower.contains("out of memory: killed process")
            || lower.contains("oom-kill:")
            || lower.contains("killed process "))
        {
            continue;
        }
        let timestamp = line
            .split_whitespace()
            .next()
            .filter(|t| t.contains('-') || t.contains(':'))
            .unwrap_or("")
            .to_string();
        let victim = line
            .split("Killed process ")
            .nth(1)
            .or_else(|| line.split("oom-kill:").nth(1))
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        out.push(OomEvent {
            timestamp,
            victim,
            message: line.trim().to_string(),
        });
    }
    out.dedup_by(|a, b| a.message == b.message);
    out
}

pub fn state_name(hex: &str) -> &'static str {
    match hex.to_ascii_uppercase().as_str() {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" => "LISTEN",
        "0B" => "CLOSING",
        "0C" => "NEW_SYN_RECV",
        _ => "OTHER",
    }
}

pub fn parse_tcp_states(text: &str) -> BTreeMap<String, u64> {
    let mut map: BTreeMap<String, u64> = BTreeMap::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        *map.entry(state_name(cols[3]).to_string()).or_insert(0) += 1;
    }
    map
}

pub fn tcp_notes(states: &BTreeMap<String, u64>) -> Vec<String> {
    let get = |key: &str| states.get(key).copied().unwrap_or(0);
    let mut notes = Vec::new();
    if get("SYN_RECV") >= 30 {
        notes.push(format!("SYN_RECV {} (possible SYN flood)", get("SYN_RECV")));
    }
    if get("CLOSE_WAIT") >= 50 {
        notes.push(format!(
            "CLOSE_WAIT {} (an application is not closing sockets)",
            get("CLOSE_WAIT")
        ));
    }
    if get("TIME_WAIT") >= 2000 {
        notes.push(format!(
            "TIME_WAIT {} (heavy short-lived connections)",
            get("TIME_WAIT")
        ));
    }
    notes
}

#[derive(Debug, Clone, Default)]
pub struct TriageReport {
    pub cpu: CpuSample,
    pub cpu_level: Option<Level>,
    pub cpu_notes: Vec<String>,
    pub inodes: Vec<InodeRow>,
    pub oom: Vec<OomEvent>,
    pub tcp: BTreeMap<String, u64>,
    pub tcp_notes: Vec<String>,
    pub collected: String,
}

fn run(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

pub fn collect_report() -> TriageReport {
    let before = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| CpuTimes::parse_proc_stat(&t));
    std::thread::sleep(Duration::from_millis(200));
    let after = std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| CpuTimes::parse_proc_stat(&t));
    let cpu = match (before, after) {
        (Some(a), Some(b)) => cpu_delta(a, b),
        _ => CpuSample::default(),
    };
    let (cpu_level, cpu_notes) = cpu_level(cpu);
    let inodes = parse_df_inodes(&run("df", &["-PTi"]));
    let mut oom_text = run(
        "journalctl",
        &["-k", "-n", "200", "--no-pager", "-o", "short-iso"],
    );
    if oom_text.trim().is_empty() {
        oom_text = run("dmesg", &["-T"]);
        if oom_text.trim().is_empty() {
            oom_text = run("dmesg", &[]);
        }
    }
    let oom = oom_events(&oom_text);
    let mut tcp_text = std::fs::read_to_string("/proc/net/tcp").unwrap_or_default();
    tcp_text.push_str(&std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default());
    let tcp = parse_tcp_states(&tcp_text);
    let tcp_notes = tcp_notes(&tcp);
    TriageReport {
        cpu,
        cpu_level: Some(cpu_level),
        cpu_notes,
        inodes,
        oom,
        tcp,
        tcp_notes,
        collected: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_delta_computes_exact_percentages() {
        let prev = CpuTimes {
            user: 100,
            nice: 0,
            system: 50,
            idle: 800,
            iowait: 30,
            irq: 10,
            softirq: 10,
            steal: 0,
        };
        let cur = CpuTimes {
            user: 160,
            nice: 0,
            system: 70,
            idle: 860,
            iowait: 60,
            irq: 12,
            softirq: 18,
            steal: 20,
        };
        let sample = cpu_delta(prev, cur);
        // total delta = 200
        assert!((sample.user - 30.0).abs() < 0.01);
        assert!((sample.system - 15.0).abs() < 0.01);
        assert!((sample.iowait - 15.0).abs() < 0.01);
        assert!((sample.steal - 10.0).abs() < 0.01);
        assert!((sample.idle - 30.0).abs() < 0.01);
        assert_eq!(cpu_delta(prev, prev), CpuSample::default());
        let (level, _) = cpu_level(CpuSample {
            steal: 25.0,
            iowait: 35.0,
            ..Default::default()
        });
        assert_eq!(level, Level::Crit);
    }

    #[test]
    fn tcp_states_parse_from_proc_net() {
        let text = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1234 1\n   1: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000     0        0 1235 1\n   2: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1236 1\n";
        let states = parse_tcp_states(text);
        assert_eq!(states.get("LISTEN"), Some(&2));
        assert_eq!(states.get("ESTABLISHED"), Some(&1));
        assert_eq!(state_name("0A"), "LISTEN");
        assert_eq!(state_name("08"), "CLOSE_WAIT");
        assert_eq!(state_name("0C"), "NEW_SYN_RECV");
        let mut many = BTreeMap::new();
        many.insert("SYN_RECV".to_string(), 30);
        many.insert("CLOSE_WAIT".to_string(), 50);
        many.insert("TIME_WAIT".to_string(), 2000);
        assert_eq!(tcp_notes(&many).len(), 3);
    }

    #[test]
    fn oom_lines_are_extracted() {
        let text = "Dec 20 01:00:00 host kernel: Out of memory: Killed process 1234 (nginx) total-vm:1000kB\nDec 20 01:00:01 host kernel: oom-kill:constraint=CONSTRAINT_NONE,nodemask=1\nDec 20 01:00:02 host kernel: Killed process 5678 (redis-server) total-vm:2000kB\nordinary line\n";
        let events = oom_events(text);
        assert_eq!(events.len(), 3);
        assert!(events[0].victim.contains("1234"));
        assert!(events[1].message.contains("oom-kill"));
        assert!(events[2].victim.contains("redis-server"));
    }

    #[test]
    fn inode_thresholds_and_parsing() {
        assert_eq!(inode_level(10.0), Level::Ok);
        assert_eq!(inode_level(80.0), Level::Warn);
        assert_eq!(inode_level(90.0), Level::Crit);
        let text = "Filesystem     Type   Inodes IUsed IFree IUse% Mounted on\n/dev/sda1      ext4  100000 85000 15000   85% /\ntmpfs         tmpfs    1000   100   900   10% /run\n/dev/sdb1      xfs   200000 10000 190000    5% /data\n";
        let rows = parse_df_inodes(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].mount, "/");
        assert_eq!(rows[0].pct, 85.0);
        assert_eq!(rows[1].mount, "/data");
    }
}
