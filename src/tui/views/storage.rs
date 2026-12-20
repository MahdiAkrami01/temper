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
        for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() > 1
                && matches!(
                    cols[1],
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
            {
                continue;
            }
            disks.push(line.replace('\t', " "));
        }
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
        if text.lines().count() > 1 {
            swap.push(format!(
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
                swap.push(format!(
                    "{:<22} {:<10} {:>10} {:>10} {:>5}",
                    cols[0],
                    cols[1],
                    fmt(size),
                    fmt(used),
                    cols[4]
                ));
            }
        }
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
