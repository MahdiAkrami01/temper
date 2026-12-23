// SPDX-License-Identifier: AGPL-3.0-or-later

//! Full `systemd-resolved` DNS manager: parse/render all `resolved.conf(5)`
//! `[Resolve]` directives, validate DNS/DoT/domain/time values, apply a
//! managed drop-in, read live `resolvectl` state and support a plain
//! `/etc/resolv.conf` fallback when resolved is not active.

use crate::audit;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::process::Command;

pub const RESOLVED_CONF: &str = "/etc/systemd/resolved.conf";
pub const RESOLVED_DROPIN_DIR: &str = "/etc/systemd/resolved.conf.d";
pub const RESOLVED_VENDOR_DROPIN_DIR: &str = "/usr/lib/systemd/resolved.conf.d";
pub const RESOLVED_RUN_DROPIN_DIR: &str = "/run/systemd/resolved.conf.d";
pub const TEMPER_DROPIN: &str = "/etc/systemd/resolved.conf.d/99-temper-dns.conf";

/// Every supported `[Resolve]` directive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedConfig {
    pub dns: String,
    pub fallback_dns: String,
    pub domains: String,
    pub dnssec: String,
    pub dns_over_tls: String,
    pub cache: String,
    pub cache_from_localhost: String,
    pub dns_stub_listener: String,
    pub dns_stub_listener_extra: String,
    pub read_etc_hosts: String,
    pub llmnr: String,
    pub multicast_dns: String,
    pub resolve_unicast_single_label: String,
    pub stale_retention_sec: String,
}

pub struct DnsField {
    pub key: &'static str,
    pub config_key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    /// Non-empty for enum fields; the first item is the empty default.
    pub options: &'static [&'static str],
}

pub const FIELDS: &[DnsField] = &[
    DnsField {
        key: "dns",
        config_key: "DNS",
        label: "DNS Servers",
        hint: "Space-separated IP[:port][#servername], e.g. 1.1.1.1#cloudflare-dns.com",
        options: &[],
    },
    DnsField {
        key: "fallback_dns",
        config_key: "FallbackDNS",
        label: "Fallback DNS",
        hint: "Space-separated fallback servers (empty disables compiled-in fallback)",
        options: &[],
    },
    DnsField {
        key: "domains",
        config_key: "Domains",
        label: "Domains",
        hint: "Search & routing domains, e.g. example.com ~corp.local ~.",
        options: &[],
    },
    DnsField {
        key: "dnssec",
        config_key: "DNSSEC",
        label: "DNSSEC",
        hint: "",
        options: &["", "no", "allow-downgrade", "yes"],
    },
    DnsField {
        key: "dns_over_tls",
        config_key: "DNSOverTLS",
        label: "DNS over TLS",
        hint: "",
        options: &["", "no", "opportunistic", "yes"],
    },
    DnsField {
        key: "cache",
        config_key: "Cache",
        label: "Cache",
        hint: "",
        options: &["", "yes", "no", "no-negative"],
    },
    DnsField {
        key: "cache_from_localhost",
        config_key: "CacheFromLocalhost",
        label: "Cache from localhost",
        hint: "",
        options: &["", "no", "yes"],
    },
    DnsField {
        key: "dns_stub_listener",
        config_key: "DNSStubListener",
        label: "DNS stub listener",
        hint: "",
        options: &["", "yes", "no", "udp", "tcp"],
    },
    DnsField {
        key: "dns_stub_listener_extra",
        config_key: "DNSStubListenerExtra",
        label: "Stub listener extra",
        hint: "Optional IP[:port] list for extra stub listeners",
        options: &[],
    },
    DnsField {
        key: "read_etc_hosts",
        config_key: "ReadEtcHosts",
        label: "Read /etc/hosts",
        hint: "",
        options: &["", "yes", "no"],
    },
    DnsField {
        key: "llmnr",
        config_key: "LLMNR",
        label: "LLMNR",
        hint: "",
        options: &["", "yes", "no", "resolve"],
    },
    DnsField {
        key: "multicast_dns",
        config_key: "MulticastDNS",
        label: "MulticastDNS",
        hint: "",
        options: &["", "yes", "no", "resolve"],
    },
    DnsField {
        key: "resolve_unicast_single_label",
        config_key: "ResolveUnicastSingleLabel",
        label: "Resolve unicast single label",
        hint: "",
        options: &["", "no", "yes"],
    },
    DnsField {
        key: "stale_retention_sec",
        config_key: "StaleRetentionSec",
        label: "Stale retention",
        hint: "Cache lifetime, e.g. 0, 1h, 1d",
        options: &[],
    },
];

pub struct ResolvField {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
}

pub const RESOLV_FIELDS: &[ResolvField] = &[
    ResolvField {
        key: "nameservers",
        label: "Nameservers",
        hint: "Space-separated IPv4/IPv6 addresses, e.g. 1.1.1.1 1.0.0.1",
    },
    ResolvField {
        key: "search",
        label: "Search",
        hint: "Space-separated search domains",
    },
    ResolvField {
        key: "domain",
        label: "Domain",
        hint: "Local domain name (single value)",
    },
    ResolvField {
        key: "options",
        label: "Options",
        hint: "Space-separated resolver options, e.g. edns0 trust-ad",
    },
];

impl ResolvedConfig {
    pub fn get(&self, key: &str) -> &str {
        match key {
            "dns" => &self.dns,
            "fallback_dns" => &self.fallback_dns,
            "domains" => &self.domains,
            "dnssec" => &self.dnssec,
            "dns_over_tls" => &self.dns_over_tls,
            "cache" => &self.cache,
            "cache_from_localhost" => &self.cache_from_localhost,
            "dns_stub_listener" => &self.dns_stub_listener,
            "dns_stub_listener_extra" => &self.dns_stub_listener_extra,
            "read_etc_hosts" => &self.read_etc_hosts,
            "llmnr" => &self.llmnr,
            "multicast_dns" => &self.multicast_dns,
            "resolve_unicast_single_label" => &self.resolve_unicast_single_label,
            "stale_retention_sec" => &self.stale_retention_sec,
            _ => "",
        }
    }

    pub fn set(&mut self, key: &str, value: &str) {
        let slot = match key {
            "dns" => &mut self.dns,
            "fallback_dns" => &mut self.fallback_dns,
            "domains" => &mut self.domains,
            "dnssec" => &mut self.dnssec,
            "dns_over_tls" => &mut self.dns_over_tls,
            "cache" => &mut self.cache,
            "cache_from_localhost" => &mut self.cache_from_localhost,
            "dns_stub_listener" => &mut self.dns_stub_listener,
            "dns_stub_listener_extra" => &mut self.dns_stub_listener_extra,
            "read_etc_hosts" => &mut self.read_etc_hosts,
            "llmnr" => &mut self.llmnr,
            "multicast_dns" => &mut self.multicast_dns,
            "resolve_unicast_single_label" => &mut self.resolve_unicast_single_label,
            "stale_retention_sec" => &mut self.stale_retention_sec,
            _ => return,
        };
        *slot = value.trim().to_string();
    }

    /// Merge `[Resolve]` keys from one file's text over the current values.
    pub fn parse_into(&mut self, text: &str) {
        let mut in_resolve = true;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                in_resolve = line.eq_ignore_ascii_case("[Resolve]");
                continue;
            }
            if !in_resolve {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if let Some(field) = FIELDS
                .iter()
                .find(|f| f.config_key.eq_ignore_ascii_case(key))
            {
                self.set(field.key, value);
            }
        }
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        cfg.parse_into(text);
        cfg
    }

    /// Merge the main config plus sorted drop-ins (later overrides earlier).
    #[cfg(test)]
    pub fn parse_merged(base: &str, dropins: &[String]) -> Self {
        let mut cfg = Self::parse(base);
        for text in dropins {
            cfg.parse_into(text);
        }
        cfg
    }

    /// Read resolved configuration in systemd's precedence order:
    /// vendor drop-ins, runtime drop-ins, `/etc/systemd/resolved.conf`, then
    /// administrator drop-ins (later overrides earlier).
    pub fn load_from(vendor_dir: &str, run_dir: &str, main_conf: &str, etc_dir: &str) -> Self {
        fn dir_texts(dir: &str) -> Vec<String> {
            let mut files: Vec<_> = fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("conf"))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            files
                .iter()
                .filter_map(|p| fs::read_to_string(p).ok())
                .collect()
        }
        let mut cfg = Self::default();
        for text in dir_texts(vendor_dir) {
            cfg.parse_into(&text);
        }
        for text in dir_texts(run_dir) {
            cfg.parse_into(&text);
        }
        if let Ok(text) = fs::read_to_string(main_conf) {
            cfg.parse_into(&text);
        }
        for text in dir_texts(etc_dir) {
            cfg.parse_into(&text);
        }
        cfg
    }

    pub fn load() -> Self {
        Self::load_from(
            RESOLVED_VENDOR_DROPIN_DIR,
            RESOLVED_RUN_DROPIN_DIR,
            RESOLVED_CONF,
            RESOLVED_DROPIN_DIR,
        )
    }

    /// Render temper's managed drop-in. Empty values fall back to defaults.
    pub fn render(&self) -> String {
        let mut out = String::from("# Managed by temper\n[Resolve]\n");
        for field in FIELDS {
            let value = self.get(field.key).trim();
            if value.is_empty() {
                continue;
            }
            out.push_str(&format!("{}={}\n", field.config_key, value));
        }
        out
    }
}

/// Parse `/etc/resolv.conf` into its four editable directives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvConf {
    pub nameservers: Vec<String>,
    pub search: Vec<String>,
    pub domain: String,
    pub options: Vec<String>,
}

impl ResolvConf {
    pub fn parse(text: &str) -> Self {
        let mut conf = Self::default();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(key) = parts.next() else {
                continue;
            };
            let rest: Vec<String> = parts.map(str::to_string).collect();
            match key {
                "nameserver" => {
                    if let Some(ns) = rest.first() {
                        conf.nameservers.push(ns.clone());
                    }
                }
                "search" => conf.search = rest,
                "domain" => conf.domain = rest.first().cloned().unwrap_or_default(),
                "options" => conf.options = rest,
                _ => {}
            }
        }
        conf
    }

    pub fn get(&self, key: &str) -> String {
        match key {
            "nameservers" => self.nameservers.join(" "),
            "search" => self.search.join(" "),
            "domain" => self.domain.clone(),
            "options" => self.options.join(" "),
            _ => String::new(),
        }
    }

    pub fn set(&mut self, key: &str, value: &str) {
        let tokens: Vec<String> = value.split_whitespace().map(str::to_string).collect();
        match key {
            "nameservers" => self.nameservers = tokens,
            "search" => self.search = tokens,
            "domain" => self.domain = tokens.into_iter().next().unwrap_or_default(),
            "options" => self.options = tokens,
            _ => {}
        }
    }

    /// Render a clean `/etc/resolv.conf` (drops comments and stale entries).
    pub fn render(&self) -> String {
        let mut out = String::from("# Managed by temper\n");
        if !self.search.is_empty() {
            out.push_str(&format!("search {}\n", self.search.join(" ")));
        }
        if !self.domain.trim().is_empty() {
            out.push_str(&format!("domain {}\n", self.domain.trim()));
        }
        for ns in &self.nameservers {
            out.push_str(&format!("nameserver {}\n", ns));
        }
        if !self.options.is_empty() {
            out.push_str(&format!("options {}\n", self.options.join(" ")));
        }
        out
    }
}

/// Built-in DNS presets offered by the `[P]` picker.
pub struct DnsPreset {
    pub name: &'static str,
    pub desc: &'static str,
    pub dns: &'static str,
    pub dns_over_tls: &'static str,
    pub dnssec: &'static str,
    pub dns_stub_listener: &'static str,
    /// Servers written to a plain `/etc/resolv.conf`.
    pub plain_nameservers: &'static [&'static str],
}

pub const DNS_PRESETS: &[DnsPreset] = &[
    DnsPreset {
        name: "Cloudflare",
        desc: "Fast public resolver over plain DNS.",
        dns: "1.1.1.1 1.0.0.1",
        dns_over_tls: "",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["1.1.1.1", "1.0.0.1"],
    },
    DnsPreset {
        name: "Cloudflare DoT",
        desc: "Encrypted DNS-over-TLS with strict certificate validation.",
        dns: "1.1.1.1#cloudflare-dns.com 1.0.0.1#cloudflare-dns.com",
        dns_over_tls: "yes",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["1.1.1.1", "1.0.0.1"],
    },
    DnsPreset {
        name: "Quad9 DoT",
        desc: "Malware-blocking resolver over strict DNS-over-TLS.",
        dns: "9.9.9.9#dns.quad9.net 149.112.112.112#dns.quad9.net",
        dns_over_tls: "yes",
        dnssec: "allow-downgrade",
        dns_stub_listener: "",
        plain_nameservers: &["9.9.9.9", "149.112.112.112"],
    },
    DnsPreset {
        name: "Google",
        desc: "Google Public DNS.",
        dns: "8.8.8.8 8.8.4.4",
        dns_over_tls: "",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["8.8.8.8", "8.8.4.4"],
    },
    DnsPreset {
        name: "Shecan (IR — شکن)",
        desc: "Iranian public resolver (Shecan).",
        dns: "185.51.200.1 178.22.122.101",
        dns_over_tls: "no",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["185.51.200.1", "178.22.122.101"],
    },
    DnsPreset {
        name: "IR DNS (212.80.8.8)",
        desc: "Iranian public DNS resolver.",
        dns: "212.80.8.8",
        dns_over_tls: "no",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["212.80.8.8"],
    },
    DnsPreset {
        name: "403.online (IR)",
        desc: "Iranian 403.online resolver.",
        dns: "10.202.10.202 10.202.10.102",
        dns_over_tls: "no",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["10.202.10.202", "10.202.10.102"],
    },
    DnsPreset {
        name: "Electro (IR)",
        desc: "Iranian Electro resolver.",
        dns: "78.157.42.100 78.157.42.101",
        dns_over_tls: "no",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["78.157.42.100", "78.157.42.101"],
    },
    DnsPreset {
        name: "Mullvad Ad-Block DoT",
        desc: "Mullvad ad-blocking resolver over strict DNS-over-TLS.",
        dns: "194.242.2.3#adblock.dns.mullvad.net",
        dns_over_tls: "yes",
        dnssec: "",
        dns_stub_listener: "",
        plain_nameservers: &["194.242.2.3"],
    },
    DnsPreset {
        name: "Disable Stub Listener (Free Port 53)",
        desc: "Free port 53 for AdGuard, Pi-hole, Unbound or sing-box.",
        dns: "",
        dns_over_tls: "",
        dnssec: "",
        dns_stub_listener: "no",
        plain_nameservers: &[],
    },
];

pub fn apply_preset(cfg: &mut ResolvedConfig, resolv: &mut ResolvConf, idx: usize) {
    let Some(preset) = DNS_PRESETS.get(idx) else {
        return;
    };
    if !preset.dns.is_empty() {
        // Provider presets replace all DNS transport settings together so
        // switching from DoT/DNSSEC back to plain DNS clears stale values.
        cfg.dns = preset.dns.to_string();
        cfg.dns_over_tls = preset.dns_over_tls.to_string();
        cfg.dnssec = preset.dnssec.to_string();
    } else if !preset.dns_stub_listener.is_empty() {
        cfg.dns_stub_listener = preset.dns_stub_listener.to_string();
    }
    if !preset.plain_nameservers.is_empty() {
        resolv.nameservers = preset
            .plain_nameservers
            .iter()
            .map(|s| s.to_string())
            .collect();
    }
}

/// Validate one server token: `IP`, `[IPv6]`, `IP:port`, `[IPv6]:port`,
/// each optionally followed by `#servername` for DoT SNI.
pub fn validate_resolved_dns_entry(token: &str) -> Result<(), String> {
    if token.is_empty() {
        return Err("empty DNS server".into());
    }
    if token.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!(
            "'{}' contains control or whitespace characters",
            token
        ));
    }
    let (addr, sni) = match token.split_once('#') {
        Some((a, s)) => (a, Some(s)),
        None => (token, None),
    };
    if let Some(sni) = sni {
        validate_sni(sni).map_err(|e| format!("'{}': {}", token, e))?;
    }
    if addr.is_empty() {
        return Err(format!("'{}' is missing a server address", token));
    }
    let parsed = if let Some(rest) = addr.strip_prefix('[') {
        let Some((v6, tail)) = rest.split_once(']') else {
            return Err(format!("'{}' has an unclosed IPv6 bracket", token));
        };
        v6.parse::<Ipv6Addr>()
            .map_err(|_| format!("'{}' is not a valid IPv6 address", token))?;
        if tail.is_empty() {
            true
        } else if let Some(port) = tail.strip_prefix(':') {
            validate_port(port).map_err(|e| format!("'{}': {}", token, e))?;
            true
        } else {
            return Err(format!("'{}' has an unexpected suffix after ']'", token));
        }
    } else if addr.parse::<IpAddr>().is_ok() {
        true
    } else if let Some((ip, port)) = addr.rsplit_once(':') {
        if ip.parse::<Ipv4Addr>().is_ok() {
            validate_port(port).map_err(|e| format!("'{}': {}", token, e))?;
            true
        } else {
            return Err(format!("'{}' is not a valid IPv4 or IPv6 address", token));
        }
    } else {
        return Err(format!("'{}' is not a valid IPv4 or IPv6 address", token));
    };
    if parsed {
        Ok(())
    } else {
        Err(format!("'{}' is not a valid DNS entry", token))
    }
}

fn validate_port(port: &str) -> Result<(), String> {
    if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("invalid port '{}'", port));
    }
    let n: u32 = port
        .parse()
        .map_err(|_| format!("invalid port '{}'", port))?;
    if !(1..=65535).contains(&n) {
        return Err(format!("port {} out of range", n));
    }
    Ok(())
}

fn validate_sni(sni: &str) -> Result<(), String> {
    if sni.is_empty() {
        return Err("empty DoT servername".into());
    }
    if sni.len() > 253 {
        return Err("DoT servername too long".into());
    }
    for label in sni.split('.') {
        if label.is_empty() {
            return Err(format!("invalid DoT servername '{}'", sni));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("invalid DoT servername '{}'", sni));
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("invalid DoT servername '{}'", sni));
        }
    }
    Ok(())
}

pub fn validate_resolved_dns_list(value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Ok(());
    }
    for token in value.split_whitespace() {
        validate_resolved_dns_entry(token)?;
    }
    Ok(())
}

pub fn validate_domains(value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Ok(());
    }
    for token in value.split_whitespace() {
        if token.chars().any(|c| c.is_control()) {
            return Err(format!("'{}' contains control characters", token));
        }
        let base = token.strip_prefix('~').unwrap_or(token);
        if base == "." {
            continue;
        }
        if base.is_empty() || base.len() > 253 {
            return Err(format!("invalid domain '{}'", token));
        }
        for label in base.split('.') {
            if label.is_empty() || label.starts_with('-') || label.ends_with('-') {
                return Err(format!("invalid domain '{}'", token));
            }
            if !label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return Err(format!("invalid domain '{}'", token));
            }
        }
    }
    Ok(())
}

/// Validate a systemd time span like `0`, `1h`, `1d` or `1h 30m`.
pub fn validate_duration(value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    for part in trimmed.split_whitespace() {
        if part.chars().any(|c| c.is_control()) {
            return Err(format!("invalid duration '{}'", value));
        }
        let digits_len = part.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits_len == 0 {
            return Err(format!("invalid duration '{}'", value));
        }
        let unit = &part[digits_len..];
        const UNITS: &[&str] = &[
            "", "us", "µs", "ms", "s", "sec", "second", "seconds", "m", "min", "minute", "minutes",
            "h", "hr", "hour", "hours", "d", "day", "days", "w", "week", "weeks", "M", "month",
            "months", "y", "year", "years",
        ];
        if !UNITS.contains(&unit) {
            return Err(format!("invalid duration unit in '{}'", value));
        }
    }
    Ok(())
}

pub fn validate_enum(key: &str, value: &str) -> Result<(), String> {
    let Some(field) = FIELDS.iter().find(|f| f.key == key) else {
        return Ok(());
    };
    if field.options.is_empty() || value.is_empty() {
        return Ok(());
    }
    if field.options.contains(&value) {
        Ok(())
    } else {
        Err(format!(
            "{} must be one of {}",
            field.label,
            field.options[1..].join(", ")
        ))
    }
}

/// Validate every field of an edited configuration before writing.
pub fn validate_config(cfg: &ResolvedConfig) -> Result<()> {
    validate_resolved_dns_list(&cfg.dns).map_err(|e| anyhow!("DNS: {}", e))?;
    validate_resolved_dns_list(&cfg.fallback_dns).map_err(|e| anyhow!("FallbackDNS: {}", e))?;
    validate_domains(&cfg.domains).map_err(|e| anyhow!("Domains: {}", e))?;
    validate_resolved_dns_list(&cfg.dns_stub_listener_extra)
        .map_err(|e| anyhow!("DNSStubListenerExtra: {}", e))?;
    validate_duration(&cfg.stale_retention_sec).map_err(|e| anyhow!("StaleRetentionSec: {}", e))?;
    for field in FIELDS {
        validate_enum(field.key, cfg.get(field.key)).map_err(|e| anyhow!("{}", e))?;
    }
    Ok(())
}

/// Write temper's managed drop-in and restart `systemd-resolved`.
pub fn apply_resolved_config(ctx: &mut Ctx, cfg: &ResolvedConfig) -> Result<()> {
    validate_config(cfg)?;
    let content = cfg.render();
    ctx.write_config_file(TEMPER_DROPIN, 0o644, &content);
    let restart = ctx.run_cmd(
        "Restart systemd-resolved",
        &["systemctl", "restart", "systemd-resolved"],
    );
    let result = restart.map_err(|e| anyhow!("could not restart systemd-resolved: {}", e));
    audit::append(
        "dns",
        "apply-resolved-config",
        TEMPER_DROPIN,
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "applied".to_string()),
    );
    result
}

/// Write a clean `/etc/resolv.conf` (the non-resolved fallback).
pub fn apply_resolv_conf(ctx: &mut Ctx, conf: &ResolvConf) -> Result<()> {
    for ns in &conf.nameservers {
        if ns.parse::<IpAddr>().is_err() {
            return Err(anyhow!("'{}' is not a valid IPv4 or IPv6 address", ns));
        }
    }
    validate_domains(&conf.search.join(" ")).map_err(|e| anyhow!("search: {}", e))?;
    if !conf.domain.trim().is_empty() {
        validate_domains(&conf.domain).map_err(|e| anyhow!("domain: {}", e))?;
    }
    let content = conf.render();
    let result: Result<()> = if ctx.dry_run {
        ctx.log.info("[dry-run] would write /etc/resolv.conf");
        Ok(())
    } else {
        // Write through a symlink target so NetworkManager links survive.
        let real = fs::canonicalize("/etc/resolv.conf")
            .unwrap_or_else(|_| Path::new("/etc/resolv.conf").to_path_buf());
        ctx.write_config_file(real.to_string_lossy().as_ref(), 0o644, &content);
        Ok(())
    };
    audit::append(
        "dns",
        "apply-resolv-conf",
        "/etc/resolv.conf",
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "applied".to_string()),
    );
    result
}

/// Flush the `systemd-resolved` cache.
pub fn flush_caches(ctx: &mut Ctx) -> Result<()> {
    let result: Result<()> = if ctx.dry_run {
        ctx.log.info("[dry-run] would run: resolvectl flush-caches");
        Ok(())
    } else {
        match Command::new("resolvectl").arg("flush-caches").output() {
            Ok(out) if out.status.success() => Ok(()),
            Ok(out) => Err(anyhow!(
                "resolvectl flush-caches failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(e) => Err(anyhow!("could not run resolvectl: {}", e)),
        }
    };
    audit::append(
        "dns",
        "flush-caches",
        "systemd-resolved",
        result.is_ok(),
        result
            .as_ref()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_else(|| "flushed".to_string()),
    );
    result
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkDns {
    pub name: String,
    pub dns: Vec<String>,
    pub domains: Vec<String>,
    pub current: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub current_size: String,
    pub hits: String,
    pub misses: String,
}

/// Which resolver stack owns name resolution right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DnsMode {
    #[default]
    SystemdResolved,
    PlainResolvConf,
}

impl DnsMode {
    pub fn label(self) -> &'static str {
        match self {
            DnsMode::SystemdResolved => "systemd-resolved",
            DnsMode::PlainResolvConf => "Plain /etc/resolv.conf",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DnsSnapshot {
    pub resolved_installed: bool,
    pub resolved_active: bool,
    pub mode: DnsMode,
    pub resolv_is_symlink: bool,
    pub backend: String,
    pub global_dns: Vec<String>,
    pub current_dns: String,
    pub protocols: String,
    pub links: Vec<LinkDns>,
    pub cache_stats: Option<CacheStats>,
    pub config: ResolvedConfig,
    pub resolv_conf: ResolvConf,
}

impl DnsSnapshot {
    /// Every active upstream server (global plus per-link, deduplicated).
    pub fn all_upstreams(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut push = |v: &str| {
            if !v.is_empty() && !out.iter().any(|x| x == v) {
                out.push(v.to_string());
            }
        };
        for s in &self.global_dns {
            push(s);
        }
        if !self.resolved_active {
            for s in &self.resolv_conf.nameservers {
                push(s);
            }
        }
        for link in &self.links {
            push(&link.current);
            for s in &link.dns {
                push(s);
            }
        }
        out
    }
}

pub fn parse_resolvectl_status(text: &str) -> (Vec<String>, String, String, Vec<LinkDns>) {
    let mut global_dns: Vec<String> = Vec::new();
    let mut current_dns = String::new();
    let mut protocols = String::new();
    let mut links: Vec<LinkDns> = Vec::new();
    let mut in_global = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line == "Global" {
            in_global = true;
            continue;
        }
        if line.starts_with("Link ") {
            in_global = false;
            let name = line
                .split_once('(')
                .and_then(|(_, rest)| rest.split_once(')'))
                .map(|(n, _)| n.trim().to_string())
                .unwrap_or_else(|| line.to_string());
            links.push(LinkDns {
                name,
                ..Default::default()
            });
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Protocols" => {
                if in_global {
                    protocols = value.to_string();
                }
            }
            "DNS Servers" => {
                let tokens: Vec<String> = value.split_whitespace().map(str::to_string).collect();
                if in_global {
                    global_dns = tokens;
                } else if let Some(link) = links.last_mut() {
                    link.dns = tokens;
                }
            }
            "Current DNS Server" => {
                if in_global {
                    current_dns = value.to_string();
                } else if let Some(link) = links.last_mut() {
                    link.current = value.to_string();
                }
            }
            "DNS Domain" => {
                if let Some(link) = links.last_mut() {
                    link.domains = value.split_whitespace().map(str::to_string).collect();
                }
            }
            _ => {}
        }
    }
    (global_dns, current_dns, protocols, links)
}

pub fn parse_resolvectl_statistics(text: &str) -> Option<CacheStats> {
    let mut stats = CacheStats::default();
    let mut found = false;
    for raw in text.lines() {
        let line = raw.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "Current Cache Size" => {
                stats.current_size = value.trim().to_string();
                found = true;
            }
            "Cache Hits" => {
                stats.hits = value.trim().to_string();
                found = true;
            }
            "Cache Misses" => {
                stats.misses = value.trim().to_string();
                found = true;
            }
            _ => {}
        }
    }
    if found {
        Some(stats)
    } else {
        None
    }
}

fn resolved_is_active() -> bool {
    if let Ok(out) = Command::new("systemctl")
        .args(["is-active", "systemd-resolved"])
        .output()
    {
        if String::from_utf8_lossy(&out.stdout).trim() == "active" {
            return true;
        }
    }
    Path::new("/run/systemd/resolve").exists()
}

/// Current upstream resolvers, read before disabling resolved so the plain
/// `/etc/resolv.conf` never ends up empty.
fn current_upstreams() -> Vec<String> {
    if let Ok(out) = Command::new("resolvectl").arg("status").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let (global, _, _, links) = parse_resolvectl_status(&text);
        let mut all = global;
        for link in links {
            all.extend(link.dns);
        }
        if !all.is_empty() {
            return all;
        }
    }
    ResolvConf::parse(&fs::read_to_string("/etc/resolv.conf").unwrap_or_default()).nameservers
}

fn audit_mode(ctx: &Ctx, action: &str, detail: &str) {
    audit::append(
        "dns",
        action,
        "resolver-mode",
        true,
        if ctx.dry_run {
            format!("dry-run: {}", detail)
        } else {
            detail.to_string()
        },
    );
}

/// Switch between systemd-resolved and a plain `/etc/resolv.conf`.
fn resolved_package_needed(
    resolvectl_present: bool,
    resolved_binary_present: bool,
    unit_file_present: bool,
) -> bool {
    !resolvectl_present && !resolved_binary_present && !unit_file_present
}

pub fn switch_dns_mode(ctx: &mut Ctx, target: DnsMode, remove_resolved: bool) -> Result<String> {
    let resolv = Path::new("/etc/resolv.conf");
    match target {
        DnsMode::SystemdResolved => {
            if resolved_package_needed(
                have("resolvectl"),
                Path::new("/usr/lib/systemd/systemd-resolved").exists(),
                crate::sys::systemd_unit_file_exists("systemd-resolved.service"),
            ) {
                crate::sys::pkg::pm_install(ctx, &["systemd-resolved".to_string()])?;
            }
            ctx.run_cmd(
                "Enable and start systemd-resolved",
                &["systemctl", "enable", "--now", "systemd-resolved"],
            )?;
            if ctx.dry_run {
                ctx.log.info(
                    "[dry-run] would back up /etc/resolv.conf and link it to /run/systemd/resolve/stub-resolv.conf",
                );
            } else {
                if let Ok(meta) = fs::symlink_metadata(resolv) {
                    if !meta.file_type().is_symlink() {
                        let backup = Path::new("/etc/resolv.conf.temper-backup");
                        if !backup.exists() {
                            let _ = fs::copy(resolv, backup);
                        }
                    }
                }
                let _ = fs::remove_file(resolv);
                std::os::unix::fs::symlink("/run/systemd/resolve/stub-resolv.conf", resolv)?;
            }
            audit_mode(ctx, "mode-resolved", "switched to systemd-resolved");
            Ok("Switched to systemd-resolved".into())
        }
        DnsMode::PlainResolvConf => {
            let upstreams = if ctx.dry_run {
                ResolvConf::parse(&fs::read_to_string("/etc/resolv.conf").unwrap_or_default())
                    .nameservers
            } else {
                current_upstreams()
            };
            ctx.run_cmd(
                "Stop and disable systemd-resolved",
                &["systemctl", "disable", "--now", "systemd-resolved"],
            )?;
            if remove_resolved {
                let _ = crate::sys::pkg::pm_remove(ctx, &["systemd-resolved".to_string()]);
            }
            let servers = if upstreams.is_empty() {
                vec!["1.1.1.1".to_string(), "9.9.9.9".to_string()]
            } else {
                upstreams
            };
            if ctx.dry_run {
                ctx.log.info(&format!(
                    "[dry-run] would write a plain /etc/resolv.conf with {}",
                    servers.join(" ")
                ));
            } else {
                if let Ok(meta) = fs::symlink_metadata(resolv) {
                    if meta.file_type().is_symlink() {
                        let _ = fs::remove_file(resolv);
                    }
                }
                let mut body = String::from("# Managed by temper: plain resolver mode\n");
                for server in &servers {
                    body.push_str(&format!("nameserver {}\n", server));
                }
                fs::write(resolv, body)?;
            }
            audit_mode(
                ctx,
                "mode-plain",
                &format!(
                    "switched to plain /etc/resolv.conf (remove_resolved={})",
                    remove_resolved
                ),
            );
            Ok("Switched to plain /etc/resolv.conf".into())
        }
    }
}

/// Collect live DNS runtime state. Runs on a worker thread (spawns commands).
pub fn collect_snapshot() -> DnsSnapshot {
    let active = resolved_is_active();
    let config = ResolvedConfig::load();
    let resolv_conf =
        ResolvConf::parse(&fs::read_to_string("/etc/resolv.conf").unwrap_or_default());
    let resolved_installed = have("resolvectl")
        || Path::new("/usr/lib/systemd/systemd-resolved").exists()
        || Path::new("/lib/systemd/systemd-resolved").exists();
    let resolv_is_symlink = fs::symlink_metadata("/etc/resolv.conf")
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    let mut snap = DnsSnapshot {
        resolved_installed,
        resolved_active: active,
        mode: if active {
            DnsMode::SystemdResolved
        } else {
            DnsMode::PlainResolvConf
        },
        resolv_is_symlink,
        backend: if active {
            "systemd-resolved (active)".to_string()
        } else {
            "/etc/resolv.conf".to_string()
        },
        config,
        resolv_conf,
        ..Default::default()
    };
    if active {
        if let Ok(out) = Command::new("resolvectl").arg("status").output() {
            let text = String::from_utf8_lossy(&out.stdout);
            let (global_dns, current_dns, protocols, links) = parse_resolvectl_status(&text);
            snap.global_dns = global_dns;
            snap.current_dns = current_dns;
            snap.protocols = protocols;
            snap.links = links;
        }
        if let Ok(out) = Command::new("resolvectl").arg("statistics").output() {
            let text = String::from_utf8_lossy(&out.stdout);
            snap.cache_stats = parse_resolvectl_statistics(&text);
        }
    }
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_config_parse_render_round_trip_covers_all_directives() {
        let cfg = ResolvedConfig {
            dns: "1.1.1.1#cloudflare-dns.com 9.9.9.9:853#dns.quad9.net".into(),
            fallback_dns: "8.8.8.8 8.8.4.4".into(),
            domains: "example.com ~corp.local ~.".into(),
            dnssec: "allow-downgrade".into(),
            dns_over_tls: "yes".into(),
            cache: "no-negative".into(),
            cache_from_localhost: "no".into(),
            dns_stub_listener: "no".into(),
            dns_stub_listener_extra: "127.0.0.1:5353".into(),
            read_etc_hosts: "yes".into(),
            llmnr: "resolve".into(),
            multicast_dns: "no".into(),
            resolve_unicast_single_label: "yes".into(),
            stale_retention_sec: "1h".into(),
        };
        let rendered = cfg.render();
        assert!(rendered.contains("[Resolve]"));
        for field in FIELDS {
            assert!(
                rendered.contains(&format!("{}={}", field.config_key, cfg.get(field.key))),
                "missing directive {}",
                field.config_key
            );
        }
        let parsed = ResolvedConfig::parse(&rendered);
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn later_drop_in_overrides_earlier_keys() {
        let base = "[Resolve]\nDNS=1.1.1.1\nDNSOverTLS=no\n";
        let dropin_a = "[Resolve]\nDNS=9.9.9.9\n";
        let dropin_b = "[Resolve]\nDNSOverTLS=yes\n";
        let cfg = ResolvedConfig::parse_merged(base, &[dropin_a.to_string(), dropin_b.to_string()]);
        assert_eq!(cfg.dns, "9.9.9.9");
        assert_eq!(cfg.dns_over_tls, "yes");
    }

    #[test]
    fn dns_entry_validation_accepts_supported_forms() {
        for ok in [
            "1.1.1.1",
            "2606:4700:4700::1111",
            "[2606:4700:4700::1111]",
            "1.1.1.1:853",
            "[2606:4700:4700::1111]:853",
            "1.1.1.1#cloudflare-dns.com",
            "1.1.1.1:853#cloudflare-dns.com",
            "[2606:4700:4700::1111]:853#cloudflare-dns.com",
        ] {
            assert!(
                validate_resolved_dns_entry(ok).is_ok(),
                "should accept {ok}"
            );
        }
        for bad in [
            "",
            "not-an-ip",
            "1.1.1.1:0",
            "1.1.1.1:99999",
            "1.1.1.1#",
            "1.1.1.1#bad host",
            "1.1.1.1\n2.2.2.2",
            "1.1.1.1:port",
            "[::1",
            "1.1.1.1#-bad.example",
        ] {
            assert!(
                validate_resolved_dns_entry(bad).is_err(),
                "should reject {bad:?}"
            );
        }
    }

    #[test]
    fn domain_duration_and_enum_validators() {
        assert!(validate_domains("example.com ~corp.local ~.").is_ok());
        assert!(validate_domains("bad!domain").is_err());
        assert!(validate_domains("-bad.com").is_err());
        assert!(validate_duration("0").is_ok());
        assert!(validate_duration("1h").is_ok());
        assert!(validate_duration("1h 30m").is_ok());
        assert!(validate_duration("1d").is_ok());
        assert!(validate_duration("banana").is_err());
        assert!(validate_duration("-1h").is_err());
        assert!(validate_enum("dnssec", "allow-downgrade").is_ok());
        assert!(validate_enum("dnssec", "").is_ok());
        assert!(validate_enum("dnssec", "maybe").is_err());
    }

    #[test]
    fn presets_cover_expected_providers_and_validate() {
        assert!(DNS_PRESETS.len() >= 6);
        let mut cfg = ResolvedConfig::default();
        apply_preset(&mut cfg, &mut ResolvConf::default(), 1);
        assert!(cfg.dns.contains("cloudflare-dns.com"));
        assert_eq!(cfg.dns_over_tls, "yes");
        assert!(validate_config(&cfg).is_ok());
        apply_preset(&mut cfg, &mut ResolvConf::default(), 2);
        assert_eq!(cfg.dnssec, "allow-downgrade");
        assert!(validate_config(&cfg).is_ok());
        let before_toggle = (
            cfg.dns.clone(),
            cfg.dns_over_tls.clone(),
            cfg.dnssec.clone(),
        );
        let stub_idx = DNS_PRESETS
            .iter()
            .position(|p| !p.dns_stub_listener.is_empty())
            .unwrap();
        apply_preset(&mut cfg, &mut ResolvConf::default(), stub_idx);
        assert_eq!(cfg.dns_stub_listener, "no");
        assert_eq!(
            (
                cfg.dns.as_str(),
                cfg.dns_over_tls.as_str(),
                cfg.dnssec.as_str()
            ),
            (
                before_toggle.0.as_str(),
                before_toggle.1.as_str(),
                before_toggle.2.as_str()
            )
        );
        assert!(validate_config(&cfg).is_ok());
    }

    #[test]
    fn presets_include_iranian_servers_and_fill_both_resolver_views() {
        let shecan = DNS_PRESETS
            .iter()
            .find(|p| p.name.contains("Shecan"))
            .expect("Shecan preset");
        assert!(shecan.plain_nameservers.contains(&"185.51.200.1"));
        assert!(shecan.plain_nameservers.contains(&"178.22.122.101"));
        assert!(DNS_PRESETS
            .iter()
            .any(|p| p.plain_nameservers.contains(&"212.80.8.8")));
        let mut cfg = ResolvedConfig::default();
        let mut resolv = ResolvConf::default();
        let idx = DNS_PRESETS
            .iter()
            .position(|p| p.name.contains("Shecan"))
            .unwrap();
        apply_preset(&mut cfg, &mut resolv, idx);
        assert!(cfg.dns.contains("185.51.200.1"));
        assert_eq!(resolv.nameservers, vec!["185.51.200.1", "178.22.122.101"]);
    }

    #[test]
    fn switch_dns_mode_honors_dry_run() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(switch_dns_mode(&mut ctx, DnsMode::SystemdResolved, false).is_ok());
        assert!(switch_dns_mode(&mut ctx, DnsMode::PlainResolvConf, false).is_ok());
        assert!(switch_dns_mode(&mut ctx, DnsMode::PlainResolvConf, true).is_ok());
    }

    #[test]
    fn cloudflare_dot_to_plain_clears_dns_over_tls() {
        let mut cfg = ResolvedConfig::default();
        apply_preset(&mut cfg, &mut ResolvConf::default(), 1);
        assert_eq!(cfg.dns_over_tls, "yes");
        apply_preset(&mut cfg, &mut ResolvConf::default(), 0);
        assert_eq!(cfg.dns, "1.1.1.1 1.0.0.1");
        assert_eq!(cfg.dns_over_tls, "");
        assert_eq!(cfg.dnssec, "");
    }

    #[test]
    fn quad9_dot_to_cloudflare_clears_dns_over_tls_and_dnssec() {
        let mut cfg = ResolvedConfig::default();
        apply_preset(&mut cfg, &mut ResolvConf::default(), 2);
        assert_eq!(cfg.dns_over_tls, "yes");
        assert_eq!(cfg.dnssec, "allow-downgrade");
        apply_preset(&mut cfg, &mut ResolvConf::default(), 0);
        assert_eq!(cfg.dns_over_tls, "");
        assert_eq!(cfg.dnssec, "");
        assert_eq!(cfg.dns, "1.1.1.1 1.0.0.1");
    }

    #[test]
    fn resolvectl_status_and_statistics_parsers() {
        let status = "\
Global
       Protocols: +LLMNR +mDNS -DNSOverTLS DNSSEC=no/unsupported
resolv.conf mode: stub

Link 2 (eth0)
    Current Scopes: DNS
         Protocols: +DefaultRoute +LLMNR -mDNS -DNSOverTLS
Current DNS Server: 1.1.1.1
       DNS Servers: 1.1.1.1 1.0.0.1
        DNS Domain: example.com ~.

Link 7 (wg0)
    Current Scopes: DNS
Current DNS Server: 10.64.0.1
       DNS Servers: 10.64.0.1
        DNS Domain: ~.
";
        let (global, current, protocols, links) = parse_resolvectl_status(status);
        assert!(global.is_empty());
        assert!(current.is_empty());
        assert!(protocols.contains("-DNSOverTLS"));
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].name, "eth0");
        assert_eq!(links[0].dns, vec!["1.1.1.1", "1.0.0.1"]);
        assert_eq!(links[0].current, "1.1.1.1");
        assert_eq!(links[0].domains, vec!["example.com", "~."]);
        assert_eq!(links[1].name, "wg0");
        assert_eq!(links[1].current, "10.64.0.1");

        let stats = "\
Cache
  Current Cache Size: 12
          Cache Hits: 100
        Cache Misses: 50
Transactions
      Current Transactions: 2
";
        let parsed = parse_resolvectl_statistics(stats).unwrap();
        assert_eq!(parsed.current_size, "12");
        assert_eq!(parsed.hits, "100");
        assert_eq!(parsed.misses, "50");
        assert!(parse_resolvectl_statistics("nothing here").is_none());
    }

    #[test]
    fn resolv_conf_fallback_round_trips() {
        let conf = ResolvConf::parse(
            "# comment\nsearch example.com corp.local\ndomain lab.local\nnameserver 1.1.1.1\nnameserver 9.9.9.9\noptions edns0 trust-ad\n",
        );
        assert_eq!(conf.nameservers, vec!["1.1.1.1", "9.9.9.9"]);
        assert_eq!(conf.search, vec!["example.com", "corp.local"]);
        assert_eq!(conf.domain, "lab.local");
        assert_eq!(conf.options, vec!["edns0", "trust-ad"]);
        assert_eq!(ResolvConf::parse(&conf.render()), conf);
    }

    fn unique_tmp(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "temper-dns-{}-{}-{}",
            label,
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn resolved_load_precedence_vendor_run_main_etc_and_sorted_dropins() {
        let dir = unique_tmp("precedence");
        let vendor = dir.join("vendor");
        let run = dir.join("run");
        let etc = dir.join("etc");
        std::fs::create_dir_all(&vendor).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        let main = dir.join("resolved.conf");
        std::fs::write(&main, "[Resolve]\nDNS=3.3.3.3\nDNSSEC=yes\n").unwrap();

        // vendor drop-in sets directives that later layers do not override.
        std::fs::write(
            vendor.join("10-vendor.conf"),
            "[Resolve]\nCache=no\nDomains=vendor.example\n",
        )
        .unwrap();
        // runtime drop-in overrides vendor.
        std::fs::write(run.join("20-run.conf"), "[Resolve]\nCache=yes\n").unwrap();
        // etc drop-ins override main and are sorted; non-.conf files are ignored.
        std::fs::write(etc.join("10-a.conf"), "[Resolve]\nDNS=4.4.4.4\n").unwrap();
        std::fs::write(
            etc.join("90-z.conf"),
            "[Resolve]\nDNS=5.5.5.5\nFallbackDNS=8.8.8.8\n",
        )
        .unwrap();
        std::fs::write(etc.join("99-ignored.txt"), "[Resolve]\nDNS=6.6.6.6\n").unwrap();

        let cfg = ResolvedConfig::load_from(
            vendor.to_str().unwrap(),
            run.to_str().unwrap(),
            main.to_str().unwrap(),
            etc.to_str().unwrap(),
        );
        assert_eq!(cfg.dns, "5.5.5.5");
        assert_eq!(cfg.fallback_dns, "8.8.8.8");
        assert_eq!(cfg.cache, "yes");
        assert_eq!(cfg.domains, "vendor.example");
        assert_eq!(cfg.dnssec, "yes");

        // main overrides run when no etc drop-in sets the same key.
        std::fs::remove_dir_all(&etc).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        let cfg = ResolvedConfig::load_from(
            vendor.to_str().unwrap(),
            run.to_str().unwrap(),
            main.to_str().unwrap(),
            etc.to_str().unwrap(),
        );
        assert_eq!(cfg.dns, "3.3.3.3");
        assert_eq!(cfg.cache, "yes");

        // Missing directories and main config degrade to defaults.
        let missing = ResolvedConfig::load_from(
            dir.join("no-vendor").to_str().unwrap(),
            dir.join("no-run").to_str().unwrap(),
            dir.join("no-main.conf").to_str().unwrap(),
            dir.join("no-etc").to_str().unwrap(),
        );
        assert_eq!(missing, ResolvedConfig::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolved_package_is_skipped_when_service_unit_exists() {
        assert!(resolved_package_needed(false, false, false));
        assert!(!resolved_package_needed(true, false, false));
        assert!(!resolved_package_needed(false, true, false));
        // Unit file present (e.g. split systemd-resolved packaging) skips install.
        assert!(!resolved_package_needed(false, false, true));
        assert!(!resolved_package_needed(false, true, true));
    }
}
