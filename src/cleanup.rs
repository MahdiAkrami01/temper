// SPDX-License-Identifier: AGPL-3.0-or-later

//! Safe disk cleanup. The scanner only ever proposes paths it can prove are
//! disposable: package caches, rotated logs, stale temp files, dangling
//! container images and old temper backup snapshots. It never touches running
//! containers, named volumes, or the earliest (baseline) backup snapshot.

use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupSection {
    SystemJunk,
    ContainerGarbage,
    LogFiles,
}

impl CleanupSection {
    pub fn label(self) -> &'static str {
        match self {
            CleanupSection::SystemJunk => "System Junk",
            CleanupSection::ContainerGarbage => "Container Garbage",
            CleanupSection::LogFiles => "Log Files",
        }
    }
    pub fn order(self) -> u8 {
        match self {
            CleanupSection::SystemJunk => 0,
            CleanupSection::ContainerGarbage => 1,
            CleanupSection::LogFiles => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recommendation {
    Recommended,
    Caution,
}

impl Recommendation {
    pub fn label(self) -> &'static str {
        match self {
            Recommendation::Recommended => "Recommended",
            Recommendation::Caution => "Caution",
        }
    }
    pub fn default_selected(self) -> bool {
        matches!(self, Recommendation::Recommended)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    AptCache,
    DnfCache,
    TmpFiles,
    Backups,
    DanglingImages,
    StoppedContainers,
    BuildCache,
    Journal,
    RotatedLogs,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::AptCache => "APT cache",
            Category::DnfCache => "DNF cache",
            Category::TmpFiles => "Temp files",
            Category::Backups => "Backup snapshots",
            Category::DanglingImages => "Dangling images",
            Category::StoppedContainers => "Stopped containers",
            Category::BuildCache => "Build cache",
            Category::Journal => "Journal",
            Category::RotatedLogs => "Rotated logs",
        }
    }

    pub fn section(self) -> CleanupSection {
        match self {
            Category::AptCache | Category::DnfCache | Category::TmpFiles | Category::Backups => {
                CleanupSection::SystemJunk
            }
            Category::DanglingImages | Category::StoppedContainers | Category::BuildCache => {
                CleanupSection::ContainerGarbage
            }
            Category::Journal | Category::RotatedLogs => CleanupSection::LogFiles,
        }
    }

    pub fn recommendation(self) -> Recommendation {
        match self {
            Category::StoppedContainers | Category::Backups => Recommendation::Caution,
            _ => Recommendation::Recommended,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub category: Category,
    pub target: String,
    pub size_bytes: u64,
    pub detail: String,
    pub selected: bool,
    pub recommendation: Recommendation,
    /// Age floor the scanner used for this candidate. The apply step reuses
    /// it so scanning and deletion can never disagree (e.g. /tmp at 7 days
    /// but /var/tmp at 14).
    pub min_age_days: u64,
}

#[derive(Debug, Clone, Default)]
pub struct CleanupPlan {
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<String>,
}

impl CleanupPlan {
    pub fn total_bytes(&self) -> u64 {
        self.candidates
            .iter()
            .filter(|c| c.selected)
            .map(|c| c.size_bytes)
            .sum()
    }

    pub fn select_all(&mut self, on: bool) {
        for c in &mut self.candidates {
            c.selected = on;
        }
    }
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(rd) = fs::read_dir(path) else {
        return 0;
    };
    for entry in rd.flatten() {
        // `file_type()` never follows symlinks, so a link cycle inside a
        // backup snapshot cannot recurse forever.
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            total += dir_size(&entry.path());
        } else if ft.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

fn age_of(meta: &fs::Metadata) -> Duration {
    meta.modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .unwrap_or_default()
}

fn older_than(meta: &fs::Metadata, days: u64) -> bool {
    age_of(meta) >= Duration::from_secs(days * 86_400)
}

/// Sum regular files with `ext` under `root`, optionally walking subdirectories.
fn cached_archives(root: &Path, ext: &str, recursive: bool) -> (u64, usize) {
    let mut size = 0u64;
    let mut count = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                if recursive {
                    stack.push(path);
                }
            } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some(ext) {
                if let Ok(meta) = entry.metadata() {
                    size += meta.len();
                    count += 1;
                }
            }
        }
    }
    (size, count)
}

/// Collect `*.deb` archives from the apt cache.
pub fn scan_apt_cache(root: &Path) -> Option<Candidate> {
    if !root.is_dir() {
        return None;
    }
    let (size, count) = cached_archives(root, "deb", false);
    if count == 0 {
        return None;
    }
    Some(Candidate {
        category: Category::AptCache,
        target: root.to_string_lossy().to_string(),
        size_bytes: size,
        detail: format!("{} archived .deb package(s)", count),
        recommendation: Category::AptCache.recommendation(),
        selected: Category::AptCache.recommendation().default_selected(),
        min_age_days: 0,
    })
}

/// Collect `*.rpm` archives from the DNF cache (repo subdirectories included).
pub fn scan_dnf_cache(root: &Path) -> Option<Candidate> {
    if !root.is_dir() {
        return None;
    }
    let (size, count) = cached_archives(root, "rpm", true);
    if count == 0 {
        return None;
    }
    Some(Candidate {
        category: Category::DnfCache,
        target: root.to_string_lossy().to_string(),
        size_bytes: size,
        detail: format!("{} archived .rpm package(s)", count),
        recommendation: Category::DnfCache.recommendation(),
        selected: Category::DnfCache.recommendation().default_selected(),
        min_age_days: 0,
    })
}

/// Rotated logs older than `days`, plus `*.gz`/`*.old` siblings.
pub fn scan_rotated_logs(root: &Path, days: u64) -> Option<Candidate> {
    if !root.is_dir() {
        return None;
    }
    let mut size = 0u64;
    let mut count = 0usize;
    let Ok(rd) = fs::read_dir(root) else {
        return None;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let rotated = name.ends_with(".gz")
            || name.ends_with(".old")
            || name.ends_with(".1")
            || name.ends_with(".2")
            || name.ends_with(".3");
        if !rotated {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if older_than(&meta, days) {
                size += meta.len();
                count += 1;
            }
        }
    }
    if count == 0 {
        return None;
    }
    Some(Candidate {
        category: Category::RotatedLogs,
        target: root.to_string_lossy().to_string(),
        size_bytes: size,
        detail: format!("{} rotated file(s) older than {} days", count, days),
        recommendation: Category::RotatedLogs.recommendation(),
        selected: Category::RotatedLogs.recommendation().default_selected(),
        min_age_days: days,
    })
}

/// Files under `/tmp` (and `/var/tmp`) untouched for `days`.
pub fn scan_tmp(root: &Path, days: u64) -> Option<Candidate> {
    if !root.is_dir() {
        return None;
    }
    let mut size = 0u64;
    let mut count = 0usize;
    let Ok(rd) = fs::read_dir(root) else {
        return None;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if older_than(&meta, days) {
            size += meta.len();
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    Some(Candidate {
        category: Category::TmpFiles,
        target: root.to_string_lossy().to_string(),
        size_bytes: size,
        detail: format!("{} stale file(s) older than {} days", count, days),
        recommendation: Category::TmpFiles.recommendation(),
        selected: Category::TmpFiles.recommendation().default_selected(),
        min_age_days: days,
    })
}

fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Container runtimes that should be scanned and cleaned: real Docker (never
/// the `podman-docker` shim, which fronts Podman) and Podman.
fn active_runtimes_from(docker: bool, docker_is_shim: bool, podman: bool) -> Vec<&'static str> {
    let mut runtimes = Vec::new();
    if docker && !docker_is_shim {
        runtimes.push("docker");
    }
    if podman {
        runtimes.push("podman");
    }
    runtimes
}

fn active_container_runtimes() -> Vec<&'static str> {
    let has_docker = have("docker");
    let docker_is_shim = has_docker && crate::containers::docker_is_podman_shim();
    active_runtimes_from(has_docker, docker_is_shim, have("podman"))
}

/// Runtime targets recorded in a candidate, falling back to every active
/// runtime when the target is empty or unrecognised.
fn target_runtimes(target: &str) -> Vec<&'static str> {
    let parsed: Vec<&'static str> = target
        .split(',')
        .map(str::trim)
        .filter_map(|runtime| match runtime {
            "docker" => Some("docker"),
            "podman" => Some("podman"),
            _ => None,
        })
        .collect();
    if parsed.is_empty() {
        active_container_runtimes()
    } else {
        parsed
    }
}

/// Dangling (untagged, unused) images only, per active runtime. Volumes and
/// running containers are never included: `--volumes` is deliberately absent
/// from the prune call.
pub fn scan_dangling_images() -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for program in active_container_runtimes() {
        let ids = output(program, &["images", "-q", "--filter", "dangling=true"]);
        let count = ids.lines().filter(|l| !l.trim().is_empty()).count();
        if count == 0 {
            continue;
        }
        let sizes = output(
            program,
            &[
                "images",
                "--filter",
                "dangling=true",
                "--format",
                "{{.Size}}",
            ],
        );
        let size = sizes.lines().filter_map(parse_size).sum::<u64>();
        candidates.push(Candidate {
            category: Category::DanglingImages,
            target: program.to_string(),
            size_bytes: size,
            detail: format!("{} dangling image(s) (no volumes touched)", count),
            recommendation: Category::DanglingImages.recommendation(),
            selected: Category::DanglingImages.recommendation().default_selected(),
            min_age_days: 0,
        });
    }
    candidates
}

/// Stopped/created containers only, per active runtime; running containers are
/// never listed.
pub fn scan_stopped_containers() -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for program in active_container_runtimes() {
        let ids = output(
            program,
            &[
                "ps",
                "-a",
                "--filter",
                "status=exited",
                "--filter",
                "status=created",
                "-q",
            ],
        );
        let count = ids.lines().filter(|l| !l.trim().is_empty()).count();
        if count == 0 {
            continue;
        }
        let sizes = output(
            program,
            &[
                "ps",
                "-a",
                "--filter",
                "status=exited",
                "--filter",
                "status=created",
                "--format",
                "{{.Size}}",
            ],
        );
        let size = sizes
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .filter_map(parse_size)
            .sum::<u64>();
        candidates.push(Candidate {
            category: Category::StoppedContainers,
            target: program.to_string(),
            size_bytes: size,
            detail: format!("{} stopped container(s) (running ones untouched)", count),
            recommendation: Category::StoppedContainers.recommendation(),
            selected: Category::StoppedContainers
                .recommendation()
                .default_selected(),
            min_age_days: 0,
        });
    }
    candidates
}

/// Reclaimable container build cache (never images, containers or volumes),
/// per active runtime.
pub fn scan_build_cache() -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for program in active_container_runtimes() {
        let out = output(
            program,
            &["system", "df", "--format", "{{.Type}}	{{.Reclaimable}}"],
        );
        let mut size = 0u64;
        for line in out.lines() {
            if !line.to_ascii_lowercase().starts_with("build cache") {
                continue;
            }
            size += line
                .split_whitespace()
                .skip(1)
                .find_map(parse_size)
                .unwrap_or(0);
        }
        if size == 0 {
            // Older Podman: plain `system df` table.
            let out = output(program, &["system", "df"]);
            for line in out.lines() {
                if !line.to_ascii_lowercase().starts_with("build cache") {
                    continue;
                }
                size += line
                    .split_whitespace()
                    .filter_map(parse_size)
                    .max()
                    .unwrap_or(0);
            }
        }
        if size == 0 {
            continue;
        }
        candidates.push(Candidate {
            category: Category::BuildCache,
            target: program.to_string(),
            size_bytes: size,
            detail: "reclaimable build cache".to_string(),
            recommendation: Category::BuildCache.recommendation(),
            selected: Category::BuildCache.recommendation().default_selected(),
            min_age_days: 0,
        });
    }
    candidates
}

/// Stable section order so Up/Down in the cleanup list never jumps between
/// categories while preserving the scan order inside each section.
pub fn sort_candidates(candidates: &mut [Candidate]) {
    candidates.sort_by_key(|c| c.category.section().order());
}

pub fn grouped(plan: &CleanupPlan) -> Vec<(CleanupSection, Vec<usize>)> {
    [
        CleanupSection::SystemJunk,
        CleanupSection::ContainerGarbage,
        CleanupSection::LogFiles,
    ]
    .into_iter()
    .filter_map(|section| {
        let items: Vec<usize> = plan
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| c.category.section() == section)
            .map(|(idx, _)| idx)
            .collect();
        if items.is_empty() {
            None
        } else {
            Some((section, items))
        }
    })
    .collect()
}

fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let (num, unit) = text.split_at(text.find(|c: char| c.is_alphabetic()).unwrap_or(text.len()));
    let value: f64 = num
        .trim()
        .trim_end_matches(|c: char| c.is_alphabetic())
        .parse()
        .ok()?;
    let mult = match unit.trim().to_ascii_uppercase().as_str() {
        "B" | "" => 1.0,
        "KB" | "K" => 1024.0,
        "MB" | "M" => 1024.0 * 1024.0,
        "GB" | "G" => 1024.0 * 1024.0 * 1024.0,
        "TB" | "T" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((value * mult) as u64)
}

/// Every `temper-YYYYmmdd-HHMMSS` directory under `base`, oldest first.
pub fn backup_dirs(base: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let Ok(rd) = fs::read_dir(base) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("temper-") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Which backup directories may be removed, ignoring manifest protection.
#[allow(dead_code)]
pub fn select_removable_backups(dirs: &[PathBuf], keep_extra: usize) -> Vec<PathBuf> {
    select_removable_backups_protected(dirs, keep_extra, &[])
}

pub fn select_removable_backups_protected(
    dirs: &[PathBuf],
    keep_extra: usize,
    protected: &[PathBuf],
) -> Vec<PathBuf> {
    if dirs.len() <= 1 {
        return Vec::new();
    }
    // Always keep `dirs[0]` (the earliest manifest baseline backup) and the
    // newest `keep_extra` snapshots. Anything strictly between may be removed
    // unless the manifest still points inside it.
    let keep_newest = keep_extra.min(dirs.len() - 1);
    let end = dirs.len() - keep_newest;
    if end <= 1 {
        return Vec::new();
    }
    dirs[1..end]
        .iter()
        .filter(|dir| !protected.iter().any(|p| p.starts_with(dir)))
        .cloned()
        .collect()
}

/// Every backup path the manifest may need for revert.
fn manifest_backup_paths() -> Vec<PathBuf> {
    let manifest = crate::manifest::Manifest::load();
    let mut out = Vec::new();
    for entry in manifest.modules.values() {
        for modified in &entry.modified {
            if !modified.backup.trim().is_empty() {
                out.push(PathBuf::from(&modified.backup));
            }
        }
    }
    out
}

pub fn scan_backups(base: &Path, keep_extra: usize) -> Option<Candidate> {
    let dirs = backup_dirs(base);
    let protected = manifest_backup_paths();
    let removable = select_removable_backups_protected(&dirs, keep_extra, &protected);
    if removable.is_empty() {
        return None;
    }
    let size: u64 = removable.iter().map(|p| dir_size(p)).sum();
    Some(Candidate {
        category: Category::Backups,
        target: base.to_string_lossy().to_string(),
        size_bytes: size,
        detail: format!(
            "{} old snapshot(s); baseline + {} recent kept",
            removable.len(),
            keep_extra
        ),
        recommendation: Category::Backups.recommendation(),
        selected: Category::Backups.recommendation().default_selected(),
        min_age_days: 0,
    })
}

pub fn scan(backup_base: &Path) -> CleanupPlan {
    let mut plan = CleanupPlan::default();
    if let Some(c) = scan_apt_cache(Path::new("/var/cache/apt/archives")) {
        plan.candidates.push(c);
    }
    if have("dnf") {
        if let Some(c) = scan_dnf_cache(Path::new("/var/cache/dnf")) {
            plan.candidates.push(c);
        }
    }
    if have("journalctl") {
        let size = output("journalctl", &["--disk-usage"]);
        if let Some(bytes) = parse_journal_size(&size) {
            if bytes > 0 {
                plan.candidates.push(Candidate {
                    category: Category::Journal,
                    target: "journalctl --vacuum-time=7d".to_string(),
                    size_bytes: bytes,
                    detail: "journal entries older than 7 days".to_string(),
                    recommendation: Category::Journal.recommendation(),
                    selected: Category::Journal.recommendation().default_selected(),
                    min_age_days: 7,
                });
            }
        }
    }
    if let Some(c) = scan_rotated_logs(Path::new("/var/log"), 14) {
        plan.candidates.push(c);
    }
    if let Some(c) = scan_tmp(Path::new("/tmp"), 7) {
        plan.candidates.push(c);
    }
    if let Some(c) = scan_tmp(Path::new("/var/tmp"), 14) {
        plan.candidates.push(c);
    }
    for c in scan_dangling_images() {
        plan.candidates.push(c);
    }
    for c in scan_stopped_containers() {
        plan.candidates.push(c);
    }
    for c in scan_build_cache() {
        plan.candidates.push(c);
    }
    if let Some(c) = scan_backups(backup_base, 2) {
        plan.candidates.push(c);
    }
    if plan.candidates.is_empty() {
        plan.skipped
            .push("nothing to reclaim — the disk is already tidy".to_string());
    }
    sort_candidates(&mut plan.candidates);
    plan
}

fn parse_journal_size(text: &str) -> Option<u64> {
    // "Archived and active journals take up 128.0M in the file system."
    for token in text.split_whitespace() {
        if let Some(v) = parse_size(token) {
            return Some(v);
        }
    }
    None
}

/// A guard so a runaway path can never be removed.
pub fn is_protected_path(path: &Path) -> bool {
    // Normalise `.`/`..` and trailing slashes first: "/var/log/" and
    // "/var/log/.." must not sneak past the exact-match list.
    let mut cleaned = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                cleaned.pop();
            }
            std::path::Component::CurDir => {}
            other => cleaned.push(other.as_os_str()),
        }
    }
    let text = cleaned.to_string_lossy();
    matches!(
        text.as_ref(),
        "/" | "/bin"
            | "/boot"
            | "/dev"
            | "/etc"
            | "/home"
            | "/lib"
            | "/lib64"
            | "/proc"
            | "/root"
            | "/run"
            | "/sbin"
            | "/srv"
            | "/sys"
            | "/usr"
            | "/var"
            | "/var/log"
            | "/var/lib"
            | "/var/cache"
    )
}

/// Reclaim the selected candidates. Returns the number of actions performed.
pub fn apply(ctx: &mut Ctx, plan: &CleanupPlan) -> Result<usize> {
    let mut done = 0usize;
    for row in plan.candidates.iter().filter(|c| c.selected) {
        // Only the backup branch deletes the candidate path itself; the other
        // branches delete children inside it (e.g. rotated files in /var/log),
        // so guarding their root would silently disable them.
        if matches!(row.category, Category::Backups) && is_protected_path(Path::new(&row.target)) {
            ctx.log
                .warn(&format!("Refusing to clean protected path {}", row.target));
            continue;
        }
        match row.category {
            Category::AptCache => {
                ctx.run_cmd("Clean the apt cache", &["apt-get", "clean"])?;
                done += 1;
            }
            Category::DnfCache => {
                ctx.run_cmd("Clean the DNF package cache", &["dnf", "clean", "packages"])?;
                done += 1;
            }
            Category::Journal => {
                ctx.run_cmd(
                    "Vacuum the systemd journal",
                    &["journalctl", "--vacuum-time=7d"],
                )?;
                done += 1;
            }
            Category::RotatedLogs => {
                done += remove_rotated(Path::new(&row.target), row.min_age_days, ctx.dry_run)?;
            }
            Category::TmpFiles => {
                done += remove_stale(Path::new(&row.target), row.min_age_days, ctx.dry_run)?;
            }
            Category::DanglingImages => {
                for program in target_runtimes(&row.target) {
                    ctx.run_cmd(
                        &format!("Prune dangling container images ({})", program),
                        &[program, "image", "prune", "-f"],
                    )?;
                    done += 1;
                }
            }
            Category::StoppedContainers => {
                for program in target_runtimes(&row.target) {
                    ctx.run_cmd(
                        &format!(
                            "Prune stopped containers ({}, running ones untouched)",
                            program
                        ),
                        &[program, "container", "prune", "-f"],
                    )?;
                    done += 1;
                }
            }
            Category::BuildCache => {
                for program in target_runtimes(&row.target) {
                    ctx.run_cmd(
                        &format!("Prune container build cache ({})", program),
                        &[program, "builder", "prune", "-f"],
                    )?;
                    done += 1;
                }
            }
            Category::Backups => {
                let base = PathBuf::from(&row.target);
                let protected = manifest_backup_paths();
                let removable =
                    select_removable_backups_protected(&backup_dirs(&base), 2, &protected);
                for dir in removable {
                    if is_protected_path(&dir) {
                        continue;
                    }
                    if ctx.dry_run {
                        ctx.log
                            .info(&format!("[dry-run] would remove {}", dir.display()));
                    } else {
                        let _ = fs::remove_dir_all(&dir);
                        ctx.log.info(&format!("Removed snapshot {}", dir.display()));
                    }
                    done += 1;
                }
            }
        }
    }
    if done == 0 {
        return Err(anyhow!("nothing selected to clean"));
    }
    Ok(done)
}

fn remove_rotated(root: &Path, days: u64, dry_run: bool) -> Result<usize> {
    let mut removed = 0usize;
    let Ok(rd) = fs::read_dir(root) else {
        return Ok(0);
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rotated = name.ends_with(".gz")
            || name.ends_with(".old")
            || name.ends_with(".1")
            || name.ends_with(".2")
            || name.ends_with(".3");
        if !rotated {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !older_than(&meta, days) {
            continue;
        }
        if dry_run {
            removed += 1;
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

fn remove_stale(root: &Path, days: u64, dry_run: bool) -> Result<usize> {
    let mut removed = 0usize;
    let Ok(rd) = fs::read_dir(root) else {
        return Ok(0);
    };
    for entry in rd.flatten() {
        // Only regular files: never unlink an active socket, FIFO, device,
        // mountpoint or symlink that a running service may still hold.
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !older_than(&meta, days) {
            continue;
        }
        if dry_run {
            removed += 1;
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn active_container_runtimes_skip_podman_docker_shim() {
        assert_eq!(active_runtimes_from(true, true, true), vec!["podman"]);
        assert_eq!(
            active_runtimes_from(true, false, true),
            vec!["docker", "podman"]
        );
        assert_eq!(active_runtimes_from(true, false, false), vec!["docker"]);
        assert_eq!(active_runtimes_from(false, false, true), vec!["podman"]);
        assert!(active_runtimes_from(false, false, false).is_empty());
    }

    #[test]
    fn baseline_backup_is_never_removable() {
        let all = dirs(&[
            "/var/backups/temper-20250101-000000",
            "/var/backups/temper-20250201-000000",
            "/var/backups/temper-20250301-000000",
            "/var/backups/temper-20250401-000000",
        ]);
        let removable = select_removable_backups(&all, 2);
        assert_eq!(removable.len(), 1);
        assert_eq!(
            removable[0],
            PathBuf::from("/var/backups/temper-20250201-000000")
        );
        // Earliest baseline and the two newest snapshots are kept.
        assert!(!removable.contains(&PathBuf::from("/var/backups/temper-20250101-000000")));
    }

    #[test]
    fn single_or_no_backup_is_kept() {
        assert!(select_removable_backups(&dirs(&["/b/temper-1"]), 2).is_empty());
        assert!(select_removable_backups(&[], 2).is_empty());
    }

    #[test]
    fn critical_roots_are_protected() {
        assert!(is_protected_path(Path::new("/")));
        assert!(is_protected_path(Path::new("/etc")));
        assert!(is_protected_path(Path::new("/var/log")));
        assert!(!is_protected_path(Path::new("/var/cache/apt/archives")));
        assert!(!is_protected_path(Path::new("/tmp")));
    }

    #[test]
    fn sizes_and_journal_usage_parse() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(
            parse_journal_size("take up 128.0M in the file system."),
            Some(134_217_728)
        );
        assert_eq!(parse_size("1.5G"), Some(1_610_612_736));
        assert_eq!(parse_size("oops"), None);
    }

    #[test]
    fn dry_run_removal_never_deletes_files() {
        let dir = std::env::temp_dir().join(format!("temper-cleanup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("stale.tmp");
        fs::write(&file, b"stale").unwrap();
        // days=0 makes every file eligible regardless of timestamp.
        assert_eq!(remove_stale(&dir, 0, true).unwrap(), 1);
        assert!(file.exists(), "dry-run must not delete temp files");
        assert_eq!(remove_stale(&dir, 0, false).unwrap(), 1);
        assert!(!file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_removal_skips_non_regular_files() {
        let dir = std::env::temp_dir().join(format!("temper-cleanup-kinds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("active.fifo");
        let cpath = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
        let target = dir.join("target.tmp");
        fs::write(&target, b"x").unwrap();
        let link = dir.join("link.tmp");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let removed = remove_stale(&dir, 0, false).unwrap();
        assert_eq!(removed, 1);
        assert!(fifo.exists(), "active FIFO must never be unlinked");
        assert!(
            std::fs::symlink_metadata(&link).is_ok(),
            "symlink must not be unlinked"
        );
        assert!(!target.exists());
        let _ = fs::remove_file(&fifo);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dir_size_does_not_follow_symlink_cycles() {
        let dir = std::env::temp_dir().join(format!("temper-cleanup-cycle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::write(dir.join("a/data.bin"), vec![0u8; 100]).unwrap();
        std::os::unix::fs::symlink(&dir, dir.join("a/loop")).unwrap();
        // Must terminate and count only the real 100-byte file.
        assert_eq!(dir_size(&dir), 100);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn protected_backup_snapshots_are_never_removable() {
        let all = dirs(&[
            "/b/temper-20250101-000000",
            "/b/temper-20250201-000000",
            "/b/temper-20250301-000000",
            "/b/temper-20250401-000000",
        ]);
        let protected = vec![PathBuf::from(
            "/b/temper-20250201-000000/etc/ssh/sshd_config",
        )];
        let removable = select_removable_backups_protected(&all, 2, &protected);
        assert!(removable.is_empty(), "{:?}", removable);
        // Without the manifest reference the same snapshot is removable.
        assert_eq!(select_removable_backups(&all, 2).len(), 1);
    }

    #[test]
    fn protected_paths_are_normalised() {
        assert!(is_protected_path(Path::new("/var/log")));
        assert!(is_protected_path(Path::new("/var/log/")));
        assert!(is_protected_path(Path::new("/var/log/.")));
        assert!(is_protected_path(Path::new("/etc/../var/log")));
        assert!(!is_protected_path(Path::new("/var/log/temper.log")));
        assert!(!is_protected_path(Path::new("/var/backups/temper-1")));
    }

    #[test]
    fn baseline_is_kept_even_when_newest_window_overlaps() {
        let two = dirs(&["/b/temper-20250101-000000", "/b/temper-20250201-000000"]);
        assert!(select_removable_backups(&two, 2).is_empty());
        let three = dirs(&[
            "/b/temper-20250101-000000",
            "/b/temper-20250201-000000",
            "/b/temper-20250301-000000",
        ]);
        assert!(select_removable_backups(&three, 2).is_empty());
        assert_eq!(
            select_removable_backups(&three, 1),
            vec![PathBuf::from("/b/temper-20250201-000000")]
        );
    }

    #[test]
    fn package_cache_scans_handle_nested_layouts() {
        let dir = std::env::temp_dir().join(format!("temper-cleanup-dnf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("repo/packages")).unwrap();
        fs::write(dir.join("repo/packages/a.rpm"), vec![0u8; 10]).unwrap();
        fs::write(dir.join("repo/packages/b.rpm"), vec![0u8; 20]).unwrap();
        fs::write(dir.join("repo/packages/notes.txt"), b"ignored").unwrap();
        let cand = scan_dnf_cache(&dir).expect("rpm cache detected");
        assert_eq!(cand.size_bytes, 30);
        assert_eq!(cand.min_age_days, 0);
        assert!(cand.detail.contains("2 archived"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tmp_candidates_carry_their_own_age_floor() {
        let dir = std::env::temp_dir().join(format!("temper-cleanup-age-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ten-days-old.tmp");
        fs::write(&file, b"x").unwrap();
        let old = SystemTime::now() - Duration::from_secs(10 * 86_400);
        let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
        handle
            .set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
        // 7-day scan sees it and stores the floor the apply step must reuse.
        let cand = scan_tmp(&dir, 7).expect("file is older than 7 days");
        assert_eq!(cand.min_age_days, 7);
        // The 14-day scan (/var/tmp) must not propose it at all…
        assert!(scan_tmp(&dir, 14).is_none());
        // …and the apply step must honour the stored floor: 14 days keeps the
        // file, while the 7-day floor the old code hardcoded would delete it.
        assert_eq!(remove_stale(&dir, 14, true).unwrap(), 0);
        assert_eq!(remove_stale(&dir, cand.min_age_days, true).unwrap(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn selection_total_only_counts_selected() {
        let mut plan = CleanupPlan {
            candidates: vec![
                Candidate {
                    category: Category::AptCache,
                    target: "/var/cache/apt/archives".into(),
                    size_bytes: 100,
                    detail: String::new(),
                    recommendation: Recommendation::Recommended,
                    selected: true,
                    min_age_days: 0,
                },
                Candidate {
                    category: Category::TmpFiles,
                    target: "/tmp".into(),
                    size_bytes: 50,
                    detail: String::new(),
                    recommendation: Recommendation::Caution,
                    selected: false,
                    min_age_days: 7,
                },
            ],
            skipped: Vec::new(),
        };
        assert_eq!(plan.total_bytes(), 100);
        plan.select_all(true);
        assert_eq!(plan.total_bytes(), 150);
    }
    fn cand(cat: Category) -> Candidate {
        Candidate {
            category: cat,
            target: "x".into(),
            size_bytes: 1,
            detail: String::new(),
            recommendation: cat.recommendation(),
            selected: cat.recommendation().default_selected(),
            min_age_days: 0,
        }
    }

    #[test]
    fn categories_group_and_default_by_recommendation() {
        assert_eq!(Category::AptCache.section(), CleanupSection::SystemJunk);
        assert_eq!(
            Category::DanglingImages.section(),
            CleanupSection::ContainerGarbage
        );
        assert_eq!(Category::Journal.section(), CleanupSection::LogFiles);
        assert!(Recommendation::Recommended.default_selected());
        assert!(!Recommendation::Caution.default_selected());
        assert!(!cand(Category::StoppedContainers).selected);
        assert!(cand(Category::BuildCache).selected);
        let plan = CleanupPlan {
            candidates: vec![
                cand(Category::Journal),
                cand(Category::AptCache),
                cand(Category::StoppedContainers),
            ],
            skipped: Vec::new(),
        };
        let groups = grouped(&plan);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].0, CleanupSection::SystemJunk);
        assert_eq!(groups[1].0, CleanupSection::ContainerGarbage);
        assert_eq!(groups[2].0, CleanupSection::LogFiles);
    }
    #[test]
    fn candidates_are_sorted_by_section_stably() {
        let mut rows = vec![
            cand(Category::Journal),
            cand(Category::DanglingImages),
            cand(Category::AptCache),
            cand(Category::BuildCache),
        ];
        sort_candidates(&mut rows);
        let sections: Vec<CleanupSection> = rows.iter().map(|c| c.category.section()).collect();
        assert_eq!(
            sections,
            vec![
                CleanupSection::SystemJunk,
                CleanupSection::ContainerGarbage,
                CleanupSection::ContainerGarbage,
                CleanupSection::LogFiles,
            ]
        );
        assert_eq!(rows[1].category, Category::DanglingImages);
        assert_eq!(rows[2].category, Category::BuildCache);
    }
}
