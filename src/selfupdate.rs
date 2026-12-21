// SPDX-License-Identifier: AGPL-3.0-or-later

//! Version comparison and self-update. Updating downloads the matching
//! prebuilt binary, verifies it against the release's `SHA256SUMS`, and swaps
//! it into `/usr/local/bin/temper` atomically.

use crate::sys::http;
use crate::sys::Logger;
use anyhow::{anyhow, Context, Result};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

pub const REPO: &str = "MahdiAkrami01/temper";

/// Where the release binary is installed.
pub const INSTALL_PATH: &str = "/usr/local/bin/temper";
/// Compatibility link for sudoers whose `secure_path` omits `/usr/local/bin`
/// (the RHEL family default).
pub const USR_BIN_LINK: &str = "/usr/bin/temper";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallStatus {
    #[default]
    NotInstalled,
    Installed,
    InstalledDifferent,
    /// The binary on disk was replaced while this process still runs the old
    /// (deleted) image: a restart is all that is left.
    RestartPending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Dot-separated pre-release identifiers; empty for a final release.
    pub pre: Vec<String>,
}

impl SemVer {
    /// Parse `0.1.0`, `v0.1.0`, `0.1.0-pre.1`, or `0.1.0+build` (build
    /// metadata ignored). Pre-release identifiers are kept for ordering.
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim().trim_start_matches(['v', 'V']);
        let t = t.split('+').next()?;
        let (core, pre_raw) = match t.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (t, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        let pre = pre_raw
            .filter(|p| !p.is_empty())
            .map(|p| p.split('.').map(str::to_string).collect())
            .unwrap_or_default();
        Some(SemVer {
            major,
            minor,
            patch,
            pre,
        })
    }

    #[cfg(test)]
    pub fn label(&self) -> String {
        let core = format!("{}.{}.{}", self.major, self.minor, self.patch);
        if self.pre.is_empty() {
            core
        } else {
            format!("{}-{}", core, self.pre.join("."))
        }
    }
}

fn cmp_pre(a: &[String], b: &[String]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        // A final release outranks any pre-release of the same core version.
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (x, y) in a.iter().zip(b.iter()) {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(nx), Ok(ny)) => nx.cmp(&ny),
                    // Numeric identifiers always have lower precedence.
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then(self.minor.cmp(&other.minor))
            .then(self.patch.cmp(&other.patch))
            .then_with(|| cmp_pre(&self.pre, &other.pre))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// True when `version` is a `0.x` series or carries a pre-release suffix, so
/// release lookups must consider pre-releases (GitHub's `/releases/latest`
/// ignores them).
pub fn uses_prerelease_channel(version: &str) -> bool {
    let t = version.trim().trim_start_matches(['v', 'V']);
    if t.contains('-') {
        return true;
    }
    SemVer::parse(t).map(|v| v.major == 0).unwrap_or(false)
}

pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(SemVer::parse(a)?.cmp(&SemVer::parse(b)?))
}

/// True when `latest` is strictly greater than `current` (numeric, not
/// lexicographic: 0.10.0 > 0.2.0; final > pre-release).
pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!(compare(latest, current), Some(Ordering::Greater))
}

pub fn asset_name() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "temper-linux-arm64",
        _ => "temper-linux-amd64",
    }
}

/// Pick the hex digest for `asset` out of a `SHA256SUMS` file. Malformed or
/// blank lines are skipped: one stray line must not hide a valid checksum.
pub fn parse_sha256sums(text: &str, asset: &str) -> Option<String> {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(digest) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        let name = name.trim_start_matches('*');
        if name == asset && digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    let out = h.finalize();
    let mut s = String::with_capacity(64);
    for b in out {
        use std::fmt::Write;
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

/// First release tag in a `releases.atom` feed (`.../releases/tag/<tag>`).
/// The feed is served from github.com, newest-first and includes pre-releases,
/// so it never hits the unauthenticated API rate limit.
pub fn extract_atom_tag(text: &str) -> Option<String> {
    let marker = "/releases/tag/";
    let pos = text.find(marker)?;
    let rest = &text[pos + marker.len()..];
    let tag = rest.split('"').next()?.trim();
    (!tag.is_empty()).then(|| tag.to_string())
}

/// `TEMPER_PRERELEASE=1` (or `TEMPER_CHANNEL=beta|pre`) opts into the newest
/// release including pre-releases even after a stable release exists.
pub fn prerelease_requested() -> bool {
    let flag = std::env::var("TEMPER_PRERELEASE")
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);
    let channel = std::env::var("TEMPER_CHANNEL")
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "beta" | "pre" | "prerelease"
            )
        })
        .unwrap_or(false);
    flag || channel
}

/// Resolve a release tag, preferring the stable endpoint unless a
/// pre-release was requested, then the rate-limit-free Atom feed, and only
/// then the GitHub API.
pub fn resolve_release_tag(include_prerelease: bool, proxy: Option<&str>) -> Result<String> {
    let want_prerelease = include_prerelease || prerelease_requested();
    if !want_prerelease {
        if let Ok(tag) = http::resolve_latest_tag_with(REPO, proxy, false) {
            if !tag.trim().is_empty() {
                return Ok(tag);
            }
        }
    }
    let atom_url = format!("https://github.com/{}/releases.atom", REPO);
    if let Ok(body) = http::get_text(&atom_url, proxy) {
        if let Some(tag) = extract_atom_tag(&body) {
            return Ok(tag);
        }
    }
    http::resolve_latest_tag_with(REPO, proxy, true)
        .map_err(|e| anyhow!("{} (set TEMPER_RELEASE_TAG=vX.Y.Z to pin a release)", e))
}

/// Check GitHub for a newer release. Returns the new version tag (without the
/// leading `v`) when one exists. On the pre-1.0 / pre-release channel it also
/// considers pre-releases, because `/releases/latest` skips them.
pub fn check_latest(current: &str, proxy: Option<&str>) -> Result<Option<String>> {
    let include_prerelease = uses_prerelease_channel(current);
    let tag = resolve_release_tag(include_prerelease, proxy)?;
    let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
    if is_newer(&version, current) {
        Ok(Some(version))
    } else {
        Ok(None)
    }
}

/// Temporary path for the new binary. It must live in the *same directory* as
/// the target: `/tmp` is often tmpfs, and `rename` across filesystems fails
/// with `EXDEV`.
fn update_tmp_path(dest: &Path) -> std::path::PathBuf {
    dest.with_extension(format!("new.{}", std::process::id()))
}

/// Replace `/usr/local/bin/temper` with `bytes` atomically, keeping 0755.
pub fn replace_self(bytes: &[u8], dest: &Path) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow!("install path has no parent"))?;
    fs::create_dir_all(parent)?;
    let tmp = update_tmp_path(dest);
    let result = (|| -> Result<()> {
        fs::write(&tmp, bytes)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Classify the installation by comparing the running executable with the
/// installed binary. Pure so it can be tested without touching the host.
pub fn detect_install_status_from(
    current_exe: Option<&Path>,
    install_path: &Path,
) -> InstallStatus {
    if let Some(exe) = current_exe {
        let text = exe.to_string_lossy();
        if let Some(stripped) = text.strip_suffix(" (deleted)") {
            let stripped = Path::new(stripped);
            if stripped == install_path
                || stripped == Path::new(USR_BIN_LINK)
                || install_path.exists()
            {
                return InstallStatus::RestartPending;
            }
        }
    }
    if !install_path.exists() {
        return InstallStatus::NotInstalled;
    }
    let Some(exe) = current_exe else {
        return InstallStatus::InstalledDifferent;
    };
    if exe == install_path {
        return InstallStatus::Installed;
    }
    match (fs::canonicalize(exe), fs::canonicalize(install_path)) {
        (Ok(a), Ok(b)) if a == b => InstallStatus::Installed,
        _ => InstallStatus::InstalledDifferent,
    }
}

/// Detect the installation status of this process and the path it runs from.
pub fn detect_install_status() -> (InstallStatus, String) {
    let current = std::env::current_exe().ok();
    let display = current
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "temper".to_string());
    (
        detect_install_status_from(current.as_deref(), Path::new(INSTALL_PATH)),
        display,
    )
}

/// Make sure `/usr/bin/temper` points at the installed binary so `sudo temper`
/// works when sudoers' `secure_path` excludes `/usr/local/bin`.
///
/// Returns `Ok(true)` when the link is (or was made) correct, `Ok(false)` when
/// something unrelated already occupies the path and was deliberately left
/// alone. Never overwrites a regular file.
pub fn ensure_usr_bin_symlink(
    install_path: &Path,
    usr_bin_link: &Path,
    dry_run: bool,
) -> Result<bool> {
    use std::os::unix::fs::symlink;
    match fs::symlink_metadata(usr_bin_link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !dry_run {
                symlink(install_path, usr_bin_link)
                    .with_context(|| format!("failed to link {}", usr_bin_link.display()))?;
            }
            Ok(true)
        }
        Err(e) => Err(e).with_context(|| format!("failed to inspect {}", usr_bin_link.display())),
        Ok(meta) => {
            if !meta.file_type().is_symlink() {
                return Ok(false);
            }
            let target = fs::read_link(usr_bin_link)?;
            let points_here = target == install_path
                || matches!(
                    (fs::canonicalize(&target), fs::canonicalize(install_path)),
                    (Ok(a), Ok(b)) if a == b
                );
            if !points_here {
                return Ok(false);
            }
            if target != install_path && !dry_run {
                fs::remove_file(usr_bin_link)?;
                symlink(install_path, usr_bin_link)?;
            }
            Ok(true)
        }
    }
}

/// Install the running binary to [`INSTALL_PATH`] atomically (same-directory
/// stage, so `rename` never hits `EXDEV`) and bridge [`USR_BIN_LINK`].
///
/// Writes nothing to stdout/stderr: it is called from the TUI.
pub fn install_current_binary(dry_run: bool) -> Result<PathBuf> {
    let src = std::env::current_exe().context("cannot resolve the running binary")?;
    let src_text = src.to_string_lossy();
    if src_text.ends_with(" (deleted)") || !src.exists() {
        return Err(anyhow!(
            "the running binary was replaced on disk; restart temper and try again"
        ));
    }
    let dest = Path::new(INSTALL_PATH);
    if dry_run {
        return Ok(dest.to_path_buf());
    }
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow!("install path has no parent"))?;
    fs::create_dir_all(parent)?;
    let tmp = update_tmp_path(dest);
    let result = (|| -> Result<()> {
        fs::copy(&src, &tmp)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    let _ = crate::sys::files::selinux_relabel(dest);
    let bridged = ensure_usr_bin_symlink(dest, Path::new(USR_BIN_LINK), false)?;
    crate::audit::append(
        "self-update",
        "install-binary",
        dest.display().to_string(),
        true,
        if bridged {
            format!("installed from {}; linked {}", src.display(), USR_BIN_LINK)
        } else {
            format!(
                "installed from {}; {} left untouched",
                src.display(),
                USR_BIN_LINK
            )
        },
    );
    Ok(dest.to_path_buf())
}

/// Download, verify and install the requested release version.
pub fn perform_update(version: &str, proxy: Option<&str>, log: &Logger) -> Result<()> {
    let tag = if version.starts_with('v') {
        version.to_string()
    } else {
        format!("v{}", version)
    };
    let asset = asset_name();
    let base = format!("https://github.com/{}/releases/download/{}", REPO, tag);
    log.info(&format!("Downloading {} from {} ...", asset, tag));
    let bytes = http::download_bytes(&format!("{}/{}", base, asset), proxy)
        .with_context(|| format!("failed to download {}", asset))?;
    let sums = http::download_bytes(&format!("{}/SHA256SUMS", base), proxy)
        .context("failed to download SHA256SUMS")?;
    let sums_text = String::from_utf8_lossy(&sums);
    let expected = parse_sha256sums(&sums_text, asset)
        .ok_or_else(|| anyhow!("no checksum for {} in SHA256SUMS", asset))?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        return Err(anyhow!(
            "checksum mismatch for {}: expected {}, got {}",
            asset,
            expected,
            actual
        ));
    }
    let dest = Path::new(INSTALL_PATH);
    replace_self(&bytes, dest)?;
    let _ = crate::sys::files::selinux_relabel(dest);
    match ensure_usr_bin_symlink(dest, Path::new(USR_BIN_LINK), false) {
        Ok(true) => {}
        Ok(false) => log.warn(&format!(
            "{} exists and is not a temper link; run temper via {}",
            USR_BIN_LINK,
            dest.display()
        )),
        Err(e) => log.warn(&format!("Could not create {}: {}", USR_BIN_LINK, e)),
    }
    log.ok(&format!("Updated temper to {} at {}", tag, dest.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_version_comparison_is_numeric() {
        assert!(is_newer("2.2.1", "2.2.0"));
        assert!(is_newer("2.10.0", "2.2.0"));
        assert!(!is_newer("2.2.0", "2.2.0"));
        assert!(!is_newer("2.1.9", "2.2.0"));
        assert!(is_newer("v3.0.0", "2.99.99"));
        assert!(is_newer("2.2.0-rc1", "2.1.0"));
        assert_eq!(compare("2.2.0", "2.2.0"), Some(Ordering::Equal));
        assert_eq!(SemVer::parse("junk"), None);
        assert_eq!(
            SemVer::parse("v2.2.0-beta.1"),
            Some(SemVer {
                major: 2,
                minor: 2,
                patch: 0,
                pre: vec!["beta".into(), "1".into()]
            })
        );
    }

    #[test]
    fn prerelease_ordering_follows_semver() {
        // A final release outranks its own pre-releases.
        assert!(is_newer("0.1.0", "0.1.0-pre.1"));
        assert!(!is_newer("0.1.0-pre.1", "0.1.0"));
        // Core ordering dominates the pre-release suffix.
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.2.0"));
        assert!(is_newer("0.1.0-pre.2", "0.1.0-pre.1"));
        assert!(is_newer("0.1.0-pre.10", "0.1.0-pre.2"));
        assert!(is_newer("0.1.0-rc.1", "0.1.0-pre.9"));
        assert!(!is_newer("0.1.0-pre.1", "0.1.0-pre.1"));
        // Numeric identifiers sort below alphanumeric ones.
        assert!(is_newer("0.1.0-pre.alpha", "0.1.0-pre.1"));
        // Longer identifier lists win when the shared prefix is equal.
        assert!(is_newer("0.1.0-pre.1.2", "0.1.0-pre.1"));
        assert_eq!(
            SemVer::parse("v0.1.0-pre.1").unwrap().label(),
            "0.1.0-pre.1"
        );
        assert_eq!(SemVer::parse("0.1.0+build.7").unwrap().label(), "0.1.0");
    }

    #[test]
    fn prerelease_channel_detection() {
        assert!(uses_prerelease_channel("0.1.0-pre.1"));
        assert!(uses_prerelease_channel("0.2.0"));
        assert!(uses_prerelease_channel("v0.9.9"));
        assert!(uses_prerelease_channel("1.0.0-rc.1"));
        assert!(!uses_prerelease_channel("1.0.0"));
        assert!(!uses_prerelease_channel("2.2.0"));
    }

    #[test]
    fn sha256sums_selects_the_right_asset() {
        let sums = "\
aaaa  temper-linux-amd64
bbbb  temper-linux-arm64
";
        assert_eq!(parse_sha256sums(sums, "temper-linux-arm64"), None);
        let long = format!("{}  temper-linux-amd64\n", "a".repeat(64));
        assert_eq!(
            parse_sha256sums(&long, "temper-linux-amd64"),
            Some("a".repeat(64))
        );
        let arm = format!("{}  temper-linux-arm64\n", "b".repeat(64));
        assert_eq!(
            parse_sha256sums(&arm, "temper-linux-arm64"),
            Some("b".repeat(64))
        );
    }

    #[test]
    fn sha256sums_skips_blank_and_malformed_lines() {
        let sums = format!(
            "\n# generated by the release job\nstray-token\n{}  temper-linux-amd64\n",
            "c".repeat(64)
        );
        assert_eq!(
            parse_sha256sums(&sums, "temper-linux-amd64"),
            Some("c".repeat(64))
        );
        // A digest of the wrong length is never accepted.
        assert_eq!(
            parse_sha256sums("abc  temper-linux-amd64\n", "temper-linux-amd64"),
            None
        );
    }

    #[test]
    fn update_temp_file_is_beside_the_target() {
        let dest = Path::new("/usr/local/bin/temper");
        let tmp = update_tmp_path(dest);
        assert_eq!(tmp.parent(), dest.parent(), "rename would hit EXDEV");
        assert_ne!(tmp, dest.to_path_buf());
    }

    #[test]
    fn replace_self_swaps_atomically_with_mode_0755() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("temper-selfupdate-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("temper");
        fs::write(&dest, b"old").unwrap();
        replace_self(b"new-binary", &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new-binary");
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n != "temper")
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left: {:?}",
            leftovers
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_status_compares_running_binary_with_install_path() {
        let dir =
            std::env::temp_dir().join(format!("temper-install-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("temper");
        assert_eq!(
            detect_install_status_from(Some(&installed), &installed),
            InstallStatus::NotInstalled
        );
        fs::write(&installed, b"binary").unwrap();
        assert_eq!(
            detect_install_status_from(Some(&installed), &installed),
            InstallStatus::Installed
        );
        let other = dir.join("other");
        fs::write(&other, b"binary").unwrap();
        assert_eq!(
            detect_install_status_from(Some(&other), &installed),
            InstallStatus::InstalledDifferent
        );
        // A symlink that resolves to the installed binary counts as installed.
        let link = dir.join("link");
        std::os::unix::fs::symlink(&installed, &link).unwrap();
        assert_eq!(
            detect_install_status_from(Some(&link), &installed),
            InstallStatus::Installed
        );
        assert_eq!(
            detect_install_status_from(None, &installed),
            InstallStatus::InstalledDifferent
        );
        // A process whose binary was replaced on disk only needs a restart.
        let deleted = installed.with_file_name("temper (deleted)");
        assert_eq!(
            detect_install_status_from(Some(&deleted), &installed),
            InstallStatus::RestartPending
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_current_binary_dry_run_writes_nothing() {
        let before = fs::metadata(INSTALL_PATH).ok().map(|m| m.len());
        let path = install_current_binary(true).unwrap();
        assert_eq!(path, Path::new(INSTALL_PATH));
        assert_eq!(fs::metadata(INSTALL_PATH).ok().map(|m| m.len()), before);
    }

    #[test]
    fn usr_bin_symlink_creates_refreshes_and_never_clobbers_files() {
        let dir = std::env::temp_dir().join(format!("temper-usr-bin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let install = dir.join("temper");
        fs::write(&install, b"binary").unwrap();
        let link = dir.join("temper-link");

        // Missing link: created.
        assert!(ensure_usr_bin_symlink(&install, &link, false).unwrap());
        assert_eq!(fs::read_link(&link).unwrap(), install);

        // Symlink that resolves to the install path via another spelling:
        // refreshed to point at install_path directly.
        let alias = dir.join(".").join("temper");
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&alias, &link).unwrap();
        assert!(ensure_usr_bin_symlink(&install, &link, false).unwrap());
        assert_eq!(fs::read_link(&link).unwrap(), install);

        // Symlink to something unrelated: refused, untouched.
        let stale = dir.join("stale");
        fs::write(&stale, b"old").unwrap();
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&stale, &link).unwrap();
        assert!(!ensure_usr_bin_symlink(&install, &link, false).unwrap());
        assert_eq!(fs::read_link(&link).unwrap(), stale);

        // Regular file: refused, untouched.
        fs::remove_file(&link).unwrap();
        fs::write(&link, b"keep me").unwrap();
        assert!(!ensure_usr_bin_symlink(&install, &link, false).unwrap());
        assert_eq!(fs::read(&link).unwrap(), b"keep me");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_hex_known_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn atom_feed_tag_extraction_includes_prereleases() {
        let feed = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <title>v0.6.0-pre.4</title>
    <link rel="alternate" type="text/html" href="https://github.com/MahdiAkrami01/temper/releases/tag/v0.6.0-pre.4"/>
  </entry>
  <entry>
    <title>v0.6.0-pre.3</title>
    <link rel="alternate" type="text/html" href="https://github.com/MahdiAkrami01/temper/releases/tag/v0.6.0-pre.3"/>
  </entry>
</feed>"#;
        assert_eq!(extract_atom_tag(feed).as_deref(), Some("v0.6.0-pre.4"));
        assert_eq!(
            extract_atom_tag("<link href=\"https://github.com/x/y/releases/tag/v1.2.3\"/>")
                .as_deref(),
            Some("v1.2.3")
        );
        assert_eq!(extract_atom_tag("<feed></feed>"), None);
        assert_eq!(extract_atom_tag("href=\"/releases/tag/\""), None);
    }
}
