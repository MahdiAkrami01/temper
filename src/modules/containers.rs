// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{is_truthy, Settings};
use crate::sys::cmd::have;
use crate::sys::http;
use crate::sys::pkg::{
    pkg_install_optional, pkg_is_installed, pm_install, pm_install_no_recommends, pm_refresh_force,
    pm_refresh_once,
};
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const DOCKER_COMPOSE_BIN: &str = "/usr/local/bin/docker-compose";

fn toml_effective(raw: &str) -> String {
    if raw.trim().is_empty() {
        "latest".into()
    } else {
        raw.trim().to_string()
    }
}

/// Podman's TOML wants a bare `host[:port]`, never a URL or a trailing slash.
pub fn bare_registry_host(raw: &str) -> String {
    let text = raw.trim();
    let text = text
        .strip_prefix("http://")
        .or_else(|| text.strip_prefix("https://"))
        .unwrap_or(text);
    text.trim_end_matches('/').to_string()
}

/// Docker's daemon.json wants a full URL; default to https.
pub fn docker_registry_mirror_url(raw: &str) -> String {
    let text = raw.trim().trim_end_matches('/');
    if text.is_empty() {
        String::new()
    } else if text.starts_with("http://") || text.starts_with("https://") {
        text.to_string()
    } else {
        format!("https://{}", text)
    }
}

pub fn podman_registries_conf(mirror: &str, insecure: bool) -> String {
    let host = bare_registry_host(mirror);
    let mut out = String::from(
        "unqualified-search-registries = [\"docker.io\"]\nshort-name-mode = \"disabled\"\n",
    );
    if !host.is_empty() {
        out.push_str(&format!(
            "\n[[registry]]\nlocation = \"docker.io\"\n[[registry.mirror]]\nlocation = \"{}\"\ninsecure = {}\n",
            host, insecure
        ));
    }
    out
}

pub fn pasta_enabled(settings: &Settings, pasta_available: bool) -> bool {
    if !pasta_available {
        return false;
    }
    !matches!(
        settings.podman_pasta.trim().to_ascii_lowercase().as_str(),
        "no" | "0" | "false" | "off"
    )
}

pub fn podman_ports_sysctl() -> &'static str {
    "net.ipv4.ip_unprivileged_port_start=80\n"
}

pub fn merge_registry_mirrors(root: &mut Map<String, Value>, raw: &str) {
    let url = docker_registry_mirror_url(raw);
    if url.is_empty() {
        return;
    }
    let mut list = root
        .get("registry-mirrors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !list.iter().any(|v| v.as_str() == Some(url.as_str())) {
        list.insert(0, Value::String(url));
    }
    root.insert("registry-mirrors".into(), Value::Array(list));
}

fn docker_repo_distro_id(ctx: &Ctx) -> &'static str {
    if ctx.env.os_family == "debian" {
        if ctx.env.os_id == "debian" {
            "debian"
        } else {
            "ubuntu"
        }
    } else {
        match ctx.env.os_id.as_str() {
            "rhel" => "rhel",
            "fedora" => "fedora",
            _ => "centos",
        }
    }
}

fn docker_install_official(ctx: &mut Ctx) -> Result<()> {
    if have("docker")
        && pkg_is_installed(ctx, "docker-ce")
        && Command::new("docker")
            .args(["compose", "version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    {
        ctx.log
            .ok("Docker CE and the Compose plugin are already installed");
        return Ok(());
    }
    let repo_id = docker_repo_distro_id(ctx).to_string();
    let os_family = ctx.env.os_family.clone();
    pm_refresh_once(ctx)?;

    if os_family == "debian" {
        let mut codename = ctx.env.os_version_codename.clone();
        if codename.is_empty() && have("lsb_release") {
            codename = Command::new("lsb_release")
                .arg("-sc")
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
        }
        if codename.is_empty() || !codename.chars().all(|c| c.is_ascii_lowercase()) {
            ctx.log.error(&format!(
                "Cannot determine a valid {} codename for the Docker APT repository",
                ctx.env.os_id
            ));
            return Err(anyhow!("invalid codename"));
        }
        let mut dpkg_arch = ctx.env.arch.clone();
        if have("dpkg") {
            if let Ok(o) = Command::new("dpkg").arg("--print-architecture").output() {
                let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !t.is_empty() {
                    dpkg_arch = t;
                }
            }
        }
        let keyring = "/etc/apt/keyrings/docker.asc";
        if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would download Docker GPG key to {}, add {}/{} APT repo and install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin",
                keyring, repo_id, codename
            ));
            return Ok(());
        }
        let _ = pkg_install_optional(
            ctx,
            &["ca-certificates".into(), "curl".into(), "gnupg".into()],
        );
        let key_tmp = ctx.tmpdir.join(format!("dockergpg.{}", std::process::id()));
        if http::download_to(
            &format!("https://download.docker.com/linux/{}/gpg", repo_id),
            &key_tmp,
            None,
        )
        .is_err()
        {
            let _ = fs::remove_file(&key_tmp);
            return Err(anyhow!("docker gpg download failed"));
        }
        let _ = fs::create_dir_all("/etc/apt/keyrings");
        if let Ok(bytes) = fs::read(&key_tmp) {
            let _ = fs::write(keyring, bytes);
            let _ = fs::set_permissions(keyring, fs::Permissions::from_mode(0o644));
        }
        let _ = fs::remove_file(&key_tmp);
        let sources = format!(
            "deb [arch={} signed-by={}] https://download.docker.com/linux/{} {} stable\n",
            dpkg_arch, keyring, repo_id, codename
        );
        ctx.write_config_file("/etc/apt/sources.list.d/docker.list", 0o644, &sources);
        pm_refresh_force(ctx)?;
        let pkgs: Vec<String> = [
            "docker-ce",
            "docker-ce-cli",
            "containerd.io",
            "docker-buildx-plugin",
            "docker-compose-plugin",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        pm_install(ctx, &pkgs)?;
    } else {
        if ctx.dry_run {
            ctx.log.info(&format!(
                "[dry-run] would configure the official Docker CE repository ({}) and install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin",
                repo_id
            ));
            return Ok(());
        }
        let _ = pkg_install_optional(ctx, &["dnf-plugins-core".into()]);
        let repo_tmp = ctx
            .tmpdir
            .join(format!("dockerrepo.{}", std::process::id()));
        if http::download_to(
            &format!(
                "https://download.docker.com/linux/{}/docker-ce.repo",
                repo_id
            ),
            &repo_tmp,
            None,
        )
        .is_err()
        {
            let _ = fs::remove_file(&repo_tmp);
            return Err(anyhow!("docker repo download failed"));
        }
        let text = fs::read_to_string(&repo_tmp).unwrap_or_default();
        if text.lines().any(|l| l.trim() == "[docker-ce-stable]") {
            ctx.write_config_file("/etc/yum.repos.d/docker-ce.repo", 0o644, &text);
        } else {
            ctx.log.warn(
                "Downloaded Docker repository file did not look like a repo file; installing via dnf config-manager",
            );
            if ctx
                .run_cmd(
                    "Add Docker CE repository",
                    &[
                        "dnf",
                        "config-manager",
                        "--add-repo",
                        &format!(
                            "https://download.docker.com/linux/{}/docker-ce.repo",
                            repo_id
                        ),
                    ],
                )
                .is_err()
            {
                let _ = fs::remove_file(&repo_tmp);
                return Err(anyhow!("docker repo config failed"));
            }
        }
        let _ = fs::remove_file(&repo_tmp);
        pm_refresh_force(ctx)?;
        let pkgs: Vec<String> = [
            "docker-ce",
            "docker-ce-cli",
            "containerd.io",
            "docker-buildx-plugin",
            "docker-compose-plugin",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        pm_install(ctx, &pkgs)?;
    }
    if !have("docker") {
        ctx.log
            .error("Docker CE installation did not produce a docker binary");
        return Err(anyhow!("docker missing"));
    }
    if !Command::new("docker")
        .args(["compose", "version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        ctx.log
            .warn("Docker CLI installed, but 'docker compose' plugin is not responding");
    }
    ctx.log.ok("Docker CE installed");
    Ok(())
}

fn compose_ensure_cli_plugin(src: &str) {
    if src.is_empty() {
        return;
    }
    let _ = fs::create_dir_all("/usr/libexec/docker/cli-plugins");
    let _ = Command::new("ln")
        .args([
            "-sfn",
            src,
            "/usr/libexec/docker/cli-plugins/docker-compose",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn docker_install_distro(ctx: &mut Ctx) -> Result<()> {
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would install distro Docker packages (docker.io + compose) from {}",
            ctx.env.pkg_mgr
        ));
        return Ok(());
    }
    if ctx.env.os_family == "debian" {
        if have("docker") && have("docker-compose") {
            ctx.log.ok("Distro Docker packages are already installed");
            return Ok(());
        }
        pm_refresh_once(ctx)?;
        pm_install(ctx, &["docker.io".to_string()])?;
        let _ = pkg_install_optional(ctx, &["docker-compose-v2".into()]);
        let compose_ok = Command::new("docker")
            .args(["compose", "version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !compose_ok && have("docker-compose") {
            if let Ok(o) = Command::new("sh")
                .args(["-c", "command -v docker-compose"])
                .output()
            {
                let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if !path.is_empty() {
                    compose_ensure_cli_plugin(&path);
                }
            }
        }
    } else {
        if have("docker") {
            ctx.log.ok("Distro Docker packages are already installed");
            return Ok(());
        }
        pm_refresh_once(ctx)?;
        if pm_install(ctx, &["docker".to_string()]).is_err() {
            ctx.log.error(
                "Native Docker is not available in the configured RedHat repositories; use TEMPER_DOCKER_REPO=official",
            );
            return Err(anyhow!("docker distro install failed"));
        }
    }
    if !have("docker") {
        ctx.log
            .error("Distro Docker installation did not produce a docker binary");
        return Err(anyhow!("docker missing"));
    }
    let ver = Command::new("docker")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase())
        .unwrap_or_default();
    if crate::containers::is_podman_docker_shim(&ver) {
        ctx.log.warn(
            "The native 'docker' on this distro is the Podman Docker shim (podman-docker), not Docker Engine",
        );
    }
    ctx.log.ok("Docker installed from distro packages");
    Ok(())
}

fn docker_install_packages(ctx: &mut Ctx) -> Result<()> {
    match ctx.settings.docker_repo.to_ascii_lowercase().as_str() {
        "official" => docker_install_official(ctx),
        "distro" => docker_install_distro(ctx),
        _ => {
            let raw = ctx.settings.docker_repo.clone();
            ctx.log.error(&format!(
                "Invalid TEMPER_DOCKER_REPO '{}' (official | distro)",
                raw
            ));
            Err(anyhow!("invalid docker repo"))
        }
    }
}

fn docker_write_daemon_json(ctx: &mut Ctx) -> Result<()> {
    let path = "/etc/docker/daemon.json";
    let s = ctx.settings.clone();
    let lr = is_truthy(&s.docker_live_restore);
    let up = is_truthy(&s.docker_userland_proxy);

    let existing_text = fs::read_to_string(path)
        .ok()
        .filter(|t| !t.trim().is_empty());
    let mut root = if let Some(text) = existing_text {
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                ctx.log.error(&format!(
                    "Existing {} is not a JSON object; refusing to overwrite it",
                    path
                ));
                return Err(anyhow!("daemon.json not object"));
            }
            Err(_) => {
                ctx.log.error(&format!(
                    "Existing {} is not valid JSON; refusing to overwrite it",
                    path
                ));
                return Err(anyhow!("daemon.json invalid"));
            }
        }
    } else {
        Map::new()
    };

    root.insert("log-driver".into(), Value::String("json-file".into()));
    let mut log_opts = root
        .get("log-opts")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    log_opts.insert(
        "max-size".into(),
        Value::String(s.docker_log_max_size.clone()),
    );
    log_opts.insert(
        "max-file".into(),
        Value::String(s.docker_log_max_file.clone()),
    );
    root.insert("log-opts".into(), Value::Object(log_opts));
    root.insert("live-restore".into(), Value::Bool(lr));
    root.insert("userland-proxy".into(), Value::Bool(up));
    merge_registry_mirrors(&mut root, &s.registry_mirror);

    let rendered = serde_json::to_string_pretty(&Value::Object(root))? + "\n";
    ctx.write_config_file(path, 0o644, &rendered);
    Ok(())
}

fn user_exists(user: &str) -> bool {
    Command::new("id")
        .args(["-u", user])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn docker_configure(ctx: &mut Ctx) -> Result<()> {
    docker_install_packages(ctx)?;
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would merge /etc/docker/daemon.json (json-file max-size={} max-file={}, live-restore={}, userland-proxy={}), enable and start docker.service",
            ctx.settings.docker_log_max_size,
            ctx.settings.docker_log_max_file,
            ctx.settings.docker_live_restore,
            ctx.settings.docker_userland_proxy
        ));
        return Ok(());
    }
    docker_write_daemon_json(ctx)?;
    let daemon_changed = ctx.write_changed;

    if ctx.is_systemd() {
        if ctx.service_active("docker.service") {
            if daemon_changed {
                ctx.run_cmd(
                    "Restart docker to apply daemon.json",
                    &["systemctl", "restart", "docker.service"],
                )?;
            } else {
                ctx.log
                    .debug("docker is already active with the configured daemon.json");
            }
        } else {
            ctx.run_cmd(
                "Enable and start docker.service",
                &["systemctl", "enable", "--now", "docker.service"],
            )?;
        }
        if Path::new("/etc/systemd/system/temper-docker-firewall.service").is_file()
            && is_truthy(&ctx.settings.firewall_docker_protect)
        {
            let _ = ctx.run_cmd(
                "Reload systemd manager configuration",
                &["systemctl", "daemon-reload"],
            );
            if ctx
                .run_cmd(
                    "Enable temper-docker-firewall.service",
                    &["systemctl", "enable", "temper-docker-firewall.service"],
                )
                .is_err()
            {
                ctx.log
                    .warn("Could not enable temper-docker-firewall.service");
            }
            if ctx
                .run_cmd(
                    "Start temper-docker-firewall.service (DOCKER-USER guard)",
                    &["systemctl", "start", "temper-docker-firewall.service"],
                )
                .is_err()
            {
                ctx.log.warn(
                    "DOCKER-USER guard failed to start; inspect: systemctl status temper-docker-firewall.service",
                );
            }
        }
    } else {
        ctx.log
            .warn("systemd is not running (container/chroot); docker installed but not started");
    }

    if is_truthy(&ctx.settings.docker_group) {
        let target = ctx.target_user().clone();
        let target_user = if target.is_root {
            String::new()
        } else {
            target.name.clone()
        };
        if !target_user.is_empty() && user_exists(&target_user) {
            let in_group = Command::new("id")
                .args(["-nG", &target_user])
                .output()
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .split_whitespace()
                        .any(|g| g == "docker")
                })
                .unwrap_or(false);
            if in_group {
                ctx.log
                    .debug(&format!("{} is already in the docker group", target_user));
            } else if ctx
                .run_cmd(
                    &format!("Add {} to docker group", target_user),
                    &["usermod", "-aG", "docker", &target_user],
                )
                .is_err()
            {
                ctx.log
                    .warn(&format!("Could not add {} to docker group", target_user));
            }
        }
    }
    ctx.log
        .ok("Docker CE configured (daemon.json log rotation, live-restore, no userland proxy)");
    Ok(())
}

fn toml_section_merge(existing: Option<&str>, section: &str, pairs: &[(String, String)]) -> String {
    let header = format!("[{}]", section);
    let mut out = String::new();
    if let Some(existing) = existing {
        let keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
        let mut in_section = false;
        let mut seen = false;
        let mut done = false;
        let emit = |out: &mut String| {
            for (k, v) in pairs {
                out.push_str(&format!("{} = {}\n", k, v));
            }
        };
        for line in existing.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                if in_section && !done {
                    emit(&mut out);
                    done = true;
                }
                in_section = trimmed == header;
                if in_section {
                    seen = true;
                }
                out.push_str(line);
                out.push('\n');
                continue;
            }
            if in_section {
                if let Some(eq) = line.find('=') {
                    let lhs = line[..eq].trim();
                    if !lhs.is_empty()
                        && lhs
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                        && keys.contains(&lhs)
                    {
                        continue;
                    }
                }
            }
            out.push_str(line);
            out.push('\n');
        }
        if in_section && !done {
            emit(&mut out);
        }
        if !seen {
            out.push_str(&header);
            out.push('\n');
            emit(&mut out);
        }
    } else {
        out.push_str(&header);
        out.push('\n');
        for (k, v) in pairs {
            out.push_str(&format!("{} = {}\n", k, v));
        }
    }
    out
}

fn toml_top_set(ctx: &mut Ctx, file: &str, key: &str, value: &str) {
    let mut out = String::new();
    if Path::new(file).is_file() {
        let existing = fs::read_to_string(file).unwrap_or_default();
        out.push_str(&format!("{} = {}\n", key, value));
        let mut intable = false;
        for line in existing.lines() {
            if line.trim_start().starts_with('[') {
                intable = true;
            }
            if !intable {
                if let Some(eq) = line.find('=') {
                    if line[..eq].trim() == key {
                        continue;
                    }
                }
            }
            out.push_str(line);
            out.push('\n');
        }
    } else {
        out.push_str(&format!("{} = {}\n", key, value));
    }
    ctx.write_config_file(file, 0o644, &out);
}

pub fn podman_backports_suite() -> String {
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let default_sources = "/etc/apt/sources.list";
    if Path::new(default_sources).exists() {
        files.push(default_sources.into());
    }
    if let Ok(rd) = fs::read_dir("/etc/apt/sources.list.d") {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.ends_with(".list") || name.ends_with(".sources") {
                files.push(p);
            }
        }
    }
    for f in &files {
        let Ok(text) = fs::read_to_string(f) else {
            continue;
        };
        let is_list = f.extension().and_then(|s| s.to_str()) == Some("list");
        if is_list {
            for line in text.lines() {
                let t = line.trim_start();
                if t.starts_with("deb ") || t.starts_with("deb-src ") {
                    for tok in t.split_whitespace() {
                        let stripped = tok.trim_end_matches('/');
                        if stripped.ends_with("-backports") {
                            return tok.trim_end_matches('/').to_string();
                        }
                    }
                }
            }
        } else {
            for line in text.lines() {
                let t = line.trim_start();
                if t.to_ascii_lowercase().starts_with("suites:") {
                    let rest = t.split_once(':').map(|(_, r)| r).unwrap_or("");
                    for tok in rest.split_whitespace() {
                        if tok.ends_with("-backports") {
                            return tok.to_string();
                        }
                    }
                }
            }
        }
    }
    String::new()
}

fn podman_install_packages(ctx: &mut Ctx) -> Result<()> {
    let repo_mode = ctx.settings.podman_repo.to_ascii_lowercase();
    if repo_mode != "distro" && repo_mode != "backports" {
        let raw = ctx.settings.podman_repo.clone();
        ctx.log.error(&format!(
            "Invalid TEMPER_PODMAN_REPO '{}' (distro | backports)",
            raw
        ));
        return Err(anyhow!("invalid podman repo"));
    }
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would install podman, netavark, aardvark-dns and passt (plus fuse-overlayfs/uidmap on Debian, optional slirp4netns fallback; never podman-compose), repo={}",
            repo_mode
        ));
        return Ok(());
    }
    if have("podman") && (have("pasta") || have("slirp4netns")) {
        ctx.log
            .debug("Podman and a rootless port forwarder are already installed");
    } else {
        pm_refresh_once(ctx)?;
        let mut podman_pkgs: Vec<String> =
            vec!["podman".into(), "netavark".into(), "aardvark-dns".into()];
        if ctx.env.os_family == "debian" {
            podman_pkgs.push("fuse-overlayfs".into());
            podman_pkgs.push("uidmap".into());
        }
        let mut suite = String::new();
        if repo_mode == "backports" {
            if ctx.env.os_family == "debian" {
                suite = podman_backports_suite();
                if suite.is_empty() {
                    ctx.log.warn(
                        "No *-backports APT repository found; installing Podman from the normal repositories",
                    );
                }
            } else {
                ctx.log
                    .warn("Podman backports only exist for Debian; using the distro packages");
            }
        }
        if !suite.is_empty() {
            let mut args: Vec<String> = vec![
                "apt-get".into(),
                "install".into(),
                "-y".into(),
                "-t".into(),
                suite.clone(),
            ];
            args.extend(podman_pkgs.iter().cloned());
            ctx.run_cmd_env(
                &format!("Install Podman from {}", suite),
                &[("DEBIAN_FRONTEND", "noninteractive")],
                &args,
            )?;
        } else {
            pm_install(ctx, &podman_pkgs)?;
        }
        let _ = pkg_install_optional(ctx, &["passt".into()]);
        let _ = pkg_install_optional(ctx, &["slirp4netns".into()]);
    }
    if !have("podman") {
        ctx.log
            .error("Podman installation did not produce a podman binary");
        return Err(anyhow!("podman missing"));
    }
    let pver = Command::new("podman")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    ctx.log.ok(&format!("Podman installed ({})", pver));
    Ok(())
}

fn compose_resolve_tag(ctx: &Ctx) -> Result<String> {
    let want = toml_effective(&ctx.settings.compose_version);
    let mut tag = if want == "latest" {
        http::resolve_latest_tag("docker/compose", None)?
    } else {
        want
    };
    if !tag.starts_with('v') {
        tag = format!("v{}", tag);
    }
    let bytes = tag.as_bytes();
    let ok = bytes.len() >= 2
        && bytes[0] == b'v'
        && bytes[1].is_ascii_digit()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !ok {
        return Err(anyhow!("invalid compose tag"));
    }
    Ok(tag)
}

pub fn compose_binary_is_official(bin: &str) -> bool {
    if bin.is_empty() || !Path::new(bin).exists() {
        return false;
    }
    let meta = match fs::metadata(bin) {
        Ok(m) => m,
        Err(_) => return false,
    };
    if meta.permissions().mode() & 0o111 == 0 {
        return false;
    }
    let out = Command::new(bin)
        .arg("version")
        .output()
        .map(|o| {
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        })
        .unwrap_or_default();
    for line in out.lines() {
        if let Some(idx) = line.find("Docker Compose version ") {
            let rest = &line[idx + "Docker Compose version ".len()..];
            let rest = rest.strip_prefix('v').unwrap_or(rest);
            let major: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = major.parse::<u32>() {
                return n >= 2;
            }
        }
    }
    false
}

fn compose_detect_effective() -> Option<String> {
    for bin in ["/usr/local/bin/docker-compose", "/usr/bin/docker-compose"] {
        if let Ok(m) = fs::metadata(bin) {
            if m.permissions().mode() & 0o111 != 0 {
                return Some(bin.to_string());
            }
        }
    }
    if have("docker-compose") {
        if let Ok(o) = Command::new("sh")
            .args(["-c", "command -v docker-compose"])
            .output()
        {
            let p = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !p.is_empty() {
                return Some(p);
            }
        }
    }
    None
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let d = h.finalize();
    d.iter().map(|b| format!("{:02x}", b)).collect()
}

fn compose_install_binary(ctx: &mut Ctx) -> Result<()> {
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would use a native official Docker Compose when available, otherwise download and verify the official release binary from github.com/docker/compose/releases and install it to {} and /usr/libexec/docker/cli-plugins/docker-compose",
            DOCKER_COMPOSE_BIN
        ));
        ctx.compose_bin_effective = DOCKER_COMPOSE_BIN.into();
        return Ok(());
    }

    match ctx.settings.compose_source.to_ascii_lowercase().as_str() {
        "github" => {
            if have("docker-compose") {
                let native = Command::new("docker-compose")
                    .arg("version")
                    .output()
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .next()
                            .unwrap_or("")
                            .to_string()
                    })
                    .unwrap_or_default();
                ctx.log.info(&format!(
                    "TEMPER_COMPOSE_SOURCE=github: installing the latest official Docker Compose binary (native: {})",
                    native
                ));
            }
        }
        "distro" => {
            if ctx.env.os_id == "fedora" && !have("docker-compose") {
                let _ = pkg_install_optional(ctx, &["docker-compose".into()]);
            }
            if ctx.env.os_family == "debian" && !have("docker-compose") {
                let _ = pkg_install_optional(ctx, &["docker-compose-v2".into()]);
            }
            if let Some(bin) = compose_detect_effective() {
                if compose_binary_is_official(&bin) {
                    let ver = Command::new(&bin)
                        .arg("version")
                        .output()
                        .map(|o| {
                            String::from_utf8_lossy(&o.stdout)
                                .lines()
                                .next()
                                .unwrap_or("")
                                .to_string()
                        })
                        .unwrap_or_default();
                    ctx.log.ok(&format!(
                        "Using distro official Docker Compose ({}): {}",
                        bin, ver
                    ));
                    compose_ensure_cli_plugin(&bin);
                    ctx.compose_bin_effective = bin;
                    return Ok(());
                }
            }
            ctx.log.warn(
                "No official Docker Compose found in the distro repositories; using the verified GitHub release instead",
            );
        }
        _ => {
            let raw = ctx.settings.compose_source.clone();
            ctx.log.error(&format!(
                "Invalid TEMPER_COMPOSE_SOURCE '{}' (github | distro)",
                raw
            ));
            return Err(anyhow!("invalid compose source"));
        }
    }
    let arch_name = match ctx.env.arch.as_str() {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        other => {
            ctx.log.error(&format!(
                "Unsupported architecture for Docker Compose binary: {}",
                other
            ));
            return Err(anyhow!("unsupported arch"));
        }
    };
    let tag = match compose_resolve_tag(ctx) {
        Ok(t) => t,
        Err(_) => {
            ctx.log.error(&format!(
                "Could not resolve Docker Compose release tag (TEMPER_COMPOSE_VERSION='{}')",
                ctx.settings.compose_version
            ));
            return Err(anyhow!("compose tag resolve failed"));
        }
    };
    let version = tag.trim_start_matches('v');
    if Path::new(DOCKER_COMPOSE_BIN).exists()
        && compose_binary_is_official(DOCKER_COMPOSE_BIN)
        && Command::new(DOCKER_COMPOSE_BIN)
            .arg("version")
            .output()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
                .contains(version)
            })
            .unwrap_or(false)
    {
        ctx.log.ok(&format!(
            "Official Docker Compose {} is already installed at {}",
            tag, DOCKER_COMPOSE_BIN
        ));
        ctx.compose_bin_effective = DOCKER_COMPOSE_BIN.into();
        compose_ensure_cli_plugin(DOCKER_COMPOSE_BIN);
        return Ok(());
    }

    let asset = format!("docker-compose-linux-{}", arch_name);
    let base = format!(
        "https://github.com/docker/compose/releases/download/{}/{}",
        tag, asset
    );
    let tmpdir = ctx.tmpdir.join(format!("compose.{}", std::process::id()));
    let _ = fs::create_dir_all(&tmpdir);
    let binary = tmpdir.join(&asset);
    let checksum_file = tmpdir.join(format!("{}.sha256", asset));

    if http::download_to(&base, &binary, None).is_err() {
        let _ = fs::remove_dir_all(&tmpdir);
        return Err(anyhow!("compose binary download failed"));
    }
    if http::download_to(&format!("{}.sha256", base), &checksum_file, None).is_err() {
        ctx.log.error(&format!(
            "Official checksum file is unavailable for {} ({}); refusing unverified install",
            asset, tag
        ));
        let _ = fs::remove_dir_all(&tmpdir);
        return Err(anyhow!("compose checksum download failed"));
    }
    let expected = fs::read_to_string(&checksum_file)
        .unwrap_or_default()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_string();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        ctx.log
            .error(&format!("Could not parse SHA-256 checksum for {}", asset));
        let _ = fs::remove_dir_all(&tmpdir);
        return Err(anyhow!("compose checksum invalid"));
    }
    let bytes = fs::read(&binary).unwrap_or_default();
    let actual = sha256_hex(&bytes);
    if !expected.eq_ignore_ascii_case(&actual) {
        ctx.log.error(&format!(
            "Checksum mismatch for {} (expected {}, got {})",
            asset, expected, actual
        ));
        let _ = fs::remove_dir_all(&tmpdir);
        return Err(anyhow!("compose checksum mismatch"));
    }
    ctx.log
        .ok(&format!("Verified Docker Compose {} SHA-256 checksum", tag));
    if let Some(parent) = Path::new(DOCKER_COMPOSE_BIN).parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::create_dir_all("/usr/libexec/docker/cli-plugins");
    let compose_existed = Path::new(DOCKER_COMPOSE_BIN).exists();
    if let Err(e) = fs::write(DOCKER_COMPOSE_BIN, &bytes) {
        ctx.log
            .error(&format!("Failed to write {}: {}", DOCKER_COMPOSE_BIN, e));
        let _ = fs::remove_dir_all(&tmpdir);
        return Err(anyhow!("compose install write failed"));
    }
    if !compose_existed {
        ctx.record_created_path(DOCKER_COMPOSE_BIN);
    }
    let _ = fs::set_permissions(DOCKER_COMPOSE_BIN, fs::Permissions::from_mode(0o755));
    let _ = crate::sys::files::selinux_relabel(Path::new(DOCKER_COMPOSE_BIN));
    compose_ensure_cli_plugin(DOCKER_COMPOSE_BIN);
    let _ = fs::remove_dir_all(&tmpdir);
    ctx.compose_bin_effective = DOCKER_COMPOSE_BIN.into();
    let works = Command::new(DOCKER_COMPOSE_BIN)
        .arg("version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if works {
        ctx.log.ok(&format!(
            "Installed official Docker Compose {} to {} and /usr/libexec/docker/cli-plugins/docker-compose",
            tag, DOCKER_COMPOSE_BIN
        ));
    } else {
        ctx.log
            .warn("docker-compose binary was installed but 'docker-compose version' failed");
    }
    Ok(())
}

pub fn podman_compose_providers_toml(effective: &str) -> String {
    let mut paths: Vec<String> = Vec::new();
    for candidate in [
        effective,
        "/usr/local/bin/docker-compose",
        "/usr/bin/docker-compose",
    ] {
        if candidate.is_empty() {
            continue;
        }
        if !paths.iter().any(|p| p == candidate) {
            paths.push(candidate.to_string());
        }
    }
    let quoted: Vec<String> = paths.iter().map(|p| format!("\"{}\"", p)).collect();
    format!("[{}]", quoted.join(", "))
}

fn profile_script() -> &'static str {
    "# Managed by temper - point Docker-compatible CLI tools at the right Podman socket\nif [ \"$(id -u)\" -eq 0 ]; then\n    if [ -S /run/podman/podman.sock ]; then\n        export DOCKER_HOST=\"unix:///run/podman/podman.sock\"\n    fi\nelif [ -S \"/run/user/$(id -u)/podman/podman.sock\" ]; then\n    export DOCKER_HOST=\"unix:///run/user/$(id -u)/podman/podman.sock\"\nfi\n"
}

fn podman_configure_socket_and_user(ctx: &mut Ctx) -> Result<()> {
    let target = ctx.target_user().clone();
    let linger_user = if target.is_root {
        String::new()
    } else {
        target.name.clone()
    };
    if ctx.dry_run {
        ctx.log.info(&format!(
            "[dry-run] would enable podman.socket (system), configure linger and user podman.socket + podman-restart for {}, and create docker.sock compatibility",
            if linger_user.is_empty() {
                "<no target user>"
            } else {
                &linger_user
            }
        ));
        return Ok(());
    }
    if ctx.is_systemd() {
        let listed = Command::new("systemctl")
            .args(["list-unit-files", "--no-legend", "podman.socket"])
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.starts_with("podman.socket"))
            })
            .unwrap_or(false);
        if listed {
            if ctx
                .run_cmd(
                    "Enable and start podman.socket (system)",
                    &["systemctl", "enable", "--now", "podman.socket"],
                )
                .is_err()
            {
                ctx.log.warn("Could not enable podman.socket");
            }
        } else {
            ctx.log
                .warn("podman.socket unit not found; skipping system-wide socket");
        }
    } else {
        ctx.log
            .warn("systemd is not running; podman.socket not enabled");
    }

    if is_truthy(&ctx.settings.podman_linger)
        && !linger_user.is_empty()
        && user_exists(&linger_user)
    {
        if have("loginctl")
            && ctx
                .run_cmd(
                    &format!("Enable linger for {}", linger_user),
                    &["loginctl", "enable-linger", &linger_user],
                )
                .is_err()
        {
            ctx.log
                .warn(&format!("Could not enable linger for {}", linger_user));
        }
        if ctx.is_systemd() {
            let mut ok = false;
            for _ in 0..3 {
                let desc = format!(
                    "Enable user-level podman.socket + podman-restart for {}",
                    linger_user
                );
                if ctx
                    .run_as_target_user(
                        &desc,
                        &[
                            "systemctl",
                            "--user",
                            "enable",
                            "--now",
                            "podman.socket",
                            "podman-restart.service",
                        ],
                    )
                    .is_ok()
                {
                    ok = true;
                    break;
                }
                // podman-restart.service is missing on some versions; the
                // socket alone is still useful.
                if ctx
                    .run_as_target_user(
                        &desc,
                        &["systemctl", "--user", "enable", "--now", "podman.socket"],
                    )
                    .is_ok()
                {
                    ok = true;
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            if !ok {
                ctx.log.warn(&format!(
                    "Could not enable user-level podman.socket for {}; it will be enabled at next login",
                    linger_user
                ));
            }
        }
    } else if is_truthy(&ctx.settings.podman_linger) {
        ctx.log
            .debug("No target user available for rootless linger setup");
    }

    if is_truthy(&ctx.settings.podman_docker_socket) {
        let link = Path::new("/var/run/docker.sock");
        let is_symlink = fs::symlink_metadata(link)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if link.exists() && !is_symlink {
            ctx.log
                .warn("Existing non-symlink /var/run/docker.sock found; refusing to replace it");
        } else {
            ctx.write_config_file(
                "/etc/tmpfiles.d/temper-podman-docker.conf",
                0o644,
                "# Managed by temper - keep the Docker socket compatibility link after reboot\nL+ /run/docker.sock - - - - /run/podman/podman.sock\n",
            );
            if have("systemd-tmpfiles")
                && ctx
                    .run_cmd(
                        "Create /run/docker.sock compatibility link",
                        &[
                            "systemd-tmpfiles",
                            "--create",
                            "/etc/tmpfiles.d/temper-podman-docker.conf",
                        ],
                    )
                    .is_err()
            {
                ctx.log
                    .warn("Could not create /run/docker.sock now; it will be created at boot");
            }
        }
        ctx.write_config_file(
            "/etc/profile.d/99-temper-podman-docker.sh",
            0o644,
            profile_script(),
        );
    }
    Ok(())
}

fn podman_install_docker_compat(ctx: &mut Ctx) -> Result<()> {
    if !is_truthy(&ctx.settings.podman_docker_socket) {
        return Ok(());
    }
    if ctx.env.os_family == "debian" {
        if !pkg_is_installed(ctx, "podman-docker")
            && pm_install_no_recommends(ctx, &["podman-docker".to_string()]).is_err()
        {
            ctx.log.warn("Could not install podman-docker (optional)");
        }
    } else {
        let _ = pkg_install_optional(ctx, &["podman-docker".into()]);
    }
    ctx.write_config_file("/etc/containers/nodocker", 0o644, "");
    Ok(())
}

fn run_with_timeout(cmd: &mut Command, secs: u64) -> String {
    if have("timeout") {
        let program = cmd.get_program().to_string_lossy().to_string();
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let mut c = Command::new("timeout");
        c.arg(secs.to_string()).arg(program).args(args);
        c.output()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
            })
            .unwrap_or_default()
    } else {
        cmd.output()
            .map(|o| {
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                )
            })
            .unwrap_or_default()
    }
}

fn podman_compose_verify(ctx: &mut Ctx) {
    if !have("podman") {
        return;
    }
    let pver = Command::new("podman")
        .arg("--version")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .unwrap_or_default();
    let mut out = run_with_timeout(Command::new("podman").args(["compose", "-v"]), 20);
    if out.contains("Docker Compose version") {
        out = out
            .lines()
            .find(|l| l.contains("Docker Compose version"))
            .unwrap_or("")
            .to_string();
        let mut docker_note = String::new();
        if have("docker") {
            let docker_out = run_with_timeout(Command::new("docker").args(["compose", "-v"]), 20);
            if let Some(line) = docker_out
                .lines()
                .find(|l| l.contains("Docker Compose version"))
            {
                docker_note = format!(" | docker compose -v: {}", line);
            }
        }
        ctx.log.ok(&format!(
            "podman compose -v: {} ({}){}",
            out, pver, docker_note
        ));
        return;
    }
    let first = out.lines().next().unwrap_or("");
    ctx.log
        .warn(&format!("podman compose is not usable here: {}", first));
    let eff = if ctx.compose_bin_effective.is_empty() {
        DOCKER_COMPOSE_BIN
    } else {
        &ctx.compose_bin_effective
    };
    ctx.log.warn(&format!(
        "podman compose needs Podman 4.7+ (installed: {}). {} still works directly against the Podman socket, for example: DOCKER_HOST=unix:///run/podman/podman.sock docker-compose version",
        pver, eff
    ));
}

fn podman_configure_unprivileged_ports(ctx: &mut Ctx) -> Result<()> {
    let path = "/etc/sysctl.d/99-temper-podman-ports.conf";
    if is_truthy(&ctx.settings.podman_unprivileged_ports) {
        ctx.write_config_file(path, 0o644, podman_ports_sysctl());
        let _ = ctx.run_cmd(
            "Allow rootless containers to bind ports >= 80",
            &["sysctl", "-p", path],
        );
    } else {
        ctx.remove_file(path);
    }
    Ok(())
}

fn chown_path(path: &Path, uid: u32, gid: u32) {
    if let Ok(cpath) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) {
        unsafe {
            libc::chown(cpath.as_ptr(), uid, gid);
        }
    }
}

fn write_owned_user_config(
    ctx: &mut Ctx,
    user: &crate::containers::RootlessPodmanUser,
    rel_path: &str,
    mode: u32,
    content: &str,
) -> bool {
    let full = Path::new(&user.home).join(rel_path);
    let path_str = full.to_string_lossy().to_string();
    if ctx.dry_run {
        return ctx.write_config_file(&path_str, mode, content);
    }
    let existed_before = full.exists() || fs::symlink_metadata(&full).is_ok();
    let mut created_dirs = Vec::new();
    if let Some(parent) = full.parent() {
        let mut missing: Vec<std::path::PathBuf> = Vec::new();
        let mut cur = parent.to_path_buf();
        while !cur.exists() {
            missing.push(cur.clone());
            match cur.parent() {
                Some(p) if p != cur => cur = p.to_path_buf(),
                _ => break,
            }
        }
        if fs::create_dir_all(parent).is_ok() {
            created_dirs = missing.into_iter().rev().collect();
        }
    }
    let changed = ctx.write_config_file(&path_str, mode, content);
    for dir in &created_dirs {
        chown_path(dir, user.uid, user.gid);
        ctx.record_created_path(&dir.to_string_lossy());
    }
    if (changed || !existed_before) && full.exists() {
        chown_path(&full, user.uid, user.gid);
    }
    changed
}

fn podman_dropin_content(existing: Option<&str>, providers: &str, pasta: bool) -> String {
    let mut out = toml_section_merge(
        existing,
        "engine",
        &[
            ("compose_providers".into(), providers.to_string()),
            ("compose_warning_logs".into(), "false".into()),
        ],
    );
    if pasta {
        out = toml_section_merge(
            Some(&out),
            "network",
            &[("rootless_port_forwarder".into(), "\"pasta\"".into())],
        );
    }
    out
}

fn write_podman_scope_dropins(
    ctx: &mut Ctx,
    scope: &crate::containers::PodmanConfigScope,
    scope_user: Option<&crate::containers::RootlessPodmanUser>,
    providers: &str,
    pasta: bool,
    mirror: &str,
    insecure: bool,
) -> Result<()> {
    match scope {
        crate::containers::PodmanConfigScope::System => {
            let path = crate::containers::SYSTEM_PODMAN_DROPIN;
            let existing = fs::read_to_string(path).ok();
            let content = podman_dropin_content(existing.as_deref(), providers, pasta);
            ctx.write_config_file(path, 0o644, &content);
            let reg_path = crate::containers::SYSTEM_REGISTRIES_DROPIN;
            if mirror.trim().is_empty() {
                ctx.remove_file(reg_path);
            } else {
                ctx.write_config_file(reg_path, 0o644, &podman_registries_conf(mirror, insecure));
            }
            toml_top_set(
                ctx,
                "/etc/containers/registries.conf",
                "unqualified-search-registries",
                "[\"docker.io\"]",
            );
            toml_top_set(
                ctx,
                "/etc/containers/registries.conf",
                "short-name-mode",
                "\"disabled\"",
            );
        }
        crate::containers::PodmanConfigScope::User(name) => {
            let user = match scope_user {
                Some(user) => user.clone(),
                None => crate::containers::rootless_user_for_name(name)
                    .ok_or_else(|| anyhow!("unknown user '{}' for Podman config scope", name))?,
            };
            let home = Path::new(&user.home);
            let conf_path = scope.containers_dropin(home);
            let existing = fs::read_to_string(&conf_path).ok();
            let content = podman_dropin_content(existing.as_deref(), providers, pasta);
            write_owned_user_config(
                ctx,
                &user,
                ".config/containers/containers.conf.d/99-temper-podman.conf",
                0o644,
                &content,
            );
            if mirror.trim().is_empty() {
                let reg_path = scope.registries_dropin(home);
                ctx.remove_file(&reg_path.to_string_lossy());
            } else {
                write_owned_user_config(
                    ctx,
                    &user,
                    ".config/containers/registries.conf.d/99-temper-mirror.conf",
                    0o644,
                    &podman_registries_conf(mirror, insecure),
                );
            }
        }
    }
    Ok(())
}

fn restart_rootless_socket(
    ctx: &mut Ctx,
    user: &crate::containers::RootlessPodmanUser,
    reason: &str,
) {
    if !ctx.is_systemd() || !user.socket_active {
        return;
    }
    let unit_user = format!("{}@", user.name);
    let _ = ctx.run_cmd(
        &format!(
            "Restart rootless podman.socket for {} {}",
            user.name, reason
        ),
        &[
            "systemctl",
            "--user",
            "-M",
            &unit_user,
            "restart",
            "podman.socket",
        ],
    );
}

fn restart_podman_sockets(
    ctx: &mut Ctx,
    scope: &crate::containers::PodmanConfigScope,
    rootless_users: &[crate::containers::RootlessPodmanUser],
) {
    if !ctx.is_systemd() {
        return;
    }
    match scope {
        crate::containers::PodmanConfigScope::System => {
            if ctx.service_active("podman.socket") {
                let _ = ctx.run_cmd(
                    "Restart podman.socket to apply Podman configuration",
                    &["systemctl", "restart", "podman.socket"],
                );
            }
            for user in rootless_users {
                restart_rootless_socket(ctx, user, "to apply Podman configuration");
            }
        }
        crate::containers::PodmanConfigScope::User(name) => {
            if let Some(user) = rootless_users.iter().find(|u| &u.name == name).cloned() {
                restart_rootless_socket(ctx, &user, "to apply Podman configuration");
            } else if let Some(user) = crate::containers::rootless_user_for_name(name) {
                restart_rootless_socket(ctx, &user, "to apply Podman configuration");
            }
        }
    }
}

fn podman_configure(
    ctx: &mut Ctx,
    scope: Option<crate::containers::PodmanConfigScope>,
) -> Result<()> {
    podman_install_packages(ctx)?;
    podman_install_docker_compat(ctx)?;
    compose_install_binary(ctx)?;
    let providers = podman_compose_providers_toml(&ctx.compose_bin_effective);
    let mirror = ctx.settings.registry_mirror.clone();
    let insecure = is_truthy(&ctx.settings.registry_mirror_insecure);
    let pasta_available = have("pasta");
    let pasta = pasta_enabled(&ctx.settings, pasta_available);
    if ctx.settings.podman_pasta.trim().eq_ignore_ascii_case("yes") && !pasta_available {
        ctx.log.warn(
            "TEMPER_PODMAN_PASTA=yes but pasta is not installed; leaving the port forwarder at its default",
        );
    }
    let scope =
        scope.unwrap_or_else(|| crate::containers::default_podman_config_scope(ctx.target_user()));
    let rootless_users = crate::containers::discover_rootless_podman_users(&ctx.target_user().name);
    if matches!(scope, crate::containers::PodmanConfigScope::System) {
        for name in crate::containers::rootless_override_conflicts(&rootless_users) {
            ctx.log.warn(&format!(
                "WARN: rootless user '{}' has ~/.config/containers overrides that shadow /etc/containers; System scope changes may not apply to that user until its overrides are aligned",
                name
            ));
        }
    }
    let scope_user = match &scope {
        crate::containers::PodmanConfigScope::User(name) => rootless_users
            .iter()
            .find(|u| &u.name == name)
            .cloned()
            .or_else(|| crate::containers::rootless_user_for_name(name)),
        crate::containers::PodmanConfigScope::System => None,
    };
    ctx.log.debug(&format!(
        "Target Podman config dir: {}",
        ctx.target_config_dir().display()
    ));
    ctx.log
        .info(&format!("Podman config scope: {}", scope.label()));
    write_podman_scope_dropins(
        ctx,
        &scope,
        scope_user.as_ref(),
        &providers,
        pasta,
        &mirror,
        insecure,
    )?;
    podman_configure_unprivileged_ports(ctx)?;
    ctx.log.ok(&format!(
        "Configured Podman compose providers ({}), registry settings and rootless networking ({})",
        providers,
        scope.label()
    ));
    if podman_configure_socket_and_user(ctx).is_err() {
        ctx.log
            .warn("Some Podman socket/linger options failed; review the warnings above");
    }
    restart_podman_sockets(ctx, &scope, &rootless_users);
    if !ctx.dry_run {
        podman_compose_verify(ctx);
    }
    Ok(())
}

fn state_label(v: &str) -> &'static str {
    if is_truthy(v) {
        "ON"
    } else {
        "OFF"
    }
}

pub fn summary(settings: &Settings, compose_effective: &str) -> String {
    let rt = settings.container_runtime.to_ascii_lowercase();
    let mut out = format!("  Runtime: {}\n", rt);
    match rt.as_str() {
        "docker" => {
            out.push_str(&format!(
                "  Docker source: {} | log rotation json-file max-size={} max-file={}\n",
                settings.docker_repo, settings.docker_log_max_size, settings.docker_log_max_file
            ));
            out.push_str(&format!(
                "  live-restore={} userland-proxy={} add admin to docker group={}\n",
                settings.docker_live_restore,
                settings.docker_userland_proxy,
                state_label(&settings.docker_group)
            ));
        }
        "podman" => {
            out.push_str(&format!(
                "  Podman + official Docker Compose ({}), never podman-compose\n",
                settings.compose_version
            ));
            out.push_str(&format!(
                "  podman source: {} | compose source: {}\n",
                settings.podman_repo, settings.compose_source
            ));
            let eff = if compose_effective.is_empty() {
                DOCKER_COMPOSE_BIN
            } else {
                compose_effective
            };
            out.push_str(&format!(
                "  compose provider: {} | unqualified registries: docker.io\n",
                eff
            ));
            out.push_str(&format!(
                "  rootless linger: {} | docker.sock compatibility: {}\n",
                state_label(&settings.podman_linger),
                state_label(&settings.podman_docker_socket)
            ));
            out.push_str(&format!(
                "  registry mirror: {} | pasta: {} | unprivileged ports: {}\n",
                if settings.registry_mirror.trim().is_empty() {
                    "none"
                } else {
                    settings.registry_mirror.trim()
                },
                settings.podman_pasta,
                state_label(&settings.podman_unprivileged_ports)
            ));
        }
        _ => out.push_str("  No container runtime will be installed\n"),
    }
    out
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    run_with_scope(ctx, None)
}

pub fn run_with_scope(
    ctx: &mut Ctx,
    scope: Option<crate::containers::PodmanConfigScope>,
) -> Result<()> {
    match ctx.settings.container_runtime.to_ascii_lowercase().as_str() {
        "none" => {
            ctx.log
                .info("Container runtime 'none' - skipping container installation");
            Ok(())
        }
        "docker" => docker_configure(ctx),
        "podman" => podman_configure(ctx, scope),
        _ => {
            let raw = ctx.settings.container_runtime.clone();
            ctx.log.error(&format!(
                "Invalid TEMPER_CONTAINER_RUNTIME '{}' (none | docker | podman)",
                raw
            ));
            Err(anyhow!("invalid container runtime"))
        }
    }
}

fn unit_present_for_uninstall(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["list-unit-files", "--no-legend", unit])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.starts_with(unit))
        })
        .unwrap_or(false)
}

pub fn uninstall(ctx: &mut Ctx, purge_packages: bool) -> Result<()> {
    crate::uninstall::apply_manifest_revert_with(
        ctx,
        "containers",
        &["/usr/local/bin/docker-compose"],
    );
    for path in [
        "/etc/containers/nodocker",
        "/etc/containers/containers.conf.d/99-temper-podman.conf",
        "/etc/containers/registries.conf.d/99-temper-mirror.conf",
        "/etc/sysctl.d/99-temper-podman-ports.conf",
        "/etc/tmpfiles.d/temper-podman-docker.conf",
        "/etc/profile.d/99-temper-podman-docker.sh",
        "/usr/libexec/docker/cli-plugins/docker-compose",
    ] {
        crate::uninstall::purge_unmanifested(ctx, "containers", path);
    }
    if purge_packages {
        ctx.purge_file("/usr/local/bin/docker-compose");
        if ctx.is_systemd() {
            for unit in [
                "docker.service",
                "docker.socket",
                "podman.socket",
                "podman.service",
            ] {
                if unit_present_for_uninstall(unit) {
                    let _ = ctx.run_cmd(
                        &format!("Stop and disable {}", unit),
                        &["systemctl", "disable", "--now", unit],
                    );
                }
            }
        }
        if let Some(entry) = ctx.manifest_entry("containers") {
            if !entry.packages.is_empty() {
                crate::sys::pkg::pm_remove(ctx, &entry.packages)?;
            }
        }
    }
    if ctx.is_systemd() {
        let _ = ctx.run_cmd(
            "Reload systemd manager configuration",
            &["systemctl", "daemon-reload"],
        );
    }
    ctx.log.info("containers module reverted");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_version_matching() {
        assert!(!compose_binary_is_official("/bin/true"));
        let dir = std::env::temp_dir().join(format!("temper-test-compose-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let script = dir.join("docker-compose");
        let cases = [
            ("Docker Compose version v2.29.2", true),
            ("Docker Compose version 2.29.2", true),
            ("Docker Compose version v5.8.1", true),
            ("Docker Compose version v5.0.1", true),
            ("Docker Compose version 1.29.2", false),
        ];
        for (body, expected) in cases {
            fs::write(&script, format!("#!/bin/sh\necho '{}'\n", body)).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            // Executing a freshly written script can transiently fail under a
            // heavily parallel test run; retry before declaring a mismatch.
            let mut got = compose_binary_is_official(script.to_str().unwrap());
            for _ in 0..2 {
                if got == expected {
                    break;
                }
                got = compose_binary_is_official(script.to_str().unwrap());
            }
            assert_eq!(got, expected, "case {}", body);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn provider_toml_dedupes_paths() {
        assert_eq!(
            podman_compose_providers_toml("/usr/local/bin/docker-compose"),
            "[\"/usr/local/bin/docker-compose\", \"/usr/bin/docker-compose\"]"
        );
        assert_eq!(
            podman_compose_providers_toml(""),
            "[\"/usr/local/bin/docker-compose\", \"/usr/bin/docker-compose\"]"
        );
    }
    #[test]
    fn podman_registry_mirror_is_a_bare_host() {
        let text = podman_registries_conf("https://docker.arvancloud.ir/", false);
        assert!(text.contains("short-name-mode = \"disabled\""));
        assert!(text.contains("unqualified-search-registries = [\"docker.io\"]"));
        assert!(text.contains("location = \"docker.arvancloud.ir\""));
        assert!(!text.contains("https://"));
        assert!(text.contains("insecure = false"));
        assert!(
            podman_registries_conf("http://mirror.example.com:5000/", true)
                .contains("insecure = true")
        );
        assert_eq!(bare_registry_host("https://x/"), "x");
    }

    #[test]
    fn docker_mirror_url_defaults_to_https_and_merges() {
        assert_eq!(
            docker_registry_mirror_url("docker.arvancloud.ir"),
            "https://docker.arvancloud.ir"
        );
        assert_eq!(
            docker_registry_mirror_url("http://mirror.local/"),
            "http://mirror.local"
        );
        let mut root = serde_json::Map::new();
        root.insert("log-driver".into(), Value::String("json-file".into()));
        root.insert(
            "registry-mirrors".into(),
            Value::Array(vec![Value::String("https://keep.example".into())]),
        );
        merge_registry_mirrors(&mut root, "docker.arvancloud.ir");
        assert_eq!(root.get("log-driver").unwrap(), "json-file");
        let mirrors = root.get("registry-mirrors").unwrap().as_array().unwrap();
        assert_eq!(mirrors[0], "https://docker.arvancloud.ir");
        assert_eq!(mirrors[1], "https://keep.example");
    }

    #[test]
    fn pasta_and_unprivileged_ports_logic() {
        let mut settings = Settings::default();
        assert!(pasta_enabled(&settings, true));
        assert!(!pasta_enabled(&settings, false));
        settings.podman_pasta = "no".into();
        assert!(!pasta_enabled(&settings, true));
        settings.podman_pasta = "yes".into();
        assert!(pasta_enabled(&settings, true));
        assert_eq!(
            podman_ports_sysctl(),
            "net.ipv4.ip_unprivileged_port_start=80\n"
        );
    }
}
