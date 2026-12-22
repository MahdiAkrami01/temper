// SPDX-License-Identifier: AGPL-3.0-or-later

//! Network interfaces, listening sockets and remote-IP attack aggregation.

use std::collections::BTreeMap;
use std::fs;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct Iface {
    pub name: String,
    pub up: bool,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub mac: String,
    pub mtu: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ListenPort {
    pub port: u16,
    pub proto: String,
    pub bind: String,
    pub process: String,
    pub pid: u32,
    pub container: String,
    pub firewall: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FloodLevel {
    #[default]
    Normal,
    High,
    Flood,
}

impl FloodLevel {
    pub fn label(self) -> &'static str {
        match self {
            FloodLevel::Normal => "",
            FloodLevel::High => "⚠ HIGH",
            FloodLevel::Flood => "🚨 FLOOD",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RemoteActivity {
    pub ip: String,
    pub total: u32,
    pub established: u32,
    pub syn_recv: u32,
    pub time_wait: u32,
    pub level: FloodLevel,
}

fn read_trim(path: &str) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn read_num(path: &str) -> u64 {
    read_trim(path).parse().unwrap_or(0)
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
}

/// Whether an interface is administratively up. Virtual, TUN, WireGuard and
/// loopback interfaces report `operstate=unknown` even while `IFF_UP` is set,
/// so fall back to the kernel flags (`/sys/class/net/<if>/flags`, bit `0x1`)
/// or the `<...,UP,LOWER_UP>` tokens of `ip link`.
pub fn iface_is_up(operstate: &str, flags_hex: Option<&str>, ip_flags: Option<&str>) -> bool {
    let state = operstate.trim();
    if state.eq_ignore_ascii_case("up") {
        return true;
    }
    if !state.eq_ignore_ascii_case("unknown") {
        return false;
    }
    if let Some(flags) = flags_hex {
        let flags = u64::from_str_radix(flags.trim().trim_start_matches("0x"), 16).unwrap_or(0);
        if flags & 0x1 != 0 {
            return true;
        }
    }
    if let Some(flags) = ip_flags {
        let inner = flags.trim().trim_start_matches('<').trim_end_matches('>');
        if inner
            .split(',')
            .any(|token| matches!(token.trim(), "UP" | "LOWER_UP"))
        {
            return true;
        }
    }
    false
}

/// Parse the `<FLAGS>` column of `ip -o link show` into `name -> <FLAGS>`.
pub fn parse_ip_link_flags(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let Some(open) = line.find('<') else { continue };
        let Some(close) = line[open..].find('>') else {
            continue;
        };
        let flags = &line[open..open + close + 1];
        let before = line[..open].trim_end_matches([' ', ':']);
        let name = before
            .rsplit([' ', ':'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !name.is_empty() {
            map.insert(name, flags.to_string());
        }
    }
    map
}

/// Parse `ip -o addr show` into `name -> (ipv4, ipv6)`.
pub fn parse_ip_addr(text: &str) -> BTreeMap<String, (Vec<String>, Vec<String>)> {
    let mut map: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let name = cols[1].trim_end_matches(':').to_string();
        let family = cols[2];
        let addr = cols[3].split('/').next().unwrap_or(cols[3]).to_string();
        let entry = map.entry(name).or_default();
        if family == "inet" {
            entry.0.push(addr);
        } else if family == "inet6" {
            entry.1.push(addr);
        }
    }
    map
}

pub fn interfaces() -> Vec<Iface> {
    let addrs = run("ip", &["-o", "addr", "show"])
        .map(|t| parse_ip_addr(&t))
        .unwrap_or_default();
    let link_flags = run("ip", &["-o", "link", "show"])
        .map(|t| parse_ip_link_flags(&t))
        .unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir("/sys/class/net") {
        for entry in rd.flatten() {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    for name in addrs.keys() {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names.sort();
    let mut out = Vec::new();
    for name in names {
        let base = format!("/sys/class/net/{}", name);
        let (ipv4, ipv6) = addrs.get(&name).cloned().unwrap_or_default();
        let operstate = read_trim(&format!("{}/operstate", base));
        let flags = read_trim(&format!("{}/flags", base));
        let mac = read_trim(&format!("{}/address", base));
        out.push(Iface {
            up: iface_is_up(
                &operstate,
                Some(&flags),
                link_flags.get(&name).map(String::as_str),
            ),
            // Loopback and virtual interfaces report an all-zero MAC; keep it
            // empty so the view does not paint a noisy yellow placeholder.
            mac: if mac == "00:00:00:00:00:00" {
                String::new()
            } else {
                mac
            },
            mtu: read_num(&format!("{}/mtu", base)),
            rx_bytes: read_num(&format!("{}/statistics/rx_bytes", base)),
            tx_bytes: read_num(&format!("{}/statistics/tx_bytes", base)),
            name,
            ipv4,
            ipv6,
        });
    }
    out
}

/// Split a `host:port` socket address, handling IPv6 `[::1]:22` and `:::22`.
fn split_socket(addr: &str) -> (String, u16) {
    let addr = addr.trim();
    if let Some(rest) = addr.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            let port = tail.trim_start_matches(':').parse().unwrap_or(0);
            return (crate::sys::normalize_ip(host), port);
        }
    }
    match addr.rsplit_once(':') {
        Some((host, port)) => (
            crate::sys::normalize_ip(host.trim_matches(|c| c == '[' || c == ']')),
            port.parse().unwrap_or(0),
        ),
        None => (addr.to_string(), 0),
    }
}

/// Parse the process column of `ss`, e.g. `users:(("sshd",pid=812,fd=3))`.
fn parse_process(field: &str) -> String {
    let Some(start) = field.find("((\"") else {
        return String::new();
    };
    let rest = &field[start + 3..];
    let name = rest.split('"').next().unwrap_or("");
    let pid = rest
        .split("pid=")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
        .unwrap_or("");
    if pid.is_empty() {
        name.to_string()
    } else {
        format!("{} ({})", name, pid)
    }
}

pub fn parse_listening(text: &str) -> Vec<ListenPort> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        let proto = cols[0].to_string();
        let local = cols[4];
        let (bind, port) = split_socket(local);
        if port == 0 {
            continue;
        }
        let users = cols.iter().find(|c| c.contains("users:"));
        let process = users.map(|c| parse_process(c)).unwrap_or_default();
        let pid = users
            .and_then(|c| c.split("pid=").nth(1))
            .and_then(|rest| rest.split(|ch: char| !ch.is_ascii_digit()).next())
            .and_then(|raw| raw.parse().ok())
            .unwrap_or(0);
        out.push(ListenPort {
            port,
            proto,
            bind,
            process,
            pid,
            container: String::new(),
            firewall: String::new(),
        });
    }
    out.sort_by_key(|p| p.port);
    out
}

pub fn listening_ports() -> Vec<ListenPort> {
    run("ss", &["-tulnp"])
        .or_else(|| run("ss", &["-tuln"]))
        .map(|t| parse_listening(&t))
        .unwrap_or_default()
}

/// Aggregate `ss -ntu` output by remote IP and flag floods.
pub fn aggregate_connections(text: &str) -> Vec<RemoteActivity> {
    let mut map: BTreeMap<String, RemoteActivity> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let state = cols[1];
        if !matches!(
            state,
            "ESTAB" | "SYN-RECV" | "SYN-SENT" | "TIME-WAIT" | "CLOSE-WAIT" | "FIN-WAIT-1"
        ) {
            continue;
        }
        let (ip, port) = split_socket(cols[5]);
        if port == 0 || ip.is_empty() || ip == "*" || ip == "0.0.0.0" || ip == "::" {
            continue;
        }
        let entry = map.entry(ip.clone()).or_insert_with(|| RemoteActivity {
            ip,
            ..Default::default()
        });
        entry.total += 1;
        match state {
            "ESTAB" => entry.established += 1,
            "SYN-RECV" => entry.syn_recv += 1,
            "TIME-WAIT" => entry.time_wait += 1,
            _ => {}
        }
    }
    let mut out: Vec<RemoteActivity> = map.into_values().collect();
    for row in &mut out {
        row.level = flood_level(row.total, row.syn_recv);
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.total));
    out
}

pub fn flood_level(total: u32, syn_recv: u32) -> FloodLevel {
    if total >= 150 || syn_recv >= 30 {
        FloodLevel::Flood
    } else if total >= 50 || syn_recv >= 10 {
        FloodLevel::High
    } else {
        FloodLevel::Normal
    }
}

pub fn remote_activity() -> Vec<RemoteActivity> {
    run("ss", &["-ntu"])
        .map(|t| aggregate_connections(&t))
        .unwrap_or_default()
}

/// A single snapshot of everything the Network tab renders. Collecting it
/// shells out to `ip`, `ss`, `ufw` and `journalctl`, so callers run it on a
/// background thread.
#[derive(Debug, Clone, Default)]
pub struct NetworkSnapshot {
    pub interfaces: Vec<Iface>,
    pub ports: Vec<ListenPort>,
    pub remotes: Vec<RemoteActivity>,
    pub firewall: Vec<crate::firewall::Rule>,
    pub firewall_status: String,
    #[allow(dead_code)]
    pub firewall_active: bool,
    pub logins: Vec<crate::logs::LoginEvent>,
    pub ssh_client: Option<String>,
    pub firewall_backend: String,
    pub ping_disabled: bool,
    pub docker_guard: String,
    pub ipv6_enabled: bool,
    pub ssh_summary: Vec<(String, String)>,
}

fn ssh_summary() -> Vec<(String, String)> {
    let bin = if std::path::Path::new("/usr/sbin/sshd").exists() {
        "/usr/sbin/sshd"
    } else {
        "sshd"
    };
    let mut text = Command::new(bin)
        .arg("-T")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    if text.trim().is_empty() {
        let mut files: Vec<std::path::PathBuf> = fs::read_dir("/etc/ssh/sshd_config.d")
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for file in files {
            text.push_str(&fs::read_to_string(file).unwrap_or_default());
            text.push('\n');
        }
        text.push_str(&fs::read_to_string("/etc/ssh/sshd_config").unwrap_or_default());
    }
    let get = |key: &str| -> String {
        text.lines()
            .find_map(|line| {
                let mut parts = line.split_whitespace();
                if parts
                    .next()
                    .map(|p| p.eq_ignore_ascii_case(key))
                    .unwrap_or(false)
                {
                    parts.next().map(str::to_string)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| "unknown".into())
    };
    vec![
        ("Port".into(), get("port")),
        ("PermitRootLogin".into(), get("permitrootlogin")),
        (
            "PasswordAuthentication".into(),
            get("passwordauthentication"),
        ),
        ("MaxAuthTries".into(), get("maxauthtries")),
        (
            "Rollback guard".into(),
            if crate::modules::ssh::guard_active() {
                "ARMED".into()
            } else {
                "off".into()
            },
        ),
    ]
}

pub fn collect_snapshot() -> NetworkSnapshot {
    let firewall_status = crate::firewall::status_text();
    let firewall = crate::firewall::rules();
    let containers = container_port_map();
    let fw_map = firewall_port_map(&firewall);
    let mut ports = listening_ports();
    for port in &mut ports {
        let key = (port.port, port.proto.clone());
        port.container = containers.get(&key).cloned().unwrap_or_default();
        port.firewall = fw_map.get(&key).cloned().unwrap_or_else(|| "none".into());
    }
    NetworkSnapshot {
        interfaces: interfaces(),
        ports,
        remotes: remote_activity(),
        firewall,
        firewall_active: firewall_status.contains("Status: active"),
        firewall_status,
        logins: crate::logs::read_ssh_logs(),
        ssh_client: crate::sys::current_ssh_client_raw(),
        firewall_backend: crate::firewall::backend_label().to_string(),
        ping_disabled: crate::firewall::ping_disabled(),
        docker_guard: crate::firewall::docker_guard_status(),
        ipv6_enabled: crate::firewall::ipv6_enabled(),
        ssh_summary: ssh_summary(),
    }
}

/// Map published host ports from `docker/podman ps` output to container names.
pub fn parse_published_ports(text: &str) -> BTreeMap<(u16, String), String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let Some((name, ports)) = line.split_once('\t') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        for mapping in ports.split(',') {
            let Some((host, guest)) = mapping.split_once("->") else {
                continue;
            };
            let proto = guest.split('/').nth(1).unwrap_or("tcp").trim().to_string();
            let host_port = host
                .trim()
                .rsplit(':')
                .next()
                .and_then(|p| p.parse::<u16>().ok());
            if let Some(port) = host_port {
                map.insert((port, proto), name.to_string());
            }
        }
    }
    map
}

fn collect_rootless_podman_ports(
    users: &[crate::containers::RootlessPodmanUser],
    query: impl Fn(&crate::containers::RootlessPodmanUser, &[&str]) -> Option<String>,
) -> BTreeMap<(u16, String), String> {
    let mut map = BTreeMap::new();
    for user in users {
        if let Some(out) = query(user, &["ps", "--format", "{{.Names}}\t{{.Ports}}"]) {
            map.extend(parse_published_ports(&out));
        }
    }
    map
}

fn container_port_map() -> BTreeMap<(u16, String), String> {
    let mut map = BTreeMap::new();
    for runtime in ["docker", "podman"] {
        if let Some(out) = run(runtime, &["ps", "--format", "{{.Names}}\t{{.Ports}}"]) {
            map.extend(parse_published_ports(&out));
        }
    }
    let users = crate::containers::discover_rootless_podman_users("");
    let rootless = collect_rootless_podman_ports(&users, |user, args| {
        crate::containers::rootless_command(user, "podman", args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).to_string())
    });
    map.extend(rootless);
    map
}

/// Well-known firewalld service names mapped to their listening ports.
pub fn service_ports(service: &str) -> &'static [(u16, &'static str)] {
    match service.trim().to_ascii_lowercase().as_str() {
        "ssh" => &[(22, "tcp")],
        "http" => &[(80, "tcp")],
        "https" => &[(443, "tcp")],
        "http3" => &[(443, "udp")],
        "dns" => &[(53, "tcp"), (53, "udp")],
        "smtp" => &[(25, "tcp")],
        "smtps" => &[(465, "tcp")],
        "submission" => &[(587, "tcp")],
        "imap" => &[(143, "tcp")],
        "imaps" => &[(993, "tcp")],
        "pop3" => &[(110, "tcp")],
        "pop3s" => &[(995, "tcp")],
        "mysql" => &[(3306, "tcp")],
        "postgresql" => &[(5432, "tcp")],
        "redis" => &[(6379, "tcp")],
        "samba" => &[(445, "tcp")],
        "cockpit" => &[(9090, "tcp")],
        "wireguard" => &[(51820, "udp")],
        _ => &[],
    }
}

/// Extract the `(port, protocol)` entries declared by a firewalld service XML
/// file (`<port protocol="tcp" port="8080"/>`, including simple `a-b` ranges).
pub fn parse_firewalld_service_xml(xml: &str) -> Vec<(u16, String)> {
    let mut out: Vec<(u16, String)> = Vec::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<port") {
        let after = &rest[pos + "<port".len()..];
        let Some(rel_end) = after.find('>') else {
            break;
        };
        let tag = &after[..rel_end];
        rest = &after[rel_end + 1..];
        if tag.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            // A different tag such as <ports> or <portrange>.
            continue;
        }
        let attr = |name: &str| -> Option<String> {
            let needle = format!("{}=", name);
            let at = tag.find(&needle)?;
            let value = tag[at + needle.len()..].trim_start();
            let quote = value.chars().next()?;
            if quote != '"' && quote != '\'' {
                return None;
            }
            let inner = &value[1..];
            let end = inner.find(quote)?;
            Some(inner[..end].trim().to_string())
        };
        let proto = attr("protocol")
            .map(|p| p.to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "tcp".to_string());
        let Some(raw_port) = attr("port") else {
            continue;
        };
        for piece in raw_port.split(',') {
            let piece = piece.trim();
            if let Some((a, b)) = piece.split_once('-') {
                if let (Ok(start), Ok(end)) = (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
                    if start <= end && end - start <= 1024 {
                        for port in start..=end {
                            out.push((port, proto.clone()));
                        }
                    }
                }
            } else if let Ok(port) = piece.parse::<u16>() {
                out.push((port, proto.clone()));
            }
        }
    }
    out
}

fn firewalld_service_ports_in(service: &str, dirs: &[&str]) -> Vec<(u16, String)> {
    let mut out: Vec<(u16, String)> = service_ports(service)
        .iter()
        .map(|(port, proto)| (*port, (*proto).to_string()))
        .collect();
    let name = service.trim().to_ascii_lowercase();
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.chars().any(|c| c.is_whitespace())
    {
        return out;
    }
    for dir in dirs {
        let path = std::path::Path::new(dir).join(format!("{}.xml", name));
        let Ok(xml) = fs::read_to_string(&path) else {
            continue;
        };
        for (port, proto) in parse_firewalld_service_xml(&xml) {
            if !out.iter().any(|(p, pr)| *p == port && pr == &proto) {
                out.push((port, proto));
            }
        }
    }
    out
}

/// Resolve a firewalld service to known standard ports plus optional XML
/// definitions from `/etc/firewalld/services` and `/usr/lib/firewalld/services`.
pub fn firewalld_service_ports(service: &str) -> Vec<(u16, String)> {
    firewalld_service_ports_in(
        service,
        &["/etc/firewalld/services", "/usr/lib/firewalld/services"],
    )
}

fn service_rule_name(rule: &crate::firewall::Rule) -> Option<String> {
    if let Some(service) = rule.to.strip_suffix(" (service)") {
        return Some(service.trim().to_string());
    }
    match &rule.kind {
        crate::firewall::RuleKind::FirewalldService(service) => {
            let service = service.trim();
            (!service.is_empty()).then(|| service.to_string())
        }
        _ => None,
    }
}

/// Map `(port, proto)` to the strongest firewall verdict found.
pub fn firewall_port_map(rules: &[crate::firewall::Rule]) -> BTreeMap<(u16, String), String> {
    let mut map: BTreeMap<(u16, String), String> = BTreeMap::new();
    for rule in rules {
        if let Some(service) = service_rule_name(rule) {
            let upper = rule.action.to_ascii_uppercase();
            let verdict =
                if upper.contains("DENY") || upper.contains("DROP") || upper.contains("REJECT") {
                    "DENY"
                } else {
                    "ALLOW"
                };
            for (port, proto) in firewalld_service_ports(&service) {
                map.insert((port, proto.clone()), verdict.to_string());
                map.insert((port, "any".to_string()), verdict.to_string());
            }
            continue;
        }
        let Some(port) = rule.port() else { continue };
        let upper = rule.action.to_ascii_uppercase();
        let verdict =
            if upper.contains("DENY") || upper.contains("DROP") || upper.contains("REJECT") {
                "DENY"
            } else if rule.allows() {
                "ALLOW"
            } else {
                "OTHER"
            };
        let protos = [rule.proto().to_string(), "any".to_string()];
        for proto in protos {
            let entry = map
                .entry((port, proto))
                .or_insert_with(|| verdict.to_string());
            if verdict == "DENY" {
                *entry = "DENY".to_string();
            }
        }
    }
    map
}

fn usage_for_port(port: u16, proto: &str, ports: &[ListenPort]) -> Option<String> {
    let listen = ports
        .iter()
        .find(|p| p.port == port && (proto == "any" || p.proto == proto || p.proto.is_empty()))?;
    if !listen.container.is_empty() {
        return Some(format!("ctr:{} ({})", listen.container, port));
    }
    if !listen.process.is_empty() {
        let name = listen.process.split(" (").next().unwrap_or(&listen.process);
        return Some(format!("{} ({})", name, port));
    }
    Some(format!("? ({})", port))
}

/// Human badge for a firewall rule: which process/container owns the port, if any.
pub fn usage_for_rule(rule: &crate::firewall::Rule, ports: &[ListenPort]) -> String {
    if let Some(service) = service_rule_name(rule) {
        for (port, proto) in firewalld_service_ports(&service) {
            if let Some(usage) = usage_for_port(port, &proto, ports) {
                return usage;
            }
        }
        return "Unused".to_string();
    }
    rule.port()
        .and_then(|port| usage_for_port(port, rule.proto(), ports))
        .unwrap_or_else(|| "Unused".to_string())
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_parser_handles_ipv4_and_ipv6() {
        let text = "\
Netid State  Recv-Q Send-Q Local Address:Port Peer Address:Port Process
tcp   LISTEN 0      4096   0.0.0.0:22         0.0.0.0:*    users:((\"sshd\",pid=812,fd=3))
udp   UNCONN 0      0      [::]:68            [::]:*       users:((\"dhclient\",pid=900,fd=7))
";
        let rows = parse_listening(text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].port, 22);
        assert_eq!(rows[0].process, "sshd (812)");
        assert_eq!(rows[0].pid, 812);
        assert_eq!(rows[1].port, 68);
        assert_eq!(rows[1].bind, "::");
    }

    #[test]
    fn iface_up_state_prefers_kernel_flags_for_unknown_operstate() {
        // Loopback and WireGuard/TUN report operstate=unknown with IFF_UP set.
        assert!(iface_is_up("unknown", Some("0x10049"), None));
        assert!(iface_is_up("unknown", Some("0x1091"), None));
        // An idle Wi-Fi NIC that is genuinely down stays down.
        assert!(!iface_is_up("down", Some("0x1002"), None));
        assert!(iface_is_up(
            "unknown",
            None,
            Some("<POINTOPOINT,MULTICAST,NOARP,UP,LOWER_UP>")
        ));
        assert!(iface_is_up("up", None, None));
        assert!(!iface_is_up("unknown", Some("0x1000"), None));
        assert!(!iface_is_up("unknown", None, Some("<BROADCAST,MULTICAST>")));
    }

    #[test]
    fn ip_link_flags_parse_per_interface() {
        let text =
            "1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536\n2: wlp9s0: <BROADCAST,MULTICAST> mtu 1500\n";
        let map = parse_ip_link_flags(text);
        assert!(map.get("lo").unwrap().contains("UP"));
        assert!(!map.get("wlp9s0").unwrap().contains("UP"));
    }

    #[test]
    fn connection_aggregation_flags_floods() {
        let mut text = String::from("Netid State Recv-Q Send-Q Local Peer\n");
        for _ in 0..60 {
            text.push_str("tcp ESTAB 0 0 10.0.0.1:22 1.2.3.4:5000\n");
        }
        for _ in 0..12 {
            text.push_str("tcp SYN-RECV 0 0 10.0.0.1:443 5.6.7.8:6000\n");
        }
        let rows = aggregate_connections(&text);
        assert_eq!(rows.len(), 2);
        let high = rows.iter().find(|r| r.ip == "1.2.3.4").unwrap();
        assert_eq!(high.total, 60);
        assert_eq!(high.level, FloodLevel::High);
        let flood = rows.iter().find(|r| r.ip == "5.6.7.8").unwrap();
        assert_eq!(flood.syn_recv, 12);
        assert_eq!(flood.level, FloodLevel::High);
        assert_eq!(flood_level(160, 0), FloodLevel::Flood);
        assert_eq!(flood_level(1, 31), FloodLevel::Flood);
        assert_eq!(flood_level(1, 1), FloodLevel::Normal);
    }

    #[test]
    fn ipv4_mapped_ipv6_peers_are_not_double_counted() {
        let text = "\
Netid State  Recv-Q Send-Q Local Peer
 tcp  ESTAB  0      0      10.0.0.1:22  1.2.3.4:5000
 tcp  ESTAB  0      0      10.0.0.1:22  [::ffff:1.2.3.4]:5001
 tcp  SYN-RECV 0    0      10.0.0.1:443 [::ffff:5.6.7.8]:6000
";
        let rows = aggregate_connections(text);
        let v4 = rows.iter().find(|r| r.ip == "1.2.3.4").expect("merged row");
        assert_eq!(v4.total, 2);
        assert!(rows.iter().all(|r| r.ip != "::ffff:1.2.3.4"));
        let mapped = rows.iter().find(|r| r.ip == "5.6.7.8").unwrap();
        assert_eq!(mapped.syn_recv, 1);
    }

    #[test]
    fn ip_addr_parser() {
        let text = "2: eth0    inet 10.0.0.5/24 brd 10.0.0.255 scope global eth0\n\
                    2: eth0    inet6 fe80::1/64 scope link\n";
        let map = parse_ip_addr(text);
        let (v4, v6) = map.get("eth0").unwrap();
        assert_eq!(v4, &vec!["10.0.0.5".to_string()]);
        assert_eq!(v6, &vec!["fe80::1".to_string()]);
    }
    #[test]
    fn rootless_podman_published_ports_are_collected() {
        let users = vec![crate::containers::RootlessPodmanUser {
            name: "alice".into(),
            uid: 1000,
            gid: 1000,
            home: "/home/alice".into(),
            socket_path: "/run/user/1000/podman/podman.sock".into(),
            socket_active: true,
            linger: true,
            has_user_config: false,
        }];
        let map = collect_rootless_podman_ports(&users, |user, args| {
            assert_eq!(user.name, "alice");
            assert_eq!(args[0], "ps");
            Some("rootless-web\t127.0.0.1:8081->80/tcp\n".into())
        });
        assert_eq!(
            map.get(&(8081, "tcp".into())).map(String::as_str),
            Some("rootless-web")
        );
    }

    #[test]
    fn port_container_firewall_correlation() {
        let containers = parse_published_ports(
            "web\t0.0.0.0:8080->80/tcp, :::8080->80/tcp\napi\t0.0.0.0:9000->9000/udp\n",
        );
        assert_eq!(
            containers.get(&(8080, "tcp".into())).map(String::as_str),
            Some("web")
        );
        assert_eq!(
            containers.get(&(9000, "udp".into())).map(String::as_str),
            Some("api")
        );
        let rules = vec![crate::firewall::Rule {
            num: 1,
            to: "8080/tcp".into(),
            action: "ALLOW IN".into(),
            from: "Anywhere".into(),
            kind: crate::firewall::RuleKind::Ufw,
        }];
        let fw = firewall_port_map(&rules);
        assert_eq!(
            fw.get(&(8080, "tcp".into())).map(String::as_str),
            Some("ALLOW")
        );
        let listening = vec![ListenPort {
            port: 8080,
            proto: "tcp".into(),
            bind: "0.0.0.0".into(),
            process: "nginx (42)".into(),
            pid: 42,
            container: "web".into(),
            firewall: "ALLOW".into(),
        }];
        assert_eq!(usage_for_rule(&rules[0], &listening), "ctr:web (8080)");
        let plain = vec![ListenPort {
            container: String::new(),
            ..listening[0].clone()
        }];
        assert_eq!(usage_for_rule(&rules[0], &plain), "nginx (8080)");
        assert_eq!(usage_for_rule(&rules[0], &[]), "Unused");
    }
    #[test]
    fn firewalld_services_map_to_ports() {
        let rule = crate::firewall::Rule {
            num: 1,
            to: "ssh (service)".into(),
            action: "ALLOW (firewalld)".into(),
            from: "anywhere".into(),
            kind: crate::firewall::RuleKind::FirewalldService("ssh".into()),
        };
        let map = firewall_port_map(std::slice::from_ref(&rule));
        assert_eq!(
            map.get(&(22, "tcp".into())).map(String::as_str),
            Some("ALLOW")
        );
        let ports = vec![ListenPort {
            port: 22,
            proto: "tcp".into(),
            process: "sshd (812)".into(),
            pid: 812,
            ..Default::default()
        }];
        assert_eq!(usage_for_rule(&rule, &ports), "sshd (22)");
        let unknown = crate::firewall::Rule {
            to: "mystery (service)".into(),
            ..rule.clone()
        };
        assert_eq!(usage_for_rule(&unknown, &ports), "Unused");
        // Additional standard services resolve to their listening ports.
        let wireguard = crate::firewall::Rule {
            to: "wireguard (service)".into(),
            action: "ALLOW (firewalld)".into(),
            from: "anywhere".into(),
            kind: crate::firewall::RuleKind::FirewalldService("wireguard".into()),
            ..rule.clone()
        };
        let wg_ports = vec![ListenPort {
            port: 51820,
            proto: "udp".into(),
            process: "wireguard (99)".into(),
            pid: 99,
            ..Default::default()
        }];
        assert_eq!(usage_for_rule(&wireguard, &wg_ports), "wireguard (51820)");
        let cockpit = crate::firewall::Rule {
            to: "cockpit (service)".into(),
            kind: crate::firewall::RuleKind::FirewalldService("cockpit".into()),
            ..rule
        };
        let cockpit_ports = vec![ListenPort {
            port: 9090,
            proto: "tcp".into(),
            process: "cockpit-ws (55)".into(),
            pid: 55,
            ..Default::default()
        }];
        assert_eq!(
            usage_for_rule(&cockpit, &cockpit_ports),
            "cockpit-ws (9090)"
        );
        // Rule kind alone is enough when the display text has no suffix.
        let kind_only = crate::firewall::Rule {
            to: "ssh".into(),
            action: "ALLOW (firewalld)".into(),
            from: "anywhere".into(),
            kind: crate::firewall::RuleKind::FirewalldService("ssh".into()),
            num: 3,
        };
        assert_eq!(usage_for_rule(&kind_only, &ports), "sshd (22)");
        assert!(
            firewall_port_map(std::slice::from_ref(&kind_only))
                .get(&(22, "tcp".into()))
                .map(String::as_str)
                == Some("ALLOW")
        );
    }

    #[test]
    fn firewalld_service_xml_ports_are_parsed() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<service>
  <short>Custom</short>
  <port protocol="tcp" port="8080"/>
  <port port="9000-9001" protocol="udp"/>
  <port protocol="tcp" port="7000"/>
  <ports><port protocol="tcp" port="1"/></ports>
</service>"#;
        let parsed = parse_firewalld_service_xml(xml);
        assert!(parsed.contains(&(8080, "tcp".to_string())));
        assert!(parsed.contains(&(9000, "udp".to_string())));
        assert!(parsed.contains(&(9001, "udp".to_string())));
        assert!(parsed.contains(&(7000, "tcp".to_string())));
        assert!(!parsed.is_empty());
        // XML lookup from explicit directories merges standard + custom ports.
        let dir = std::env::temp_dir().join(format!("temper-fw-xml-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        fs::write(
            dir.join("tempercustom.xml"),
            r#"<service><port protocol="tcp" port="12345"/></service>"#,
        )
        .unwrap();
        let ports = firewalld_service_ports_in("tempercustom", &[dir.to_str().unwrap()]);
        assert!(ports.contains(&(12345, "tcp".to_string())));
        let rule = crate::firewall::Rule {
            num: 1,
            to: "ssh (service)".into(),
            action: "ALLOW (firewalld)".into(),
            from: "anywhere".into(),
            kind: crate::firewall::RuleKind::FirewalldService("ssh".into()),
        };
        let custom = crate::firewall::Rule {
            num: 2,
            to: "tempercustom (service)".into(),
            kind: crate::firewall::RuleKind::FirewalldService("tempercustom".into()),
            ..rule
        };
        let _ = custom;
        let _ = fs::remove_dir_all(&dir);
    }
}
