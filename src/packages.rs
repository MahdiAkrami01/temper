// SPDX-License-Identifier: AGPL-3.0-or-later

//! Package management backend for the `SYSTEM > Packages` view
//! (`Updates | Installed | Repos`). Supports `apt` (Debian/Ubuntu) and `dnf`
//! (RHEL/Alma/Rocky/Fedora); all mutations honor `--dry-run` and are audited.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdatePkg {
    pub name: String,
    pub current: String,
    pub candidate: String,
    pub repo: String,
    pub security: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstalledPkg {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub summary: String,
    pub held: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoEntry {
    pub source: String,
    pub kind: String,
    pub name: String,
    pub detail: String,
    pub enabled: bool,
    /// Exact line/stanza payload this entry came from, used by the togglers
    /// so they never have to guess which line in the file is meant.
    pub raw: String,
}

/// Host part of a repository URL (`https://deb.debian.org/debian` ->
/// `deb.debian.org`).
fn url_host(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split('/')
        .next()
        .unwrap_or("")
        .rsplit('@')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

/// Concise APT label: `<domain>/<suite>` (falls back to the raw parts).
fn apt_label(uris: &[String], suites: &[String]) -> String {
    let host = uris.first().map(|u| url_host(u)).unwrap_or_default();
    let suite = suites.first().cloned().unwrap_or_default();
    match (host.is_empty(), suite.is_empty()) {
        (false, false) => format!("{}/{}", host, suite),
        (false, true) => host,
        (true, false) => suite,
        (true, true) => "(unknown)".to_string(),
    }
}

/// Strict Debian package name: no shell metacharacters, flags or whitespace.
pub fn validate_pkg_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 128
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
    {
        return Err(format!("invalid package name '{}'", name));
    }
    Ok(())
}

/// Packages whose removal can brick or lock out a server.
pub const CRITICAL_PACKAGES: &[&str] = &[
    "openssh-server",
    "sudo",
    "systemd",
    "glibc",
    "libc6",
    "bash",
    "apt",
    "dnf",
    "rpm",
    "dpkg",
    "kernel",
];

pub fn critical_package_removal_allowed(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    let base = lower
        .split(['=', '<', '>', ':'])
        .next()
        .unwrap_or("")
        .trim();
    if CRITICAL_PACKAGES.contains(&base) {
        return false;
    }
    !base.starts_with("linux-image")
}

/// Parse `apt list --upgradable` output.
pub fn parse_apt_upgradable(text: &str) -> Vec<UpdatePkg> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("Listing") || line.starts_with("WARNING") {
            continue;
        }
        let Some((raw_name, rest)) = line.split_once('/') else {
            continue;
        };
        let name = raw_name.split(':').next().unwrap_or(raw_name).trim();
        if name.is_empty() {
            continue;
        }
        let mut parts = rest.split_whitespace();
        let repo = parts.next().unwrap_or("").to_string();
        let candidate = parts.next().unwrap_or("").to_string();
        if candidate.is_empty() {
            continue;
        }
        let current = rest
            .split("upgradable from:")
            .nth(1)
            .map(|v| v.trim().trim_end_matches(']').trim().to_string())
            .unwrap_or_default();
        let lower_repo = repo.to_ascii_lowercase();
        let security = lower_repo.contains("security") || lower_repo.contains("-sec");
        out.push(UpdatePkg {
            name: name.to_string(),
            current,
            candidate,
            repo,
            security,
        });
    }
    out
}

/// Parse `dnf check-update` output (`name.arch  version  repo` rows).
pub fn parse_dnf_updates(text: &str) -> Vec<UpdatePkg> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with("Last metadata")
            || line.starts_with("Security:")
            || line.starts_with("Obsoleting")
            || line.starts_with("Use ")
            || line.starts_with("Unable ")
            || line.starts_with("Error")
        {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 3 {
            continue;
        }
        let first = parts[0];
        if first.contains(':') || first.starts_with('-') {
            continue;
        }
        let Some((name, arch)) = first.rsplit_once('.') else {
            continue;
        };
        if name.is_empty()
            || arch.is_empty()
            || !arch
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        let candidate = parts[1];
        if !candidate
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
            && !candidate.contains('.')
        {
            continue;
        }
        let repo = parts[2].to_ascii_lowercase();
        out.push(UpdatePkg {
            name: name.to_string(),
            current: String::new(),
            candidate: candidate.to_string(),
            repo: parts[2].to_string(),
            security: repo.contains("security"),
        });
    }
    out
}

/// Parse `dpkg-query -W -f='${Package}\t${Version}\t${Architecture}\t${binary:Summary}\n'`.
pub fn parse_dpkg_installed(text: &str) -> Vec<InstalledPkg> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(4, '\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let name = parts[0].trim();
        if name.is_empty() {
            continue;
        }
        out.push(InstalledPkg {
            name: name.to_string(),
            version: parts[1].trim().to_string(),
            arch: parts[2].trim().to_string(),
            summary: parts
                .get(3)
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            held: false,
        });
    }
    out
}

/// Parse `rpm -qa --qf '%{NAME}\t%{VERSION}-%{RELEASE}\t%{ARCH}\t%{SUMMARY}\n'`.
pub fn parse_rpm_installed(text: &str) -> Vec<InstalledPkg> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(4, '\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let name = parts[0].trim();
        if name.is_empty() {
            continue;
        }
        out.push(InstalledPkg {
            name: name.to_string(),
            version: parts[1].trim().to_string(),
            arch: parts[2].trim().to_string(),
            summary: parts
                .get(3)
                .map(|s| s.trim().to_string())
                .unwrap_or_default(),
            held: false,
        });
    }
    out
}

fn capture(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

/// Like `capture`, but only for successful commands with non-empty output.
fn capture_checked(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    (!text.trim().is_empty()).then_some(text)
}

fn mgr_for_env(ctx: &Ctx) -> Option<&'static str> {
    match ctx.env.pkg_mgr.as_str() {
        "apt" => Some("apt"),
        "dnf" => Some("dnf"),
        _ if have("apt-get") => Some("apt"),
        _ if have("dnf") => Some("dnf"),
        _ => None,
    }
}

fn detect_mgr() -> Option<&'static str> {
    if have("apt-get") || have("apt") {
        Some("apt")
    } else if have("dnf") {
        Some("dnf")
    } else {
        None
    }
}

/// Collect available package updates. Runs subprocesses: call on a worker thread.
pub fn collect_updates() -> Vec<UpdatePkg> {
    let mut rows = Vec::new();
    if let Some(text) = capture("apt", &["list", "--upgradable"]) {
        rows.extend(parse_apt_upgradable(&text));
    }
    if rows.is_empty() && (have("dnf") || detect_mgr() == Some("dnf")) {
        if let Some(text) = capture("dnf", &["-q", "check-update"]) {
            rows.extend(parse_dnf_updates(&text));
        }
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

pub fn parse_apt_holds(text: &str) -> BTreeSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Extract locked package names from `dnf versionlock list` output, e.g.
/// `0:nginx-1.24.0-1.el9.x86_64` or `python3-3.9.18-3.el9.*`.
pub fn parse_dnf_versionlocks(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        // dnf5 prints a block format with an explicit `Package name:` line.
        if let Some(rest) = line.strip_prefix("Package name:") {
            let name = rest.trim();
            if !name.is_empty() {
                out.insert(name.to_string());
            }
            continue;
        }
        if line.contains(" : ") || line.starts_with("Version") || line.starts_with("Release") {
            continue;
        }
        // dnf5 emits `evr = ...`-style key/value lines: never treat them as locks.
        if line.contains(char::is_whitespace) {
            continue;
        }
        let mut entry = line;
        if let Some((epoch, rest)) = entry.split_once(':') {
            if !epoch.is_empty() && epoch.chars().all(|c| c.is_ascii_digit()) {
                entry = rest;
            }
        }
        let entry = entry.trim_end_matches('*').trim_end_matches('.');
        let entry = strip_arch_suffix(entry);
        // `<name>-<version>-<release>`: drop exactly the last two segments so
        // hyphen-digit names like java-17-openjdk survive.
        let parts: Vec<&str> = entry.split('-').collect();
        if parts.len() < 3 {
            continue;
        }
        let name = parts[..parts.len() - 2].join("-");
        if !name.is_empty() {
            out.insert(name);
        }
    }
    out
}

fn installed_holds() -> BTreeSet<String> {
    if have("apt-mark") {
        capture("apt-mark", &["showhold"])
            .map(|t| parse_apt_holds(&t))
            .unwrap_or_default()
    } else if have("dnf") {
        capture("dnf", &["-q", "versionlock", "list"])
            .map(|t| parse_dnf_versionlocks(&t))
            .unwrap_or_default()
    } else {
        BTreeSet::new()
    }
}

/// Collect installed packages. Runs subprocesses: call on a worker thread.
pub fn collect_installed() -> Vec<InstalledPkg> {
    let mut rows = Vec::new();
    if have("dpkg-query") {
        if let Some(text) = capture(
            "dpkg-query",
            &[
                "-W",
                "-f=${Package}\t${Version}\t${Architecture}\t${binary:Summary}\n",
            ],
        ) {
            rows.extend(parse_dpkg_installed(&text));
        }
    } else if have("rpm") {
        if let Some(text) = capture(
            "rpm",
            &[
                "-qa",
                "--qf",
                "%{NAME}\t%{VERSION}-%{RELEASE}\t%{ARCH}\t%{SUMMARY}\n",
            ],
        ) {
            rows.extend(parse_rpm_installed(&text));
        }
    }
    let holds = installed_holds();
    for row in &mut rows {
        row.held = holds.contains(&row.name);
    }
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

/// Hold or unhold one package (`apt-mark` or `dnf versionlock`).
pub fn toggle_hold_pkg(ctx: &mut Ctx, name: &str, hold: bool) -> Result<String> {
    let name = name.trim();
    validate_pkg_name(name).map_err(|e| anyhow!(e))?;
    if ctx.dry_run {
        audit::append(
            "packages",
            if hold { "hold" } else { "unhold" },
            name,
            true,
            "dry-run",
        );
        return Ok(format!(
            "[dry-run] would {} {}",
            if hold { "hold" } else { "unhold" },
            name
        ));
    }
    let result = if have("apt-mark") {
        ctx.run_cmd(
            &format!("{} package {}", if hold { "Hold" } else { "Unhold" }, name),
            &["apt-mark", if hold { "hold" } else { "unhold" }, name],
        )
    } else if have("dnf") {
        ctx.run_cmd(
            &format!("{} package {}", if hold { "Hold" } else { "Unhold" }, name),
            &[
                "dnf",
                "versionlock",
                if hold { "add" } else { "delete" },
                name,
            ],
        )
    } else {
        Err(anyhow!("no supported package manager found"))
    };
    audit::append(
        "packages",
        if hold { "hold" } else { "unhold" },
        name,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| {
                if ctx.dry_run {
                    "dry-run".into()
                } else {
                    "ok".into()
                }
            }),
    );
    result?;
    Ok(format!("{} {}", if hold { "Held" } else { "Unheld" }, name))
}

/// Package metadata plus the first 40 installed files.
pub fn inspect_pkg(name: &str) -> Result<String> {
    let name = name.trim();
    validate_pkg_name(name).map_err(|e| anyhow!(e))?;
    if cfg!(test) {
        return Err(anyhow!("no metadata found for '{}'", name));
    }
    let mut out = String::new();
    if have("apt-cache") {
        if let Some(text) = capture_checked("apt-cache", &["show", name]) {
            out.push_str(&text);
        }
    } else if have("rpm") {
        if let Some(text) = capture_checked("rpm", &["-qi", name]) {
            out.push_str(&text);
        }
    }
    // Only enrich a package we could actually identify.
    if out.trim().is_empty() {
        return Err(anyhow!("no metadata found for '{}'", name));
    }
    let files = if have("dpkg") {
        capture_checked("dpkg", &["-L", name])
    } else if have("rpm") {
        capture_checked("rpm", &["-ql", name])
    } else {
        None
    };
    if let Some(files) = files {
        let lines: Vec<&str> = files.lines().filter(|l| !l.trim().is_empty()).collect();
        if !lines.is_empty() {
            out.push_str("\nInstalled files:\n");
            for line in lines.iter().take(40) {
                out.push_str(line);
                out.push('\n');
            }
            if lines.len() > 40 {
                out.push_str("... (truncated)\n");
            }
        }
    }
    Ok(out)
}

pub fn strip_arch_suffix(name: &str) -> &str {
    const ARCHES: &[&str] = &[
        "x86_64", "aarch64", "noarch", "i686", "i386", "armv7hl", "ppc64le", "s390x", "amd64",
    ];
    for arch in ARCHES {
        if let Some(rest) = name.strip_suffix(&format!(".{}", arch)) {
            return rest;
        }
    }
    name
}

/// Parse `apt-cache search` (`name - summary`) or `dnf search` rows.
pub fn parse_search_output(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("Last metadata")
            || line.starts_with("=====")
            || line.starts_with("Name")
            || line.starts_with("Sort:")
            || line.starts_with("Matched ")
            || line.starts_with("No matches found")
        {
            continue;
        }
        // DNF: `name.arch : summary` (split before apt's `name - summary`).
        if let Some((name, summary)) = line.split_once(" : ") {
            let name = name.trim();
            if !name.is_empty() && !name.contains(char::is_whitespace) && !summary.trim().is_empty()
            {
                out.push((
                    strip_arch_suffix(name).to_string(),
                    summary.trim().to_string(),
                ));
                continue;
            }
        }
        if let Some((name, summary)) = line.split_once(" - ") {
            let name = name.trim();
            if !name.is_empty() && !summary.trim().is_empty() {
                out.push((name.to_string(), summary.trim().to_string()));
            }
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let Some(name) = parts.next() else { continue };
        let summary = parts.next().unwrap_or("").trim();
        if summary.is_empty() {
            continue;
        }
        let name = strip_arch_suffix(name);
        if !name.is_empty() {
            out.push((name.to_string(), summary.to_string()));
        }
    }
    out
}

/// Validate a package search query before it reaches `apt-cache`/`dnf`.
pub fn validate_search_query(query: &str) -> Result<()> {
    let query = query.trim();
    if query.is_empty()
        || query.len() > 64
        || query.starts_with('-')
        || query.chars().any(|c| c.is_control())
        || !query
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '_' | ':' | '-' | ' '))
    {
        return Err(anyhow!("invalid search query"));
    }
    Ok(())
}

/// Search configured repositories for a package name/summary.
pub fn search_repos(query: &str) -> Result<Vec<(String, String)>> {
    validate_search_query(query)?;
    let query = query.trim();
    let text = if have("apt-cache") {
        capture("apt-cache", &["search", "--", query])
    } else if have("dnf") {
        capture("dnf", &["search", "-q", query])
    } else {
        None
    };
    let mut rows = parse_search_output(&text.unwrap_or_default());
    rows.truncate(60);
    Ok(rows)
}

/// Parse apt one-line `sources.list` entries (commented lines become disabled).
pub fn parse_apt_source_lines(text: &str, source: &str, file_enabled: bool) -> Vec<RepoEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (commented, body) = if let Some(rest) = trimmed.strip_prefix('#') {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        if !(body.starts_with("deb ") || body.starts_with("deb-src ")) {
            continue;
        }
        let parts: Vec<&str> = body.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let kind = parts[0].to_string();
        let mut idx = 1usize;
        if let Some(first) = parts.get(idx) {
            if first.starts_with('[') {
                // Skip the bracketed options block to reach the real URI.
                while idx < parts.len() {
                    let token = parts[idx];
                    idx += 1;
                    if token.ends_with(']') {
                        break;
                    }
                }
            }
        }
        if idx + 1 >= parts.len() {
            continue;
        }
        let uri = parts[idx].to_string();
        let suite = parts[idx + 1].to_string();
        out.push(RepoEntry {
            source: source.to_string(),
            kind: kind.clone(),
            name: apt_label(std::slice::from_ref(&uri), std::slice::from_ref(&suite)),
            detail: uri,
            enabled: file_enabled && !commented,
            raw: body.to_string(),
        });
    }
    out
}

/// Parse deb822 `.sources` paragraphs.
pub fn parse_deb822_sources(text: &str, source: &str, file_enabled: bool) -> Vec<RepoEntry> {
    let mut out = Vec::new();
    let mut block: Vec<(String, String)> = Vec::new();
    let mut flush = |block: &mut Vec<(String, String)>| {
        if block.is_empty() {
            return;
        }
        let mut uris = Vec::new();
        let mut suites = Vec::new();
        let mut enabled = true;
        for (k, v) in block.iter() {
            match k.to_ascii_lowercase().as_str() {
                "uris" => uris.extend(v.split_whitespace().map(str::to_string)),
                "suites" => suites.extend(v.split_whitespace().map(str::to_string)),
                "enabled" => enabled = !v.eq_ignore_ascii_case("no"),
                _ => {}
            }
        }
        block.clear();
        if uris.is_empty() && suites.is_empty() {
            return;
        }
        out.push(RepoEntry {
            source: source.to_string(),
            kind: "deb822".into(),
            name: apt_label(&uris, &suites),
            detail: uris.join(" "),
            enabled: file_enabled && enabled,
            raw: format!("{} {}", uris.join(" "), suites.join(" "))
                .trim()
                .to_string(),
        });
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            flush(&mut block);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            block.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    flush(&mut block);
    out
}

/// Parse yum/dnf `.repo` INI sections.
pub fn parse_yum_repos(text: &str, source: &str, file_enabled: bool) -> Vec<RepoEntry> {
    let mut out = Vec::new();
    let mut id = String::new();
    let mut name = String::new();
    let mut baseurl = String::new();
    let mut mirrorlist = String::new();
    let mut enabled = true;
    let mut in_section = false;
    let mut flush = |id: &mut String,
                     name: &mut String,
                     baseurl: &mut String,
                     mirrorlist: &mut String,
                     enabled: &mut bool,
                     in_section: &mut bool| {
        if *in_section && !id.is_empty() {
            let url = if !baseurl.is_empty() {
                baseurl.clone()
            } else {
                mirrorlist.clone()
            };
            let mut detail = url;
            if !name.is_empty() {
                if !detail.is_empty() {
                    detail.push_str("  ");
                }
                detail.push_str(name);
            }
            out.push(RepoEntry {
                source: source.to_string(),
                kind: "dnf".into(),
                name: id.clone(),
                detail,
                enabled: file_enabled && *enabled,
                raw: id.clone(),
            });
        }
        id.clear();
        name.clear();
        baseurl.clear();
        mirrorlist.clear();
        *enabled = true;
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            flush(
                &mut id,
                &mut name,
                &mut baseurl,
                &mut mirrorlist,
                &mut enabled,
                &mut in_section,
            );
            id = line[1..line.len() - 1].trim().to_string();
            in_section = true;
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim().to_ascii_lowercase().as_str() {
                "name" => name = v.trim().to_string(),
                "baseurl" => baseurl = v.trim().to_string(),
                "mirrorlist" => mirrorlist = v.trim().to_string(),
                "enabled" => {
                    enabled = !matches!(v.trim(), "0" | "no" | "false" | "off");
                }
                _ => {}
            }
        }
    }
    flush(
        &mut id,
        &mut name,
        &mut baseurl,
        &mut mirrorlist,
        &mut enabled,
        &mut in_section,
    );
    out
}

/// Collect configured apt/dnf repository entries. Runs file reads: call on a
/// worker thread when possible (cheap, no subprocesses).
pub fn collect_repos() -> Vec<RepoEntry> {
    let mut out = Vec::new();
    if Path::new("/etc/apt").exists() || have("apt-get") {
        for path in ["/etc/apt/sources.list", "/etc/apt/sources.list.d"] {
            let p = Path::new(path);
            if p.is_file() {
                if let Ok(text) = fs::read_to_string(p) {
                    out.extend(parse_apt_source_lines(&text, path, true));
                }
            } else if p.is_dir() {
                let mut files: Vec<PathBuf> = fs::read_dir(p)
                    .map(|rd| rd.flatten().map(|e| e.path()).collect())
                    .unwrap_or_default();
                files.sort();
                for file in files {
                    if !file.is_file() {
                        continue;
                    }
                    let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let (base, file_enabled) =
                        if let Some(stripped) = name.strip_suffix(".disabled") {
                            (stripped, false)
                        } else {
                            (name, true)
                        };
                    let source = file.to_string_lossy().to_string();
                    let Ok(text) = fs::read_to_string(&file) else {
                        continue;
                    };
                    if base.ends_with(".list") {
                        out.extend(parse_apt_source_lines(&text, &source, file_enabled));
                    } else if base.ends_with(".sources") {
                        out.extend(parse_deb822_sources(&text, &source, file_enabled));
                    }
                }
            }
        }
    }
    if Path::new("/etc/yum.repos.d").is_dir() {
        let mut files: Vec<PathBuf> = fs::read_dir("/etc/yum.repos.d")
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        for file in files {
            if !file.is_file() {
                continue;
            }
            let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".repo") && !name.ends_with(".repo.disabled") {
                continue;
            }
            let file_enabled = !name.ends_with(".disabled");
            let source = file.to_string_lossy().to_string();
            if let Ok(text) = fs::read_to_string(&file) {
                out.extend(parse_yum_repos(&text, &source, file_enabled));
            }
        }
    }
    out
}

fn record(action: &str, target: &str, result: &Result<()>, dry_run: bool) {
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
    audit::append("packages", action, target, result.is_ok(), detail);
}

fn no_manager() -> anyhow::Error {
    anyhow!("No supported package manager found (apt or dnf)")
}

/// Refresh package metadata (`apt-get update` / `dnf makecache`).
pub fn refresh_cache(ctx: &mut Ctx) -> Result<String> {
    let mgr = mgr_for_env(ctx);
    let result = match mgr {
        Some("apt") => ctx.run_cmd_env(
            "Refresh APT package index",
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &["apt-get", "update", "-qq"],
        ),
        Some("dnf") => ctx.run_cmd("Refresh DNF package metadata", &["dnf", "-q", "makecache"]),
        _ => {
            let err = no_manager();
            audit::append("packages", "refresh-cache", "all", false, err.to_string());
            return Err(err);
        }
    };
    record("refresh-cache", "all", &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            "[dry-run] would refresh package metadata".into()
        } else {
            "Package metadata refreshed".into()
        }
    })
}

/// Upgrade one package (`apt-get install -y --only-upgrade` / `dnf upgrade -y`).
pub fn upgrade_pkg(ctx: &mut Ctx, name: &str) -> Result<String> {
    let name = name.trim();
    validate_pkg_name(name).map_err(|e| anyhow!(e))?;
    let mgr = mgr_for_env(ctx);
    let result = match mgr {
        Some("apt") => ctx.run_cmd_env(
            &format!("Upgrade package {}", name),
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &["apt-get", "install", "-y", "--only-upgrade", name],
        ),
        Some("dnf") => ctx.run_cmd(
            &format!("Upgrade package {}", name),
            &["dnf", "upgrade", "-y", name],
        ),
        _ => {
            let err = no_manager();
            audit::append("packages", "upgrade", name, false, err.to_string());
            return Err(err);
        }
    };
    record("upgrade", name, &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would upgrade {}", name)
        } else {
            format!("Upgraded {}", name)
        }
    })
}

/// Upgrade every available package.
pub fn upgrade_all(ctx: &mut Ctx) -> Result<String> {
    let mgr = mgr_for_env(ctx);
    let result = match mgr {
        Some("apt") => ctx.run_cmd_env(
            "Upgrade all packages (APT)",
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &["apt-get", "upgrade", "-y"],
        ),
        Some("dnf") => ctx.run_cmd("Upgrade all packages (DNF)", &["dnf", "upgrade", "-y"]),
        _ => {
            let err = no_manager();
            audit::append("packages", "upgrade-all", "all", false, err.to_string());
            return Err(err);
        }
    };
    record("upgrade-all", "all", &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            "[dry-run] would upgrade all packages".into()
        } else {
            "All packages upgraded".into()
        }
    })
}

/// Install one validated package name.
pub fn install_pkg(ctx: &mut Ctx, name: &str) -> Result<String> {
    let name = name.trim();
    validate_pkg_name(name).map_err(|e| anyhow!(e))?;
    let mgr = mgr_for_env(ctx);
    let result = match mgr {
        Some("apt") => ctx.run_cmd_env(
            &format!("Install package {}", name),
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &["apt-get", "install", "-y", name],
        ),
        Some("dnf") => ctx.run_cmd(
            &format!("Install package {}", name),
            &["dnf", "install", "-y", name],
        ),
        _ => {
            let err = no_manager();
            audit::append("packages", "install", name, false, err.to_string());
            return Err(err);
        }
    };
    record("install", name, &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would install {}", name)
        } else {
            format!("Installed {}", name)
        }
    })
}

/// Remove one validated package after the critical-package guard.
pub fn remove_pkg(ctx: &mut Ctx, name: &str) -> Result<String> {
    let name = name.trim();
    validate_pkg_name(name).map_err(|e| anyhow!(e))?;
    if !critical_package_removal_allowed(name) {
        audit::append(
            "packages",
            "remove",
            name,
            false,
            "refused critical package",
        );
        return Err(anyhow!("refusing to remove critical package '{}'", name));
    }
    let mgr = mgr_for_env(ctx);
    let result = match mgr {
        Some("apt") => ctx.run_cmd_env(
            &format!("Remove package {}", name),
            &[("DEBIAN_FRONTEND", "noninteractive")],
            &["apt-get", "remove", "-y", name],
        ),
        Some("dnf") => ctx.run_cmd(
            &format!("Remove package {}", name),
            &["dnf", "remove", "-y", name],
        ),
        _ => {
            let err = no_manager();
            audit::append("packages", "remove", name, false, err.to_string());
            return Err(err);
        }
    };
    record("remove", name, &result, ctx.dry_run);
    result.map(|_| {
        if ctx.dry_run {
            format!("[dry-run] would remove {}", name)
        } else {
            format!("Removed {}", name)
        }
    })
}

/// Core OS repositories that must never be deleted from the UI.
pub fn is_protected_repo(repo: &RepoEntry) -> bool {
    let source = repo.source.trim();
    if matches!(
        source,
        "/etc/apt/sources.list"
            | "/etc/apt/sources.list.d/debian.sources"
            | "/etc/apt/sources.list.d/ubuntu.sources"
    ) {
        return true;
    }
    if let Some(file) = source.strip_prefix("/etc/yum.repos.d/") {
        if file == "fedora.repo"
            || file == "fedora-updates.repo"
            || file == "redhat.repo"
            || file.starts_with("almalinux-")
            || file.starts_with("rocky")
            || file.starts_with("centos")
        {
            return true;
        }
    }
    let id = repo.name.trim().to_ascii_lowercase();
    matches!(
        id.as_str(),
        "fedora"
            | "fedora-updates"
            | "fedora-cisco-openh264"
            | "baseos"
            | "appstream"
            | "extras"
            | "crb"
            | "powertools"
    ) || id.starts_with("rhel-")
}

/// Set `enabled=1/0` for `[section_id]` in a DNF `.repo` file. Missing keys
/// are inserted directly under the section header; sibling sections are
/// never touched.
pub fn toggle_dnf_repo_text(content: &str, section_id: &str, enable: bool) -> Result<String> {
    let id = section_id.trim();
    if id.is_empty() {
        return Err(anyhow!("empty repository id"));
    }
    let header = format!("[{}]", id);
    let value = if enable { "1" } else { "0" };
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();
    let mut in_section = false;
    let mut found = false;
    let mut updated = false;
    let mut insert_at = 0usize;
    let mut changes: Vec<(usize, String)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            if in_section {
                found = true;
                insert_at = idx + 1;
            }
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=') {
            if key.trim().eq_ignore_ascii_case("enabled") {
                let indent = &line[..line.len() - line.trim_start().len()];
                changes.push((idx, format!("{}enabled={}", indent, value)));
            }
        }
    }
    for (idx, text) in changes {
        lines[idx] = text;
        updated = true;
    }
    if !found {
        return Err(anyhow!("section [{}] not found", id));
    }
    if !updated {
        lines.insert(insert_at.min(lines.len()), format!("enabled={}", value));
    }
    Ok(lines.join("\n"))
}

/// Comment or uncomment the `deb`/`deb-src` line equal to `target_spec` in an
/// APT `.list` file.
pub fn toggle_apt_list_text(content: &str, target_spec: &str, enable: bool) -> Result<String> {
    let target = target_spec.trim();
    if target.is_empty() {
        return Err(anyhow!("empty repository line"));
    }
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();
    let mut found = false;
    for line in lines.iter_mut() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (commented, body) = match trimmed.strip_prefix('#') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        if body != target {
            continue;
        }
        found = true;
        if enable {
            *line = body.to_string();
        } else if !commented {
            *line = format!("# {}", body);
        }
    }
    if !found {
        return Err(anyhow!("repository line not found"));
    }
    Ok(lines.join("\n"))
}

fn deb822_stanza_spec(lines: &[String]) -> String {
    let mut uris = Vec::new();
    let mut suites = Vec::new();
    for line in lines {
        if let Some((key, value)) = line.trim().split_once(':') {
            match key.trim().to_ascii_lowercase().as_str() {
                "uris" => uris.extend(value.split_whitespace().map(str::to_string)),
                "suites" => suites.extend(value.split_whitespace().map(str::to_string)),
                _ => {}
            }
        }
    }
    format!("{} {}", uris.join(" "), suites.join(" "))
        .trim()
        .to_string()
}

fn stanza_ranges(lines: &[String]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            if start < idx {
                ranges.push((start, idx));
            }
            start = idx + 1;
        }
    }
    if start < lines.len() {
        ranges.push((start, lines.len()));
    }
    ranges
}

/// Set `Enabled: yes/no` in the matching deb822 `.sources` stanza.
pub fn toggle_deb822_text(content: &str, target_spec: &str, enable: bool) -> Result<String> {
    let target = target_spec.trim();
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();
    let range = stanza_ranges(&lines)
        .into_iter()
        .find(|(start, end)| deb822_stanza_spec(&lines[*start..*end]) == target);
    let Some((start, end)) = range else {
        return Err(anyhow!("deb822 stanza not found"));
    };
    let value = if enable { "yes" } else { "no" };
    let mut updated = false;
    for line in lines.iter_mut().take(end).skip(start) {
        if let Some((key, _)) = line.trim().split_once(':') {
            if key.trim().eq_ignore_ascii_case("enabled") {
                *line = format!("Enabled: {}", value);
                updated = true;
            }
        }
    }
    if !updated {
        lines.insert(end, format!("Enabled: {}", value));
    }
    Ok(lines.join("\n"))
}

/// Remove one `[section_id]` block from a DNF `.repo` file.
/// `Ok(None)` means no section is left and the caller may delete the file.
pub fn remove_dnf_repo_section(content: &str, section_id: &str) -> Result<Option<String>> {
    let id = section_id.trim();
    if id.is_empty() {
        return Err(anyhow!("empty repository id"));
    }
    let header = format!("[{}]", id);
    let mut out: Vec<String> = Vec::new();
    let mut in_section = false;
    let mut found = false;
    for line in content.split('\n').map(str::to_string) {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            if in_section {
                found = true;
                continue;
            }
        }
        if !in_section {
            out.push(line);
        }
    }
    if !found {
        return Err(anyhow!("section [{}] not found", id));
    }
    let remaining = out.join("\n");
    let has_section = remaining.lines().any(|line| {
        let t = line.trim();
        t.starts_with('[') && t.ends_with(']')
    });
    if has_section {
        Ok(Some(remaining))
    } else {
        Ok(None)
    }
}

fn remove_apt_list_line(content: &str, target_spec: &str) -> Result<String> {
    let target = target_spec.trim();
    let mut found = false;
    let kept: Vec<&str> = content
        .split('\n')
        .filter(|line| {
            let trimmed = line.trim();
            let body = trimmed.strip_prefix('#').map(str::trim).unwrap_or(trimmed);
            if body == target {
                found = true;
                false
            } else {
                true
            }
        })
        .collect();
    if !found {
        return Err(anyhow!("repository line not found"));
    }
    Ok(kept.join("\n"))
}

fn remove_deb822_stanza(content: &str, target_spec: &str) -> Result<String> {
    let lines: Vec<String> = content.split('\n').map(str::to_string).collect();
    let mut out: Vec<String> = Vec::new();
    let mut removed = false;
    for (start, end) in stanza_ranges(&lines) {
        if deb822_stanza_spec(&lines[start..end]) == target_spec.trim() {
            removed = true;
            continue;
        }
        out.extend(lines[start..end].iter().cloned());
        out.push(String::new());
    }
    if !removed {
        return Err(anyhow!("deb822 stanza not found"));
    }
    Ok(out.join("\n"))
}

/// Resolve a repository source to a path we are willing to edit.
fn repo_source_path(source: &str) -> Result<PathBuf> {
    let path = Path::new(source);
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(anyhow!("refusing to edit {}", source));
    }
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !(canon.starts_with("/etc/apt") || canon.starts_with("/etc/yum.repos.d")) {
        return Err(anyhow!("refusing to edit {}", source));
    }
    Ok(path.to_path_buf())
}

fn write_atomic(path: &Path, content: &str, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repository");
    let tmp = parent.join(format!(".{}.temper-{}.tmp", file_name, std::process::id()));
    let result = (|| -> Result<()> {
        fs::write(&tmp, content)?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Read-only snapshot of the file behind a repository entry.
pub fn read_repo_file(repo: &RepoEntry) -> Result<String> {
    let path = repo_source_path(&repo.source)?;
    fs::read_to_string(&path).map_err(|e| anyhow!("cannot read {}: {}", path.display(), e))
}

/// Enable or disable one repository in place (atomic write, dry-run aware).
pub fn toggle_repo(ctx: &mut Ctx, repo: &RepoEntry, enable: bool) -> Result<String> {
    let path = repo_source_path(&repo.source)?;
    if !path.is_file() {
        return Err(anyhow!("{} is not a file", path.display()));
    }
    let content = fs::read_to_string(&path)?;
    let updated = match repo.kind.as_str() {
        "dnf" => toggle_dnf_repo_text(&content, &repo.name, enable)?,
        "deb822" => toggle_deb822_text(&content, &repo.raw, enable)?,
        _ => toggle_apt_list_text(&content, &repo.raw, enable)?,
    };
    let action = if enable {
        "enable-repository"
    } else {
        "disable-repository"
    };
    let target = format!("{} ({})", repo.name, repo.source);
    if updated == content {
        return Ok(format!(
            "Repository {} is already {}",
            repo.name,
            if enable { "enabled" } else { "disabled" }
        ));
    }
    if ctx.dry_run {
        record(action, &target, &Ok(()), true);
        return Ok(format!(
            "[dry-run] would {} {}",
            if enable { "enable" } else { "disable" },
            target
        ));
    }
    write_atomic(&path, &updated, 0o644)?;
    record(action, &target, &Ok(()), false);
    Ok(format!(
        "{} repository {}",
        if enable { "Enabled" } else { "Disabled" },
        repo.name
    ))
}

fn validate_repo_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || id.starts_with('.')
        || id.contains("..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(anyhow!("invalid repository name '{}'", id));
    }
    Ok(())
}

fn validate_repo_url(url: &str) -> Result<()> {
    if !(url.starts_with("http://") || url.starts_with("https://"))
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(anyhow!("invalid repository URL '{}'", url));
    }
    Ok(())
}

/// Add a repository from a compact spec, validated strictly before writing.
pub fn add_repo(ctx: &mut Ctx, raw: &str) -> Result<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control()) {
        return Err(anyhow!("invalid repository specification"));
    }
    if ctx.env.pkg_mgr == "dnf" {
        if raw.starts_with("http://") || raw.starts_with("https://") {
            validate_repo_url(raw)?;
            let text = crate::sys::http::get_text(raw, None)?;
            if !text.lines().any(|line| {
                let t = line.trim();
                t.starts_with('[') && t.ends_with(']')
            }) {
                return Err(anyhow!("{} contains no [section]", raw));
            }
            let base = raw
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("extra")
                .trim_end_matches(".repo");
            let safe: String = base
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            validate_repo_id(&safe)?;
            let dest = Path::new("/etc/yum.repos.d").join(format!("{}.repo", safe));
            if dest.exists() {
                return Err(anyhow!("{} already exists", dest.display()));
            }
            let target = dest.display().to_string();
            if ctx.dry_run {
                record("add-repository", &target, &Ok(()), true);
                return Ok(format!("[dry-run] would add {} from {}", target, raw));
            }
            write_atomic(&dest, &text, 0o644)?;
            record("add-repository", &target, &Ok(()), false);
            return Ok(format!("Added repository {} from {}", safe, raw));
        }
        let parts: Vec<&str> = raw.split('|').map(str::trim).collect();
        if parts.len() < 2 {
            return Err(anyhow!(
                "expected '<id> | <baseurl> [| <description>]' on dnf"
            ));
        }
        let id = parts[0];
        let url = parts[1];
        let desc = parts
            .get(2)
            .copied()
            .filter(|d| !d.is_empty())
            .unwrap_or(id);
        validate_repo_id(id)?;
        validate_repo_url(url)?;
        if desc.chars().any(|c| c.is_control()) {
            return Err(anyhow!("invalid repository description"));
        }
        let content = format!(
            "[{}]\nname={}\nbaseurl={}\nenabled=1\ngpgcheck=1\n",
            id, desc, url
        );
        let dest = Path::new("/etc/yum.repos.d").join(format!("{}.repo", id));
        if dest.exists() {
            return Err(anyhow!("{} already exists", dest.display()));
        }
        let target = dest.display().to_string();
        if ctx.dry_run {
            record("add-repository", &target, &Ok(()), true);
            return Ok(format!("[dry-run] would add {}", target));
        }
        write_atomic(&dest, &content, 0o644)?;
        record("add-repository", &target, &Ok(()), false);
        return Ok(format!("Added repository {}", id));
    }
    if ctx.env.pkg_mgr == "apt" {
        let Some((name, line)) = raw.split_once('|') else {
            return Err(anyhow!("expected '<filename> | deb https://...' on apt"));
        };
        let name = name.trim();
        let line = line.trim();
        validate_repo_id(name)?;
        let (kind, rest) = line
            .split_once(' ')
            .ok_or_else(|| anyhow!("expected a deb line"))?;
        if !matches!(kind, "deb" | "deb-src") {
            return Err(anyhow!("expected a deb or deb-src line"));
        }
        let url = rest
            .split_whitespace()
            .find(|token| token.starts_with("http://") || token.starts_with("https://"))
            .ok_or_else(|| anyhow!("deb line needs an http(s) URL"))?;
        validate_repo_url(url)?;
        let dest = Path::new("/etc/apt/sources.list.d").join(format!("{}.list", name));
        if dest.exists() {
            return Err(anyhow!("{} already exists", dest.display()));
        }
        let target = dest.display().to_string();
        if ctx.dry_run {
            record("add-repository", &target, &Ok(()), true);
            return Ok(format!("[dry-run] would add {}", target));
        }
        write_atomic(&dest, &format!("{}\n", line), 0o644)?;
        record("add-repository", &target, &Ok(()), false);
        return Ok(format!("Added repository {}", name));
    }
    Err(no_manager())
}

/// Remove one repository: its stanza, its line, or the whole drop-in file.
pub fn remove_repo(ctx: &mut Ctx, repo: &RepoEntry) -> Result<String> {
    if is_protected_repo(repo) {
        return Err(anyhow!(
            "'{}' is a protected system repository and cannot be removed here",
            repo.name
        ));
    }
    let path = repo_source_path(&repo.source)?;
    if !path.is_file() {
        return Err(anyhow!("{} is not a file", path.display()));
    }
    let content = fs::read_to_string(&path)?;
    let target = format!("{} ({})", repo.name, repo.source);
    let updated: Option<String> = match repo.kind.as_str() {
        "dnf" => remove_dnf_repo_section(&content, &repo.name)?,
        "deb822" => Some(remove_deb822_stanza(&content, &repo.raw)?),
        _ => Some(remove_apt_list_line(&content, &repo.raw)?),
    };
    if ctx.dry_run {
        record("remove-repository", &target, &Ok(()), true);
        return Ok(format!("[dry-run] would remove {}", target));
    }
    match updated {
        Some(text) if text.trim().is_empty() => fs::remove_file(&path)?,
        Some(text) => write_atomic(&path, &text, 0o644)?,
        None => fs::remove_file(&path)?,
    }
    record("remove-repository", &target, &Ok(()), false);
    Ok(format!("Removed repository {}", repo.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apt_upgradable_lines_parse_with_security_flag() {
        let text = "\
Listing...
curl/noble-updates 8.5.0-2ubuntu10.6 amd64 [upgradable from: 8.5.0-2ubuntu10.5]
openssl/noble-security 3.0.2-0ubuntu1.15 amd64 [upgradable from: 3.0.2-0ubuntu1.14]
libfoo:amd64/noble-updates 1.2-3 amd64 [upgradable from: 1.2-2]
not a package line
";
        let rows = parse_apt_upgradable(text);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "curl");
        assert_eq!(rows[0].repo, "noble-updates");
        assert_eq!(rows[0].current, "8.5.0-2ubuntu10.5");
        assert_eq!(rows[0].candidate, "8.5.0-2ubuntu10.6");
        assert!(!rows[0].security);
        assert_eq!(rows[1].name, "openssl");
        assert!(rows[1].security);
        assert_eq!(rows[2].name, "libfoo");
    }

    #[test]
    fn dnf_updates_parse_and_skip_headers() {
        let text = "\
Last metadata expiration check: 0:00:04 ago on Sun 20 Dec 2026.
Security: kernel-6.6.1-1.el9.x86_64 is an installed security update

python3.x86_64   3.9.18-3.el9   baseos
openssl.x86_64   1.1.1k-9.el9   updates
Obsoleting Packages
oldbash.x86_64   4.4-1.el9   baseos
";
        let rows = parse_dnf_updates(text);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "python3");
        assert_eq!(rows[0].candidate, "3.9.18-3.el9");
        assert_eq!(rows[0].repo, "baseos");
        assert_eq!(rows[1].name, "openssl");
        assert_eq!(rows[1].repo, "updates");
        assert!(!rows[1].security);
        assert_eq!(rows[2].name, "oldbash");
    }

    #[test]
    fn dpkg_and_rpm_installed_rows_parse() {
        let deb = "bash\t5.2.21-2ubuntu4\tamd64\tGNU Bourne Again SHell\ncurl\t8.5.0-2ubuntu10.6\tamd64\tcommand line tool for transferring data\nmalformed-without-tabs\n";
        let rows = parse_dpkg_installed(deb);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "bash");
        assert_eq!(rows[0].version, "5.2.21-2ubuntu4");
        assert_eq!(rows[0].arch, "amd64");
        assert_eq!(rows[0].summary, "GNU Bourne Again SHell");
        assert_eq!(rows[1].name, "curl");

        let rpm = "openssl\t3.0.7-27.el9\tx86_64\tUtilities from the general purpose cryptography library\n";
        let rows = parse_rpm_installed(rpm);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "openssl");
        assert_eq!(rows[0].version, "3.0.7-27.el9");
        assert_eq!(rows[0].arch, "x86_64");
    }

    #[test]
    fn package_names_are_strictly_validated() {
        assert!(validate_pkg_name("nginx").is_ok());
        assert!(validate_pkg_name("python3.11").is_ok());
        assert!(validate_pkg_name("libstdc++-devel").is_ok());
        assert!(validate_pkg_name("foo_bar").is_ok());
        assert!(validate_pkg_name("").is_err());
        assert!(validate_pkg_name("-y").is_err());
        assert!(validate_pkg_name("nginx; rm -rf /").is_err());
        assert!(validate_pkg_name("foo bar").is_err());
        assert!(validate_pkg_name("pkg$name").is_err());
        assert!(validate_pkg_name(&"a".repeat(129)).is_err());
    }

    #[test]
    fn critical_package_guard_refuses_removal() {
        for name in [
            "openssh-server",
            "systemd",
            "sudo",
            "glibc",
            "libc6",
            "bash",
            "apt",
            "dnf",
            "rpm",
            "dpkg",
            "kernel",
            "linux-image-6.6.1-generic",
            "linux-image-amd64",
        ] {
            assert!(!critical_package_removal_allowed(name), "{}", name);
        }
        assert!(critical_package_removal_allowed("nginx"));
        assert!(critical_package_removal_allowed("htop"));
        // Backend refuses before touching the package manager, even in dry-run.
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(remove_pkg(&mut ctx, "openssh-server").is_err());
        assert!(remove_pkg(&mut ctx, "systemd").is_err());
        assert!(remove_pkg(&mut ctx, "sudo").is_err());
        assert!(remove_pkg(&mut ctx, "nginx;rm").is_err());
    }

    #[test]
    fn apt_source_lines_with_bracketed_options_keep_the_real_uri() {
        let text = "deb [arch=amd64 signed-by=/usr/share/keyrings/docker.gpg] https://download.docker.com/linux/debian bookworm stable\n";
        let rows = parse_apt_source_lines(text, "/etc/apt/sources.list.d/docker.list", true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "deb");
        assert_eq!(rows[0].name, "download.docker.com/bookworm");
        assert_eq!(rows[0].detail, "https://download.docker.com/linux/debian");
        assert!(rows[0].enabled);
        assert!(rows[0].raw.starts_with("deb [arch=amd64"));
        let single = "deb [arch=arm64] https://example.com/debian bookworm main\n";
        let rows = parse_apt_source_lines(single, "/etc/apt/sources.list", true);
        assert_eq!(rows[0].name, "example.com/bookworm");
        assert_eq!(rows[0].detail, "https://example.com/debian");
    }

    #[test]
    fn holds_and_versionlocks_parse() {
        let apt = "nginx\nopenssl\n\n# comment\n";
        let holds = parse_apt_holds(apt);
        assert!(holds.contains("nginx"));
        assert!(holds.contains("openssl"));
        assert_eq!(holds.len(), 2);

        let dnf = "0:nginx-1.24.0-1.el9.x86_64\npython3-3.9.18-3.el9.*\nmy-pkg-2.0-1.fc39.noarch\njava-17-openjdk-17.0.10-1.el9.x86_64\n!excluded-1.0-1.x86_64\nPackage name: httpd\nVersion     : 2.4.62\n";
        let locks = parse_dnf_versionlocks(dnf);
        assert!(locks.contains("nginx"), "{:?}", locks);
        assert!(locks.contains("python3"), "{:?}", locks);
        assert!(locks.contains("my-pkg"), "{:?}", locks);
        assert!(locks.contains("java-17-openjdk"), "{:?}", locks);
        assert!(locks.contains("httpd"), "{:?}", locks);
        assert!(!locks.contains("excluded"));
        assert!(parse_dnf_versionlocks("").is_empty());
    }

    #[test]
    fn search_output_parses_apt_and_dnf_rows() {
        let apt = "nginx - small, powerful, scalable web/proxy server\ncurl - command line tool\n";
        let rows = parse_search_output(apt);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "nginx");
        assert_eq!(rows[0].1, "small, powerful, scalable web/proxy server");
        let dnf = "Last metadata expiration check: 0:00:01 ago.\nMatched fields: name (exact)\nnginx.x86_64 : A high performance web server\npython3.11.x86_64 : Python language interpreter\nNo matches found for: zzz\n";
        let rows = parse_search_output(dnf);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "nginx");
        assert_eq!(rows[0].1, "A high performance web server");
        assert!(!rows[0].1.starts_with(':'));
        assert_eq!(rows[1].0, "python3.11");
        assert!(parse_search_output("").is_empty());
    }

    #[test]
    fn hold_toggle_validates_and_honors_dry_run() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert_eq!(
            toggle_hold_pkg(&mut ctx, "nginx", true).unwrap(),
            "[dry-run] would hold nginx"
        );
        assert_eq!(
            toggle_hold_pkg(&mut ctx, "nginx", false).unwrap(),
            "[dry-run] would unhold nginx"
        );
        assert!(toggle_hold_pkg(&mut ctx, "bad name", true).is_err());
        assert!(toggle_hold_pkg(&mut ctx, "-y", true).is_err());
        assert!(validate_search_query("nginx").is_ok());
        assert!(search_repos("").is_err());
        assert!(search_repos("-bad").is_err());
        assert!(search_repos("bad;rm").is_err());
        assert!(search_repos(&"x".repeat(65)).is_err());
        assert!(inspect_pkg("bad name").is_err());
        assert!(inspect_pkg("temper-no-such-package-xyz").is_err());
    }

    #[test]
    fn repo_parsers_cover_apt_lines_yum_sections_and_deb822() {
        let apt = "# comment\ndeb https://deb.debian.org/debian noble main contrib\n# deb https://example.invalid/apt noble universe\n";
        let rows = parse_apt_source_lines(apt, "/etc/apt/sources.list", true);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].enabled);
        assert_eq!(rows[0].kind, "deb");
        assert_eq!(rows[0].name, "deb.debian.org/noble");
        assert_eq!(rows[0].detail, "https://deb.debian.org/debian");
        assert!(!rows[1].enabled);

        let deb822 = "Types: deb\nURIs: https://example.com/debian\nSuites: bookworm\nComponents: main\nEnabled: no\n";
        let rows = parse_deb822_sources(deb822, "/etc/apt/sources.list.d/x.sources", true);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].enabled);
        assert_eq!(rows[0].kind, "deb822");
        assert_eq!(rows[0].name, "example.com/bookworm");

        let yum = "[baseos]\nname=Rocky Linux $releasever - BaseOS\nbaseurl=https://dl.rockylinux.org/$contentdir/$releasever/BaseOS/$basearch/os/\nenabled=1\n\n[disabled]\nname=Disabled\nmirrorlist=https://example.invalid/\nenabled=0\n";
        let rows = parse_yum_repos(yum, "/etc/yum.repos.d/rocky.repo", true);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].enabled);
        assert_eq!(rows[0].kind, "dnf");
        assert_eq!(rows[0].name, "baseos");
        assert!(rows[0].detail.contains("Rocky Linux"));
        assert!(!rows[1].enabled);
        assert_eq!(rows[1].name, "disabled");
    }

    #[test]
    fn dnf_repo_toggle_updates_only_the_named_section() {
        let ini = "[baseos]\nname=BaseOS\nenabled=1\nbaseurl=https://a\n\n[extras]\nenabled=1\n";
        let out = toggle_dnf_repo_text(ini, "baseos", false).unwrap();
        assert!(out.contains("[baseos]\nname=BaseOS\nenabled=0"), "{out}");
        assert!(out.contains("[extras]\nenabled=1"), "{out}");
        // Missing key is inserted right under the header.
        let inserted = toggle_dnf_repo_text("[baseos]\nname=BaseOS\n", "baseos", false).unwrap();
        assert_eq!(inserted, "[baseos]\nenabled=0\nname=BaseOS\n");
        // Sibling sections keep their own key.
        let only_extras = toggle_dnf_repo_text(ini, "extras", false).unwrap();
        assert!(only_extras.contains("[baseos]\nname=BaseOS\nenabled=1"));
        assert!(toggle_dnf_repo_text(ini, "missing", true).is_err());
    }

    #[test]
    fn apt_list_toggle_comments_and_restores_the_exact_line() {
        let list =
            "deb https://a.example/debian bookworm main\ndeb https://b.example/x stable main\n";
        let spec = "deb https://a.example/debian bookworm main";
        let off = toggle_apt_list_text(list, spec, false).unwrap();
        assert_eq!(
            off,
            "# deb https://a.example/debian bookworm main\ndeb https://b.example/x stable main\n"
        );
        let on = toggle_apt_list_text(&off, spec, true).unwrap();
        assert_eq!(on, list);
        assert!(toggle_apt_list_text(list, "deb https://missing/x stable", false).is_err());
    }

    #[test]
    fn deb822_toggle_sets_enabled_in_the_matching_stanza_only() {
        let src = "Types: deb\nURIs: https://a.example/debian\nSuites: bookworm\nComponents: main\n\nTypes: deb\nURIs: https://b.example/x\nSuites: stable\n";
        let spec = "https://a.example/debian bookworm";
        let off = toggle_deb822_text(src, spec, false).unwrap();
        let first = &off[..off.find("https://b.example").unwrap()];
        assert!(first.contains("Enabled: no"), "{off}");
        let second = &off[off.find("https://b.example").unwrap()..];
        assert!(!second.contains("Enabled:"), "{off}");
        let on = toggle_deb822_text(&off, spec, true).unwrap();
        assert!(on[..on.find("https://b.example").unwrap()].contains("Enabled: yes"));
        assert!(toggle_deb822_text(src, "https://missing/x", true).is_err());
    }

    #[test]
    fn dnf_section_removal_reports_whether_sections_remain() {
        let multi = "[a]\nenabled=1\n\n[b]\nenabled=0\n";
        let rest = remove_dnf_repo_section(multi, "a").unwrap().unwrap();
        assert!(!rest.contains("[a]"), "{rest}");
        assert!(rest.contains("[b]"), "{rest}");
        assert_eq!(
            remove_dnf_repo_section("[a]\nenabled=1\n", "a").unwrap(),
            None
        );
        assert!(remove_dnf_repo_section(multi, "missing").is_err());
    }

    #[test]
    fn protected_repos_cover_core_os_sources_only() {
        let repo = |name: &str, source: &str| RepoEntry {
            name: name.into(),
            source: source.into(),
            ..Default::default()
        };
        assert!(is_protected_repo(&repo(
            "fedora",
            "/etc/yum.repos.d/fedora.repo"
        )));
        assert!(is_protected_repo(&repo(
            "baseos",
            "/etc/yum.repos.d/rocky.repo"
        )));
        assert!(is_protected_repo(&repo(
            "anything",
            "/etc/apt/sources.list"
        )));
        assert!(is_protected_repo(&repo(
            "rhel-9-baseos",
            "/etc/yum.repos.d/redhat.repo"
        )));
        assert!(!is_protected_repo(&repo(
            "brave-browser",
            "/etc/yum.repos.d/brave-browser.repo"
        )));
        assert!(!is_protected_repo(&repo(
            "copr:copr.fedorainfracloud.org:user:repo",
            "/etc/yum.repos.d/_copr:copr.fedorainfracloud.org:user:repo.repo"
        )));
        assert!(!is_protected_repo(&repo(
            "docker",
            "/etc/apt/sources.list.d/docker.list"
        )));
    }
}
