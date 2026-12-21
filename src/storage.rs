// SPDX-License-Identifier: AGPL-3.0-or-later

//! Storage CRUD backend for `SYSTEM > Storage` (`Disks | Mounts | Swap | Cleanup`):
//! lsblk/SMART/usage collection, `/proc/mounts` + `/etc/fstab` parsing and
//! guarded mount/fstab/swap actions. All writes honor `--dry-run` and are audited.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlockDevice {
    pub name: String,
    pub size: u64,
    pub dev_type: String,
    pub fstype: String,
    pub mountpoint: String,
    pub model: String,
    pub smart: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RaidArray {
    pub device: String,
    pub level: String,
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LvmVolume {
    pub vg: String,
    pub lv: String,
    pub size: String,
    pub attr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StorageDisks {
    pub devices: Vec<BlockDevice>,
    pub usage: Vec<(String, String)>,
    pub raid: Vec<RaidArray>,
    pub lvm: Vec<LvmVolume>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MountRow {
    pub source: String,
    pub target: String,
    pub fstype: String,
    pub options: String,
    pub mounted: bool,
    pub in_fstab: bool,
}

/// Kernel/pseudo filesystems that are not real storage. A mount listed in
/// `/etc/fstab` is always treated as real, even when it is `tmpfs`.
pub fn is_virtual_mount(row: &MountRow) -> bool {
    if row.in_fstab {
        return false;
    }
    const VIRTUAL: &[&str] = &[
        "sysfs",
        "proc",
        "devtmpfs",
        "devpts",
        "tmpfs",
        "cgroup",
        "cgroup2",
        "pstore",
        "efivarfs",
        "bpf",
        "configfs",
        "selinuxfs",
        "autofs",
        "tracefs",
        "hugetlbfs",
        "mqueue",
        "debugfs",
        "fusectl",
        "securityfs",
        "rpc_pipefs",
        "nsfs",
        "ramfs",
        "binfmt_misc",
        "overlay",
        "squashfs",
        "fuse.portal",
        "fuse.gvfsd-fuse",
    ];
    let fstype = row.fstype.to_ascii_lowercase();
    VIRTUAL.iter().any(|kind| fstype == *kind)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FstabEntry {
    pub source: String,
    pub target: String,
    pub fstype: String,
    pub options: String,
    pub dump: String,
    pub pass: String,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SwapRow {
    pub filename: String,
    pub kind: String,
    pub size_kb: u64,
    pub used_kb: u64,
    pub priority: i32,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StorageSnapshot {
    pub disks: StorageDisks,
    pub mounts: Vec<MountRow>,
    pub swaps: Vec<SwapRow>,
    pub zram_active: bool,
    pub zram_size: String,
    pub zram_algo: String,
}

pub fn format_bytes(bytes: u64) -> String {
    let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb >= 1.0 {
        format!("{:.1} GiB", gb)
    } else {
        format!("{:.0} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn parse_lsblk_pairs_line(line: &str) -> Vec<(String, String)> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let key_start = i;
        while i < chars.len() && chars[i] != '=' {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let key: String = chars[key_start..i].iter().collect();
        i += 1; // skip '='
        let mut value = String::new();
        if i < chars.len() && chars[i] == '"' {
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                    value.push(chars[i]);
                    i += 1;
                } else if chars[i] == '"' {
                    i += 1;
                    break;
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
        } else {
            let val_start = i;
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            value = chars[val_start..i].iter().collect();
        }
        out.push((key.trim().to_string(), value));
    }
    out
}

/// Parse `lsblk -P -b -o NAME,SIZE,TYPE,FSTYPE,MOUNTPOINT,MODEL` output.
pub fn parse_lsblk_pairs(text: &str) -> Vec<BlockDevice> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let pairs = parse_lsblk_pairs_line(line);
        if pairs.is_empty() {
            continue;
        }
        let mut dev = BlockDevice::default();
        for (key, value) in pairs {
            match key.as_str() {
                "NAME" => dev.name = value,
                "SIZE" => dev.size = value.trim().parse::<u64>().unwrap_or(0),
                "TYPE" => dev.dev_type = value,
                "FSTYPE" => dev.fstype = value,
                "MOUNTPOINT" => dev.mountpoint = value,
                "MODEL" => dev.model = value,
                _ => {}
            }
        }
        if !dev.name.is_empty() {
            out.push(dev);
        }
    }
    out
}

pub fn parse_du_output(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 2 {
            continue;
        }
        let Ok(kb) = cols[0].parse::<u64>() else {
            continue;
        };
        let path = cols[1..].join(" ");
        out.push((path, format_bytes(kb.saturating_mul(1024))));
    }
    out
}

/// Parse `/proc/mdstat` into software RAID arrays.
pub fn parse_mdstat(text: &str) -> Vec<RaidArray> {
    let mut out: Vec<RaidArray> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim_end();
        if line.trim().is_empty() || line.starts_with("Personalities") || line.starts_with("unused")
        {
            continue;
        }
        if let Some((left, right)) = line.split_once(" : ") {
            let device = left.trim().to_string();
            if device.is_empty() {
                continue;
            }
            let tokens: Vec<&str> = right.split_whitespace().collect();
            let state = tokens.first().copied().unwrap_or("").to_string();
            let level = tokens
                .iter()
                .find(|t| {
                    t.starts_with("raid") || t.starts_with("linear") || t.starts_with("multipath")
                })
                .copied()
                .unwrap_or("")
                .to_string();
            let level_ref = level.as_str();
            let members: Vec<&str> = tokens
                .iter()
                .skip(1)
                .filter(|t| !t.starts_with("raid") && **t != level_ref)
                .copied()
                .collect();
            let detail = members.join(" ");
            out.push(RaidArray {
                device,
                level,
                state,
                detail,
            });
        } else if line.starts_with(' ') && !out.is_empty() {
            // Indented continuation: block counts and [UU] sync state.
            let extra = line.trim();
            if extra.contains("blocks") || extra.contains('[') {
                if let Some(last) = out.last_mut() {
                    if !last.detail.is_empty() {
                        last.detail.push_str("  ");
                    }
                    last.detail.push_str(extra);
                }
            }
        }
    }
    out
}

/// Parse `lvs --noheadings --separator '|' -o vg_name,lv_name,lv_size,lv_attr`.
pub fn parse_lvs(text: &str) -> Vec<LvmVolume> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('|').map(str::trim).collect();
        if cols.len() < 4 || cols[0].is_empty() || cols[1].is_empty() {
            continue;
        }
        out.push(LvmVolume {
            vg: cols[0].to_string(),
            lv: cols[1].to_string(),
            size: cols[2].to_string(),
            attr: cols[3].to_string(),
        });
    }
    out
}

fn smart_health(name: &str) -> String {
    if !have("smartctl") {
        return String::new();
    }
    let dev = format!("/dev/{}", name);
    let Ok(out) = Command::new("smartctl").args(["-H", &dev]).output() else {
        return String::new();
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let upper = text.to_ascii_uppercase();
    if upper.contains("PASSED") {
        "PASSED".into()
    } else if upper.contains("FAILED") {
        "FAILED".into()
    } else {
        String::new()
    }
}

/// Collect block devices, best-effort SMART health and top-level directory
/// usage. Runs subprocesses: call it on a worker thread.
pub fn collect_disks() -> StorageDisks {
    let mut devices = Vec::new();
    if have("lsblk") {
        if let Ok(out) = Command::new("lsblk")
            .args(["-P", "-b", "-o", "NAME,SIZE,TYPE,FSTYPE,MOUNTPOINT,MODEL"])
            .output()
        {
            if out.status.success() {
                devices = parse_lsblk_pairs(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    for dev in &mut devices {
        // SMART health only applies to whole disks; partitions share it.
        if dev.dev_type == "disk" {
            dev.smart = smart_health(&dev.name);
        }
    }
    let mut usage = Vec::new();
    let dirs: Vec<&str> = ["/var", "/home", "/opt", "/usr", "/tmp", "/etc"]
        .into_iter()
        .filter(|d| Path::new(d).is_dir())
        .collect();
    if have("du") && !dirs.is_empty() {
        let mut args: Vec<&str> = vec!["-x", "-s", "-k"];
        args.extend(dirs.iter().copied());
        if let Ok(out) = Command::new("du").args(&args).output() {
            if out.status.success() {
                usage = parse_du_output(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    let raid = fs::read_to_string("/proc/mdstat")
        .map(|t| parse_mdstat(&t))
        .unwrap_or_default();
    let mut lvm = Vec::new();
    if have("lvs") {
        if let Ok(out) = Command::new("lvs")
            .args([
                "--noheadings",
                "--separator",
                "|",
                "-o",
                "vg_name,lv_name,lv_size,lv_attr",
            ])
            .output()
        {
            if out.status.success() {
                lvm = parse_lvs(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    StorageDisks {
        devices,
        usage,
        raid,
        lvm,
    }
}

fn unescape_octal(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let oct = &text[i + 1..i + 4];
            if oct.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                if let Ok(val) = u8::from_str_radix(oct, 8) {
                    out.push(val as char);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Parse `/proc/mounts` rows (`source target fstype options ...`).
pub fn parse_proc_mounts(text: &str) -> Vec<MountRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        out.push(MountRow {
            source: unescape_octal(cols[0]),
            target: unescape_octal(cols[1]),
            fstype: cols[2].to_string(),
            options: cols[3].to_string(),
            mounted: true,
            in_fstab: false,
        });
    }
    out
}

/// Parse `/etc/fstab` lines with six fields.
pub fn parse_fstab_entries(text: &str) -> Vec<FstabEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        out.push(FstabEntry {
            source: cols[0].to_string(),
            target: cols[1].to_string(),
            fstype: cols[2].to_string(),
            options: cols[3].to_string(),
            dump: cols[4].to_string(),
            pass: cols[5].to_string(),
            raw: trimmed.to_string(),
        });
    }
    out
}

/// Merge mounted filesystems with fstab entries into selectable rows.
pub fn build_mount_rows(proc_text: &str, fstab_text: &str) -> Vec<MountRow> {
    let fstab = parse_fstab_entries(fstab_text);
    let mut rows = parse_proc_mounts(proc_text);
    for row in &mut rows {
        row.in_fstab = fstab.iter().any(|entry| entry.target == row.target);
    }
    for entry in fstab {
        if !rows.iter().any(|row| row.target == entry.target) {
            rows.push(MountRow {
                source: entry.source,
                target: entry.target,
                fstype: entry.fstype,
                options: entry.options,
                mounted: false,
                in_fstab: true,
            });
        }
    }
    rows
}

/// Validate a strict six-field fstab line with no control characters.
pub fn validate_fstab_line(line: &str) -> Result<(), String> {
    if line
        .chars()
        .any(|c| c.is_control() || c == '\n' || c == '\r')
    {
        return Err("fstab entry must be a single line without control characters".into());
    }
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Err("fstab entry is empty".into());
    }
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() != 6 {
        return Err(format!(
            "fstab entry needs exactly 6 fields (got {})",
            cols.len()
        ));
    }
    if cols[0].is_empty() {
        return Err("fstab source is empty".into());
    }
    let swap_target = cols[2] == "swap" && matches!(cols[1], "none" | "swap");
    if !swap_target && (!cols[1].starts_with('/') || cols[1].contains('\0')) {
        return Err("fstab mount point must be an absolute path".into());
    }
    if !cols[2]
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return Err(format!("invalid fstab filesystem '{}'", cols[2]));
    }
    if cols[3].is_empty() {
        return Err("fstab options are empty".into());
    }
    if !matches!(cols[4], "0" | "1") {
        return Err("fstab dump field must be 0 or 1".into());
    }
    if !matches!(cols[5], "0" | "1" | "2") {
        return Err("fstab pass field must be 0, 1 or 2".into());
    }
    Ok(())
}

pub fn append_fstab_line(existing: &str, line: &str) -> Result<String, String> {
    validate_fstab_line(line)?;
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(line.trim());
    out.push('\n');
    Ok(out)
}

fn normalize_mount(target: &str) -> String {
    let mut t = target.trim().to_string();
    while t.len() > 1 && t.ends_with('/') {
        t.pop();
    }
    t
}

/// Critical mount points that must never be unmounted.
pub fn is_protected_mount(target: &str) -> bool {
    let t = normalize_mount(target);
    matches!(
        t.as_str(),
        "/" | "/boot" | "/boot/efi" | "/usr" | "/var" | "/proc" | "/sys" | "/dev" | "/run"
    )
}

fn valid_mount_point(target: &str) -> Result<String, String> {
    let t = normalize_mount(target);
    if t.is_empty() || !t.starts_with('/') || t.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("invalid mount point '{}'", target));
    }
    Ok(t)
}

fn audit_storage(action: &str, target: &str, result: &Result<()>, dry_run: bool) {
    let detail = match result {
        Ok(()) => {
            if dry_run {
                "dry-run".to_string()
            } else {
                "ok".to_string()
            }
        }
        Err(e) => e.to_string(),
    };
    audit::append("storage", action, target, result.is_ok(), detail);
}

pub fn mount_target(ctx: &mut Ctx, target: &str) -> Result<String> {
    let target = valid_mount_point(target).map_err(|e| anyhow!(e))?;
    let result = ctx.run_cmd(&format!("Mount {}", target), &["mount", target.as_str()]);
    audit_storage("mount", &target, &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would mount {}", target)
        } else {
            format!("Mounted {}", target)
        }
    })
}

pub fn umount_target(ctx: &mut Ctx, target: &str) -> Result<String> {
    let target = valid_mount_point(target).map_err(|e| anyhow!(e))?;
    if is_protected_mount(&target) {
        let msg = format!("refusing to unmount protected mount point '{}'", target);
        audit::append("storage", "umount", &target, false, &msg);
        return Err(anyhow!(msg));
    }
    let result = ctx.run_cmd(&format!("Unmount {}", target), &["umount", target.as_str()]);
    audit_storage("umount", &target, &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would unmount {}", target)
        } else {
            format!("Unmounted {}", target)
        }
    })
}

pub fn add_fstab_entry(ctx: &mut Ctx, line: &str) -> Result<String> {
    validate_fstab_line(line).map_err(|e| anyhow!(e))?;
    let line = line.trim();
    let existing = fs::read_to_string("/etc/fstab").unwrap_or_default();
    let content = append_fstab_line(&existing, line).map_err(|e| anyhow!(e))?;
    ctx.write_config_file("/etc/fstab", 0o644, &content);
    let reload = ctx.run_cmd(
        "Reload systemd manager configuration",
        &["systemctl", "daemon-reload"],
    );
    audit_storage("fstab-add", line, &reload, ctx.dry_run);
    reload.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would add fstab entry: {}", line)
        } else {
            format!("Added fstab entry: {}", line)
        }
    })
}

/// Parse `/proc/swaps` into selectable swap rows.
pub fn parse_proc_swaps_rows(text: &str) -> Vec<SwapRow> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let filename = cols[0].to_string();
        if filename.is_empty() {
            continue;
        }
        out.push(SwapRow {
            filename,
            kind: cols[1].to_string(),
            size_kb: cols[2].parse::<u64>().unwrap_or(0),
            used_kb: cols[3].parse::<u64>().unwrap_or(0),
            priority: cols[4].parse::<i32>().unwrap_or(0),
            active: true,
        });
    }
    out
}

/// Parse swapfile size strings (`64`, `512M`, `2G`, `0.5G`, `1T`) into MiB.
pub fn parse_swap_size(raw: &str) -> Result<u64, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("invalid swapfile size".into());
    }
    let last = raw.chars().last().unwrap();
    let (number, factor) = if last.is_ascii_alphabetic() {
        let number = &raw[..raw.len() - last.len_utf8()];
        let factor = match last.to_ascii_uppercase() {
            'K' => 1.0 / 1024.0,
            'M' => 1.0,
            'G' => 1024.0,
            'T' => 1024.0 * 1024.0,
            _ => return Err(format!("unsupported swapfile size suffix '{}'", last)),
        };
        (number, factor)
    } else {
        (raw, 1.0)
    };
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err(format!("invalid swapfile size '{}'", raw));
    }
    let value: f64 = number
        .parse()
        .map_err(|_| format!("invalid swapfile size '{}'", raw))?;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!("invalid swapfile size '{}'", raw));
    }
    let mib = (value * factor).round();
    if mib < 64.0 {
        return Err("swapfile must be at least 64 MiB".into());
    }
    if mib > 16.0 * 1024.0 * 1024.0 {
        return Err("swapfile size is too large".into());
    }
    Ok(mib as u64)
}

pub fn validate_swap_path(path: &str) -> Result<String, String> {
    let path = path.trim();
    if path.is_empty()
        || !path.starts_with('/')
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("invalid swapfile path '{}'", path));
    }
    let mut normalized = String::from("/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => return Err("swapfile path must not contain '..'".into()),
            s => parts.push(s),
        }
    }
    normalized.push_str(&parts.join("/"));
    if normalized == "/" {
        return Err("invalid swapfile path '/'".into());
    }
    Ok(normalized)
}

pub fn parse_swapfile_input(raw: &str) -> Result<(String, u64), String> {
    let raw = raw.trim();
    let mut parts = raw.splitn(2, char::is_whitespace);
    let path = parts.next().unwrap_or("").trim();
    let size = parts.next().unwrap_or("").trim();
    if path.is_empty() || size.is_empty() {
        return Err("expected: <path> <size>, for example /swapfile 2G".into());
    }
    let path = validate_swap_path(path)?;
    let size_mb = parse_swap_size(size)?;
    Ok((path, size_mb))
}

pub fn create_swapfile(ctx: &mut Ctx, path: &str, size_mb: u64) -> Result<String> {
    let path = validate_swap_path(path).map_err(|e| anyhow!(e))?;
    if size_mb < 64 {
        return Err(anyhow!("swapfile must be at least 64 MiB"));
    }
    if Path::new(&path).exists() {
        let msg = format!("{} already exists", path);
        audit::append("storage", "swap-create", &path, false, &msg);
        return Err(anyhow!(msg));
    }
    if ctx.dry_run {
        audit::append("storage", "swap-create", &path, true, "dry-run");
        return Ok(format!(
            "[dry-run] would create a {} MiB swapfile at {}",
            size_mb, path
        ));
    }
    let size_arg = format!("{}M", size_mb);
    let mut allocated = ctx.run_cmd(
        &format!("Allocate swapfile {}", path),
        &["fallocate", "-l", size_arg.as_str(), path.as_str()],
    );
    if allocated.is_err() {
        let count_arg = size_mb.to_string();
        allocated = ctx.run_cmd(
            &format!("Allocate swapfile {} (dd)", path),
            &[
                "dd",
                "if=/dev/zero",
                &format!("of={}", path),
                "bs=1M",
                &format!("count={}", count_arg),
                "status=none",
            ],
        );
    }
    if let Err(e) = allocated {
        audit::append("storage", "swap-create", &path, false, e.to_string());
        return Err(e);
    }
    use std::os::unix::fs::PermissionsExt;
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
        audit::append("storage", "swap-create", &path, false, e.to_string());
        return Err(anyhow!("could not chmod {}: {}", path, e));
    }
    ctx.run_cmd(
        &format!("Format swapfile {}", path),
        &["mkswap", path.as_str()],
    )?;
    ctx.run_cmd(
        &format!("Enable swapfile {}", path),
        &["swapon", path.as_str()],
    )?;
    let line = format!("{} none swap sw 0 0", path);
    let existing = fs::read_to_string("/etc/fstab").unwrap_or_default();
    let content = append_fstab_line(&existing, &line).map_err(|e| anyhow!(e))?;
    ctx.write_config_file("/etc/fstab", 0o644, &content);
    let _ = ctx.run_cmd(
        "Reload systemd manager configuration",
        &["systemctl", "daemon-reload"],
    );
    audit::append(
        "storage",
        "swap-create",
        &path,
        true,
        format!("{} MiB", size_mb),
    );
    Ok(format!(
        "Created and enabled {} MiB swapfile at {}",
        size_mb, path
    ))
}

pub fn toggle_swap(ctx: &mut Ctx, path: &str, enable: bool) -> Result<String> {
    let path = validate_swap_path(path).map_err(|e| anyhow!(e))?;
    let (action, verb, desc) = if enable {
        ("swap-on", "swapon", format!("Enable swap {}", path))
    } else {
        ("swap-off", "swapoff", format!("Disable swap {}", path))
    };
    let result = ctx.run_cmd(&desc, &[verb, path.as_str()]);
    audit_storage(action, &path, &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would {} {}", verb, path)
        } else if enable {
            format!("Enabled swap {}", path)
        } else {
            format!("Disabled swap {}", path)
        }
    })
}

/// Collect disks, mounts and swaps off the UI thread.
pub fn collect_snapshot() -> StorageSnapshot {
    let disks = collect_disks();
    let proc_mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let fstab = fs::read_to_string("/etc/fstab").unwrap_or_default();
    let mounts = build_mount_rows(&proc_mounts, &fstab);
    let swap_text = fs::read_to_string("/proc/swaps").unwrap_or_default();
    let swaps = parse_proc_swaps_rows(&swap_text);
    let zram_active = crate::sys::is_zram_active();
    let zram_size = fs::read_to_string("/sys/block/zram0/disksize")
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
        .map(format_bytes)
        .unwrap_or_default();
    let zram_algo = fs::read_to_string("/sys/block/zram0/comp_algorithm")
        .map(|t| {
            let t = t.trim();
            t.split_whitespace()
                .find(|w| w.starts_with('['))
                .map(|w| w.trim_matches(['[', ']']).to_string())
                .unwrap_or_else(|| t.split_whitespace().next().unwrap_or("").to_string())
        })
        .unwrap_or_default();
    StorageSnapshot {
        disks,
        mounts,
        swaps,
        zram_active,
        zram_size,
        zram_algo,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_mounts_hide_pseudo_filesystems_but_keep_fstab_entries() {
        let row = |fstype: &str, in_fstab: bool| MountRow {
            fstype: fstype.into(),
            in_fstab,
            ..Default::default()
        };
        for kind in ["sysfs", "proc", "cgroup2", "tmpfs"] {
            assert!(is_virtual_mount(&row(kind, false)), "{kind}");
        }
        for kind in ["ext4", "btrfs", "xfs"] {
            assert!(!is_virtual_mount(&row(kind, false)), "{kind}");
        }
        // An fstab-declared tmpfs is real storage the user asked for.
        assert!(!is_virtual_mount(&row("tmpfs", true)));
    }

    #[test]
    fn lsblk_pairs_parse_devices_and_models_with_spaces() {
        let text = "\
NAME=\"sda\" SIZE=\"256060514304\" TYPE=\"disk\" FSTYPE=\"\" MOUNTPOINT=\"\" MODEL=\"Samsung SSD 980 PRO 1TB\"
NAME=\"sda1\" SIZE=\"1073741824\" TYPE=\"part\" FSTYPE=\"vfat\" MOUNTPOINT=\"/boot/efi\" MODEL=\"\"
NAME=\"nvme0n1\" SIZE=\"512110190592\" TYPE=\"disk\" FSTYPE=\"\" MOUNTPOINT=\"\" MODEL=\"WD Black SN850X\"
NAME=\"sda2\" SIZE=\"255000000000\" TYPE=\"part\" FSTYPE=\"ext4\" MOUNTPOINT=\"/\" MODEL=\"\"
";
        let devices = parse_lsblk_pairs(text);
        assert_eq!(devices.len(), 4);
        assert_eq!(devices[0].name, "sda");
        assert_eq!(devices[0].size, 256060514304);
        assert_eq!(devices[0].dev_type, "disk");
        assert_eq!(devices[0].model, "Samsung SSD 980 PRO 1TB");
        assert_eq!(devices[1].mountpoint, "/boot/efi");
        assert_eq!(devices[1].fstype, "vfat");
        assert_eq!(devices[2].name, "nvme0n1");
        assert_eq!(devices[3].mountpoint, "/");
    }

    #[test]
    fn proc_mounts_and_fstab_merge_with_validation() {
        let proc_text = "\
sysfs /sys sysfs rw,nosuid 0 0
/dev/sda2 / ext4 rw,relatime 0 0
/dev/sda1 /boot/efi vfat rw,relatime 0 0
/dev/sdb1 /data ext4 rw,noatime 0 0
";
        let fstab_text = "\
# /etc/fstab
UUID=abc / ext4 errors=remount-ro 0 1
UUID=def /boot/efi vfat umask=0077 0 1
UUID=ghi /backup xfs defaults,noatime 0 2
";
        let rows = build_mount_rows(proc_text, fstab_text);
        assert_eq!(rows.len(), 5);
        let root = rows.iter().find(|r| r.target == "/").unwrap();
        assert!(root.mounted);
        assert!(root.in_fstab);
        let data = rows.iter().find(|r| r.target == "/data").unwrap();
        assert!(data.mounted);
        assert!(!data.in_fstab);
        let backup = rows.iter().find(|r| r.target == "/backup").unwrap();
        assert!(!backup.mounted);
        assert!(backup.in_fstab);
        assert_eq!(backup.source, "UUID=ghi");
        assert_eq!(backup.fstype, "xfs");

        let fstab = parse_fstab_entries(fstab_text);
        assert_eq!(fstab.len(), 3);
        assert_eq!(fstab[2].options, "defaults,noatime");
        assert!(validate_fstab_line("UUID=123 /data ext4 defaults,noatime 0 2").is_ok());
        assert!(validate_fstab_line("tmpfs /tmp tmpfs defaults 0 0").is_ok());
        assert!(append_fstab_line("", "/swapfile none swap sw 0 0").is_ok());
        assert!(validate_fstab_line("/swapfile none swap sw 0 0").is_ok());
        assert!(validate_fstab_line("/swapfile none ext4 sw 0 0").is_err());
        assert!(validate_fstab_line("/dev/sdb1 data ext4 defaults 0 2").is_err());
        assert!(validate_fstab_line("/dev/sdb1 /data ext4 defaults 0").is_err());
        assert!(validate_fstab_line("UUID=123 data ext4 defaults 0 2").is_err());
        assert!(validate_fstab_line("UUID=123 /data ext4 defaults 0 2\nrm -rf /").is_err());
        assert!(validate_fstab_line("UUID=123 /data ext4 defaults 9 9").is_err());
        let updated = append_fstab_line(
            "UUID=old / ext4 defaults 0 1",
            "UUID=123 /data ext4 defaults 0 2",
        )
        .unwrap();
        assert!(updated.ends_with("UUID=123 /data ext4 defaults 0 2\n"));
        assert!(updated.contains("UUID=old / ext4 defaults 0 1\n"));
    }

    #[test]
    fn mdstat_and_lvm_output_parse() {
        let md = "\
Personalities : [raid1] [raid6]
md0 : active raid1 sda1[0] sdb1[1]
      1046528 blocks super 1.2 [2/2] [UU]

md1 : active raid6 sdc1[0] sdd1[1] sde1[2]
      2095104 blocks super 1.2 level 6, 512k chunk, algorithm 2 [3/3] [UUU]

unused devices: <none>
";
        let arrays = parse_mdstat(md);
        assert_eq!(arrays.len(), 2);
        assert_eq!(arrays[0].device, "md0");
        assert_eq!(arrays[0].level, "raid1");
        assert_eq!(arrays[0].state, "active");
        assert!(arrays[0].detail.contains("sda1[0]"));
        assert!(arrays[0].detail.contains("1046528 blocks"));
        assert_eq!(arrays[1].device, "md1");
        assert_eq!(arrays[1].level, "raid6");

        let linear = "md2 : active linear sdf[0]\n";
        let arrays = parse_mdstat(linear);
        assert_eq!(arrays[0].level, "linear");
        assert_eq!(arrays[0].detail, "sdf[0]");
        assert!(!arrays[0].detail.contains("linear"));

        let lvs = "\
  vg0|root|20.00g|-wi-ao----
  vg0|swap|2.00g|-wi-ao----
  data|backup|100.00g|-wi-a-----
malformed
";
        let volumes = parse_lvs(lvs);
        assert_eq!(volumes.len(), 3);
        assert_eq!(volumes[0].vg, "vg0");
        assert_eq!(volumes[0].lv, "root");
        assert_eq!(volumes[0].size, "20.00g");
        assert_eq!(volumes[0].attr, "-wi-ao----");
        assert_eq!(volumes[2].vg, "data");
        assert!(parse_lvs("").is_empty());
    }

    #[test]
    fn protected_mounts_and_swap_guards() {
        for target in [
            "/",
            "/boot",
            "/boot/efi",
            "/usr",
            "/var",
            "/proc",
            "/sys",
            "/dev",
            "/run",
            "/boot/",
        ] {
            assert!(is_protected_mount(target), "{} should be protected", target);
        }
        assert!(!is_protected_mount("/data"));
        assert!(!is_protected_mount("/mnt/backup"));
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(umount_target(&mut ctx, "/").is_err());
        assert!(umount_target(&mut ctx, "/boot/efi").is_err());
        assert!(umount_target(&mut ctx, "/mnt/data").is_ok());
        assert!(mount_target(&mut ctx, "/mnt/data").is_ok());
        assert!(add_fstab_entry(&mut ctx, "UUID=123 /data ext4 defaults 0").is_err());
    }

    #[test]
    fn swap_rows_parse_and_swapfile_size_is_validated() {
        let swaps = "\
Filename				Type		Size		Used		Priority
/swapfile                               file		2097148		0		-2
/dev/sda3                               partition	8388604		1024		-3
";
        let rows = parse_proc_swaps_rows(swaps);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].filename, "/swapfile");
        assert_eq!(rows[0].kind, "file");
        assert_eq!(rows[0].size_kb, 2097148);
        assert_eq!(rows[0].priority, -2);
        assert!(rows[0].active);
        assert_eq!(rows[1].filename, "/dev/sda3");

        assert_eq!(parse_swap_size("64"), Ok(64));
        assert_eq!(parse_swap_size("512M"), Ok(512));
        assert_eq!(parse_swap_size("2G"), Ok(2048));
        assert_eq!(parse_swap_size("0.5G"), Ok(512));
        assert_eq!(parse_swap_size("1T"), Ok(1024 * 1024));
        assert!(parse_swap_size("32M").is_err());
        assert!(parse_swap_size("64K").is_err());
        assert!(parse_swap_size("abc").is_err());
        assert!(parse_swap_size("-1G").is_err());
        assert!(parse_swap_size("2X").is_err());
        assert_eq!(
            parse_swapfile_input("/swapfile 2G").unwrap(),
            ("/swapfile".into(), 2048)
        );
        assert!(parse_swapfile_input("swapfile 2G").is_err());
        assert!(parse_swapfile_input("/swapfile").is_err());
        assert!(validate_swap_path("/swapfile").is_ok());
        assert!(validate_swap_path("/var/../etc/swap").is_err());
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let swap_path = format!("/tmp/temper-swap-test-{}", std::process::id());
        let _ = fs::remove_file(&swap_path);
        assert!(create_swapfile(&mut ctx, &swap_path, 2048).is_ok());
        assert!(!Path::new(&swap_path).exists());
        assert!(create_swapfile(&mut ctx, &swap_path, 32).is_err());
        assert!(toggle_swap(&mut ctx, &swap_path, false).is_ok());
        assert!(toggle_swap(&mut ctx, &swap_path, true).is_ok());
    }
}
