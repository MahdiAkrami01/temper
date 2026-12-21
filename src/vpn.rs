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
    pub tunnels: Vec<TunnelIface>,
    pub services: Vec<VpnService>,
    pub collected: String,
}

/// Runs subprocesses and sysfs reads; the TUI calls it on a worker thread.
pub fn collect_snapshot() -> VpnSnapshot {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let wg = if crate::sys::cmd::have("wg") {
        parse_wg_dump(&run("wg", &["show", "all", "dump"]), now)
    } else {
        Vec::new()
    };
    let services = vpn_service_rows(&run(
        "systemctl",
        &["list-units", "--no-legend", "--no-pager", "--all"],
    ));
    VpnSnapshot {
        wg_installed: crate::sys::cmd::have("wg"),
        wg,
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

pub fn wg_remove_peer(ctx: &mut Ctx, iface: &str, pubkey: &str) -> Result<String> {
    if !valid_wg_iface(iface) {
        return Err(anyhow!("invalid WireGuard interface '{}'", iface));
    }
    if !valid_wg_pubkey(pubkey) {
        return Err(anyhow!("invalid WireGuard public key"));
    }
    let result = ctx
        .run_cmd(
            &format!("Remove WireGuard peer from {}", iface),
            &["wg", "set", iface, "peer", pubkey, "remove"],
        )
        .map_err(|e| anyhow!(e.to_string()));
    audit_vpn("remove-peer", iface, &result, ctx.dry_run);
    result?;
    if !ctx.dry_run {
        wg_save(ctx, iface);
    }
    Ok(format!("Removed peer from {}", iface))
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
        let ssh_iface =
            crate::sys::current_ssh_client_ip().and_then(|ip| crate::netcfg::ssh_interface(&ip));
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
