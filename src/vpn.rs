// SPDX-License-Identifier: AGPL-3.0-or-later

//! WireGuard and generic VPN/tunnel monitoring plus peer CRUD. Private and
//! preshared keys are discarded during parsing and never stored in any struct.

use crate::audit;
use crate::sys::Ctx;
use anyhow::anyhow;
use anyhow::Result;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handshake {
    Online,
    Stale,
    Never,
}

impl Handshake {
    pub fn label(self) -> &'static str {
        match self {
            Handshake::Online => "ONLINE",
            Handshake::Stale => "STALE",
            Handshake::Never => "NEVER",
        }
    }
}

pub fn classify_handshake(epoch: u64, now: u64) -> Handshake {
    if epoch == 0 {
        Handshake::Never
    } else if now.saturating_sub(epoch) < 180 {
        Handshake::Online
    } else {
        Handshake::Stale
    }
}

pub fn handshake_age(epoch: u64, now: u64) -> String {
    if epoch == 0 {
        return "never".into();
    }
    let secs = now.saturating_sub(epoch);
    if secs < 60 {
        format!("{}s ago", secs)
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgPeer {
    pub public_key: String,
    pub endpoint: String,
    pub allowed_ips: String,
    pub latest_handshake: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub persistent_keepalive: String,
    pub handshake: Handshake,
    pub age: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WgInterface {
    pub name: String,
    pub public_key: String,
    pub listen_port: u16,
    pub peers: Vec<WgPeer>,
}

/// Parse `wg show all dump`. Interface rows have 5 columns, peer rows 9.
pub fn parse_wg_dump(text: &str, now: u64) -> Vec<WgInterface> {
    let mut out: Vec<WgInterface> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.len() {
            5 => {
                // iface, private_key, public_key, listen_port, fwmark
                out.push(WgInterface {
                    name: fields[0].to_string(),
                    public_key: fields[2].to_string(),
                    listen_port: fields[3].parse().unwrap_or(0),
                    peers: Vec::new(),
                });
            }
            9 => {
                // iface, public_key, preshared_key, endpoint, allowed_ips,
                // latest_handshake, rx_bytes, tx_bytes, persistent_keepalive
                if let Some(iface) = out.iter_mut().find(|i| i.name == fields[0]) {
                    let epoch: u64 = fields[5].parse().unwrap_or(0);
                    iface.peers.push(WgPeer {
                        public_key: fields[1].to_string(),
                        endpoint: fields[3].to_string(),
                        allowed_ips: fields[4].to_string(),
                        latest_handshake: epoch,
                        rx_bytes: fields[6].parse().unwrap_or(0),
                        tx_bytes: fields[7].parse().unwrap_or(0),
                        persistent_keepalive: fields[8].to_string(),
                        handshake: classify_handshake(epoch, now),
                        age: handshake_age(epoch, now),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TunnelIface {
    pub name: String,
    pub operstate: String,
    pub mtu: u64,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

/// Prefix match plus the kernel's `tun_flags` attribute, which catches
/// custom-named tunnels such as `throne-tun`.
pub fn is_tunnel(name: &str, has_tun_flags: bool) -> bool {
    has_tun_flags
        || [
            "wg",
            "tun",
            "tap",
            "tailscale",
            "ygg",
            "nebula",
            "zt",
            "utun",
            "sing",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// TUN/TAP devices often report `operstate=unknown`; the kernel flags still
/// carry IFF_UP (0x1), so fall back to those.
pub fn effective_operstate(operstate: &str, flags_hex: &str) -> String {
    let state = operstate.trim();
    if !state.eq_ignore_ascii_case("unknown") {
        return state.to_ascii_lowercase();
    }
    let flags = u64::from_str_radix(flags_hex.trim().trim_start_matches("0x"), 16).unwrap_or(0);
    if flags & 0x1 != 0 {
        "up".to_string()
    } else {
        "unknown".to_string()
    }
}

pub fn detect_tunnel_names(net_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(net_dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let tun_flags = net_dir.join(&name).join("tun_flags").exists();
        if is_tunnel(&name, tun_flags) {
            out.push(name);
        }
    }
    out.sort();
    out
}

fn read_trim(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn read_num(path: &Path) -> u64 {
    read_trim(path).parse().unwrap_or(0)
}

/// Parse `ip -o addr show` into per-interface IPv4/IPv6 lists.
pub fn parse_ip_addr(text: &str) -> BTreeMap<String, (Vec<String>, Vec<String>)> {
    let mut map: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let Some(iface) = cols.get(1) else { continue };
        let Some(family) = cols.get(2) else { continue };
        let Some(addr) = cols.get(3) else { continue };
        let entry = map
            .entry(iface.trim_end_matches(':').to_string())
            .or_default();
        match *family {
            "inet" => entry.0.push(addr.to_string()),
            "inet6" => entry.1.push(addr.to_string()),
            _ => {}
        }
    }
    map
}

fn run(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

fn run_capture(program: &str, args: &[&str], stdin_data: Option<&str>) -> Result<Vec<u8>> {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = Command::new(program);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("could not run {}: {}", program, e))?;
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            let mut payload = data.to_string();
            if !payload.ends_with('\n') {
                payload.push('\n');
            }
            stdin
                .write_all(payload.as_bytes())
                .map_err(|e| anyhow!("could not write to {}: {}", program, e))?;
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| anyhow!("could not wait for {}: {}", program, e))?;
    if !out.status.success() {
        return Err(anyhow!("{} failed", program));
    }
    Ok(out.stdout)
}

fn collect_tunnels() -> Vec<TunnelIface> {
    let names = detect_tunnel_names(Path::new("/sys/class/net"));
    let addrs = parse_ip_addr(&run("ip", &["-o", "addr", "show"]));
    names
        .into_iter()
        .map(|name| {
            let base = Path::new("/sys/class/net").join(&name);
            let (ipv4, ipv6) = addrs.get(&name).cloned().unwrap_or_default();
            TunnelIface {
                operstate: effective_operstate(
                    &read_trim(&base.join("operstate")),
                    &read_trim(&base.join("flags")),
                ),
                mtu: read_num(&base.join("mtu")),
                rx_bytes: read_num(&base.join("statistics/rx_bytes")),
                tx_bytes: read_num(&base.join("statistics/tx_bytes")),
                ipv4,
                ipv6,
                name,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VpnService {
    pub unit: String,
    pub active: String,
}

pub fn vpn_service_rows(text: &str) -> Vec<VpnService> {
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.is_empty() {
            continue;
        }
        let unit = cols[0];
        let interesting = unit.starts_with("wg-quick@")
            || unit.contains("openvpn")
            || unit.starts_with("tailscaled")
            || unit.starts_with("sing-box")
            || unit.starts_with("yggdrasil");
        if interesting {
            out.push(VpnService {
                unit: unit.to_string(),
                active: cols.get(2).unwrap_or(&"unknown").to_string(),
            });
        }
    }
    out.sort_by(|a, b| a.unit.cmp(&b.unit));
    out
}

#[derive(Debug, Clone, Default)]
pub struct VpnSnapshot {
    /// Cached `wg` presence so render never shells out.
    pub wg_installed: bool,
    pub wg: Vec<WgInterface>,
    /// `/etc/wireguard/*.conf` (stopped interfaces included).
    pub configs: Vec<WgInterfaceConfig>,
    /// `wg-quick@<iface>` boot state.
    pub boot_enabled: BTreeMap<String, bool>,
    pub tunnels: Vec<TunnelIface>,
    pub services: Vec<VpnService>,
    pub collected: String,
}

/// Derive a WireGuard public key from a private key without logging either.
fn wg_derive_pubkey(private_key: &str) -> Option<String> {
    let output = run_capture("wg", &["pubkey"], Some(private_key)).ok()?;
    let key = String::from_utf8_lossy(&output).trim().to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// Runs subprocesses and sysfs reads; the TUI calls it on a worker thread.
pub fn collect_snapshot() -> VpnSnapshot {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let wg_installed = crate::sys::cmd::have("wg");
    let wg = if wg_installed {
        parse_wg_dump(&run("wg", &["show", "all", "dump"]), now)
    } else {
        Vec::new()
    };
    let services = vpn_service_rows(&run(
        "systemctl",
        &["list-units", "--no-legend", "--no-pager", "--all"],
    ));
    let mut configs = Vec::new();
    let mut boot_enabled = BTreeMap::new();
    if let Ok(rd) = fs::read_dir("/etc/wireguard") {
        let mut files: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for file in files {
            if file.extension().and_then(|e| e.to_str()) != Some("conf") {
                continue;
            }
            let Some(name) = file.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Ok(text) = fs::read_to_string(&file) {
                configs.push(parse_wg_config(name, &text));
            }
            let enabled = Command::new("systemctl")
                .args(["is-enabled", &format!("wg-quick@{}", name)])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            boot_enabled.insert(name.to_string(), enabled);
        }
    }
    for cfg in &mut configs {
        if !cfg.public_key.is_empty() {
            continue;
        }
        if let Some(live) = wg.iter().find(|i| i.name == cfg.name) {
            if !live.public_key.is_empty() {
                cfg.public_key = live.public_key.clone();
            }
        }
        if cfg.public_key.is_empty() && !cfg.private_key.is_empty() && wg_installed {
            if let Some(public) = wg_derive_pubkey(&cfg.private_key) {
                cfg.public_key = public;
            }
        }
    }
    VpnSnapshot {
        wg_installed,
        wg,
        configs,
        boot_enabled,
        tunnels: collect_tunnels(),
        services,
        collected: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    }
}

pub fn valid_wg_iface(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 15
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

pub fn valid_wg_pubkey(key: &str) -> bool {
    let key = key.trim();
    key.len() == 44
        && key.ends_with('=')
        && key[..43]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

pub fn valid_allowed_ips(text: &str) -> bool {
    let mut any = false;
    for token in text.split(|c: char| c == ',' || c.is_whitespace()) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        any = true;
        if !crate::firewall::valid_ip_or_cidr(token) {
            return false;
        }
    }
    any
}

pub fn valid_endpoint(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return true;
    }
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) => (host.trim_matches(['[', ']']), port),
        None => return false,
    };
    if host.is_empty() || port.parse::<u16>().map(|p| p == 0).unwrap_or(true) {
        return false;
    }
    host.parse::<std::net::IpAddr>().is_ok()
        || (!host.starts_with('-')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
}

/// Parse `<iface> | <pubkey> | <allowed_ips> [| <endpoint>]`.
pub fn parse_peer_input(text: &str) -> Result<(String, String, String, Option<String>), String> {
    let parts: Vec<&str> = text.split('|').collect();
    if parts.len() < 3 || parts.len() > 4 {
        return Err("expected: <iface> | <pubkey> | <allowed_ips> [| <endpoint>]".into());
    }
    let iface = parts[0].trim();
    let pubkey = parts[1].trim();
    let allowed = parts[2].trim();
    if !valid_wg_iface(iface) {
        return Err(format!("invalid WireGuard interface '{}'", iface));
    }
    if !valid_wg_pubkey(pubkey) {
        return Err("invalid WireGuard public key (44-char base64 ending in '=')".into());
    }
    if !valid_allowed_ips(allowed) {
        return Err("invalid AllowedIPs (comma-separated IP/CIDR)".into());
    }
    let endpoint = parts
        .get(3)
        .map(|e| e.trim().to_string())
        .filter(|e| !e.is_empty());
    if let Some(ep) = &endpoint {
        if !valid_endpoint(ep) {
            return Err(format!("invalid endpoint '{}' (expected host:port)", ep));
        }
    }
    let normalized: Vec<String> = allowed
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect();
    Ok((
        iface.to_string(),
        pubkey.to_string(),
        normalized.join(","),
        endpoint,
    ))
}

fn audit_vpn(action: &str, target: &str, result: &Result<()>, dry_run: bool) {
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
    audit::append("vpn", action, target, result.is_ok(), detail);
}

fn wg_save(ctx: &mut Ctx, iface: &str) {
    if std::path::Path::new(&format!("/etc/wireguard/{}.conf", iface)).exists() {
        let _ = ctx.run_cmd(
            &format!("Persist WireGuard configuration for {}", iface),
            &["wg-quick", "save", iface],
        );
    }
}

pub fn wg_add_peer(
    ctx: &mut Ctx,
    iface: &str,
    pubkey: &str,
    allowed_ips: &str,
    endpoint: Option<&str>,
) -> Result<String> {
    if !valid_wg_iface(iface) {
        return Err(anyhow!("invalid WireGuard interface '{}'", iface));
    }
    if !valid_wg_pubkey(pubkey) {
        return Err(anyhow!("invalid WireGuard public key"));
    }
    if !valid_allowed_ips(allowed_ips) {
        return Err(anyhow!("invalid AllowedIPs"));
    }
    if let Some(ep) = endpoint {
        if !valid_endpoint(ep) {
            return Err(anyhow!("invalid endpoint '{}'", ep));
        }
    }
    let mut argv: Vec<String> = vec![
        "wg".into(),
        "set".into(),
        iface.to_string(),
        "peer".into(),
        pubkey.to_string(),
        "allowed-ips".into(),
        allowed_ips.to_string(),
    ];
    if let Some(ep) = endpoint {
        argv.push("endpoint".into());
        argv.push(ep.to_string());
    }
    let result = ctx
        .run_cmd(&format!("Add WireGuard peer to {}", iface), &argv)
        .map_err(|e| anyhow!(e.to_string()));
    audit_vpn("add-peer", iface, &result, ctx.dry_run);
    result?;
    if !ctx.dry_run {
        wg_save(ctx, iface);
    }
    Ok(format!("Added peer to {}", iface))
}

/// Guard bringing a WireGuard interface down when it carries the SSH session.
pub fn guard_wg_down(iface: &str, ssh_iface: Option<&str>) -> Result<()> {
    crate::netcfg::guard_interface_down(iface, ssh_iface)
}

pub fn wg_set_iface(ctx: &mut Ctx, iface: &str, up: bool) -> Result<String> {
    if !valid_wg_iface(iface) {
        return Err(anyhow!("invalid WireGuard interface '{}'", iface));
    }
    if !up {
        let ssh_iface = if ctx.dry_run {
            None
        } else {
            crate::sys::current_ssh_client_ip().and_then(|ip| crate::netcfg::ssh_interface(&ip))
        };
        guard_wg_down(iface, ssh_iface.as_deref())?;
    }
    let result = ctx
        .run_cmd(
            &format!(
                "{} WireGuard interface {}",
                if up { "Bring up" } else { "Bring down" },
                iface
            ),
            &["wg-quick", if up { "up" } else { "down" }, iface],
        )
        .map_err(|e| anyhow!(e.to_string()));
    audit_vpn(
        if up { "iface-up" } else { "iface-down" },
        iface,
        &result,
        ctx.dry_run,
    );
    result?;
    Ok(format!(
        "{} {}",
        if up { "Brought up" } else { "Brought down" },
        iface
    ))
}

/// Generate a WireGuard keypair on a worker thread. Only the public key is
/// ever returned to the UI; the private key is shown once and never logged.
pub fn wg_generate_keypair() -> Result<(String, String)> {
    use std::io::Write;
    use std::process::Stdio;
    let out = Command::new("wg")
        .arg("genkey")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow!("could not run wg genkey: {}", e))?;
    if !out.status.success() {
        return Err(anyhow!("wg genkey failed"));
    }
    let private = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if private.is_empty() {
        return Err(anyhow!("wg genkey returned no key"));
    }
    let mut child = Command::new("wg")
        .arg("pubkey")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| anyhow!("could not run wg pubkey: {}", e))?;
    if let Some(stdin) = child.stdin.as_mut() {
        let _ = writeln!(stdin, "{}", private);
    }
    let pub_out = child
        .wait_with_output()
        .map_err(|e| anyhow!("wg pubkey failed: {}", e))?;
    let public = String::from_utf8_lossy(&pub_out.stdout).trim().to_string();
    if public.is_empty() {
        return Err(anyhow!("wg pubkey returned no key"));
    }
    audit::append("vpn", "genkey", "-", true, "generated (secret omitted)");
    Ok((public, private))
}

/// Install WireGuard userspace tools. Honors `--dry-run`.
pub fn install_wireguard(ctx: &mut Ctx) -> Result<String> {
    crate::sys::pkg::pm_install(ctx, &["wireguard-tools".to_string()])?;
    audit::append(
        "vpn",
        "install",
        "wireguard-tools",
        true,
        if ctx.dry_run { "dry-run" } else { "installed" },
    );
    Ok(if ctx.dry_run {
        "[dry-run] would install wireguard-tools".into()
    } else {
        "wireguard-tools installed".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = "wg0\tPRIVATE_SECRET_KEY\tPUBLIC_IFACE_KEY\t51820\toff\nwg0\tPEER_PUBLIC_KEY\tPRESHARED_SECRET\t1.2.3.4:51820\t10.0.0.2/32, fd00::2/128\t1700000000\t1024\t2048\t25\nwg0\tOTHER_PEER\t(none)\t5.6.7.8:51820\t10.0.0.3/32\t0\t10\t20\toff\nwg1\tANOTHER_PRIVATE\tPUB2\t51821\toff\n";

    #[test]
    fn wg_dump_parses_and_never_stores_keys() {
        let parsed = parse_wg_dump(DUMP, 1_700_000_100);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].listen_port, 51820);
        assert_eq!(parsed[0].peers.len(), 2);
        assert_eq!(parsed[0].peers[0].endpoint, "1.2.3.4:51820");
        assert_eq!(parsed[0].peers[0].handshake, Handshake::Online);
        assert_eq!(parsed[0].peers[0].age, "1m ago");
        assert_eq!(parsed[0].peers[1].handshake, Handshake::Never);
        assert_eq!(parsed[0].peers[1].age, "never");
        let debug = format!("{:?}", parsed);
        assert!(!debug.contains("PRIVATE_SECRET_KEY"));
        assert!(!debug.contains("PRESHARED_SECRET"));
        assert!(!debug.contains("ANOTHER_PRIVATE"));
    }

    #[test]
    fn handshake_classification() {
        assert_eq!(classify_handshake(0, 1000), Handshake::Never);
        assert_eq!(classify_handshake(900, 1000), Handshake::Online);
        assert_eq!(classify_handshake(100, 1000), Handshake::Stale);
        assert_eq!(handshake_age(1000, 1000), "0s ago");
        assert_eq!(handshake_age(1000, 1060), "1m ago");
        assert_eq!(handshake_age(1000, 4000), "50m ago");
        assert_eq!(handshake_age(1000, 10_000), "2h ago");
        assert_eq!(handshake_age(0, 10_000), "never");
    }

    #[test]
    fn tunnel_matching_includes_tun_flags() {
        assert!(is_tunnel("wg0", false));
        assert!(is_tunnel("tailscale0", false));
        assert!(is_tunnel("throne-tun", true));
        assert!(!is_tunnel("eth0", false));
        assert!(!is_tunnel("docker0", false));
    }

    #[test]
    fn tun_operstate_uses_iff_up_flags() {
        assert_eq!(effective_operstate("unknown", "0x10d1"), "up");
        assert_eq!(effective_operstate("unknown", "0x1000"), "unknown");
        assert_eq!(effective_operstate("down", "0x1"), "down");
        assert_eq!(effective_operstate("Unknown", "0x1091"), "up");
        assert_eq!(effective_operstate("UP", "0x1000"), "up");
    }

    #[test]
    fn ip_addr_parsing_groups_families() {
        let text = "1: lo    inet 127.0.0.1/8 scope host lo\n1: lo    inet6 ::1/128 scope host lo\n2: wg0    inet 10.0.0.1/24 scope global wg0\n";
        let map = parse_ip_addr(text);
        assert_eq!(map.get("lo").unwrap().0, vec!["127.0.0.1/8"]);
        assert_eq!(map.get("lo").unwrap().1, vec!["::1/128"]);
        assert_eq!(map.get("wg0").unwrap().0, vec!["10.0.0.1/24"]);
    }

    #[test]
    fn wg_validators_and_peer_input_are_strict() {
        assert!(valid_wg_iface("wg0"));
        assert!(valid_wg_iface("my_vpn-1"));
        assert!(!valid_wg_iface(""));
        assert!(!valid_wg_iface("a".repeat(16).as_str()));
        assert!(!valid_wg_iface("wg0;rm"));
        let key = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";
        assert!(valid_wg_pubkey(key));
        assert!(!valid_wg_pubkey("short="));
        assert!(!valid_wg_pubkey(
            "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg"
        ));
        assert!(valid_allowed_ips("10.0.0.2/32, fd00::2/128"));
        assert!(valid_allowed_ips("10.0.0.0/24 192.168.1.5"));
        assert!(!valid_allowed_ips(""));
        assert!(!valid_allowed_ips("10.0.0.0/33"));
        assert!(!valid_allowed_ips("not-an-ip"));
        assert!(valid_endpoint(""));
        assert!(valid_endpoint("vpn.example.com:51820"));
        assert!(valid_endpoint("1.2.3.4:51820"));
        assert!(!valid_endpoint("1.2.3.4"));
        assert!(!valid_endpoint("host:0"));
        assert!(!valid_endpoint("host:70000"));
        let (iface, pk, ips, ep) =
            parse_peer_input("wg0 | xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg= | 10.0.0.2/32, fd00::2/128 | 1.2.3.4:51820")
                .unwrap();
        assert_eq!(iface, "wg0");
        assert_eq!(pk, "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=");
        assert_eq!(ips, "10.0.0.2/32,fd00::2/128");
        assert_eq!(ep.as_deref(), Some("1.2.3.4:51820"));
        assert!(parse_peer_input("wg0 | short | 10.0.0.2/32").is_err());
        assert!(
            parse_peer_input("wg0 | xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg= | bad").is_err()
        );
        assert!(parse_peer_input(
            "wg0 | xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg= | 10.0.0.2/32 | bad endpoint"
        )
        .is_err());
    }

    #[test]
    fn wg_actions_honor_dry_run_and_guard_ssh_iface() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let key = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";
        assert!(wg_add_peer(&mut ctx, "wg0", key, "10.0.0.2/32", Some("1.2.3.4:51820")).is_ok());
        assert!(wg_add_peer(&mut ctx, "bad iface", key, "10.0.0.2/32", None).is_err());
        assert!(wg_add_peer(&mut ctx, "wg0", "short", "10.0.0.2/32", None).is_err());
        assert!(wg_add_peer(&mut ctx, "wg0", key, "bad", None).is_err());
        assert!(wg_remove_peer(&mut ctx, "wg0", key).is_ok());
        assert!(wg_remove_peer(&mut ctx, "wg0", "short").is_err());
        assert!(wg_set_iface(&mut ctx, "wg-test", true).is_ok());
        assert!(wg_set_iface(&mut ctx, "bad iface", false).is_err());
        assert!(guard_wg_down("wg0", Some("wg0")).is_err());
        assert!(guard_wg_down("wg0", Some("eth0")).is_ok());
        assert!(guard_wg_down("lo", None).is_err());
    }

    #[test]
    fn vpn_services_are_filtered() {
        let text = "wg-quick@wg0.service loaded active exited WireGuard\nssh.service loaded active running OpenSSH\ntailscaled.service loaded active running Tailscale\n";
        let rows = vpn_service_rows(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].unit, "tailscaled.service");
        assert_eq!(rows[1].unit, "wg-quick@wg0.service");
    }
}

/// One `/etc/wireguard/<name>.conf` interface. Secret keys are only ever
/// rendered back into a 0600 file, never logged.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct WgInterfaceConfig {
    pub name: String,
    pub address: String,
    pub listen_port: String,
    pub private_key: String,
    pub public_key: String,
    pub dns: String,
    pub mtu: String,
    pub table: String,
    pub pre_up: String,
    pub post_up: String,
    pub pre_down: String,
    pub post_down: String,
    pub save_config: bool,
    pub peers: Vec<WgPeerConfig>,
    /// Comment lines kept verbatim so a rewrite does not drop operator notes.
    pub comments: Vec<String>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct WgPeerConfig {
    pub name: String,
    pub public_key: String,
    pub preshared_key: String,
    pub allowed_ips: String,
    pub endpoint: String,
    pub persistent_keepalive: String,
}

impl std::fmt::Debug for WgInterfaceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgInterfaceConfig")
            .field("name", &self.name)
            .field("address", &self.address)
            .field("listen_port", &self.listen_port)
            .field(
                "private_key",
                &if self.private_key.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("public_key", &self.public_key)
            .field("peers", &self.peers.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for WgPeerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgPeerConfig")
            .field("name", &self.name)
            .field("public_key", &self.public_key)
            .field(
                "preshared_key",
                &if self.preshared_key.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("allowed_ips", &self.allowed_ips)
            .field("endpoint", &self.endpoint)
            .finish()
    }
}

fn wg_kv(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

/// Parse a `wg-quick` interface file. Comments are collected, `# Name = x`
/// right above a `[Peer]` names it.
pub fn parse_wg_config(name: &str, text: &str) -> WgInterfaceConfig {
    let mut cfg = WgInterfaceConfig {
        name: name.to_string(),
        ..Default::default()
    };
    let mut in_peer = false;
    let mut pending_name = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            let comment = comment.trim();
            let name_directive = comment.strip_prefix("Name").filter(|rest| {
                rest.is_empty()
                    || rest.starts_with(char::is_whitespace)
                    || rest.starts_with(':')
                    || rest.starts_with('=')
            });
            if let Some(rest) = name_directive {
                let name = rest
                    .trim()
                    .trim_start_matches([':', '='])
                    .trim()
                    .to_string();
                if in_peer {
                    if let Some(peer) = cfg.peers.last_mut() {
                        if peer.public_key.is_empty() {
                            peer.name = name;
                        } else {
                            pending_name = name;
                        }
                    } else {
                        pending_name = name;
                    }
                } else {
                    pending_name = name;
                }
            } else if !in_peer {
                cfg.comments.push(format!("# {}", comment));
            }
            continue;
        }
        match line.to_ascii_lowercase().as_str() {
            "[interface]" => {
                in_peer = false;
                continue;
            }
            "[peer]" => {
                in_peer = true;
                cfg.peers.push(WgPeerConfig {
                    name: std::mem::take(&mut pending_name),
                    ..Default::default()
                });
                continue;
            }
            _ => {}
        }
        let Some((key, value)) = wg_kv(line) else {
            continue;
        };
        let key = key.to_ascii_lowercase();
        if in_peer {
            let Some(peer) = cfg.peers.last_mut() else {
                continue;
            };
            match key.as_str() {
                "publickey" => peer.public_key = value.to_string(),
                "presharedkey" => peer.preshared_key = value.to_string(),
                "allowedips" => peer.allowed_ips = value.to_string(),
                "endpoint" => peer.endpoint = value.to_string(),
                "persistentkeepalive" => peer.persistent_keepalive = value.to_string(),
                _ => {}
            }
        } else {
            match key.as_str() {
                "address" => cfg.address = value.to_string(),
                "listenport" => cfg.listen_port = value.to_string(),
                "privatekey" => cfg.private_key = value.to_string(),
                "publickey" => cfg.public_key = value.to_string(),
                "dns" => cfg.dns = value.to_string(),
                "mtu" => cfg.mtu = value.to_string(),
                "table" => cfg.table = value.to_string(),
                "preup" => cfg.pre_up = value.to_string(),
                "postup" => cfg.post_up = value.to_string(),
                "predown" => cfg.pre_down = value.to_string(),
                "postdown" => cfg.post_down = value.to_string(),
                "saveconfig" => cfg.save_config = value.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }
    cfg
}

/// Serialize back to a `wg-quick` file (`0600` when written).
pub fn render_wg_config(cfg: &WgInterfaceConfig) -> String {
    let mut out = String::new();
    for comment in &cfg.comments {
        out.push_str(comment);
        out.push('\n');
    }
    out.push_str("[Interface]\n");
    fn push_field(out: &mut String, key: &str, value: &str) {
        if !value.is_empty() {
            out.push_str(&format!("{} = {}\n", key, value));
        }
    }
    push_field(&mut out, "Address", &cfg.address);
    push_field(&mut out, "ListenPort", &cfg.listen_port);
    push_field(&mut out, "PrivateKey", &cfg.private_key);
    push_field(&mut out, "DNS", &cfg.dns);
    push_field(&mut out, "MTU", &cfg.mtu);
    push_field(&mut out, "Table", &cfg.table);
    push_field(&mut out, "PreUp", &cfg.pre_up);
    push_field(&mut out, "PostUp", &cfg.post_up);
    push_field(&mut out, "PreDown", &cfg.pre_down);
    push_field(&mut out, "PostDown", &cfg.post_down);
    if cfg.save_config {
        out.push_str("SaveConfig = true\n");
    }
    for peer in &cfg.peers {
        out.push_str("\n[Peer]\n");
        if !peer.name.is_empty() {
            out.push_str(&format!("# Name = {}\n", peer.name));
        }
        push_field(&mut out, "PublicKey", &peer.public_key);
        push_field(&mut out, "PresharedKey", &peer.preshared_key);
        push_field(&mut out, "AllowedIPs", &peer.allowed_ips);
        push_field(&mut out, "Endpoint", &peer.endpoint);
        push_field(&mut out, "PersistentKeepalive", &peer.persistent_keepalive);
    }
    out
}

/// Same as [`render_wg_config`] but never prints private or preshared keys.
pub fn render_wg_config_redacted(cfg: &WgInterfaceConfig) -> String {
    let mut copy = cfg.clone();
    if !copy.private_key.is_empty() {
        copy.private_key = "<redacted>".into();
    }
    for peer in &mut copy.peers {
        if !peer.preshared_key.is_empty() {
            peer.preshared_key = "<redacted>".into();
        }
    }
    render_wg_config(&copy)
}

fn wg_conf_path(iface: &str) -> std::path::PathBuf {
    std::path::PathBuf::from("/etc/wireguard").join(format!("{}.conf", iface))
}

fn ensure_wg_dir() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = Path::new("/etc/wireguard");
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn write_wg_conf(iface: &str, content: &str) -> Result<()> {
    ensure_wg_dir()?;
    let path = wg_conf_path(iface);
    crate::sys::files::write_atomic(&path, 0o600, content.as_bytes())?;
    Ok(())
}

fn is_wg_live(iface: &str) -> bool {
    Command::new("wg")
        .args(["show", iface])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Replace the live interface config from `/etc/wireguard/<iface>.conf` via
/// `wg-quick strip` and a 0600 temp file (never shell process substitution).
fn wg_sync_live(ctx: &mut Ctx, iface: &str) -> Result<()> {
    if ctx.dry_run {
        return ctx
            .run_cmd(
                &format!("Sync WireGuard configuration for {}", iface),
                &["wg", "syncconf", iface, "<staged-conf>"],
            )
            .map_err(|e| anyhow!(e.to_string()));
    }
    let out = Command::new("wg-quick")
        .args(["strip", iface])
        .output()
        .map_err(|e| anyhow!("could not run wg-quick strip {}: {}", iface, e))?;
    if !out.status.success() {
        return Err(anyhow!("wg-quick strip {} failed", iface));
    }
    fs::create_dir_all(&ctx.tmpdir)?;
    let tmp = ctx.tmpdir.join(format!("wg-sync-{}.conf", iface));
    crate::sys::files::write_atomic(&tmp, 0o600, &out.stdout)?;
    let tmp_s = tmp.to_string_lossy().to_string();
    let res = ctx.run_cmd(
        &format!("Sync WireGuard configuration for {}", iface),
        &["wg", "syncconf", iface, &tmp_s],
    );
    let _ = fs::remove_file(&tmp);
    res.map_err(|e| anyhow!(e.to_string()))
}

fn audit_result<T>(action: &str, target: &str, result: &Result<T>, dry_run: bool) {
    let normalized = match result {
        Ok(_) => Ok(()),
        Err(e) => Err(anyhow!(e.to_string())),
    };
    audit_vpn(action, target, &normalized, dry_run);
}

fn valid_dns_list(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return true;
    }
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|token| !token.is_empty())
        .all(|token| token.parse::<std::net::IpAddr>().is_ok())
}

fn valid_optional_port(text: &str) -> bool {
    let text = text.trim();
    text.is_empty()
        || text
            .parse::<u32>()
            .map(|port| (1..=65535).contains(&port))
            .unwrap_or(false)
}

fn valid_optional_mtu(text: &str) -> bool {
    let text = text.trim();
    text.is_empty()
        || text
            .parse::<u32>()
            .map(|mtu| (576..=65535).contains(&mtu))
            .unwrap_or(false)
}

fn valid_keepalive(text: &str) -> bool {
    let text = text.trim();
    text.is_empty() || text.eq_ignore_ascii_case("off") || text.parse::<u16>().is_ok()
}

pub(crate) fn validate_wg_peer(peer: &WgPeerConfig) -> Result<()> {
    if !valid_wg_pubkey(peer.public_key.trim()) {
        return Err(anyhow!("invalid WireGuard peer public key"));
    }
    if !peer.preshared_key.trim().is_empty() && !valid_wg_pubkey(peer.preshared_key.trim()) {
        return Err(anyhow!("invalid WireGuard preshared key"));
    }
    if !valid_allowed_ips(&peer.allowed_ips) {
        return Err(anyhow!("invalid AllowedIPs"));
    }
    if !valid_endpoint(&peer.endpoint) {
        return Err(anyhow!("invalid endpoint '{}'", peer.endpoint.trim()));
    }
    if !valid_keepalive(&peer.persistent_keepalive) {
        return Err(anyhow!(
            "invalid PersistentKeepalive (expected 'off' or 0..65535)"
        ));
    }
    Ok(())
}

pub(crate) fn validate_wg_iface_config(cfg: &WgInterfaceConfig) -> Result<()> {
    if !valid_wg_iface(&cfg.name) {
        return Err(anyhow!("invalid WireGuard interface '{}'", cfg.name));
    }
    let address = cfg.address.trim();
    if address.is_empty() || !valid_allowed_ips(address) {
        return Err(anyhow!("invalid WireGuard Address"));
    }
    if !valid_optional_port(&cfg.listen_port) {
        return Err(anyhow!("invalid ListenPort (expected 1..65535)"));
    }
    if !valid_optional_mtu(&cfg.mtu) {
        return Err(anyhow!("invalid MTU (expected 576..65535)"));
    }
    if !valid_dns_list(&cfg.dns) {
        return Err(anyhow!("invalid DNS (expected IP addresses)"));
    }
    let private_key = cfg.private_key.trim();
    if !private_key.is_empty() && !valid_wg_pubkey(private_key) {
        return Err(anyhow!("invalid WireGuard PrivateKey"));
    }
    Ok(())
}

/// Generate a WireGuard preshared key. The value is never logged.
pub fn wg_gen_psk() -> Result<String> {
    let out = run_capture("wg", &["genpsk"], None)?;
    let key = String::from_utf8_lossy(&out).trim().to_string();
    if key.is_empty() {
        return Err(anyhow!("wg genpsk returned no key"));
    }
    audit::append("vpn", "genpsk", "-", true, "generated (secret omitted)");
    Ok(key)
}

/// Write `/etc/wireguard/<name>.conf` atomically (0600) and optionally bring
/// it up or live-sync a running interface, plus enable boot startup.
pub fn wg_save_interface_config(
    ctx: &mut Ctx,
    cfg: &WgInterfaceConfig,
    start_now: bool,
    enable_boot: bool,
) -> Result<String> {
    let result = (|| -> Result<String> {
        validate_wg_iface_config(cfg)?;
        let mut effective = cfg.clone();
        if effective.private_key.trim().is_empty() && !ctx.dry_run {
            let (_public, private) = wg_generate_keypair()?;
            effective.private_key = private;
        }
        let relative = wg_conf_path(&effective.name);
        if !ctx.dry_run {
            write_wg_conf(&effective.name, &render_wg_config(&effective))?;
        }
        if start_now {
            if !ctx.dry_run && is_wg_live(&effective.name) {
                wg_sync_live(ctx, &effective.name)?;
            } else {
                ctx.run_cmd(
                    &format!("Bring up WireGuard interface {}", effective.name),
                    &["wg-quick", "up", &effective.name],
                )
                .map_err(|e| anyhow!(e.to_string()))?;
            }
        }
        if enable_boot {
            ctx.run_cmd(
                &format!("Enable wg-quick@{} at boot", effective.name),
                &[
                    "systemctl",
                    "enable",
                    &format!("wg-quick@{}", effective.name),
                ],
            )
            .map_err(|e| anyhow!(e.to_string()))?;
        }
        Ok(format!(
            "Saved WireGuard configuration {}",
            relative.display()
        ))
    })();
    audit_result("save-iface", &cfg.name, &result, ctx.dry_run);
    result
}

/// Delete a WireGuard interface: guard SSH/loopback first, bring down if up,
/// disable boot startup, and remove the config file.
pub fn wg_delete_interface(ctx: &mut Ctx, iface: &str) -> Result<String> {
    let result = (|| -> Result<String> {
        if !valid_wg_iface(iface) {
            return Err(anyhow!("invalid WireGuard interface '{}'", iface));
        }
        let ssh_iface = if ctx.dry_run {
            None
        } else {
            crate::sys::current_ssh_client_ip().and_then(|ip| crate::netcfg::ssh_interface(&ip))
        };
        guard_wg_down(iface, ssh_iface.as_deref())?;
        if !ctx.dry_run && is_wg_live(iface) {
            ctx.run_cmd(
                &format!("Bring down WireGuard interface {}", iface),
                &["wg-quick", "down", iface],
            )
            .map_err(|e| anyhow!(e.to_string()))?;
        }
        let _ = ctx.run_cmd(
            &format!("Disable wg-quick@{} at boot", iface),
            &["systemctl", "disable", &format!("wg-quick@{}", iface)],
        );
        if !ctx.dry_run {
            let path = wg_conf_path(iface);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(anyhow!("could not remove {}: {}", path.display(), e)),
            }
        }
        Ok(format!("Deleted WireGuard interface {}", iface))
    })();
    audit_result("delete-iface", iface, &result, ctx.dry_run);
    result
}

/// Enable or disable boot startup for a WireGuard interface.
pub fn wg_toggle_boot(ctx: &mut Ctx, iface: &str, enable: bool) -> Result<String> {
    let result = (|| -> Result<String> {
        if !valid_wg_iface(iface) {
            return Err(anyhow!("invalid WireGuard interface '{}'", iface));
        }
        ctx.run_cmd(
            &format!(
                "{} wg-quick@{} at boot",
                if enable { "Enable" } else { "Disable" },
                iface
            ),
            &[
                "systemctl",
                if enable { "enable" } else { "disable" },
                &format!("wg-quick@{}", iface),
            ],
        )
        .map_err(|e| anyhow!(e.to_string()))?;
        Ok(format!(
            "{} wg-quick@{} at boot",
            if enable { "Enabled" } else { "Disabled" },
            iface
        ))
    })();
    audit_result(
        if enable {
            "enable-boot"
        } else {
            "disable-boot"
        },
        iface,
        &result,
        ctx.dry_run,
    );
    result
}

/// Update or append a `[Peer]` in `/etc/wireguard/<iface>.conf`, or live-set
/// it through `wg set` when no `.conf` exists. Preshared keys only ever travel
/// through a 0600 temp file (never argv or logs).
pub fn wg_upsert_peer(
    ctx: &mut Ctx,
    iface: &str,
    original_pubkey: Option<&str>,
    peer: &WgPeerConfig,
) -> Result<String> {
    let result = (|| -> Result<String> {
        if !valid_wg_iface(iface) {
            return Err(anyhow!("invalid WireGuard interface '{}'", iface));
        }
        if let Some(original) = original_pubkey {
            if !original.trim().is_empty() && !valid_wg_pubkey(original.trim()) {
                return Err(anyhow!("invalid original WireGuard peer public key"));
            }
        }
        let mut incoming = peer.clone();
        incoming.name = incoming.name.trim().to_string();
        incoming.public_key = incoming.public_key.trim().to_string();
        incoming.preshared_key = incoming.preshared_key.trim().to_string();
        incoming.allowed_ips = incoming
            .allowed_ips
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|token| !token.is_empty())
            .collect::<Vec<_>>()
            .join(",");
        incoming.endpoint = incoming.endpoint.trim().to_string();
        incoming.persistent_keepalive = incoming.persistent_keepalive.trim().to_string();
        validate_wg_peer(&incoming)?;

        let path = wg_conf_path(iface);
        if path.exists() {
            let text = fs::read_to_string(&path)?;
            let mut cfg = parse_wg_config(iface, &text);
            let original = original_pubkey.map(str::trim).filter(|key| !key.is_empty());
            let target = original.unwrap_or(&incoming.public_key);
            let mut idx = cfg.peers.iter().position(|p| p.public_key == target);
            if idx.is_none() && original.is_some() {
                idx = cfg
                    .peers
                    .iter()
                    .position(|p| p.public_key == incoming.public_key);
            }
            if let Some(i) = idx {
                cfg.peers[i] = incoming.clone();
            } else {
                cfg.peers.push(incoming.clone());
            }
            if !ctx.dry_run {
                write_wg_conf(iface, &render_wg_config(&cfg))?;
            }
            if !ctx.dry_run && is_wg_live(iface) {
                wg_sync_live(ctx, iface)?;
            }
        } else {
            let live = !ctx.dry_run && is_wg_live(iface);
            if let Some(old) = original_pubkey.map(str::trim).filter(|old| !old.is_empty()) {
                if old != incoming.public_key && (live || ctx.dry_run) {
                    ctx.run_cmd(
                        &format!("Remove old WireGuard peer from {}", iface),
                        &["wg", "set", iface, "peer", old, "remove"],
                    )
                    .map_err(|e| anyhow!(e.to_string()))?;
                }
            }
            let mut argv: Vec<String> = vec![
                "wg".into(),
                "set".into(),
                iface.into(),
                "peer".into(),
                incoming.public_key.clone(),
                "allowed-ips".into(),
                incoming.allowed_ips.clone(),
            ];
            if !incoming.endpoint.is_empty() {
                argv.push("endpoint".into());
                argv.push(incoming.endpoint.clone());
            }
            if !incoming.persistent_keepalive.is_empty() {
                argv.push("persistent-keepalive".into());
                argv.push(incoming.persistent_keepalive.clone());
            }
            let psk_tmp = if !incoming.preshared_key.is_empty() {
                fs::create_dir_all(&ctx.tmpdir)?;
                let tmp = ctx.tmpdir.join(format!("wg-psk-{}.key", iface));
                if !ctx.dry_run {
                    crate::sys::files::write_atomic(
                        &tmp,
                        0o600,
                        format!("{}\n", incoming.preshared_key).as_bytes(),
                    )?;
                }
                argv.push("preshared-key".into());
                argv.push(tmp.to_string_lossy().to_string());
                Some(tmp)
            } else {
                None
            };
            let res = ctx.run_cmd(&format!("Configure WireGuard peer on {}", iface), &argv);
            if let Some(tmp) = psk_tmp {
                if !ctx.dry_run {
                    let _ = fs::remove_file(tmp);
                }
            }
            res.map_err(|e| anyhow!(e.to_string()))?;
        }
        Ok(format!("Saved WireGuard peer for {}", iface))
    })();
    audit_result("upsert-peer", iface, &result, ctx.dry_run);
    result
}

/// Remove a `[Peer]` from the config file if present and from the live
/// interface if it is running. Stopped interfaces succeed cleanly.
pub fn wg_remove_peer(ctx: &mut Ctx, iface: &str, pubkey: &str) -> Result<String> {
    let result = (|| -> Result<String> {
        if !valid_wg_iface(iface) {
            return Err(anyhow!("invalid WireGuard interface '{}'", iface));
        }
        if !valid_wg_pubkey(pubkey.trim()) {
            return Err(anyhow!("invalid WireGuard public key"));
        }
        let key = pubkey.trim();
        let path = wg_conf_path(iface);
        if path.exists() {
            let text = fs::read_to_string(&path)?;
            let mut cfg = parse_wg_config(iface, &text);
            let before = cfg.peers.len();
            cfg.peers.retain(|p| p.public_key != key);
            if cfg.peers.len() != before {
                if !ctx.dry_run {
                    write_wg_conf(iface, &render_wg_config(&cfg))?;
                }
                if !ctx.dry_run && is_wg_live(iface) {
                    wg_sync_live(ctx, iface)?;
                }
            }
        }
        if !ctx.dry_run && is_wg_live(iface) {
            ctx.run_cmd(
                &format!("Remove WireGuard peer from {}", iface),
                &["wg", "set", iface, "peer", key, "remove"],
            )
            .map_err(|e| anyhow!(e.to_string()))?;
        }
        Ok(format!("Removed peer from {}", iface))
    })();
    audit_result("remove-peer", iface, &result, ctx.dry_run);
    result
}

/// Render a portable client config for one peer of a server interface.
pub fn wg_render_client_config(
    iface: &WgInterfaceConfig,
    peer: &WgPeerConfig,
    client_privkey: &str,
    server_endpoint: &str,
) -> String {
    let mut out = String::from("[Interface]\n");
    let private = if client_privkey.trim().is_empty() {
        "<INSERT_CLIENT_PRIVATE_KEY>"
    } else {
        client_privkey.trim()
    };
    out.push_str(&format!("PrivateKey = {}\n", private));
    let address = if peer.allowed_ips.trim().is_empty() {
        iface.address.trim()
    } else {
        peer.allowed_ips.trim()
    };
    if !address.is_empty() {
        out.push_str(&format!("Address = {}\n", address));
    }
    if !iface.dns.trim().is_empty() {
        out.push_str(&format!("DNS = {}\n", iface.dns.trim()));
    }
    if !iface.mtu.trim().is_empty() {
        out.push_str(&format!("MTU = {}\n", iface.mtu.trim()));
    }
    out.push_str("\n[Peer]\n");
    if !iface.public_key.trim().is_empty() {
        out.push_str(&format!("PublicKey = {}\n", iface.public_key.trim()));
    }
    if !peer.preshared_key.trim().is_empty() {
        out.push_str(&format!("PresharedKey = {}\n", peer.preshared_key.trim()));
    }
    out.push_str(&format!("Endpoint = {}\n", server_endpoint.trim()));
    out.push_str("AllowedIPs = 0.0.0.0/0, ::/0\n");
    if !peer.persistent_keepalive.trim().is_empty() {
        out.push_str(&format!(
            "PersistentKeepalive = {}\n",
            peer.persistent_keepalive.trim()
        ));
    }
    out
}

#[cfg(test)]
mod wg_config_tests {
    use super::*;

    #[test]
    fn wg_config_round_trips_hooks_comments_and_psk() {
        let text = "\
# managed by hand
[Interface]
Address = 10.8.0.1/24, fd00::1/64
ListenPort = 51820
PrivateKey = server-private==
PostUp = iptables -A FORWARD -i %i -j ACCEPT
PostDown = iptables -D FORWARD -i %i -j ACCEPT

[Peer]
# Name = laptop
PublicKey = peer-public==
PresharedKey = shared-psk==
AllowedIPs = 10.8.0.2/32
Endpoint = vpn.example.com:51820
PersistentKeepalive = 25
";
        let cfg = parse_wg_config("wg0", text);
        assert_eq!(cfg.name, "wg0");
        assert!(cfg.address.contains("10.8.0.1/24"));
        assert_eq!(cfg.listen_port, "51820");
        assert!(cfg.post_up.contains("iptables"));
        assert_eq!(cfg.peers.len(), 1);
        assert_eq!(cfg.peers[0].name, "laptop");
        assert_eq!(cfg.peers[0].preshared_key, "shared-psk==");
        let rendered = render_wg_config(&cfg);
        assert!(rendered.contains("# managed by hand"), "{rendered}");
        assert!(
            rendered.contains("PresharedKey = shared-psk=="),
            "{rendered}"
        );
        assert!(rendered.contains("PostDown = iptables"), "{rendered}");
        let reparsed = parse_wg_config("wg0", &rendered);
        assert_eq!(reparsed, cfg);
    }

    #[test]
    fn wg_config_peer_names_parse_per_peer() {
        let text = "\
[Interface]
Address = 10.8.0.1/24
PrivateKey = server-key

[Peer]
# Name = first
PublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=
AllowedIPs = 10.8.0.2/32

[Peer]
# Name = second
PublicKey = yTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=
AllowedIPs = 10.8.0.3/32
";
        let cfg = parse_wg_config("wg0", text);
        assert_eq!(cfg.peers.len(), 2);
        assert_eq!(cfg.peers[0].name, "first");
        assert_eq!(cfg.peers[1].name, "second");
    }

    #[test]
    fn wg_config_redacted_render_hides_secrets() {
        let cfg = parse_wg_config(
            "wg0",
            "[Interface]\nPrivateKey = super-secret-private\nAddress = 10.8.0.1/24\n[Peer]\nPublicKey = peer-public\nPresharedKey = super-secret-psk\nAllowedIPs = 10.8.0.2/32\n",
        );
        let rendered = render_wg_config_redacted(&cfg);
        assert!(!rendered.contains("super-secret-private"), "{rendered}");
        assert!(!rendered.contains("super-secret-psk"), "{rendered}");
        assert!(rendered.contains("PrivateKey = <redacted>"), "{rendered}");
        assert!(rendered.contains("PresharedKey = <redacted>"), "{rendered}");
        assert!(rendered.contains("AllowedIPs = 10.8.0.2/32"), "{rendered}");
    }

    #[test]
    fn wg_client_config_renders_expected_fields() {
        let iface = parse_wg_config(
            "wg0",
            "[Interface]\nAddress = 10.8.0.1/24\nPrivateKey = server-key\nPublicKey = server-public\nDNS = 1.1.1.1\nMTU = 1420\n[Peer]\nPublicKey = peer-public\nPresharedKey = shared-psk\nAllowedIPs = 10.8.0.2/32\nPersistentKeepalive = 25\n",
        );
        let peer = iface.peers[0].clone();
        let out = wg_render_client_config(&iface, &peer, "client-private", "vpn.example.com:51820");
        assert!(out.contains("[Interface]"), "{out}");
        assert!(out.contains("PrivateKey = client-private"), "{out}");
        assert!(out.contains("Address = 10.8.0.2/32"), "{out}");
        assert!(out.contains("DNS = 1.1.1.1"), "{out}");
        assert!(out.contains("MTU = 1420"), "{out}");
        assert!(out.contains("[Peer]"), "{out}");
        assert!(out.contains("PublicKey = server-public"), "{out}");
        assert!(out.contains("PresharedKey = shared-psk"), "{out}");
        assert!(out.contains("Endpoint = vpn.example.com:51820"), "{out}");
        assert!(out.contains("AllowedIPs = 0.0.0.0/0, ::/0"), "{out}");
        assert!(out.contains("PersistentKeepalive = 25"), "{out}");
        assert!(!out.contains("server-key"), "{out}");
        let placeholder = wg_render_client_config(&iface, &peer, "", "1.2.3.4:51820");
        assert!(
            placeholder.contains("PrivateKey = <INSERT_CLIENT_PRIVATE_KEY>"),
            "{placeholder}"
        );
    }

    #[test]
    fn wg_ops_dry_run_and_validation() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let peer = WgPeerConfig {
            name: "laptop".into(),
            public_key: "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=".into(),
            preshared_key: "".into(),
            allowed_ips: "10.8.0.2/32".into(),
            endpoint: "vpn.example.com:51820".into(),
            persistent_keepalive: "25".into(),
        };
        let cfg = WgInterfaceConfig {
            name: "wg-test0".into(),
            address: "10.8.0.1/24".into(),
            listen_port: "51820".into(),
            private_key: "".into(),
            public_key: "".into(),
            dns: "1.1.1.1".into(),
            mtu: "1420".into(),
            table: "auto".into(),
            ..Default::default()
        };
        assert!(wg_save_interface_config(&mut ctx, &cfg, true, true).is_ok());
        assert!(!std::path::Path::new("/etc/wireguard/wg-test0.conf").exists());
        let mut bad_cfg = cfg.clone();
        bad_cfg.address = "not-an-address".into();
        assert!(wg_save_interface_config(&mut ctx, &bad_cfg, false, false).is_err());
        let mut bad_name = cfg.clone();
        bad_name.name = "bad;name".into();
        assert!(wg_save_interface_config(&mut ctx, &bad_name, false, false).is_err());
        assert!(wg_delete_interface(&mut ctx, "wg-test0").is_ok());
        assert!(wg_delete_interface(&mut ctx, "bad iface").is_err());
        assert!(wg_toggle_boot(&mut ctx, "wg-test0", true).is_ok());
        assert!(wg_toggle_boot(&mut ctx, "wg-test0", false).is_ok());
        assert!(wg_toggle_boot(&mut ctx, "bad iface", true).is_err());
        assert!(wg_upsert_peer(&mut ctx, "wg-test0", None, &peer).is_ok());
        assert!(wg_upsert_peer(&mut ctx, "wg-test0", None, &WgPeerConfig::default()).is_err());
        assert!(wg_upsert_peer(&mut ctx, "bad iface", None, &peer).is_err());
        assert!(wg_remove_peer(
            &mut ctx,
            "wg-test0",
            "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg="
        )
        .is_ok());
        assert!(wg_remove_peer(&mut ctx, "wg-test0", "short").is_err());
        assert!(wg_remove_peer(
            &mut ctx,
            "bad iface",
            "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg="
        )
        .is_err());
    }

    #[test]
    fn wg_delete_refuses_loopback_and_dry_run_logs_no_secrets() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        let err = wg_delete_interface(&mut ctx, "lo")
            .expect_err("loopback must never be deleted")
            .to_string();
        assert!(err.contains("loopback"), "{err}");
        let private_key = format!("{}=", "P".repeat(43));
        let psk = format!("{}=", "S".repeat(43));
        let cfg = WgInterfaceConfig {
            name: "wg-secret0".into(),
            address: "10.8.0.1/24".into(),
            listen_port: "51820".into(),
            private_key: private_key.clone(),
            ..Default::default()
        };
        assert!(wg_save_interface_config(&mut ctx, &cfg, true, true).is_ok());
        let peer = WgPeerConfig {
            name: "laptop".into(),
            public_key: format!("{}=", "K".repeat(43)),
            preshared_key: psk.clone(),
            allowed_ips: "10.8.0.2/32".into(),
            endpoint: "vpn.example.com:51820".into(),
            persistent_keepalive: "25".into(),
        };
        assert!(wg_upsert_peer(&mut ctx, &cfg.name, None, &peer).is_ok());
        assert!(wg_remove_peer(&mut ctx, &cfg.name, &peer.public_key).is_ok());
        let log_path = ctx
            .log_file_path()
            .expect("dry-run logger should write a log file");
        let logged = std::fs::read_to_string(&log_path).unwrap_or_default();
        assert!(logged.contains("[dry-run]"), "{logged}");
        assert!(!logged.contains(&private_key), "{logged}");
        assert!(!logged.contains(&psk), "{logged}");
        assert!(!logged.contains("PrivateKey"), "{logged}");
        assert!(!logged.contains("PresharedKey"), "{logged}");
    }

    #[test]
    fn wg_config_debug_redacts_secrets() {
        let cfg = parse_wg_config(
            "wg0",
            "[Interface]\nPrivateKey = super-secret\n[Peer]\nPresharedKey = psk-secret\n",
        );
        let debug = format!("{:?} {:?}", cfg, cfg.peers[0]);
        assert!(!debug.contains("super-secret"), "{debug}");
        assert!(!debug.contains("psk-secret"), "{debug}");
        assert!(debug.contains("<redacted>"), "{debug}");
    }
}
