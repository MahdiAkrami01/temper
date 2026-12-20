// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, wrap_text};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use std::process::Command;

/// Collect disk and swap facts off the UI thread.
pub fn collect_storage() -> (Vec<String>, Vec<String>) {
    let mut disks = vec!["Physical disks".to_string()];
    let info = crate::vpsinfo::collect();
    for disk in &info.disks {
        disks.push(format!(
            "{}  {:.1} GiB  {}  {}",
            disk.name,
            disk.size_gb,
            disk.model,
            if disk.rotational { "HDD" } else { "SSD" }
        ));
    }
    disks.push("Mounted filesystems".to_string());
    if let Ok(out) = Command::new("df").arg("-PTh").output() {
        disks.extend(filter_df_mounts(&String::from_utf8_lossy(&out.stdout)));
    }
    disks.push("Inode usage".to_string());
    if let Ok(out) = Command::new("df").arg("-PTi").output() {
        for row in crate::triage::parse_df_inodes(&String::from_utf8_lossy(&out.stdout)) {
            disks.push(format!(
                "{}  {}  inodes {}/{} ({:.0}%)",
                row.mount, row.fs_type, row.used, row.total, row.pct
            ));
        }
    }
    let mut swap = vec!["Memory & Swap".to_string()];
    let live = crate::sys::metrics::snapshot();
    swap.push(live.ram_title());
    swap.push(live.swap_title());
    swap.push("Active swap devices".to_string());
    if let Ok(text) = std::fs::read_to_string("/proc/swaps") {
        swap.extend(parse_proc_swaps(&text));
    }
    swap.push("ZRAM & kernel".to_string());
    if let Ok(out) = Command::new("zramctl")
        .args(["--noheadings", "--output", "NAME,ALGORITHM,DISKSIZE"])
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            swap.push(format!("zram: {}", line.trim().replace('\t', " ")));
        }
    } else if let Ok(bytes) = std::fs::read_to_string("/sys/block/zram0/disksize") {
        if let Ok(bytes) = bytes.trim().parse::<u64>() {
            swap.push(format!("zram0 size={} MiB", bytes / 1_048_576));
        }
    }
    if let Ok(v) = std::fs::read_to_string("/proc/sys/vm/swappiness") {
        swap.push(format!("vm.swappiness={}", v.trim()));
    }
    (disks, swap)
}

fn is_pseudo_fs(fs_type: &str) -> bool {
    matches!(
        fs_type,
        "tmpfs"
            | "devtmpfs"
            | "overlay"
            | "squashfs"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "efivarfs"
            | "autofs"
            | "devpts"
            | "fusectl"
            | "pstore"
            | "bpf"
            | "tracefs"
            | "debugfs"
            | "securityfs"
    )
}

/// Filter pseudo-filesystems from `df -PTh` output and replace tabs with spaces.
pub fn filter_df_mounts(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() > 1 && is_pseudo_fs(cols[1]) {
            continue;
        }
        out.push(line.replace('\t', " "));
    }
    out
}

/// Parse `/proc/swaps` into aligned, tab-free rows with human-readable sizes.
pub fn parse_proc_swaps(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if text.lines().count() > 1 {
        out.push(format!(
            "{:<22} {:<10} {:>10} {:>10} {:>5}",
            "DEVICE", "TYPE", "SIZE", "USED", "PRIO"
        ));
    }
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 5 {
            let fmt = |kb: u64| {
                if kb >= 1_048_576 {
                    format!("{:.1} GiB", kb as f64 / 1_048_576.0)
                } else {
                    format!("{:.0} MiB", kb as f64 / 1024.0)
                }
            };
            let size = cols[2].parse::<u64>().unwrap_or(0);
            let used = cols[3].parse::<u64>().unwrap_or(0);
            out.push(format!(
                "{:<22} {:<10} {:>10} {:>10} {:>5}",
                cols[0],
                cols[1],
                fmt(size),
                fmt(used),
                cols[4]
            ));
        }
    }
    out
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.storage_sub == 2 {
        return crate::tui::views::tools::render_cleanup(frame, area, app);
    }
    let title = if app.storage_sub == 0 {
        "Disks"
    } else {
        "Swap / ZRAM"
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" Storage — {} ", title),
            theme::accent(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let lines_src = if app.storage_sub == 0 {
        &app.storage.disks
    } else {
        &app.storage.swap
    };
    let mut lines: Vec<Line> = Vec::new();
    if lines_src.is_empty() {
        lines.push(Line::from(Span::styled(
            "Collecting storage data…",
            theme::muted(),
        )));
    }
    for raw in lines_src {
        let style = if matches!(
            raw.as_str(),
            "Physical disks"
                | "Mounted filesystems"
                | "Inode usage"
                | "Memory & Swap"
                | "Active swap devices"
                | "ZRAM & kernel"
        ) {
            theme::accent()
        } else {
            theme::base()
        };
        for part in wrap_text(raw, inner.width as usize) {
            lines.push(Line::from(Span::styled(part, style)));
        }
    }
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.storage.scroll = app.storage.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.storage.scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_swaps_are_aligned_without_tabs() {
        let raw = "Filename\t\tType\t\tSize\t\tUsed\t\tPriority\n/swapfile\t\tfile\t\t2097148\t\t0\t\t-2\n/dev/sda3\t\tpartition\t\t8388604\t\t1024\t\t-3\n";
        let rows = parse_proc_swaps(raw);
        assert_eq!(rows.len(), 3);
        assert!(rows[0].starts_with("DEVICE"));
        assert!(rows[0].contains("TYPE"));
        for row in &rows {
            assert!(!row.contains('\t'), "tab leaked into row: {row:?}");
        }
        // Column starts line up across the header and every data row.
        let type_col = rows[0].find("TYPE").unwrap();
        assert_eq!(rows[1].rfind("file").unwrap(), type_col);
        assert!(rows[1][type_col..].starts_with("file"));
        assert!(rows[2][type_col..].starts_with("partition"));
        assert!(rows[1].contains("2.0 GiB"));
        assert!(rows[2].contains("8.0 GiB"));
        assert!(rows[2].contains("-3"));
    }

    #[test]
    fn df_filter_drops_pseudo_filesystems_and_tabs() {
        let raw = "Filesystem\tType\tSize\tUsed\tAvail\tUse%\tMounted on\n/dev/sda1\text4\t100G\t20G\t80G\t20%\t/\ntmpfs\ttmpfs\t1G\t1M\t1G\t1%\t/run\noverlay\toverlay\t50G\t10G\t40G\t20%\t/var/lib/docker\n/dev/sdb1\txfs\t200G\t5G\t195G\t3%\t/data\n";
        let rows = filter_df_mounts(raw);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].contains("/dev/sda1"));
        assert!(rows[1].contains("/dev/sdb1"));
        assert!(!rows
            .iter()
            .any(|r| r.contains("tmpfs") || r.contains("overlay")));
        assert!(rows.iter().all(|r| !r.contains('\t')));
    }
}
