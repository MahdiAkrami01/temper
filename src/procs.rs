// SPDX-License-Identifier: AGPL-3.0-or-later

//! Process table parsed directly from `/proc` (no `ps` subprocess), CRUD
//! queries (sort/filter) and guarded signal/renice actions.

use crate::audit;
use crate::sys::Ctx;
use crate::tui::hitmap::SortDir;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub rss_kb: u64,
    pub command: String,
    pub state: char,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ProcStat {
    pub state: char,
    pub ppid: u32,
    pub utime: u64,
    pub stime: u64,
}

/// Parse one `/proc/<pid>/stat` line, tolerating spaces and parentheses in the
/// process name by splitting after the final `)`.
pub fn parse_stat_line(line: &str) -> Option<ProcStat> {
    // Split after the LAST ')' so comm names with spaces/parentheses like
    // "(Web Content)" never shift the numeric fields.
    let after = line.rsplit_once(')')?.1;
    let fields: Vec<&str> = after.split_whitespace().collect();
    if fields.len() < 13 {
        return None;
    }
    Some(ProcStat {
        state: fields[0].chars().next().unwrap_or('?'),
        ppid: fields[1].parse().ok()?,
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
            ppid: second.ppid,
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcDetail {
    pub pid: u32,
    pub exe: String,
    pub cwd: String,
    pub fds: Vec<(u32, String)>,
    pub total_fds: usize,
}

fn io_note(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        "(permission denied)".to_string()
    } else {
        "(unreadable)".to_string()
    }
}

/// Read exe, cwd and open fds straight from `/proc` (no lsof, no subprocess).
pub fn collect_proc_detail(pid: u32) -> ProcDetail {
    let base = format!("/proc/{}", pid);
    let exe = match fs::read_link(format!("{}/exe", base)) {
        Ok(path) => path.to_string_lossy().to_string(),
        Err(e) => io_note(&e),
    };
    let cwd = match fs::read_link(format!("{}/cwd", base)) {
        Ok(path) => path.to_string_lossy().to_string(),
        Err(e) => io_note(&e),
    };
    let mut fds: Vec<(u32, String)> = Vec::new();
    let mut total_fds = 0usize;
    match fs::read_dir(format!("{}/fd", base)) {
        Ok(rd) => {
            let mut numbers: Vec<u32> = rd
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().and_then(|s| s.parse().ok()))
                .collect();
            numbers.sort_unstable();
            total_fds = numbers.len();
            for fd in numbers.into_iter().take(40) {
                let target = match fs::read_link(format!("{}/fd/{}", base, fd)) {
                    Ok(path) => path.to_string_lossy().to_string(),
                    Err(e) => io_note(&e),
                };
                fds.push((fd, target));
            }
        }
        Err(e) => {
            fds.push((0, io_note(&e)));
        }
    }
    ProcDetail {
        pid,
        exe,
        cwd,
        fds,
        total_fds,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcSortCol {
    Pid,
    User,
    #[default]
    Cpu,
    Mem,
    Rss,
    Command,
}

impl ProcSortCol {
    pub const ALL: [ProcSortCol; 6] = [
        ProcSortCol::Pid,
        ProcSortCol::User,
        ProcSortCol::Cpu,
        ProcSortCol::Mem,
        ProcSortCol::Rss,
        ProcSortCol::Command,
    ];

    pub fn index(self) -> usize {
        match self {
            ProcSortCol::Pid => 0,
            ProcSortCol::User => 1,
            ProcSortCol::Cpu => 2,
            ProcSortCol::Mem => 3,
            ProcSortCol::Rss => 4,
            ProcSortCol::Command => 5,
        }
    }

    pub fn from_index(idx: usize) -> Self {
        Self::ALL
            .get(idx % Self::ALL.len())
            .copied()
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            ProcSortCol::Pid => "PID",
            ProcSortCol::User => "USER",
            ProcSortCol::Cpu => "CPU%",
            ProcSortCol::Mem => "MEM%",
            ProcSortCol::Rss => "RSS",
            ProcSortCol::Command => "COMMAND",
        }
    }

    /// Numeric usage columns default to Desc; ids/names default to Asc.
    pub fn default_dir(self) -> SortDir {
        match self {
            ProcSortCol::Cpu | ProcSortCol::Mem | ProcSortCol::Rss => SortDir::Desc,
            _ => SortDir::Asc,
        }
    }

    pub fn next(self) -> Self {
        Self::from_index(self.index() + 1)
    }
}

#[derive(Debug, Clone)]
pub struct ProcDisplayRow {
    pub info: ProcInfo,
    pub tree_prefix: String,
    pub depth: usize,
    pub has_children: bool,
    pub collapsed: bool,
}

fn cmp_proc(a: &ProcInfo, b: &ProcInfo, col: ProcSortCol, dir: SortDir) -> Ordering {
    let ord = match col {
        ProcSortCol::Pid => a.pid.cmp(&b.pid),
        ProcSortCol::User => a.user.to_lowercase().cmp(&b.user.to_lowercase()),
        ProcSortCol::Cpu => a.cpu_pct.partial_cmp(&b.cpu_pct).unwrap_or(Ordering::Equal),
        ProcSortCol::Mem => a.mem_pct.partial_cmp(&b.mem_pct).unwrap_or(Ordering::Equal),
        ProcSortCol::Rss => a.rss_kb.cmp(&b.rss_kb),
        ProcSortCol::Command => a.command.to_lowercase().cmp(&b.command.to_lowercase()),
    };
    let ord = if dir == SortDir::Desc {
        ord.reverse()
    } else {
        ord
    };
    ord.then_with(|| a.pid.cmp(&b.pid))
}

fn proc_matches(p: &ProcInfo, query: &str) -> bool {
    query.is_empty()
        || p.command.to_ascii_lowercase().contains(query)
        || p.user.to_ascii_lowercase().contains(query)
        || p.pid.to_string().contains(query)
}

/// Flat or tree process rows: filter + sort, cycle-safe parent map, sibling
/// sorting at every level, folding and filter-with-ancestors.
pub fn build_process_rows(
    procs: &[ProcInfo],
    col: ProcSortCol,
    dir: SortDir,
    filter: &str,
    tree_mode: bool,
    collapsed: &BTreeSet<u32>,
) -> Vec<ProcDisplayRow> {
    let query = filter.trim().to_ascii_lowercase();
    if !tree_mode {
        let mut rows: Vec<ProcInfo> = procs
            .iter()
            .filter(|p| proc_matches(p, &query))
            .cloned()
            .collect();
        rows.sort_by(|a, b| cmp_proc(a, b, col, dir));
        return rows
            .into_iter()
            .map(|info| ProcDisplayRow {
                info,
                tree_prefix: String::new(),
                depth: 0,
                has_children: false,
                collapsed: false,
            })
            .collect();
    }
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut roots: Vec<u32> = Vec::new();
    for p in procs {
        let parent = p.ppid;
        if parent == 0 || parent == p.pid || !by_pid.contains_key(&parent) {
            roots.push(p.pid);
        } else {
            children.entry(parent).or_default().push(p.pid);
        }
    }
    // Reachability pass: a ppid cycle (a<->b) leaves nodes without a root, so
    // promote the first unreached node of each component to a root.
    let mut reached: HashSet<u32> = HashSet::new();
    let mut stack: Vec<u32> = roots.clone();
    while let Some(pid) = stack.pop() {
        if !reached.insert(pid) {
            continue;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    for p in procs {
        if !reached.contains(&p.pid) {
            roots.push(p.pid);
        }
    }
    roots.sort_by(|a, b| cmp_proc(by_pid[a], by_pid[b], col, dir));
    roots.dedup();
    for kids in children.values_mut() {
        kids.sort_by(|a, b| cmp_proc(by_pid[a], by_pid[b], col, dir));
    }
    let mut visible: HashSet<u32> = HashSet::new();
    if query.is_empty() {
        visible.extend(procs.iter().map(|p| p.pid));
    } else {
        for p in procs.iter().filter(|p| proc_matches(p, &query)) {
            let mut cur = p.pid;
            let mut guard: HashSet<u32> = HashSet::new();
            loop {
                if !guard.insert(cur) {
                    break;
                }
                visible.insert(cur);
                let Some(parent) = by_pid.get(&cur).map(|x| x.ppid) else {
                    break;
                };
                if parent == cur || !by_pid.contains_key(&parent) {
                    break;
                }
                cur = parent;
            }
        }
    }
    let mut out: Vec<ProcDisplayRow> = Vec::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut render_stack: Vec<(u32, String, usize, bool)> = Vec::new();
    for (i, root) in roots.iter().enumerate().rev() {
        render_stack.push((*root, String::new(), 0, i + 1 == roots.len()));
    }
    while let Some((pid, prefix, depth, is_last)) = render_stack.pop() {
        if !seen.insert(pid) || !visible.contains(&pid) {
            continue;
        }
        let Some(info) = by_pid.get(&pid) else {
            continue;
        };
        let kids: Vec<u32> = children
            .get(&pid)
            .map(|list| {
                list.iter()
                    .copied()
                    .filter(|k| visible.contains(k))
                    .collect()
            })
            .unwrap_or_default();
        let has_children = !kids.is_empty();
        let is_collapsed = has_children && collapsed.contains(&pid);
        let branch = if depth == 0 {
            String::new()
        } else if is_last {
            "└─ ".to_string()
        } else {
            "├─ ".to_string()
        };
        let indicator = if has_children {
            if is_collapsed {
                "▸ "
            } else {
                "▾ "
            }
        } else {
            ""
        };
        out.push(ProcDisplayRow {
            info: (*info).clone(),
            tree_prefix: format!("{}{}{}", prefix, branch, indicator),
            depth,
            has_children,
            collapsed: is_collapsed,
        });
        if is_collapsed {
            continue;
        }
        let child_prefix = format!(
            "{}{}",
            prefix,
            if depth == 0 {
                ""
            } else if is_last {
                "   "
            } else {
                "│  "
            }
        );
        for (i, kid) in kids.iter().enumerate().rev() {
            render_stack.push((*kid, child_prefix.clone(), depth + 1, i + 1 == kids.len()));
        }
    }
    out
}

/// Niceness values must be integers in `-20..=19`.
pub fn parse_niceness(raw: &str) -> Result<i32, String> {
    let value: i32 = raw
        .trim()
        .parse()
        .map_err(|_| "niceness must be an integer between -20 and 19".to_string())?;
    if !(-20..=19).contains(&value) {
        return Err("niceness must be an integer between -20 and 19".to_string());
    }
    Ok(value)
}

/// Hard guard before signalling or renicing a process from the UI.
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
    let trimmed = command.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return Err("refusing to signal a kernel thread".into());
    }
    let lower = command.to_ascii_lowercase();
    if lower.contains("sshd") {
        return Err("refusing to signal sshd: it can lock you out of the server".into());
    }
    Ok(())
}

/// Send one signal to a guarded process, honouring `--dry-run` and recording
/// the outcome in the audit trail.
pub fn signal_process(
    ctx: &mut Ctx,
    pid: u32,
    command: &str,
    sig: i32,
    label: &str,
) -> Result<String, String> {
    guard_kill(pid, command)?;
    let target = format!("{} ({})", pid, command);
    if ctx.dry_run {
        audit::append("processes", label, &target, true, "dry-run");
        return Ok(format!(
            "[dry-run] would send {} to PID {} ({})",
            label, pid, command
        ));
    }
    let result = send_signal(pid, sig);
    audit::append(
        "processes",
        label,
        &target,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "ok".into()),
    );
    result
        .map(|_| format!("Sent {} to PID {} ({})", label, pid, command))
        .map_err(|e| e.to_string())
}

/// Change a guarded process's niceness (`renice -n <v> -p <pid>`).
pub fn renice_process(
    ctx: &mut Ctx,
    pid: u32,
    command: &str,
    niceness: i32,
) -> Result<String, String> {
    let niceness = parse_niceness(&niceness.to_string())?;
    guard_kill(pid, command)?;
    let target = format!("{} ({})", pid, command);
    let argv = vec![
        "renice".to_string(),
        "-n".to_string(),
        niceness.to_string(),
        "-p".to_string(),
        pid.to_string(),
    ];
    let result = ctx
        .run_cmd(&format!("Renice PID {} to {}", pid, niceness), &argv)
        .map_err(|e| e.to_string());
    audit::append(
        "processes",
        "renice",
        &target,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .cloned()
            .unwrap_or_else(|| format!("niceness {}", niceness)),
    );
    result.map(|_| format!("Reniced PID {} to {}", pid, niceness))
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
    fn stat_line_tolerates_spaces_and_parentheses_in_comm() {
        let line = "1234 (weird process name) S 1 1234 1234 0 -1 4194560 100 0 0 0 55 66 0 0 20 0 1 0 1000 0 0";
        let stat = parse_stat_line(line).unwrap();
        assert_eq!(stat.state, 'S');
        assert_eq!(stat.ppid, 1);
        assert_eq!(stat.utime, 55);
        assert_eq!(stat.stime, 66);
        let chrome =
            "777 (Web Content) R 42 777 777 0 -1 4194560 100 0 0 0 7 9 0 0 20 0 1 0 1000 0 0";
        let stat = parse_stat_line(chrome).unwrap();
        assert_eq!(stat.state, 'R');
        assert_eq!(stat.ppid, 42);
        assert_eq!(stat.utime, 7);
        assert_eq!(stat.stime, 9);
        assert!(parse_stat_line("no parens here").is_none());
    }

    fn test_proc(
        pid: u32,
        ppid: u32,
        user: &str,
        cpu: f32,
        mem: f32,
        rss: u64,
        cmd: &str,
    ) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            user: user.into(),
            cpu_pct: cpu,
            mem_pct: mem,
            rss_kb: rss,
            command: cmd.into(),
            state: 'S',
        }
    }

    #[test]
    fn flat_rows_filter_and_sort_by_every_column() {
        let rows = vec![
            test_proc(30, 1, "root", 5.0, 10.0, 100, "nginx: worker"),
            test_proc(10, 1, "www", 50.0, 2.0, 900, "php-fpm"),
            test_proc(20, 1, "root", 1.0, 40.0, 500, "postgres"),
        ];
        let pids = |v: Vec<ProcDisplayRow>| v.iter().map(|r| r.info.pid).collect::<Vec<_>>();
        assert_eq!(
            pids(build_process_rows(
                &rows,
                ProcSortCol::Cpu,
                SortDir::Desc,
                "",
                false,
                &BTreeSet::new()
            )),
            vec![10, 30, 20]
        );
        assert_eq!(
            pids(build_process_rows(
                &rows,
                ProcSortCol::Cpu,
                SortDir::Asc,
                "",
                false,
                &BTreeSet::new()
            )),
            vec![20, 30, 10]
        );
        assert_eq!(
            pids(build_process_rows(
                &rows,
                ProcSortCol::Mem,
                SortDir::Desc,
                "",
                false,
                &BTreeSet::new()
            )),
            vec![20, 30, 10]
        );
        assert_eq!(
            pids(build_process_rows(
                &rows,
                ProcSortCol::Pid,
                SortDir::Asc,
                "",
                false,
                &BTreeSet::new()
            )),
            vec![10, 20, 30]
        );
        assert_eq!(
            pids(build_process_rows(
                &rows,
                ProcSortCol::Rss,
                SortDir::Desc,
                "",
                false,
                &BTreeSet::new()
            )),
            vec![10, 20, 30]
        );
        let filtered = build_process_rows(
            &rows,
            ProcSortCol::Cpu,
            SortDir::Desc,
            "NGINX",
            false,
            &BTreeSet::new(),
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].info.pid, 30);
        assert_eq!(
            build_process_rows(
                &rows,
                ProcSortCol::Cpu,
                SortDir::Desc,
                "www",
                false,
                &BTreeSet::new()
            )
            .len(),
            1
        );
        assert!(build_process_rows(
            &rows,
            ProcSortCol::Cpu,
            SortDir::Desc,
            "nope",
            false,
            &BTreeSet::new()
        )
        .is_empty());
        assert_eq!(ProcSortCol::from_index(2), ProcSortCol::Cpu);
        assert_eq!(ProcSortCol::Cpu.next(), ProcSortCol::Mem);
        assert_eq!(ProcSortCol::Command.next(), ProcSortCol::Pid);
        assert_eq!(ProcSortCol::Cpu.default_dir(), SortDir::Desc);
        assert_eq!(ProcSortCol::Pid.default_dir(), SortDir::Asc);
    }

    #[test]
    fn tree_rows_use_connectors_sibling_sorting_folding_and_ancestors() {
        let rows = vec![
            test_proc(1, 0, "root", 0.0, 0.0, 0, "systemd"),
            test_proc(10, 1, "root", 5.0, 0.0, 10, "worker-a"),
            test_proc(11, 1, "root", 50.0, 0.0, 11, "worker-b"),
            test_proc(12, 10, "www", 1.0, 0.0, 12, "grandchild"),
        ];
        let tree = build_process_rows(
            &rows,
            ProcSortCol::Pid,
            SortDir::Asc,
            "",
            true,
            &BTreeSet::new(),
        );
        let pids: Vec<u32> = tree.iter().map(|r| r.info.pid).collect();
        assert_eq!(pids, vec![1, 10, 12, 11]);
        let by_pid = |pid: u32| tree.iter().find(|r| r.info.pid == pid).unwrap().clone();
        assert_eq!(by_pid(1).tree_prefix, "▾ ");
        assert_eq!(by_pid(10).tree_prefix, "├─ ▾ ");
        assert_eq!(by_pid(12).tree_prefix, "│  └─ ");
        assert_eq!(by_pid(11).tree_prefix, "└─ ");
        assert!(by_pid(1).has_children);
        assert!(!by_pid(12).has_children);
        // Desc CPU sort orders siblings 11 before 10.
        let cpu = build_process_rows(
            &rows,
            ProcSortCol::Cpu,
            SortDir::Desc,
            "",
            true,
            &BTreeSet::new(),
        );
        let positions: Vec<u32> = cpu.iter().map(|r| r.info.pid).collect();
        assert!(positions.iter().position(|p| *p == 11) < positions.iter().position(|p| *p == 10));
        // Collapsing PID 1 hides its subtree.
        let mut collapsed = BTreeSet::new();
        collapsed.insert(1u32);
        let folded =
            build_process_rows(&rows, ProcSortCol::Pid, SortDir::Asc, "", true, &collapsed);
        assert_eq!(folded.len(), 1);
        assert!(folded[0].collapsed);
        // A filter keeps matching processes plus their ancestor chain.
        let filtered = build_process_rows(
            &rows,
            ProcSortCol::Pid,
            SortDir::Asc,
            "grandchild",
            true,
            &BTreeSet::new(),
        );
        let pids: Vec<u32> = filtered.iter().map(|r| r.info.pid).collect();
        assert_eq!(pids, vec![1, 10, 12]);
    }

    #[test]
    fn proc_detail_reads_self_from_proc_without_subprocesses() {
        let detail = collect_proc_detail(std::process::id());
        assert_eq!(detail.pid, std::process::id());
        assert!(!detail.exe.is_empty());
        assert_ne!(detail.exe, "(unreadable)");
        assert!(!detail.cwd.is_empty());
        assert!(detail.total_fds > 0);
        assert!(!detail.fds.is_empty());
        assert!(detail.fds.len() <= 40);
        // A process that does not exist degrades gracefully.
        let missing = collect_proc_detail(4_000_000_000);
        assert!(missing.exe.contains("unreadable") || missing.exe.contains("denied"));
    }

    #[test]
    fn tree_cycles_terminate_and_render_each_pid_once() {
        let rows = vec![
            test_proc(20, 21, "root", 0.0, 0.0, 0, "cycle-a"),
            test_proc(21, 20, "root", 0.0, 0.0, 0, "cycle-b"),
            test_proc(30, 30, "root", 0.0, 0.0, 0, "self-parent"),
        ];
        let tree = build_process_rows(
            &rows,
            ProcSortCol::Pid,
            SortDir::Asc,
            "",
            true,
            &BTreeSet::new(),
        );
        let mut pids: Vec<u32> = tree.iter().map(|r| r.info.pid).collect();
        pids.sort_unstable();
        assert_eq!(pids, vec![20, 21, 30]);
        assert_eq!(tree.len(), 3);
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
    fn kill_guard_refuses_init_self_kernel_threads_and_sshd() {
        assert!(guard_kill(1, "systemd").is_err());
        assert!(guard_kill(std::process::id(), "temper").is_err());
        assert!(guard_kill(42, "[kworker/0:1]").is_err());
        assert!(guard_kill(42, "sshd-session").is_err());
        assert!(guard_kill(42, "nginx").is_ok());
    }

    #[test]
    fn niceness_is_clamped_to_minus_twenty_through_nineteen() {
        assert_eq!(parse_niceness("-20"), Ok(-20));
        assert_eq!(parse_niceness("0"), Ok(0));
        assert_eq!(parse_niceness("19"), Ok(19));
        assert!(parse_niceness("-21").is_err());
        assert!(parse_niceness("20").is_err());
        assert!(parse_niceness("abc").is_err());
    }
}
