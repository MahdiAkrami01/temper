// SPDX-License-Identifier: AGPL-3.0-or-later

//! Zero-subprocess live telemetry sampled directly from `/proc` once per
//! second. The sampler runs on a background thread and publishes an immutable
//! snapshot that any UI view can read without blocking.

use std::collections::BTreeMap;
use std::fs;
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct SystemMetrics {
    pub cpu_pct: f32,
    pub steal_pct: f32,
    pub ram_pct: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub swap_pct: f32,
    pub swap_used_mb: u64,
    pub swap_total_mb: u64,
    pub disk_pct: f32,
    pub disk_used_gb: f64,
    pub disk_total_gb: f64,
    pub load1: f32,
    pub load5: f32,
    pub load15: f32,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub updated_ms: u64,
}

/// Format a gauge heading as `Title  used / total  (XX%)`.
pub fn gauge_title(label: &str, used: &str, total: &str) -> String {
    // The Gauge widget renders the percentage itself; repeating it here would
    // print it twice.
    format!("{}  {} / {}", label, used, total)
}

impl SystemMetrics {
    pub fn swap_configured(&self) -> bool {
        self.swap_total_mb > 0
    }

    pub fn ram_title(&self) -> String {
        gauge_title(
            "RAM",
            &crate::sys::format_mb(self.ram_used_mb),
            &crate::sys::format_mb(self.ram_total_mb),
        )
    }

    pub fn swap_title(&self) -> String {
        if !self.swap_configured() {
            return "Swap / ZRAM — Not configured".to_string();
        }
        gauge_title(
            "Swap / ZRAM",
            &crate::sys::format_mb(self.swap_used_mb),
            &crate::sys::format_mb(self.swap_total_mb),
        )
    }

    pub fn disk_title(&self) -> String {
        gauge_title(
            "Disk /",
            &format!("{:.1} GiB", self.disk_used_gb),
            &format!("{:.1} GiB", self.disk_total_gb),
        )
    }

    pub fn load_avg(&self) -> String {
        format!("{:.2} / {:.2} / {:.2}", self.load1, self.load5, self.load15)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
    pub steal: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Parse the aggregate `cpu` line of `/proc/stat`.
pub fn parse_proc_stat(text: &str) -> Option<CpuTimes> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let mut fields = line.split_whitespace();
    fields.next()?; // "cpu"
    let values: Vec<u64> = fields.filter_map(|v| v.parse().ok()).collect();
    if values.len() < 4 {
        return None;
    }
    // Fields: user nice system idle iowait irq softirq steal guest guest_nice.
    // guest/guest_nice are already counted in user/nice, so summing all fields
    // would double-count them and skew the CPU percentage on VMs.
    let total: u64 = values.iter().take(8).sum();
    let idle = values[3] + values.get(4).copied().unwrap_or(0);
    let steal = values.get(7).copied().unwrap_or(0);
    Some(CpuTimes { total, idle, steal })
}

/// Compute busy and steal percentages between two samples.
pub fn cpu_delta(prev: CpuTimes, cur: CpuTimes) -> (f32, f32) {
    let dt = cur.total.saturating_sub(prev.total);
    if dt == 0 {
        return (0.0, 0.0);
    }
    let didle = cur.idle.saturating_sub(prev.idle);
    let dsteal = cur.steal.saturating_sub(prev.steal);
    let busy = (dt.saturating_sub(didle)) as f32 / dt as f32 * 100.0;
    let steal = dsteal as f32 / dt as f32 * 100.0;
    (busy.clamp(0.0, 100.0), steal.clamp(0.0, 100.0))
}

/// Parse `/proc/meminfo` into `(total_kb, available_kb)`.
pub fn parse_meminfo(text: &str) -> (u64, u64) {
    let mut total = 0;
    let mut avail = 0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
        }
    }
    (total, avail)
}

/// Parse `/proc/swaps` into `(total_kb, used_kb)`.
pub fn parse_swaps(text: &str) -> (u64, u64) {
    let mut total = 0;
    let mut used = 0;
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 4 {
            total += cols[2].parse::<u64>().unwrap_or(0);
            used += cols[3].parse::<u64>().unwrap_or(0);
        }
    }
    (total, used)
}

/// Parse `/proc/net/dev` into `iface -> (rx_bytes, tx_bytes)`, excluding `lo`.
pub fn parse_net_dev(text: &str) -> BTreeMap<String, (u64, u64)> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name == "lo" {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        if cols.len() >= 9 {
            out.insert(name.to_string(), (cols[0], cols[8]));
        }
    }
    out
}

/// Sum the receive and transmit byte counters for all non-loopback interfaces.
pub fn net_totals(map: &BTreeMap<String, (u64, u64)>) -> (u64, u64) {
    map.values()
        .fold((0u64, 0u64), |acc, (rx, tx)| (acc.0 + rx, acc.1 + tx))
}

/// Convert a byte delta over an elapsed duration into bytes per second.
pub fn rate_bps(prev: u64, cur: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 || cur < prev {
        return 0.0;
    }
    (cur - prev) as f64 / secs
}

/// Human-readable transfer rate.
pub fn format_rate(bps: f64) -> String {
    let bps = if bps.is_finite() && bps > 0.0 {
        bps
    } else {
        0.0
    };
    if bps >= 1024.0 * 1024.0 {
        format!("{:.1}M", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.1}K", bps / 1024.0)
    } else {
        format!("{:.0}B", bps)
    }
}

/// Render a compact unicode bar, e.g. `[██░░░░]`.
#[allow(dead_code)] // kept for tests and future views; the TUI now uses meter_spans
pub fn bar(pct: f32, width: usize) -> String {
    let width = width.max(1);
    let pct = pct.clamp(0.0, 100.0);
    let mut filled = (((pct / 100.0) * width as f32).round() as usize).min(width);
    if pct > 0.0 && filled == 0 {
        filled = 1;
    }
    let mut out = String::from("[");
    out.push_str(&"█".repeat(filled));
    out.push_str(&"·".repeat(width - filled));
    out.push(']');
    out
}

fn read_cpu() -> Option<CpuTimes> {
    parse_proc_stat(&fs::read_to_string("/proc/stat").ok()?)
}

fn read_mem() -> (u64, u64) {
    fs::read_to_string("/proc/meminfo")
        .map(|t| parse_meminfo(&t))
        .unwrap_or((0, 0))
}

fn read_swap() -> (u64, u64) {
    fs::read_to_string("/proc/swaps")
        .map(|t| parse_swaps(&t))
        .unwrap_or((0, 0))
}

fn read_net() -> BTreeMap<String, (u64, u64)> {
    fs::read_to_string("/proc/net/dev")
        .map(|t| parse_net_dev(&t))
        .unwrap_or_default()
}

fn read_load() -> (f32, f32, f32) {
    let text = fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let mut parts = text.split_whitespace();
    let a = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let b = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let c = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    (a, b, c)
}

fn read_disk() -> (f32, f64, f64) {
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let path = c"/";
    let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
    if rc != 0 || stat.f_blocks == 0 {
        return (0.0, 0.0, 0.0);
    }
    let frsize = stat.f_frsize.max(1);
    let total = stat.f_blocks as f64 * frsize as f64;
    let free = stat.f_bavail as f64 * frsize as f64;
    let used = (total - free).max(0.0);
    let pct = if total > 0.0 {
        (used / total * 100.0) as f32
    } else {
        0.0
    };
    (
        pct.clamp(0.0, 100.0),
        used / (1024.0 * 1024.0 * 1024.0),
        total / (1024.0 * 1024.0 * 1024.0),
    )
}

fn sample(prev_cpu: &mut Option<CpuTimes>, prev_net: &mut Option<(u64, u64)>) -> SystemMetrics {
    let cur_cpu = read_cpu();
    let (cpu_pct, steal_pct) = match (prev_cpu.as_ref(), cur_cpu.as_ref()) {
        (Some(p), Some(c)) => cpu_delta(*p, *c),
        _ => (0.0, 0.0),
    };
    if cur_cpu.is_some() {
        *prev_cpu = cur_cpu;
    }

    let (mem_total_kb, mem_avail_kb) = read_mem();
    let ram_total_mb = mem_total_kb / 1024;
    let ram_used_mb = mem_total_kb.saturating_sub(mem_avail_kb) / 1024;
    let ram_pct = if mem_total_kb > 0 {
        (mem_total_kb.saturating_sub(mem_avail_kb)) as f32 / mem_total_kb as f32 * 100.0
    } else {
        0.0
    };

    let (swap_total_kb, swap_used_kb) = read_swap();
    let swap_total_mb = swap_total_kb / 1024;
    let swap_used_mb = swap_used_kb / 1024;
    let swap_pct = if swap_total_kb > 0 {
        swap_used_kb as f32 / swap_total_kb as f32 * 100.0
    } else {
        0.0
    };

    let (disk_pct, disk_used_gb, disk_total_gb) = read_disk();
    let (load1, load5, load15) = read_load();

    let cur_net = read_net();
    let (rx, tx) = net_totals(&cur_net);
    let (rx_bps, tx_bps) = match prev_net.as_ref() {
        Some((prx, ptx)) => (
            rate_bps(*prx, rx, Duration::from_secs(1)),
            rate_bps(*ptx, tx, Duration::from_secs(1)),
        ),
        _ => (0.0, 0.0),
    };
    *prev_net = Some((rx, tx));

    SystemMetrics {
        cpu_pct: cpu_pct.clamp(0.0, 100.0),
        steal_pct: steal_pct.clamp(0.0, 100.0),
        ram_pct: ram_pct.clamp(0.0, 100.0),
        ram_used_mb,
        ram_total_mb,
        swap_pct: swap_pct.clamp(0.0, 100.0),
        swap_used_mb,
        swap_total_mb,
        disk_pct,
        disk_used_gb,
        disk_total_gb,
        load1,
        load5,
        load15,
        rx_bps,
        tx_bps,
        updated_ms: now_ms(),
    }
}

static SNAPSHOT: OnceLock<Mutex<SystemMetrics>> = OnceLock::new();
static STARTED: Once = Once::new();

/// Start the background sampler. Safe to call repeatedly; only the first call
/// spawns the thread.
pub fn start() {
    STARTED.call_once(|| {
        let mut prev_cpu = read_cpu();
        let mut prev_net = Some(net_totals(&read_net()));
        let first = sample(&mut prev_cpu, &mut prev_net);
        let _ = SNAPSHOT.get_or_init(|| Mutex::new(first));
        std::thread::spawn(move || {
            let mut tick = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(1000));
                let elapsed = tick.elapsed();
                tick = Instant::now();
                let mut snap = sample(&mut prev_cpu, &mut prev_net);
                // Normalise rates against the real elapsed time.
                let secs = elapsed.as_secs_f64().max(0.001);
                snap.rx_bps = snap.rx_bps * 1.0 / secs;
                snap.tx_bps = snap.tx_bps * 1.0 / secs;
                if let Some(cell) = SNAPSHOT.get() {
                    if let Ok(mut guard) = cell.lock() {
                        *guard = snap;
                    }
                }
            }
        });
    });
}

/// Read the latest snapshot. Starts the sampler on first use.
pub fn snapshot() -> SystemMetrics {
    start();
    SNAPSHOT
        .get()
        .and_then(|cell| cell.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

/// Colour threshold helper shared by gauges and the status bar.
pub fn level(pct: f32) -> u8 {
    if pct > 85.0 {
        2
    } else if pct >= 70.0 {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_stat_delta_computes_cpu_and_steal() {
        let a = parse_proc_stat("cpu  100 0 100 800 0 0 0 0 0 0\n").unwrap();
        let b = parse_proc_stat("cpu  100 0 100 900 0 0 0 20 0 0\n").unwrap();
        assert_eq!(a.total, 1000);
        assert_eq!(a.idle, 800);
        let (cpu, steal) = cpu_delta(a, b);
        // delta total 120, delta idle 100 => busy 16.67%, steal 20/120 = 16.67%
        assert!((cpu - 16.67).abs() < 0.2, "cpu={cpu}");
        assert!((steal - 16.67).abs() < 0.2, "steal={steal}");
    }

    #[test]
    fn guest_time_is_not_double_counted() {
        // guest/guest_nice are already part of user/nice; they must not be
        // added to the total again or the CPU percentage would shrink on VMs.
        let a = parse_proc_stat("cpu  100 0 100 800 0 0 0 0 0 0\n").unwrap();
        let b = parse_proc_stat("cpu  150 0 100 850 0 0 0 0 50 0\n").unwrap();
        assert_eq!(b.total, 1100, "guest time double-counted");
        let (cpu, _) = cpu_delta(a, b);
        assert!((cpu - 50.0).abs() < 0.2, "cpu={cpu}");
    }

    #[test]
    fn zero_delta_never_divides_by_zero() {
        let a = parse_proc_stat("cpu  1 2 3 4 5 6 7 8 9 10\n").unwrap();
        assert_eq!(cpu_delta(a, a), (0.0, 0.0));
        assert!(cpu_delta(a, a).0.is_finite());
        // Counters that appear to move backwards (should not happen, but
        // kernels and readers can race) are saturated, never negative/NaN.
        let (cpu, steal) = cpu_delta(
            a,
            CpuTimes {
                total: 0,
                idle: 0,
                steal: 0,
            },
        );
        assert_eq!((cpu, steal), (0.0, 0.0));
    }

    #[test]
    fn meminfo_and_swaps_parse() {
        let (total, avail) =
            parse_meminfo("MemTotal:       2048000 kB\nMemAvailable:    512000 kB\n");
        assert_eq!(total, 2_048_000);
        assert_eq!(avail, 512_000);
        let (st, su) =
            parse_swaps("Filename\tType\tSize\tUsed\tPriority\n/swapfile file 2097152 524288 -2\n");
        assert_eq!(st, 2_097_152);
        assert_eq!(su, 524_288);
    }

    #[test]
    fn net_dev_excludes_loopback_and_rates_are_sane() {
        let text = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 999999 0 0 0 0 0 0 0 999999 0 0 0 0 0 0 0
  eth0: 1000 0 0 0 0 0 0 0 2000 0 0 0 0 0 0 0
";
        let map = parse_net_dev(text);
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("eth0"), Some(&(1000, 2000)));
        let (rx, tx) = net_totals(&map);
        assert_eq!((rx, tx), (1000, 2000));
        assert!((rate_bps(1000, 3048, Duration::from_secs(1)) - 2048.0).abs() < 1.0);
    }

    #[test]
    fn formatting_is_stable() {
        assert_eq!(format_rate(0.0), "0B");
        assert_eq!(format_rate(148.0), "148B");
        assert_eq!(format_rate(2048.0), "2.0K");
        assert_eq!(format_rate(3.0 * 1024.0 * 1024.0), "3.0M");
        assert_eq!(bar(50.0, 6), "[███···]");
        assert_eq!(bar(0.0, 6), "[······]");
        assert_eq!(bar(1.0, 6), "[█·····]");
        assert_eq!(level(10.0), 0);
        assert_eq!(level(70.0), 1);
        assert_eq!(level(95.0), 2);
    }

    #[test]
    fn load_avg_formats_three_values() {
        let snap = SystemMetrics {
            load1: 0.5,
            load5: 1.25,
            load15: 2.0,
            ..SystemMetrics::default()
        };
        assert_eq!(snap.load_avg(), "0.50 / 1.25 / 2.00");
        assert_eq!(SystemMetrics::default().load_avg(), "0.00 / 0.00 / 0.00");
    }

    #[test]
    fn unified_snapshot_formats_gauges_consistently() {
        let snap = SystemMetrics {
            ram_used_mb: 2048,
            ram_total_mb: 4096,
            ram_pct: 50.0,
            swap_total_mb: 0,
            disk_used_gb: 12.5,
            disk_total_gb: 50.0,
            disk_pct: 25.0,
            ..SystemMetrics::default()
        };
        assert!(snap.ram_title().contains("2.0 GiB / 4.0 GiB"));
        assert!(!snap.ram_title().contains('%'));
        assert!(!snap.swap_configured());
        assert_eq!(snap.swap_title(), "Swap / ZRAM — Not configured");
        assert!(snap.disk_title().contains("12.5 GiB / 50.0 GiB"));
        assert!(!snap.disk_title().contains('%'));

        let configured = SystemMetrics {
            swap_used_mb: 512,
            swap_total_mb: 2048,
            swap_pct: 25.0,
            ..snap.clone()
        };
        assert!(configured.swap_configured());
        assert!(configured.swap_title().contains("512 MiB / 2.0 GiB"));
        assert!(!configured.swap_title().contains('%'));
        assert_eq!(
            gauge_title("Disk /", "12.5 GiB", "50.0 GiB"),
            configured.disk_title()
        );
    }
}
