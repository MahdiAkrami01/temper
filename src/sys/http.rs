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

pub fn resolve_latest_tag(repo: &str, proxy_url: Option<&str>) -> Result<String> {
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let agent = build_agent(proxy_url)?;
    let mut resp = agent
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "temper")
        .call()
        .with_context(|| format!("Failed to resolve latest release tag for {}", repo))?;
    let body = resp.body_mut().read_to_string()?;
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| anyhow!("Invalid GitHub API response for {}: {}", repo, e))?;
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("No tag_name in latest release response for {}", repo))?;
    Ok(tag.to_string())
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
}
