// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{is_truthy, Settings};
use crate::containers::{discover_rootless_podman_users, RootlessPodmanUser};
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
        if parse_dnf_proxy(&text).is_some() {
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

fn unquote_shell(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2
        && ((v.starts_with('\'') && v.ends_with('\'')) || (v.starts_with('"') && v.ends_with('"')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

fn parse_apt_proxy(text: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Acquire::http::Proxy")
            || t.starts_with("Acquire::https::Proxy")
            || t.starts_with("Acquire::socks::Proxy")
        {
            if let Some(start) = t.find('"') {
                if let Some(rel_end) = t[start + 1..].find('"') {
                    let value = &t[start + 1..start + 1 + rel_end];
                    let value = value.replace("\\\"", "\"");
                    if !value.trim().is_empty() {
                        return Some(value);
                    }
                }
            }
        }
    }
    None
}

fn parse_shell_proxy(text: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        let t = t.strip_prefix("export ").unwrap_or(t).trim_start();
        let Some((key, value)) = t.split_once('=') else {
            continue;
        };
        if matches!(key.trim(), "http_proxy" | "https_proxy" | "all_proxy") {
            let v = unquote_shell(value);
            if !v.trim().is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn parse_env_assignments(text: &str) -> Option<String> {
    for key in [
        "HTTPS_PROXY=",
        "https_proxy=",
        "HTTP_PROXY=",
        "http_proxy=",
        "ALL_PROXY=",
        "all_proxy=",
    ] {
        if let Some(pos) = text.find(key) {
            let rest = &text[pos + key.len()..];
            let value = rest
                .split(['"', '\'', ' ', '\n', '\t'])
                .next()
                .unwrap_or("")
                .trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn parse_dnf_proxy(text: &str) -> Option<String> {
    let mut in_main = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_main = t == "[main]";
            continue;
        }
        if !in_main || t.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = t.split_once('=') {
            if key.trim() == "proxy" {
                let v = value.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn parse_proxychains_proxy(text: &str) -> Option<String> {
    if !text.contains("Managed by temper") {
        return None;
    }
    let mut in_list = false;
    for line in text.lines() {
        let t = line.trim();
        if t.eq_ignore_ascii_case("[ProxyList]") {
            in_list = true;
            continue;
        }
        if !in_list || t.is_empty() || t.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = t.split_whitespace().collect();
        if parts.len() >= 3 {
            let scheme = if parts[0].starts_with("socks") {
                "socks5"
            } else {
                "http"
            };
            return Some(format!("{}://{}:{}", scheme, parts[1], parts[2]));
        }
    }
    None
}

pub fn detect_active_proxy_url() -> Option<String> {
    if let Ok(text) = fs::read_to_string("/etc/apt/apt.conf.d/99proxy") {
        if let Some(url) = parse_apt_proxy(&text) {
            return Some(url);
        }
    }
    if let Ok(text) = fs::read_to_string("/etc/profile.d/99-temper-proxy.sh") {
        if let Some(url) = parse_shell_proxy(&text) {
            return Some(url);
        }
    }
    if let Ok(text) = fs::read_to_string("/etc/systemd/system/docker.service.d/http-proxy.conf") {
        if let Some(url) = parse_env_assignments(&text) {
            return Some(url);
        }
    }
    if let Ok(text) = fs::read_to_string("/etc/containers/containers.conf.d/99-temper-proxy.conf") {
        if let Some(url) = parse_env_assignments(&text) {
            return Some(url);
        }
    }
    if let Ok(text) = fs::read_to_string("/etc/dnf/dnf.conf") {
        if let Some(url) = parse_dnf_proxy(&text) {
            return Some(url);
        }
    }
    for path in ["/etc/proxychains4.conf", "/etc/proxychains.conf"] {
        if let Ok(text) = fs::read_to_string(path) {
            if let Some(url) = parse_proxychains_proxy(&text) {
                return Some(url);
            }
        }
    }
    None
}

pub fn effective_proxy_url(settings: &Settings) -> String {
    let saved = settings.proxy_url.trim();
    if !saved.is_empty() {
        saved.to_string()
    } else {
        detect_active_proxy_url().unwrap_or_default()
    }
}

pub fn proxy_badge_text(settings: &Settings) -> String {
    let state = if proxy_is_active() { "ON" } else { "OFF" };
    let url = effective_proxy_url(settings);
    if !url.is_empty() {
        match parse_proxy_url(&url) {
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

fn proxy_url_has_credentials(url: &str) -> bool {
    parse_proxy_url(url)
        .map(|p| !p.user.is_empty() || !p.pass.is_empty())
        .unwrap_or(false)
}

fn proxy_mode_for_url(url: &str) -> u32 {
    proxy_file_mode(proxy_url_has_credentials(url))
}

fn write_env(ctx: &mut Ctx) {
    let path = "/etc/profile.d/99-temper-proxy.sh";
    let qurl = sh_single_quote(&ctx.settings.proxy_url);
    let qnoproxy = sh_single_quote(&ctx.settings.no_proxy);
    let content = format!(
        "# Managed by temper - shell proxy environment\nexport http_proxy={}\nexport https_proxy={}\nexport all_proxy={}\nexport no_proxy={}\nexport HTTP_PROXY=\"$http_proxy\"\nexport HTTPS_PROXY=\"$https_proxy\"\nexport ALL_PROXY=\"$all_proxy\"\nexport NO_PROXY=\"$no_proxy\"\n",
        qurl, qurl, qurl, qnoproxy
    );
    let mode = proxy_mode_for_url(&ctx.settings.proxy_url);
    ctx.write_config_file(path, mode, &content);
    let target = ctx.target_user().clone();
    if !target.is_root && target.exists {
        let user_content = format!(
            "# Managed by temper - user shell proxy environment\nhttp_proxy={}\nhttps_proxy={}\nall_proxy={}\nno_proxy={}\nHTTP_PROXY={}\nHTTPS_PROXY={}\nALL_PROXY={}\nNO_PROXY={}\n",
            qurl, qurl, qurl, qnoproxy, qurl, qurl, qurl, qnoproxy
        );
        ctx.write_user_config_file(
            ".config/environment.d/99-temper-proxy.conf",
            0o600,
            &user_content,
        );
    }
}

fn docker_proxy_content(settings: &Settings) -> String {
    let e_url = escape_dq(&settings.proxy_url);
    let e_noproxy = escape_dq(&settings.no_proxy);
    format!(
        "# Managed by temper - Docker daemon proxy\n[Service]\nEnvironment=\"HTTP_PROXY={}\" \"HTTPS_PROXY={}\" \"ALL_PROXY={}\" \"NO_PROXY={}\" \"http_proxy={}\" \"https_proxy={}\" \"all_proxy={}\" \"no_proxy={}\"\n",
        e_url, e_url, e_url, e_noproxy, e_url, e_url, e_url, e_noproxy
    )
}

fn podman_proxy_content(settings: &Settings) -> String {
    let e_url = escape_dq(&settings.proxy_url);
    let e_noproxy = escape_dq(&settings.no_proxy);
    format!(
        "# Managed by temper - Podman engine proxy environment\n[engine]\nenv = [\n  \"http_proxy={}\",\n  \"https_proxy={}\",\n  \"all_proxy={}\",\n  \"no_proxy={}\",\n  \"HTTP_PROXY={}\",\n  \"HTTPS_PROXY={}\",\n  \"ALL_PROXY={}\",\n  \"NO_PROXY={}\",\n]\n",
        e_url, e_url, e_url, e_noproxy, e_url, e_url, e_url, e_noproxy
    )
}

fn write_docker(ctx: &mut Ctx) -> Result<()> {
    let path = "/etc/systemd/system/docker.service.d/http-proxy.conf";
    let content = docker_proxy_content(&ctx.settings);
    let mode = proxy_mode_for_url(&ctx.settings.proxy_url);
    ctx.write_config_file(path, mode, &content);
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
        if !ctx.dry_run && ctx.service_active("docker") {
            let _ = ctx.run_cmd(
                "Restart docker to apply proxy environment",
                &["systemctl", "restart", "docker"],
            );
        }
    }
    Ok(())
}

pub fn rootless_podman_socket_restart_argv(user: &str) -> Vec<String> {
    vec![
        "systemctl".into(),
        "--user".into(),
        "-M".into(),
        format!("{}@", user.trim()),
        "restart".into(),
        "podman.socket".into(),
    ]
}

fn containers_conf_sets_engine_env(home: &Path) -> bool {
    let path = home.join(".config/containers/containers.conf");
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line
                .trim_matches(|c| c == '[' || c == ']')
                .trim()
                .to_string();
            continue;
        }
        if section == "engine" {
            if let Some(eq) = line.find('=') {
                if line[..eq].trim() == "env" {
                    return true;
                }
            }
        }
    }
    false
}

fn warn_rootless_engine_env_overrides(ctx: &mut Ctx, users: &[RootlessPodmanUser]) {
    for user in users {
        if containers_conf_sets_engine_env(Path::new(&user.home)) {
            ctx.log.warn(&format!(
                "WARN: rootless user '{}' ~/.config/containers/containers.conf sets [engine] env and can override /etc/containers/containers.conf.d/99-temper-proxy.conf",
                user.name
            ));
        }
    }
}

pub fn restart_rootless_podman_sockets(ctx: &mut Ctx, users: &[RootlessPodmanUser], reason: &str) {
    for user in users {
        if !user.socket_active {
            continue;
        }
        let argv = rootless_podman_socket_restart_argv(&user.name);
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        let _ = ctx.run_cmd(
            &format!(
                "Restart rootless podman.socket for {} {}",
                user.name, reason
            ),
            &refs,
        );
    }
}

fn write_podman(ctx: &mut Ctx) -> Result<()> {
    let path = "/etc/containers/containers.conf.d/99-temper-proxy.conf";
    let content = podman_proxy_content(&ctx.settings);
    let mode = proxy_mode_for_url(&ctx.settings.proxy_url);
    ctx.write_config_file(path, mode, &content);
    let target = ctx.target_user().clone();
    if !target.is_root && target.exists {
        ctx.write_user_config_file(
            ".config/containers/containers.conf.d/99-temper-proxy.conf",
            mode,
            &content,
        );
    }
    let users = if ctx.dry_run {
        Vec::new()
    } else {
        discover_rootless_podman_users(&ctx.target_user().name)
    };
    warn_rootless_engine_env_overrides(ctx, &users);
    if !ctx.dry_run && ctx.is_systemd() && ctx.service_active("podman.socket") {
        let _ = ctx.run_cmd(
            "Restart podman.socket to apply proxy environment",
            &["systemctl", "restart", "podman.socket"],
        );
    }
    if ctx.is_systemd() {
        restart_rootless_podman_sockets(ctx, &users, "to apply proxy environment");
    }
    Ok(())
}

fn should_configure_docker(have_docker: bool, is_shim: bool, service_files_present: bool) -> bool {
    !is_shim && (have_docker || service_files_present)
}

fn configure_containers_with(ctx: &mut Ctx, docker: bool, podman: bool) -> Result<()> {
    let mut configured = false;
    if docker {
        write_docker(ctx)?;
        configured = true;
    }
    if podman {
        write_podman(ctx)?;
        configured = true;
    }
    if !configured {
        ctx.log
            .info("No container runtime detected; skipping container proxy configuration");
    }
    Ok(())
}

fn configure_containers(ctx: &mut Ctx) -> Result<()> {
    // Configure every runtime actually installed: the proxy module must not
    // depend on the containers module being selected or on one runtime name.
    // A podman-docker shim is Podman, so never emit a Docker daemon drop-in.
    let docker_shim = !cfg!(test) && crate::containers::docker_is_podman_shim();
    let docker = should_configure_docker(
        crate::sys::cmd::have("docker"),
        docker_shim,
        Path::new("/etc/systemd/system/docker.service").exists()
            || Path::new("/usr/lib/systemd/system/docker.service").exists(),
    );
    let podman = crate::sys::cmd::have("podman");
    configure_containers_with(ctx, docker, podman)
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

/// Proxy config files carry credentials when the URL has user:pass, so they
/// must not be world-readable.
fn proxy_file_mode(has_credentials: bool) -> u32 {
    if has_credentials {
        0o600
    } else {
        0o644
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
    ctx.write_config_file(
        &conf,
        proxy_file_mode(!parts.user.is_empty() || !parts.pass.is_empty()),
        &content,
    );
    Ok(())
}

fn proxy_restart_units<F: Fn(&str) -> bool>(is_active: F) -> Vec<&'static str> {
    ["docker", "podman.socket"]
        .into_iter()
        .filter(|unit| is_active(unit))
        .collect()
}

fn restart_proxy_consumers(ctx: &mut Ctx, units: &[&str]) {
    for unit in units {
        let _ = ctx.run_cmd(
            &format!("Restart {} to apply proxy removal", unit),
            &["systemctl", "restart", unit],
        );
    }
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
    let target = ctx.target_user().clone();
    if !target.is_root && target.exists {
        for rel in [
            ".config/environment.d/99-temper-proxy.conf",
            ".config/containers/containers.conf.d/99-temper-proxy.conf",
        ] {
            let user_path = ctx.target_home().join(rel).to_string_lossy().to_string();
            ctx.remove_file(&user_path);
        }
    }
    let rootless_users = if ctx.dry_run {
        Vec::new()
    } else {
        discover_rootless_podman_users(&ctx.target_user().name)
    };
    warn_rootless_engine_env_overrides(ctx, &rootless_users);
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
        let units = if ctx.dry_run {
            Vec::new()
        } else {
            proxy_restart_units(|unit| ctx.service_active(unit))
        };
        restart_proxy_consumers(ctx, &units);
        restart_rootless_podman_sockets(ctx, &rootless_users, "to apply proxy removal");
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
        if let Some(url) = detect_active_proxy_url() {
            let hidden = parse_proxy_url(&url)
                .map(|p| format!("{}://{}:{}", p.scheme, p.host, p.port))
                .unwrap_or_else(|_| "(invalid URL)".to_string());
            return format!("  Proxy is ON (detected on disk): {}\n  No URL saved - module will be skipped on next run\n", hidden);
        }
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

pub fn uninstall(ctx: &mut Ctx, _purge_packages: bool) -> Result<()> {
    crate::uninstall::apply_manifest_revert(ctx, "proxy");
    for path in [
        "/etc/apt/apt.conf.d/99proxy",
        "/etc/profile.d/99-temper-proxy.sh",
        "/etc/systemd/system/docker.service.d/http-proxy.conf",
        "/etc/containers/containers.conf.d/99-temper-proxy.conf",
    ] {
        crate::uninstall::purge_unmanifested(ctx, "proxy", path);
    }
    if !crate::uninstall::manifest_handled(ctx, "proxy", "/etc/dnf/dnf.conf") {
        if let Ok(existing) = fs::read_to_string("/etc/dnf/dnf.conf") {
            let (out, _) = dnf_conf_content(Some(&existing), "", "", "");
            if out != existing {
                ctx.purge_write_file("/etc/dnf/dnf.conf", 0o644, &out);
            }
        }
    }
    for pc in ["/etc/proxychains4.conf", "/etc/proxychains.conf"] {
        if let Ok(text) = fs::read_to_string(pc) {
            if text
                .lines()
                .next()
                .map(|l| l.trim_start().starts_with("# Managed by temper"))
                .unwrap_or(false)
            {
                crate::uninstall::purge_unmanifested(ctx, "proxy", pc);
            }
        }
    }
    ctx.log.info("Proxy module reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_file_mode_selection_for_auth_and_no_auth_urls() {
        assert_eq!(proxy_mode_for_url("http://proxy.example:3128"), 0o644);
        assert_eq!(proxy_mode_for_url("socks5://proxy.example:1080"), 0o644);
        assert_eq!(
            proxy_mode_for_url("http://user:secret@proxy.example:3128"),
            0o600
        );
        assert_eq!(
            proxy_mode_for_url("socks5h://alice:pw@proxy.example:1080"),
            0o600
        );
        assert_eq!(proxy_mode_for_url("http://user@proxy.example:3128"), 0o600);
        assert_eq!(proxy_mode_for_url("not a url"), 0o644);
        assert!(!proxy_url_has_credentials("http://proxy.example:3128"));
        assert!(proxy_url_has_credentials(
            "http://user:secret@proxy.example:3128"
        ));
    }

    #[test]
    fn proxychains_paths() {
        let mut s = Settings::default();
        assert_eq!(
            proxychains_conf_path(&s, "debian"),
            "/etc/proxychains4.conf"
        );
        s.proxychains_conf = "/custom/conf".into();
        assert_eq!(proxychains_conf_path(&s, "rhel"), "/custom/conf");
        assert_eq!(proxy_file_mode(true), 0o600);
        assert_eq!(proxy_file_mode(false), 0o644);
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

    #[test]
    fn parses_active_proxy_sources() {
        assert_eq!(
            parse_apt_proxy("Acquire::http::Proxy \"http://proxy.local:3128\";\n").as_deref(),
            Some("http://proxy.local:3128")
        );
        assert_eq!(
            parse_shell_proxy("export http_proxy='socks5://user:pass@host:1080'\n").as_deref(),
            Some("socks5://user:pass@host:1080")
        );
        assert_eq!(
            parse_dnf_proxy("[main]\nproxy=http://dnf-proxy:8080\n").as_deref(),
            Some("http://dnf-proxy:8080")
        );
        assert_eq!(
            parse_env_assignments("Environment=\"HTTP_PROXY=http://docker-proxy:8080\"\n")
                .as_deref(),
            Some("http://docker-proxy:8080")
        );
        assert_eq!(
            parse_proxychains_proxy(
                "# Managed by temper\n[ProxyList]\nsocks5 10.0.0.1 1080 user pass\n"
            )
            .as_deref(),
            Some("socks5://10.0.0.1:1080")
        );
        // dnf.conf detection ignores comments, empty values and other sections.
        assert_eq!(
            parse_dnf_proxy("[main]\n# proxy=http://old:8080\nproxy = http://dnf-proxy:8080\n")
                .as_deref(),
            Some("http://dnf-proxy:8080")
        );
        assert_eq!(parse_dnf_proxy("[main]\nproxy = \n"), None);
        assert_eq!(parse_dnf_proxy("[main]\nproxy_username=foo\n"), None);
        assert_eq!(
            parse_dnf_proxy("[other]\nproxy=http://elsewhere:8080\n"),
            None
        );
        assert_eq!(parse_dnf_proxy("# [main]\n# proxy=http://x:1\n"), None);
    }

    #[test]
    fn proxy_remove_all_restarts_only_active_consumers_and_honors_dry_run() {
        assert_eq!(proxy_restart_units(|unit| unit == "docker"), vec!["docker"]);
        assert_eq!(
            proxy_restart_units(|unit| unit == "podman.socket"),
            vec!["podman.socket"]
        );
        assert_eq!(
            proxy_restart_units(|_| true),
            vec!["docker", "podman.socket"]
        );
        assert!(proxy_restart_units(|_| false).is_empty());

        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        restart_proxy_consumers(&mut ctx, &["docker", "podman.socket"]);
        let log =
            std::fs::read_to_string(ctx.log_file_path().expect("dry-run log")).unwrap_or_default();
        assert!(
            log.contains(
                "would run (Restart docker to apply proxy removal): systemctl restart docker"
            ),
            "{log}"
        );
        assert!(
            log.contains(
                "would run (Restart podman.socket to apply proxy removal): systemctl restart podman.socket"
            ),
            "{log}"
        );
        // The whole removal path is safe under --dry-run.
        assert!(proxy_remove_all(&mut ctx).is_ok());
    }

    #[test]
    fn container_proxy_content_has_expected_environment() {
        let settings = Settings {
            proxy_url: "http://user:pass@proxy.example:3128".into(),
            no_proxy: "localhost,127.0.0.1,10.0.0.0/8".into(),
            ..Default::default()
        };
        let docker = docker_proxy_content(&settings);
        assert!(
            docker.starts_with("# Managed by temper - Docker daemon proxy\n"),
            "{docker}"
        );
        assert!(docker.contains("[Service]"), "{docker}");
        assert!(
            docker.contains(
                "Environment=\"HTTP_PROXY=http://user:pass@proxy.example:3128\" \"HTTPS_PROXY=http://user:pass@proxy.example:3128\" \"ALL_PROXY=http://user:pass@proxy.example:3128\" \"NO_PROXY=localhost,127.0.0.1,10.0.0.0/8\" \"http_proxy=http://user:pass@proxy.example:3128\" \"https_proxy=http://user:pass@proxy.example:3128\" \"all_proxy=http://user:pass@proxy.example:3128\" \"no_proxy=localhost,127.0.0.1,10.0.0.0/8\""
            ),
            "{docker}"
        );
        let podman = podman_proxy_content(&settings);
        assert!(
            podman.starts_with("# Managed by temper - Podman engine proxy environment\n"),
            "{podman}"
        );
        assert!(podman.contains("[engine]"), "{podman}");
        assert!(podman.contains("env = ["), "{podman}");
        assert!(
            podman.contains("  \"http_proxy=http://user:pass@proxy.example:3128\","),
            "{podman}"
        );
        assert!(
            podman.contains("  \"NO_PROXY=localhost,127.0.0.1,10.0.0.0/8\","),
            "{podman}"
        );
    }

    #[test]
    fn configure_containers_ignores_selected_runtime_and_dry_runs() {
        let docker_path = "/etc/systemd/system/docker.service.d/http-proxy.conf";
        let podman_path = "/etc/containers/containers.conf.d/99-temper-proxy.conf";
        for selected in ["none", "docker", "podman"] {
            let settings = Settings {
                proxy_url: "http://proxy.example:3128".into(),
                no_proxy: "localhost,127.0.0.1".into(),
                container_runtime: selected.into(),
                ..Default::default()
            };
            {
                let mut ctx = Ctx::new(settings.clone(), false, true, false);
                configure_containers_with(&mut ctx, true, true)
                    .expect("dry-run container proxy configure");
                let log = std::fs::read_to_string(
                    ctx.log_file_path().expect("dry-run context has a log file"),
                )
                .unwrap_or_default();
                assert!(
                    log.contains(&format!(
                        "[dry-run] would write {} (mode 0644)",
                        docker_path
                    )),
                    "runtime={selected}: {log}"
                );
                assert!(
                    log.contains(&format!(
                        "[dry-run] would write {} (mode 0644)",
                        podman_path
                    )),
                    "runtime={selected}: {log}"
                );
                assert!(!Path::new(docker_path).exists());
                assert!(!Path::new(podman_path).exists());
            }
            {
                let mut ctx = Ctx::new(settings, false, true, false);
                configure_containers_with(&mut ctx, false, false)
                    .expect("dry-run container proxy configure (none)");
                let log = std::fs::read_to_string(
                    ctx.log_file_path().expect("dry-run context has a log file"),
                )
                .unwrap_or_default();
                assert!(
                    log.contains("No container runtime detected"),
                    "runtime={selected}: {log}"
                );
            }
        }
    }

    #[test]
    fn configure_containers_skips_docker_dropin_for_podman_shim() {
        assert!(!should_configure_docker(true, true, true));
        assert!(should_configure_docker(true, false, false));
        assert!(should_configure_docker(false, false, true));
        assert!(!should_configure_docker(false, false, false));
    }

    #[test]
    fn rootless_podman_socket_restart_argv_honors_dry_run() {
        assert_eq!(
            rootless_podman_socket_restart_argv("mahdi"),
            vec![
                "systemctl".to_string(),
                "--user".to_string(),
                "-M".to_string(),
                "mahdi@".to_string(),
                "restart".to_string(),
                "podman.socket".to_string(),
            ]
        );
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let users = vec![
            RootlessPodmanUser {
                name: "mahdi".into(),
                uid: 1000,
                gid: 1000,
                home: "/home/mahdi".into(),
                socket_path: "/run/user/1000/podman/podman.sock".into(),
                socket_active: true,
                linger: true,
                has_user_config: false,
            },
            RootlessPodmanUser {
                name: "idle".into(),
                uid: 1001,
                gid: 1001,
                home: "/home/idle".into(),
                socket_path: "/run/user/1001/podman/podman.sock".into(),
                socket_active: false,
                linger: false,
                has_user_config: false,
            },
        ];
        restart_rootless_podman_sockets(&mut ctx, &users, "to apply proxy environment");
        let log =
            std::fs::read_to_string(ctx.log_file_path().expect("dry-run log")).unwrap_or_default();
        assert!(
            log.contains("would run (Restart rootless podman.socket for mahdi to apply proxy environment): systemctl --user -M mahdi@ restart podman.socket"),
            "{log}"
        );
        assert!(
            !log.contains("Restart rootless podman.socket for idle"),
            "{log}"
        );
    }
}
