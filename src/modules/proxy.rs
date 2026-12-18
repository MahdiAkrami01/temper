// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{is_truthy, Settings};
use crate::sys::pkg::{pkg_is_installed, pm_install, pm_refresh_once};
use crate::sys::{escape_dq, parse_proxy_url, sh_single_quote, valid_port, valid_proxy_url, Ctx};
use anyhow::Result;
use std::fs;
use std::path::Path;

pub fn proxy_is_active() -> bool {
    if Path::new("/etc/apt/apt.conf.d/99proxy").exists()
        || Path::new("/etc/profile.d/99-temper-proxy.sh").exists()
        || Path::new("/etc/systemd/system/docker.service.d/http-proxy.conf").exists()
        || Path::new("/etc/containers/containers.conf.d/99-temper-proxy.conf").exists()
    {
        return true;
    }
    if let Ok(text) = fs::read_to_string("/etc/dnf/dnf.conf") {
        if text.lines().any(|l| {
            let t = l.trim_start();
            t.starts_with("proxy") && t.contains('=') && {
                let key = t.split('=').next().unwrap_or("").trim();
                key == "proxy"
            }
        }) {
            return true;
        }
    }
    for path in ["/etc/proxychains4.conf", "/etc/proxychains.conf"] {
        if let Ok(text) = fs::read_to_string(path) {
            if text.contains("Managed by temper") {
                return true;
            }
        }
    }
    false
}

pub fn proxy_badge_text(settings: &Settings) -> String {
    let state = if proxy_is_active() { "ON" } else { "OFF" };
    if !settings.proxy_url.is_empty() {
        match parse_proxy_url(&settings.proxy_url) {
            Ok(p) => format!("{} ({}://{}:{})", state, p.scheme, p.host, p.port),
            Err(_) => format!("{} (saved URL is invalid)", state),
        }
    } else {
        state.to_string()
    }
}

fn proxy_enabled_for_run(ctx: &Ctx) -> bool {
    let s = &ctx.settings;
    if is_truthy(&s.proxy_enabled) {
        return true;
    }
    if ctx.proxy_disabled_for_run {
        return false;
    }
    let explicit_env = std::env::var("TEMPER_PROXY_URL")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if explicit_env && !s.proxy_url.is_empty() {
        return true;
    }
    if ctx.config_set_proxy_url && !s.proxy_url.is_empty() {
        return true;
    }
    false
}

pub fn export_session(settings: &Settings) {
    std::env::set_var("http_proxy", &settings.proxy_url);
    std::env::set_var("https_proxy", &settings.proxy_url);
    std::env::set_var("all_proxy", &settings.proxy_url);
    std::env::set_var("no_proxy", &settings.no_proxy);
    std::env::set_var("HTTP_PROXY", &settings.proxy_url);
    std::env::set_var("HTTPS_PROXY", &settings.proxy_url);
    std::env::set_var("ALL_PROXY", &settings.proxy_url);
    std::env::set_var("NO_PROXY", &settings.no_proxy);
}

fn write_apt(ctx: &mut Ctx) {
    let path = "/etc/apt/apt.conf.d/99proxy";
    let escaped = escape_dq(&ctx.settings.proxy_url);
    let parts = parse_proxy_url(&ctx.settings.proxy_url).ok();
    let has_creds = parts
        .as_ref()
        .map(|p| !p.user.is_empty() && !p.pass.is_empty())
        .unwrap_or(false);
    let mode = if has_creds { 0o600 } else { 0o644 };
    let content = format!(
        "// Managed by temper - APT proxy configuration\nAcquire::http::Proxy \"{}\";\nAcquire::https::Proxy \"{}\";\nAcquire::socks::Proxy \"{}\";\n",
        escaped, escaped, escaped
    );
    ctx.write_config_file(path, mode, &content);
}

fn dnf_conf_content(
    existing: Option<&str>,
    url_noauth: &str,
    user: &str,
    pass: &str,
) -> (String, u32) {
    let mut kv = String::new();
    let mut mode = 0o644;
    if !url_noauth.is_empty() {
        kv.push_str(&format!("proxy={}\n", url_noauth));
        if !user.is_empty() {
            kv.push_str(&format!("proxy_username={}\n", user));
        }
        if !pass.is_empty() {
            kv.push_str(&format!("proxy_password={}\n", pass));
        }
        if !user.is_empty() && !pass.is_empty() {
            mode = 0o600;
        }
    }
    let mut out = String::new();
    if let Some(existing) = existing {
        let mut inmain = false;
        let mut seen = false;
        let mut done = false;
        for line in existing.lines() {
            let trimmed = line.trim();
            let is_section = trimmed.starts_with('[') && trimmed.ends_with(']') && {
                let inner = &trimmed[1..trimmed.len() - 1];
                !inner.contains('[') && !inner.contains(']')
            };
            if is_section {
                inmain = trimmed == "[main]";
                if inmain {
                    seen = true;
                }
                out.push_str(line);
                out.push('\n');
                if inmain && !done {
                    out.push_str(&kv);
                    done = true;
                }
                continue;
            }
            if inmain {
                if let Some(eq) = line.find('=') {
                    let key = line[..eq].trim();
                    if matches!(key, "proxy" | "proxy_username" | "proxy_password") {
                        continue;
                    }
                }
            }
            out.push_str(line);
            out.push('\n');
        }
        if !seen {
            out.push_str("[main]\n");
            out.push_str(&kv);
        }
    } else {
        out.push_str("[main]\n");
        out.push_str(&kv);
    }
    (out, mode)
}

fn write_dnf_conf(ctx: &mut Ctx) {
    let conf = "/etc/dnf/dnf.conf";
    let parts = parse_proxy_url(&ctx.settings.proxy_url).ok();
    let (url_noauth, user, pass) = match &parts {
        Some(p) => (p.url_noauth.clone(), p.user.clone(), p.pass.clone()),
        None => (String::new(), String::new(), String::new()),
    };
    if url_noauth.is_empty() && !Path::new(conf).exists() {
        return;
    }
    let existing = fs::read_to_string(conf).ok();
    let (out, mode) = dnf_conf_content(existing.as_deref(), &url_noauth, &user, &pass);
    ctx.write_config_file(conf, mode, &out);
}

fn write_env(ctx: &mut Ctx) {
    let path = "/etc/profile.d/99-temper-proxy.sh";
    let qurl = sh_single_quote(&ctx.settings.proxy_url);
    let qnoproxy = sh_single_quote(&ctx.settings.no_proxy);
    let content = format!(
        "# Managed by temper - shell proxy environment\nexport http_proxy={}\nexport https_proxy={}\nexport all_proxy={}\nexport no_proxy={}\nexport HTTP_PROXY=\"$http_proxy\"\nexport HTTPS_PROXY=\"$https_proxy\"\nexport ALL_PROXY=\"$all_proxy\"\nexport NO_PROXY=\"$no_proxy\"\n",
        qurl, qurl, qurl, qnoproxy
    );
    ctx.write_config_file(path, 0o644, &content);
}

fn write_docker(ctx: &mut Ctx) -> Result<()> {
    let path = "/etc/systemd/system/docker.service.d/http-proxy.conf";
    let e_url = escape_dq(&ctx.settings.proxy_url);
    let e_noproxy = escape_dq(&ctx.settings.no_proxy);
    let content = format!(
        "# Managed by temper - Docker daemon proxy\n[Service]\nEnvironment=\"HTTP_PROXY={}\" \"HTTPS_PROXY={}\" \"ALL_PROXY={}\" \"NO_PROXY={}\" \"http_proxy={}\" \"https_proxy={}\" \"all_proxy={}\" \"no_proxy={}\"\n",
        e_url, e_url, e_url, e_noproxy, e_url, e_url, e_url, e_noproxy
    );
    ctx.write_config_file(path, 0o644, &content);
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
        if ctx.service_active("docker") {
            let _ = ctx.run_cmd(
                "Restart docker to apply proxy environment",
                &["systemctl", "restart", "docker"],
            );
        }
    }
    Ok(())
}

fn write_podman(ctx: &mut Ctx) -> Result<()> {
    let path = "/etc/containers/containers.conf.d/99-temper-proxy.conf";
    let e_url = escape_dq(&ctx.settings.proxy_url);
    let e_noproxy = escape_dq(&ctx.settings.no_proxy);
    let content = format!(
        "# Managed by temper - Podman engine proxy environment\n[engine]\nenv = [\n  \"http_proxy={}\",\n  \"https_proxy={}\",\n  \"all_proxy={}\",\n  \"no_proxy={}\",\n  \"HTTP_PROXY={}\",\n  \"HTTPS_PROXY={}\",\n  \"ALL_PROXY={}\",\n  \"NO_PROXY={}\",\n]\n",
        e_url, e_url, e_url, e_noproxy, e_url, e_url, e_url, e_noproxy
    );
    ctx.write_config_file(path, 0o644, &content);
    if ctx.is_systemd() && ctx.service_active("podman.socket") {
        let _ = ctx.run_cmd(
            "Restart podman.socket to apply proxy environment",
            &["systemctl", "restart", "podman.socket"],
        );
    }
    Ok(())
}

fn configure_containers(ctx: &mut Ctx) -> Result<()> {
    match ctx.settings.container_runtime.to_ascii_lowercase().as_str() {
        "docker" => write_docker(ctx),
        "podman" => write_podman(ctx),
        _ => {
            ctx.log.info(&format!(
                "Container runtime is '{}'; skipping container proxy configuration",
                if ctx.settings.container_runtime.is_empty() {
                    "none"
                } else {
                    &ctx.settings.container_runtime
                }
            ));
            Ok(())
        }
    }
}

pub fn proxychains_conf_path(settings: &Settings, os_family: &str) -> String {
    if settings.proxychains_conf != "auto" {
        return settings.proxychains_conf.clone();
    }
    if os_family == "debian" {
        return "/etc/proxychains4.conf".into();
    }
    if Path::new("/etc/proxychains.conf").exists() || !Path::new("/etc/proxychains4.conf").exists()
    {
        "/etc/proxychains.conf".into()
    } else {
        "/etc/proxychains4.conf".into()
    }
}

fn write_proxychains(ctx: &mut Ctx) -> Result<()> {
    let pkg = if ctx.env.os_family == "rhel" {
        "proxychains-ng"
    } else {
        "proxychains4"
    };
    if !pkg_is_installed(ctx, pkg) {
        if pm_refresh_once(ctx).is_err() {
            ctx.log.warn(&format!(
                "Could not refresh package metadata for {}; skipping proxychains4 configuration",
                pkg
            ));
            return Ok(());
        }
        if pm_install(ctx, &[pkg.to_string()]).is_err() {
            ctx.log.warn(&format!(
                "Could not install {}; skipping proxychains4 configuration",
                pkg
            ));
            return Ok(());
        }
    }
    let parts = parse_proxy_url(&ctx.settings.proxy_url)
        .map_err(|_| anyhow::anyhow!("Invalid proxy URL"))?;
    let chain_type = match parts.scheme.as_str() {
        "socks5h" | "socks5" => "socks5",
        _ => "http",
    };
    let conf = proxychains_conf_path(&ctx.settings, &ctx.env.os_family);
    let mut proxy_line = format!("{} {} {}", chain_type, parts.host, parts.port);
    if !parts.user.is_empty() {
        proxy_line.push_str(&format!(" {} {}", parts.user, parts.pass));
    }
    let content = format!(
        "# Managed by temper - proxychains4 configuration\nstrict_chain\nquiet_mode\nproxy_dns\nremote_dns_subnet 224\ntcp_read_time_out 15000\ntcp_connect_time_out 8000\nlocalnet 127.0.0.0/255.0.0.0\nlocalnet ::1/128\nlocalnet 10.0.0.0/255.0.0.0\nlocalnet 172.16.0.0/255.240.0.0\nlocalnet 192.168.0.0/255.255.0.0\n\n[ProxyList]\n{}\n",
        proxy_line
    );
    ctx.write_config_file(&conf, 0o644, &content);
    Ok(())
}

pub fn proxy_remove_all(ctx: &mut Ctx) -> Result<()> {
    ctx.remove_file("/etc/apt/apt.conf.d/99proxy");
    let saved_url = ctx.settings.proxy_url.clone();
    ctx.settings.proxy_url.clear();
    write_dnf_conf(ctx);
    ctx.settings.proxy_url = saved_url;
    ctx.remove_file("/etc/profile.d/99-temper-proxy.sh");
    ctx.remove_file("/etc/systemd/system/docker.service.d/http-proxy.conf");
    ctx.remove_file("/etc/containers/containers.conf.d/99-temper-proxy.conf");
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
    }
    for pc in ["/etc/proxychains4.conf", "/etc/proxychains.conf"] {
        if let Ok(text) = fs::read_to_string(pc) {
            if text
                .lines()
                .next()
                .map(|l| l.trim_start().starts_with("# Managed by temper"))
                .unwrap_or(false)
            {
                ctx.remove_file(pc);
            }
        }
    }
    ctx.log.ok("temper-managed proxy configuration removed");
    Ok(())
}

pub fn summary(settings: &Settings, proxy_disabled_for_run: bool) -> String {
    if is_truthy(&settings.proxy_remove) {
        return "  Remove all temper-managed proxy configuration\n".into();
    }
    if settings.proxy_url.is_empty() {
        return "  No proxy URL set - module will be skipped\n".into();
    }
    let enabled = is_truthy(&settings.proxy_enabled)
        || (!proxy_disabled_for_run
            && (std::env::var("TEMPER_PROXY_URL")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
                || false));
    if proxy_disabled_for_run || !enabled {
        return "  Proxy is OFF (URL kept saved)\n".into();
    }
    let Ok(parts) = parse_proxy_url(&settings.proxy_url) else {
        return format!("  INVALID proxy URL: {}\n", settings.proxy_url);
    };
    let mut out = format!(
        "  Proxy: {}://{}:{} (credentials hidden)\n  Scope: {}\n",
        parts.scheme, parts.host, parts.port, settings.proxy_scope
    );
    if settings.proxy_scope.eq_ignore_ascii_case("persistent") {
        out.push_str(&format!(
            "  Targets: apt={} dnf={} env={} containers={} proxychains={}\n  no_proxy: {}\n",
            settings.proxy_apt,
            settings.proxy_dnf,
            settings.proxy_env,
            settings.proxy_containers,
            settings.proxy_proxychains,
            settings.no_proxy
        ));
    }
    out
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    if ctx.proxy_disabled_for_run {
        ctx.log
            .info("Proxy was turned off in the switch - skipping the proxy module");
        return Ok(());
    }
    if is_truthy(&ctx.settings.proxy_remove) {
        ctx.log.info("Removing temper-managed proxy configuration");
        return proxy_remove_all(ctx);
    }
    if ctx.settings.proxy_url.is_empty() {
        ctx.log
            .info("No proxy configured (TEMPER_PROXY_URL is empty) - skipping proxy module");
        return Ok(());
    }
    if !proxy_enabled_for_run(ctx) {
        ctx.log
            .info("Proxy is currently OFF (TEMPER_PROXY_ENABLED=0); skipping");
        return Ok(());
    }
    if !valid_proxy_url(&ctx.settings.proxy_url) {
        ctx.log.error(
            "Invalid TEMPER_PROXY_URL (expected http://, https://, socks5:// or socks5h:// with optional credentials)",
        );
        return Err(anyhow::anyhow!("invalid proxy URL"));
    }
    let parts = parse_proxy_url(&ctx.settings.proxy_url)
        .map_err(|_| anyhow::anyhow!("Could not parse TEMPER_PROXY_URL"))?;
    if !valid_port(&parts.port) {
        ctx.log
            .error(&format!("Invalid proxy port: {}", parts.port));
        return Err(anyhow::anyhow!("invalid proxy port"));
    }
    export_session(&ctx.settings);

    let scope = ctx.settings.proxy_scope.to_ascii_lowercase();
    if matches!(scope.as_str(), "session" | "run" | "temp" | "temporary") {
        ctx.log.ok(&format!(
            "Proxy exported for this temper run only (scope={})",
            ctx.settings.proxy_scope
        ));
        return Ok(());
    }
    if scope != "persistent" {
        ctx.log.error(&format!(
            "Invalid TEMPER_PROXY_SCOPE '{}' (expected persistent or session)",
            ctx.settings.proxy_scope
        ));
        return Err(anyhow::anyhow!("invalid proxy scope"));
    }

    ctx.log.info(&format!(
        "Configuring persistent proxy for {}://{}:{}",
        parts.scheme, parts.host, parts.port
    ));
    if is_truthy(&ctx.settings.proxy_apt) {
        if ctx.env.os_family == "debian" {
            write_apt(ctx);
        } else {
            ctx.log.debug("Skipping APT proxy on non-Debian family");
        }
    }
    if is_truthy(&ctx.settings.proxy_dnf) {
        if ctx.env.os_family == "rhel" {
            write_dnf_conf(ctx);
        } else {
            ctx.log.debug("Skipping DNF proxy on non-RedHat family");
        }
    }
    if is_truthy(&ctx.settings.proxy_env) {
        write_env(ctx);
    }
    if is_truthy(&ctx.settings.proxy_containers) {
        configure_containers(ctx)?;
    }
    if is_truthy(&ctx.settings.proxy_proxychains) {
        write_proxychains(ctx)?;
    }
    ctx.settings.proxy_enabled = "1".into();
    ctx.log.ok("Proxy configuration complete");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxychains_paths() {
        let mut s = Settings::default();
        assert_eq!(
            proxychains_conf_path(&s, "debian"),
            "/etc/proxychains4.conf"
        );
        s.proxychains_conf = "/custom/conf".into();
        assert_eq!(proxychains_conf_path(&s, "rhel"), "/custom/conf");
    }

    #[test]
    fn dnf_no_auth_has_no_credentials() {
        let parts = parse_proxy_url("http://user:secret@proxy.example:3128").unwrap();
        let (out, mode) = dnf_conf_content(
            Some("[main]\ngpgcheck=1\nproxy=old\nproxy_username=old\nproxy_password=old\n"),
            &parts.url_noauth,
            &parts.user,
            &parts.pass,
        );
        assert_eq!(parts.url_noauth, "http://proxy.example:3128");
        assert_eq!(mode, 0o600);
        assert!(out.contains("proxy=http://proxy.example:3128"));
        assert!(out.contains("proxy_username=user"));
        assert!(out.contains("proxy_password=secret"));
        assert!(!out.contains("proxy=old"));

        let (plain, mode2) = dnf_conf_content(
            Some("[main]\ngpgcheck=1\nproxy=old\n"),
            "http://proxy.example:3128",
            "",
            "",
        );
        assert_eq!(mode2, 0o644);
        assert_eq!(
            plain,
            "[main]\nproxy=http://proxy.example:3128\ngpgcheck=1\n"
        );
        assert!(!plain.contains("proxy_username"));
        assert!(!plain.contains("proxy_password"));

        let (fresh, _) = dnf_conf_content(None, "socks5://127.0.0.1:1080", "", "");
        assert_eq!(fresh, "[main]\nproxy=socks5://127.0.0.1:1080\n");
    }
}
