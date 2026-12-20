// SPDX-License-Identifier: AGPL-3.0-or-later

use anyhow::{anyhow, Context, Result};
use std::path::Path;
use std::sync::Once;
use std::time::Duration;

static TLS_INIT: Once = Once::new();

pub fn init_tls() {
    #[allow(deprecated)]
    TLS_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub fn env_proxy_url() -> Option<String> {
    for key in [
        "https_proxy",
        "HTTPS_PROXY",
        "http_proxy",
        "HTTP_PROXY",
        "all_proxy",
        "ALL_PROXY",
    ] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

pub fn build_agent(proxy_url: Option<&str>) -> Result<ureq::Agent> {
    init_tls();
    let mut builder =
        ureq::config::Config::builder().timeout_global(Some(Duration::from_secs(600)));
    let chosen = proxy_url
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .or_else(env_proxy_url);
    if let Some(p) = chosen {
        if let Ok(proxy) = ureq::Proxy::new(&p) {
            builder = builder.proxy(Some(proxy));
        }
    }
    Ok(builder.build().new_agent())
}

pub fn get_text(url: &str, proxy_url: Option<&str>) -> Result<String> {
    let agent = build_agent(proxy_url)?;
    let mut resp = agent
        .get(url)
        .call()
        .with_context(|| format!("Request to {} failed", url))?;
    resp.body_mut()
        .read_to_string()
        .with_context(|| format!("Failed to read response from {}", url))
}

pub fn download_bytes(url: &str, proxy_url: Option<&str>) -> Result<Vec<u8>> {
    let agent = build_agent(proxy_url)?;
    let mut resp = agent
        .get(url)
        .call()
        .with_context(|| format!("Request to {} failed", url))?;
    resp.body_mut()
        .read_to_vec()
        .with_context(|| format!("Failed to read response from {}", url))
}

pub fn download_to(url: &str, dest: &Path, proxy_url: Option<&str>) -> Result<()> {
    let bytes = download_bytes(url, proxy_url)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(dest, bytes).with_context(|| format!("Failed to write {}", dest.display()))?;
    Ok(())
}

fn github_get_json(url: &str, repo: &str, proxy_url: Option<&str>) -> Result<serde_json::Value> {
    let agent = build_agent(proxy_url)?;
    let mut request = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "temper");
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        let token = token.trim();
        if !token.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", token));
        }
    }
    let mut resp = request
        .call()
        .with_context(|| format!("Failed to resolve latest release tag for {}", repo))?;
    let body = resp.body_mut().read_to_string()?;
    serde_json::from_str(&body)
        .map_err(|e| anyhow!("Invalid GitHub API response for {}: {}", repo, e))
}

fn extract_tag(value: &serde_json::Value, repo: &str) -> Result<String> {
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("No tag_name in latest release response for {}", repo))?;
    Ok(tag.to_string())
}

/// Resolve the tag of the newest published release via `/releases?per_page=1`.
/// Unlike `/releases/latest`, this includes pre-releases.
pub fn resolve_newest_release_tag(repo: &str, proxy_url: Option<&str>) -> Result<String> {
    let api_url = format!("https://api.github.com/repos/{}/releases?per_page=1", repo);
    let value = github_get_json(&api_url, repo, proxy_url)?;
    let first = value
        .as_array()
        .and_then(|arr| arr.first())
        .ok_or_else(|| anyhow!("No releases returned for {}", repo))?;
    extract_tag(first, repo)
}

fn resolve_latest_tag_stable(repo: &str, proxy_url: Option<&str>) -> Result<String> {
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let value = github_get_json(&api_url, repo, proxy_url)?;
    extract_tag(&value, repo)
}

/// Resolve the newest release tag. When `include_prerelease` is set the
/// `/releases?per_page=1` endpoint is used directly; otherwise
/// `/releases/latest` is tried first and the list endpoint is used as a
/// fallback (for example when only pre-releases exist and GitHub answers 404).
pub fn resolve_latest_tag_with(
    repo: &str,
    proxy_url: Option<&str>,
    include_prerelease: bool,
) -> Result<String> {
    if include_prerelease {
        return resolve_newest_release_tag(repo, proxy_url);
    }
    match resolve_latest_tag_stable(repo, proxy_url) {
        Ok(tag) => Ok(tag),
        Err(_) => resolve_newest_release_tag(repo, proxy_url),
    }
}

pub fn resolve_latest_tag(repo: &str, proxy_url: Option<&str>) -> Result<String> {
    resolve_latest_tag_with(repo, proxy_url, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_agent_without_explicit_proxy_does_not_panic() {
        let agent = build_agent(None).expect("agent building should succeed without a proxy");
        let _ = agent;
        assert!(build_agent(Some("http://127.0.0.1:3128")).is_ok());
    }

    #[test]
    fn release_json_tag_extraction_handles_single_and_list() {
        let single: serde_json::Value =
            serde_json::from_str(r#"{"tag_name":" v0.1.0-pre.1 "}"#).unwrap();
        assert_eq!(extract_tag(&single, "o/r").unwrap(), "v0.1.0-pre.1");
        let list: serde_json::Value =
            serde_json::from_str(r#"[{"tag_name":"v0.1.0-pre.2"},{"tag_name":"v0.1.0-pre.1"}]"#)
                .unwrap();
        let first = list.as_array().and_then(|a| a.first()).unwrap();
        assert_eq!(extract_tag(first, "o/r").unwrap(), "v0.1.0-pre.2");
        assert!(extract_tag(&serde_json::json!({}), "o/r").is_err());
    }
}
