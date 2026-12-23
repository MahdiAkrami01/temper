// SPDX-License-Identifier: AGPL-3.0-or-later

//! Network interface CRUD backend for `NETWORK > Interfaces`
//! (`Interfaces | Routes | ARP`): route/neighbour parsing, strict validators,
//! anti-lockout guards and guarded `ip` actions (dry-run + audit).

use crate::audit;
use crate::sys::{current_ssh_client_ip, Ctx};
use anyhow::{anyhow, Result};
use std::net::IpAddr;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RouteRow {
    pub dest: String,
    pub via: String,
    pub dev: String,
    pub proto: String,
    pub metric: String,
    pub raw: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArpRow {
    pub ip: String,
    pub dev: String,
    pub lladdr: String,
    pub state: String,
}

const ROUTE_TYPE_WORDS: &[&str] = &[
    "local",
    "broadcast",
    "unreachable",
    "multicast",
    "blackhole",
    "prohibit",
    "throw",
    "anycast",
];

/// Parse `ip route show` / `ip -6 route show` lines.
pub fn parse_routes(text: &str) -> Vec<RouteRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let (dest_idx, dest) = if ROUTE_TYPE_WORDS.contains(&tokens[0]) && tokens.len() > 1 {
            (1usize, tokens[1].to_string())
        } else if tokens[0] == "default" {
            (0usize, "default".to_string())
        } else {
            (0usize, tokens[0].to_string())
        };
        if dest_idx + 1 > tokens.len() {
            continue;
        }
        let mut row = RouteRow {
            dest,
            raw: line.to_string(),
            ..RouteRow::default()
        };
        let mut i = dest_idx + 1;
        while i < tokens.len() {
            match tokens[i] {
                "via" => {
                    row.via = tokens.get(i + 1).unwrap_or(&"").to_string();
                    i += 2;
                }
                "dev" => {
                    row.dev = tokens.get(i + 1).unwrap_or(&"").to_string();
                    i += 2;
                }
                "proto" => {
                    row.proto = tokens.get(i + 1).unwrap_or(&"").to_string();
                    i += 2;
                }
                "metric" => {
                    row.metric = tokens.get(i + 1).unwrap_or(&"").to_string();
                    i += 2;
                }
                _ => i += 1,
            }
        }
        out.push(row);
    }
    out
}

/// Parse `ip neigh show` lines.
pub fn parse_arp(text: &str) -> Vec<ArpRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let ip = tokens[0];
        if ip.parse::<IpAddr>().is_err() {
            continue;
        }
        let mut row = ArpRow {
            ip: ip.to_string(),
            state: tokens.last().unwrap_or(&"").to_string(),
            ..ArpRow::default()
        };
        let mut i = 1;
        while i < tokens.len() {
            match tokens[i] {
                "dev" => {
                    row.dev = tokens.get(i + 1).unwrap_or(&"").to_string();
                    i += 2;
                }
                "lladdr" => {
                    row.lladdr = tokens.get(i + 1).unwrap_or(&"").to_string();
                    i += 2;
                }
                _ => i += 1,
            }
        }
        out.push(row);
    }
    out
}

pub fn parse_route_get_dev(text: &str) -> Option<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let pos = tokens.iter().position(|t| *t == "dev")?;
    tokens.get(pos + 1).map(|s| s.to_string())
}

pub fn valid_iface(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 15
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '@' | '-'))
}

pub fn parse_cidr(text: &str) -> Option<(IpAddr, u8)> {
    let (ip, prefix) = text.trim().split_once('/')?;
    let ip: IpAddr = ip.parse().ok()?;
    let prefix: u8 = prefix.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    (prefix <= max).then_some((ip, prefix))
}

pub fn valid_cidr(text: &str) -> bool {
    parse_cidr(text).is_some()
}

pub fn valid_ip(text: &str) -> bool {
    text.trim().parse::<IpAddr>().is_ok()
}

/// Validate `<dest_cidr> via <gw_ip> [dev <iface>]`.
pub fn parse_route_spec(spec: &str) -> Result<(String, String, Option<String>), String> {
    let tokens: Vec<&str> = spec.split_whitespace().collect();
    if tokens.len() < 3 {
        return Err("expected: <dest_cidr> via <gateway_ip> [dev <iface>]".into());
    }
    let dest = tokens[0];
    if dest != "default" && !valid_cidr(dest) {
        return Err(format!(
            "invalid destination '{}' (use a CIDR or default)",
            dest
        ));
    }
    if tokens[1] != "via" {
        return Err("missing 'via <gateway_ip>'".into());
    }
    let gw = tokens[2];
    if !valid_ip(gw) {
        return Err(format!("invalid gateway '{}'", gw));
    }
    let mut dev = None;
    if tokens.len() > 3 {
        if tokens[3] != "dev" || tokens.len() != 5 || !valid_iface(tokens[4]) {
            return Err("expected optional 'dev <iface>' with a valid interface".into());
        }
        dev = Some(tokens[4].to_string());
    }
    Ok((dest.to_string(), gw.to_string(), dev))
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

/// Interface carrying a remote address, derived from `ip route get`.
pub fn ssh_interface(ssh_ip: &str) -> Option<String> {
    if !valid_ip(ssh_ip) {
        return None;
    }
    run("ip", &["route", "get", ssh_ip]).and_then(|t| parse_route_get_dev(&t))
}

/// Hard-refuse bringing down `lo` or the interface carrying the SSH session.
pub fn guard_interface_down(iface: &str, ssh_iface: Option<&str>) -> Result<()> {
    let iface = iface.trim();
    if iface == "lo" {
        return Err(anyhow!("refusing to bring down the loopback interface"));
    }
    if let Some(ssh) = ssh_iface {
        if iface == ssh.trim() {
            return Err(anyhow!(
                "refusing to bring down '{}': it carries your SSH session",
                iface
            ));
        }
    }
    Ok(())
}

/// Refuse deleting loopback addresses or the sole address carrying SSH.
pub fn guard_ip_delete(
    cidr: &str,
    ssh_client_ip: Option<&str>,
    local_ips: &[String],
) -> Result<()> {
    let (ip, _) =
        parse_cidr(cidr).ok_or_else(|| anyhow!("'{}' is not a valid address/prefix", cidr))?;
    if ip.is_loopback() {
        return Err(anyhow!("refusing to delete the loopback address {}", ip));
    }
    if let Some(client) = ssh_client_ip {
        if let Ok(client) = client.parse::<IpAddr>() {
            if ip == client {
                let others = local_ips
                    .iter()
                    .filter_map(|raw| parse_cidr(raw).map(|(ip, _)| ip))
                    .filter(|ip| !ip.is_loopback() && *ip != client)
                    .count();
                if others == 0 {
                    return Err(anyhow!(
                        "refusing to delete {}: it is the only address carrying your SSH session",
                        ip
                    ));
                }
            }
        }
    }
    Ok(())
}

pub fn guard_route_delete_with(route: &RouteRow, ssh_client_ip: Option<&str>) -> Result<()> {
    if route.dest == "default" && ssh_client_ip.is_some() {
        return Err(anyhow!(
            "refusing to delete the default route while connected over SSH"
        ));
    }
    Ok(())
}

pub fn guard_route_delete(route: &RouteRow) -> Result<()> {
    guard_route_delete_with(route, current_ssh_client_ip().as_deref())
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
    audit::append("netcfg", action, target, result.is_ok(), detail);
}

fn net_action(ctx: &mut Ctx, action: &str, target: &str, argv: &[String]) -> Result<String> {
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let result = ctx
        .run_cmd(&format!("{} {}", action, target), &refs)
        .map_err(|e| anyhow!(e.to_string()));
    record(action, target, &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        format!("[dry-run] would run: {}", argv.join(" "))
    } else {
        format!("{} ok: {}", action, target)
    })
}

pub fn set_link_state(ctx: &mut Ctx, iface: &str, up: bool) -> Result<String> {
    if !valid_iface(iface) {
        return Err(anyhow!("invalid interface '{}'", iface));
    }
    if !up {
        let ssh_iface = if ctx.dry_run {
            None
        } else {
            current_ssh_client_ip().and_then(|ip| ssh_interface(&ip))
        };
        guard_interface_down(iface, ssh_iface.as_deref())?;
    }
    let argv = vec![
        "ip".to_string(),
        "link".to_string(),
        "set".to_string(),
        iface.to_string(),
        if up { "up" } else { "down" }.to_string(),
    ];
    net_action(ctx, if up { "link-up" } else { "link-down" }, iface, &argv)
}

pub fn add_ip(ctx: &mut Ctx, iface: &str, cidr: &str) -> Result<String> {
    if !valid_iface(iface) {
        return Err(anyhow!("invalid interface '{}'", iface));
    }
    if !valid_cidr(cidr) {
        return Err(anyhow!("invalid address '{}' (expected ip/prefix)", cidr));
    }
    let argv = vec![
        "ip".to_string(),
        "addr".to_string(),
        "add".to_string(),
        cidr.to_string(),
        "dev".to_string(),
        iface.to_string(),
    ];
    net_action(ctx, "addr-add", &format!("{} {}", cidr, iface), &argv)
}

fn local_ips() -> Vec<String> {
    run("ip", &["-o", "addr", "show"])
        .map(|text| {
            text.lines()
                .filter_map(|line| line.split_whitespace().nth(3))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn del_ip(ctx: &mut Ctx, iface: &str, cidr: &str) -> Result<String> {
    if !valid_iface(iface) {
        return Err(anyhow!("invalid interface '{}'", iface));
    }
    let client = current_ssh_client_ip();
    let local = if ctx.dry_run { Vec::new() } else { local_ips() };
    guard_ip_delete(cidr, client.as_deref(), &local)?;
    let argv = vec![
        "ip".to_string(),
        "addr".to_string(),
        "del".to_string(),
        cidr.to_string(),
        "dev".to_string(),
        iface.to_string(),
    ];
    net_action(ctx, "addr-del", &format!("{} {}", cidr, iface), &argv)
}

pub fn add_route(ctx: &mut Ctx, spec: &str) -> Result<String> {
    let (dest, gw, dev) = parse_route_spec(spec).map_err(|e| anyhow!(e))?;
    let mut argv = vec![
        "ip".to_string(),
        "route".to_string(),
        "add".to_string(),
        dest.clone(),
        "via".to_string(),
        gw.clone(),
    ];
    if let Some(dev) = &dev {
        argv.push("dev".to_string());
        argv.push(dev.clone());
    }
    net_action(ctx, "route-add", &dest, &argv)
}

pub fn del_route(ctx: &mut Ctx, route: &RouteRow) -> Result<String> {
    if route.raw.trim().is_empty() {
        return Err(anyhow!("no route selected"));
    }
    guard_route_delete(route)?;
    let mut argv = vec!["ip".to_string(), "route".to_string(), "del".to_string()];
    argv.extend(route.raw.split_whitespace().map(str::to_string));
    net_action(ctx, "route-del", &route.dest, &argv)
}

pub fn flush_stale_arp(ctx: &mut Ctx) -> Result<String> {
    let argv = vec![
        "ip".to_string(),
        "neigh".to_string(),
        "flush".to_string(),
        "nud".to_string(),
        "stale".to_string(),
    ];
    net_action(ctx, "arp-flush", "stale", &argv)
}

/// Collect IPv4 + IPv6 routes. Runs subprocesses: call on a worker thread.
pub fn collect_routes() -> Vec<RouteRow> {
    let mut out = Vec::new();
    if let Some(text) = run("ip", &["route", "show"]) {
        out.extend(parse_routes(&text));
    }
    if let Some(text) = run("ip", &["-6", "route", "show"]) {
        out.extend(parse_routes(&text));
    }
    out
}

/// Collect neighbour/ARP entries. Runs subprocesses: call on a worker thread.
pub fn collect_arp() -> Vec<ArpRow> {
    run("ip", &["neigh", "show"])
        .map(|t| parse_arp(&t))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_parse_v4_v6_and_type_words() {
        let text = "\
default via 192.168.1.1 dev eth0 proto dhcp src 192.168.1.5 metric 100
192.168.1.0/24 dev eth0 proto kernel scope link src 192.168.1.5 metric 100
10.0.0.0/8 via 10.1.1.1 dev tun0
local 127.0.0.0/8 dev lo scope host
fe80::/64 dev eth0 proto kernel metric 256
";
        let rows = parse_routes(text);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].dest, "default");
        assert_eq!(rows[0].via, "192.168.1.1");
        assert_eq!(rows[0].dev, "eth0");
        assert_eq!(rows[0].proto, "dhcp");
        assert_eq!(rows[0].metric, "100");
        assert!(rows[0].raw.starts_with("default"));
        assert_eq!(rows[1].dest, "192.168.1.0/24");
        assert_eq!(rows[1].via, "");
        assert_eq!(rows[2].dest, "10.0.0.0/8");
        assert_eq!(rows[2].dev, "tun0");
        assert_eq!(rows[3].dest, "127.0.0.0/8");
        assert_eq!(rows[3].dev, "lo");
        assert_eq!(rows[4].dest, "fe80::/64");
        assert!(parse_routes("").is_empty());
    }

    #[test]
    fn arp_parses_lladdr_and_failed_entries() {
        let text = "\
10.0.0.5 dev eth0 lladdr aa:bb:cc:dd:ee:ff REACHABLE
10.0.0.9 dev eth0 FAILED
fe80::1 dev eth0 lladdr 11:22:33:44:55:66 STALE
not-an-ip dev eth0 FAILED
";
        let rows = parse_arp(text);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].ip, "10.0.0.5");
        assert_eq!(rows[0].dev, "eth0");
        assert_eq!(rows[0].lladdr, "aa:bb:cc:dd:ee:ff");
        assert_eq!(rows[0].state, "REACHABLE");
        assert_eq!(rows[1].lladdr, "");
        assert_eq!(rows[1].state, "FAILED");
        assert_eq!(rows[2].state, "STALE");
    }

    #[test]
    fn validators_reject_injection_and_bad_prefixes() {
        assert!(valid_iface("eth0"));
        assert!(valid_iface("br-1a2b3c"));
        assert!(valid_iface("eth0.100"));
        assert!(valid_iface("veth0@if2"));
        assert!(!valid_iface("eth0;rm"));
        assert!(!valid_iface("a".repeat(16).as_str()));
        assert!(!valid_iface(""));
        assert!(valid_cidr("10.0.0.5/24"));
        assert!(valid_cidr("2001:db8::1/64"));
        assert!(!valid_cidr("10.0.0.5/33"));
        assert!(!valid_cidr("2001:db8::1/129"));
        assert!(!valid_cidr("10.0.0.5"));
        assert!(!valid_cidr("nope/24"));
        assert!(parse_route_spec("10.0.0.0/24 via 192.168.1.1").is_ok());
        assert!(parse_route_spec("10.0.0.0/24 via 192.168.1.1 dev eth0").is_ok());
        assert!(parse_route_spec("default via 192.168.1.1").is_ok());
        assert!(parse_route_spec("10.0.0.0/24 192.168.1.1").is_err());
        assert!(parse_route_spec("10.0.0.0/24 via not-an-ip").is_err());
        assert!(parse_route_spec("10.0.0.0/24 via 192.168.1.1 dev bad;rm").is_err());
        assert!(parse_route_spec("10.0.0.0/24 via 192.168.1.1 extra").is_err());
    }

    #[test]
    fn guards_refuse_loopback_ssh_iface_ssh_ip_and_default_route() {
        assert!(guard_interface_down("lo", None).is_err());
        assert!(guard_interface_down("eth0", Some("eth0")).is_err());
        assert!(guard_interface_down("eth1", Some("eth0")).is_ok());
        assert!(guard_interface_down("eth0", None).is_ok());
        assert!(guard_ip_delete("127.0.0.1/8", None, &[]).is_err());
        assert!(guard_ip_delete("10.0.0.5/24", Some("10.0.0.5"), &["10.0.0.5/24".into()]).is_err());
        assert!(guard_ip_delete(
            "10.0.0.5/24",
            Some("10.0.0.5"),
            &["10.0.0.5/24".into(), "10.0.0.6/24".into()]
        )
        .is_ok());
        assert!(guard_ip_delete("10.0.0.5/24", Some("203.0.113.4"), &[]).is_ok());
        let default = RouteRow {
            dest: "default".into(),
            via: "192.168.1.1".into(),
            raw: "default via 192.168.1.1 dev eth0".into(),
            ..RouteRow::default()
        };
        assert!(guard_route_delete_with(&default, Some("203.0.113.4")).is_err());
        assert!(guard_route_delete_with(&default, None).is_ok());
        let lan = RouteRow {
            dest: "192.168.1.0/24".into(),
            raw: "192.168.1.0/24 dev eth0".into(),
            ..RouteRow::default()
        };
        assert!(guard_route_delete_with(&lan, Some("203.0.113.4")).is_ok());
    }

    #[test]
    fn actions_honor_dry_run_and_validate_inputs() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(set_link_state(&mut ctx, "eth0", true).is_ok());
        assert!(set_link_state(&mut ctx, "lo", false).is_err());
        assert!(set_link_state(&mut ctx, "bad iface", true).is_err());
        assert!(add_ip(&mut ctx, "eth0", "10.0.0.5/24").is_ok());
        assert!(add_ip(&mut ctx, "eth0", "bad").is_err());
        assert!(del_ip(&mut ctx, "eth0", "127.0.0.1/8").is_err());
        assert!(add_route(&mut ctx, "10.9.0.0/16 via 192.168.1.1").is_ok());
        assert!(add_route(&mut ctx, "10.9.0.0/16").is_err());
        assert!(flush_stale_arp(&mut ctx).is_ok());
        let route = RouteRow {
            dest: "10.9.0.0/16".into(),
            raw: "10.9.0.0/16 via 192.168.1.1".into(),
            ..RouteRow::default()
        };
        assert!(del_route(&mut ctx, &route).is_ok());
        assert!(del_route(&mut ctx, &RouteRow::default()).is_err());
        assert_eq!(
            parse_route_get_dev("10.0.0.5 dev eth0 src 10.0.0.2 uid 0"),
            Some("eth0".into())
        );
    }
}
