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

/// Search configured repositories for a package name/summary.
pub fn search_repos(query: &str) -> Result<Vec<(String, String)>> {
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
        let mut options = String::new();
        if let Some(first) = parts.get(idx) {
            if first.starts_with('[') {
                let mut opt_parts: Vec<String> = Vec::new();
                while idx < parts.len() {
                    let token = parts[idx];
                    idx += 1;
                    if let Some(rest) = token.strip_prefix('[') {
                        if let Some(stripped) = rest.strip_suffix(']') {
                            opt_parts.push(stripped.to_string());
                            break;
                        }
                        opt_parts.push(rest.to_string());
                    } else if let Some(stripped) = token.strip_suffix(']') {
                        opt_parts.push(stripped.to_string());
                        break;
                    } else {
                        opt_parts.push(token.to_string());
                    }
                }
                options = opt_parts.join(" ");
            }
        }
        if idx + 1 >= parts.len() {
            continue;
        }
        let uri = parts[idx].to_string();
        let suite = parts[idx + 1].to_string();
        let components = parts[idx + 2..].join(" ");
        let detail = if options.is_empty() {
            components
        } else if components.is_empty() {
            format!("[{}]", options)
        } else {
            format!("[{}] {}", options, components)
        };
        out.push(RepoEntry {
            source: source.to_string(),
            kind,
            name: format!("{} {}", uri, suite),
            detail,
            enabled: file_enabled && !commented,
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
        let mut types = String::new();
        let mut uris = Vec::new();
        let mut suites = Vec::new();
        let mut components = String::new();
        let mut enabled = true;
        for (k, v) in block.iter() {
            match k.to_ascii_lowercase().as_str() {
                "types" => types = v.clone(),
                "uris" => uris.extend(v.split_whitespace().map(str::to_string)),
                "suites" => suites.extend(v.split_whitespace().map(str::to_string)),
                "components" => components = v.clone(),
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
            kind: if types.is_empty() {
                "deb".into()
            } else {
                types
            },
            name: format!("{} {}", uris.join(" "), suites.join(" "))
                .trim()
                .to_string(),
            detail: components,
            enabled: file_enabled && enabled,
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
                kind: "repo".into(),
                name: id.clone(),
                detail,
                enabled: file_enabled && *enabled,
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
        assert_eq!(
            rows[0].name,
            "https://download.docker.com/linux/debian bookworm"
        );
        assert!(rows[0].detail.contains("arch=amd64"));
        assert!(rows[0]
            .detail
            .contains("signed-by=/usr/share/keyrings/docker.gpg"));
        assert!(rows[0].detail.ends_with("stable"));
        assert!(rows[0].enabled);
        let single = "deb [arch=arm64] https://example.com/debian bookworm main\n";
        let rows = parse_apt_source_lines(single, "/etc/apt/sources.list", true);
        assert_eq!(rows[0].name, "https://example.com/debian bookworm");
        assert_eq!(rows[0].detail, "[arch=arm64] main");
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
        assert!(search_repos("nginx").is_ok());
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
        assert_eq!(rows[0].name, "https://deb.debian.org/debian noble");
        assert_eq!(rows[0].detail, "main contrib");
        assert!(!rows[1].enabled);

        let deb822 = "Types: deb\nURIs: https://example.com/debian\nSuites: bookworm\nComponents: main\nEnabled: no\n";
        let rows = parse_deb822_sources(deb822, "/etc/apt/sources.list.d/x.sources", true);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].enabled);
        assert_eq!(rows[0].kind, "deb");

        let yum = "[baseos]\nname=Rocky Linux $releasever - BaseOS\nbaseurl=https://dl.rockylinux.org/$contentdir/$releasever/BaseOS/$basearch/os/\nenabled=1\n\n[disabled]\nname=Disabled\nmirrorlist=https://example.invalid/\nenabled=0\n";
        let rows = parse_yum_repos(yum, "/etc/yum.repos.d/rocky.repo", true);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].enabled);
        assert_eq!(rows[0].name, "baseos");
        assert!(rows[0].detail.contains("Rocky Linux"));
        assert!(!rows[1].enabled);
        assert_eq!(rows[1].name, "disabled");
    }
}
