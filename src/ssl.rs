// SPDX-License-Identifier: AGPL-3.0-or-later

//! SSL / TLS certificate radar: a small DER X.509 reader, local discovery and
//! an optional live TLS probe.

use crate::audit;
use crate::b64;
use crate::sys::cmd::have;
use crate::sys::Ctx;
use anyhow::{anyhow, Result};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Split `host`, `host:port`, `[::1]:port` or a bare IPv6 address.
pub fn parse_host_port(raw: &str) -> (String, u16) {
    let raw = raw.trim();
    if raw.parse::<std::net::IpAddr>().is_ok() {
        return (raw.to_string(), 443);
    }
    if let Some((host, port)) = raw.rsplit_once(':') {
        if let Ok(port) = port.parse::<u16>() {
            return (host.trim_matches(['[', ']']).to_string(), port);
        }
    }
    (raw.to_string(), 443)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Expired,
    Critical,
    Warning,
    Ok,
}

impl Urgency {
    pub fn classify(days_left: i64) -> Self {
        if days_left < 0 {
            Urgency::Expired
        } else if days_left <= 14 {
            Urgency::Critical
        } else if days_left <= 30 {
            Urgency::Warning
        } else {
            Urgency::Ok
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Urgency::Expired => "EXPIRED",
            Urgency::Critical => "CRITICAL",
            Urgency::Warning => "WARN",
            Urgency::Ok => "OK",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CertInfo {
    pub subject_cn: String,
    pub issuer_cn: String,
    pub sans: Vec<String>,
    pub not_before: Option<DateTime<Utc>>,
    pub not_after: Option<DateTime<Utc>>,
    pub days_left: i64,
    pub urgency: Urgency,
    pub source: String,
    pub verified: Option<bool>,
}

struct Der<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Der<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read(&mut self) -> Option<(u8, &'a [u8])> {
        let tag = *self.data.get(self.pos)?;
        self.pos += 1;
        let mut len = *self.data.get(self.pos)? as usize;
        self.pos += 1;
        if len & 0x80 != 0 {
            let count = len & 0x7f;
            if count == 0 || count > 4 {
                return None;
            }
            len = 0;
            for _ in 0..count {
                len = (len << 8) | *self.data.get(self.pos)? as usize;
                self.pos += 1;
            }
        }
        let end = self.pos.checked_add(len)?;
        let value = self.data.get(self.pos..end)?;
        self.pos = end;
        Some((tag, value))
    }
}

const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
const OID_O: &[u8] = &[0x55, 0x04, 0x0a];
const OID_SAN: &[u8] = &[0x55, 0x1d, 0x11];

fn parse_name(data: &[u8]) -> (String, String) {
    let mut cn = String::new();
    let mut org = String::new();
    // `data` is already the contents of the Name SEQUENCE.
    let mut seq = Der::new(data);
    while let Some((_, set)) = seq.read() {
        let mut set = Der::new(set);
        while let Some((_, atv)) = set.read() {
            let mut atv = Der::new(atv);
            let Some((_, oid)) = atv.read() else { continue };
            let Some((_, value)) = atv.read() else {
                continue;
            };
            let text = String::from_utf8_lossy(value).to_string();
            if oid == OID_CN {
                cn = text;
            } else if oid == OID_O {
                org = text;
            }
        }
    }
    (cn, org)
}

fn parse_asn1_time(tag: u8, value: &[u8]) -> Option<DateTime<Utc>> {
    let text = std::str::from_utf8(value).ok()?;
    let digits: String = text.chars().take_while(|c| c.is_ascii_digit()).collect();
    let (fmt, count) = if tag == 0x17 {
        ("%y%m%d%H%M%S", 12)
    } else {
        ("%Y%m%d%H%M%S", 14)
    };
    if digits.len() < count {
        return None;
    }
    let naive = NaiveDateTime::parse_from_str(&digits[..count], fmt).ok()?;
    Some(Utc.from_utc_datetime(&naive))
}

fn parse_validity(data: &[u8]) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    // `data` is already the contents of the Validity SEQUENCE.
    let mut seq = Der::new(data);
    let not_before = seq
        .read()
        .and_then(|(tag, value)| parse_asn1_time(tag, value));
    let not_after = seq
        .read()
        .and_then(|(tag, value)| parse_asn1_time(tag, value));
    (not_before, not_after)
}

fn parse_sans(data: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut outer = Der::new(data);
    let Some((_, seq)) = outer.read() else {
        return out;
    };
    let mut seq = Der::new(seq);
    while let Some((tag, value)) = seq.read() {
        if tag == 0x82 {
            out.push(String::from_utf8_lossy(value).to_string());
        }
    }
    out
}

/// Parse a DER certificate into the fields the radar displays.
pub fn parse_der_cert(data: &[u8]) -> Option<CertInfo> {
    let mut outer = Der::new(data);
    let (tag, cert) = outer.read()?;
    if tag != 0x30 {
        return None;
    }
    let mut cert = Der::new(cert);
    let (_, tbs) = cert.read()?;
    let (_, _sig_alg) = cert.read()?;
    let (_, _sig) = cert.read()?;
    let mut tbs = Der::new(tbs);
    let mut next = tbs.read()?;
    if next.0 == 0xA0 {
        next = tbs.read()?; // serial
    }
    let _ = next;
    let (_, _signature) = tbs.read()?;
    let (_, issuer) = tbs.read()?;
    let (_, validity) = tbs.read()?;
    let (_, subject) = tbs.read()?;
    let (_, _spki) = tbs.read()?;
    let (issuer_cn, issuer_org) = parse_name(issuer);
    let (subject_cn, _) = parse_name(subject);
    let (not_before, not_after) = parse_validity(validity);
    let mut sans = Vec::new();
    while let Some((tag, value)) = tbs.read() {
        if tag != 0xA3 {
            continue;
        }
        let mut wrapper = Der::new(value);
        let Some((_, extensions)) = wrapper.read() else {
            continue;
        };
        let mut extensions = Der::new(extensions);
        while let Some((_, extension)) = extensions.read() {
            let mut extension = Der::new(extension);
            let Some((_, oid)) = extension.read() else {
                continue;
            };
            if oid != OID_SAN {
                continue;
            }
            let mut field = extension.read();
            if matches!(field, Some((0x01, _))) {
                field = extension.read();
            }
            if let Some((0x04, octets)) = field {
                sans = parse_sans(octets);
            }
        }
    }
    let days_left = not_after.map(|d| (d - Utc::now()).num_days()).unwrap_or(0);
    Some(CertInfo {
        subject_cn,
        issuer_cn: if issuer_cn.is_empty() {
            issuer_org
        } else {
            issuer_cn
        },
        sans,
        not_before,
        not_after,
        days_left,
        urgency: Urgency::classify(days_left),
        source: String::new(),
        verified: None,
    })
}

/// First certificate in a PEM document.
pub fn parse_pem_cert(text: &str) -> Option<CertInfo> {
    let body = text.split("-----BEGIN CERTIFICATE-----").nth(1)?;
    let body = body.split("-----END CERTIFICATE-----").next()?;
    let raw: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    let der = b64::decode(&raw).ok()?;
    parse_der_cert(&der)
}

/// Extract certificate paths from Nginx/Apache configuration text.
pub fn cert_paths_from_config(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let rest = if let Some(rest) = line.strip_prefix("ssl_certificate") {
            rest
        } else if let Some(rest) = line.strip_prefix("SSLCertificateFile") {
            rest
        } else {
            continue;
        };
        let value = rest
            .trim_start_matches(|c: char| c.is_whitespace())
            .trim_end_matches(';')
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        if !value.is_empty() {
            out.push(value);
        }
    }
    out
}

fn walk_certs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 || !dir.is_dir() {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_certs(&path, depth - 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if matches!(ext, "crt" | "pem") && !path.to_string_lossy().ends_with(".key") {
                out.push(path);
            }
        }
    }
}

fn candidate_paths() -> Vec<(PathBuf, String)> {
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    if let Ok(rd) = fs::read_dir("/etc/letsencrypt/live") {
        for entry in rd.flatten() {
            let dir = entry.path();
            for name in ["fullchain.pem", "cert.pem"] {
                let path = dir.join(name);
                if path.is_file() {
                    out.push((path, "letsencrypt".into()));
                    break;
                }
            }
        }
    }
    for caddy in [
        "/var/lib/caddy/.local/share/caddy/certificates",
        "/root/.local/share/caddy/certificates",
    ] {
        let mut found = Vec::new();
        walk_certs(Path::new(caddy), 6, &mut found);
        out.extend(found.into_iter().map(|p| (p, "caddy".into())));
    }
    for dir in [
        "/etc/nginx/sites-enabled",
        "/etc/nginx/conf.d",
        "/etc/apache2/sites-enabled",
        "/etc/httpd/conf.d",
    ] {
        let Ok(rd) = fs::read_dir(dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap_or_default();
            for cert in cert_paths_from_config(&text) {
                out.push((PathBuf::from(cert), format!("config:{}", path.display())));
            }
        }
    }
    out
}

/// Discover and parse local certificates. Runs on a worker thread in the TUI.
pub fn discover_certificates() -> Vec<CertInfo> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (path, origin) in candidate_paths() {
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&canonical) else {
            continue;
        };
        if let Some(mut info) = parse_pem_cert(&text) {
            info.source = format!("{} ({})", origin, canonical.display());
            out.push(info);
        }
    }
    out.sort_by_key(|c| c.days_left);
    out
}

fn system_roots() -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore::empty();
    for path in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/cert.pem",
    ] {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for block in text.split("-----BEGIN CERTIFICATE-----").skip(1) {
            let Some(body) = block.split("-----END CERTIFICATE-----").next() else {
                continue;
            };
            let raw: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            if let Ok(der) = b64::decode(&raw) {
                let _ = roots.add(rustls::pki_types::CertificateDer::from(der));
            }
        }
    }
    roots
}

#[derive(Debug)]
struct RecordAnyCert {
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for RecordAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn connect(host: &str, port: u16) -> Result<std::net::TcpStream> {
    use std::net::ToSocketAddrs;
    use std::time::Duration;
    let addr = format!("{}:{}", host, port)
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| anyhow!("could not resolve {}", host))?;
    let sock = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
    sock.set_read_timeout(Some(Duration::from_secs(5)))?;
    sock.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(sock)
}

fn handshake(
    host: &str,
    port: u16,
    config: rustls::ClientConfig,
) -> (
    Option<Vec<rustls::pki_types::CertificateDer<'static>>>,
    Result<()>,
) {
    let mut sock = match connect(host, port) {
        Ok(sock) => sock,
        Err(e) => return (None, Err(e)),
    };
    let name = match rustls::pki_types::ServerName::try_from(host.to_string()) {
        Ok(name) => name,
        Err(e) => return (None, Err(anyhow!("invalid host name: {}", e))),
    };
    let mut conn = match rustls::ClientConnection::new(std::sync::Arc::new(config), name) {
        Ok(conn) => conn,
        Err(e) => return (None, Err(anyhow!("TLS setup failed: {}", e))),
    };
    let result = conn
        .complete_io(&mut sock)
        .map(|_| ())
        .map_err(|e| anyhow!("TLS handshake failed: {}", e));
    let certs = conn.peer_certificates().map(|c| c.to_vec());
    (certs, result)
}

/// Perform a live TLS handshake and parse the peer's leaf certificate. If
/// verification fails before we capture the certificate, retry with a
/// recording verifier so expired/self-signed certs still show up.
pub fn probe_tls(host: &str, port: u16) -> Result<CertInfo> {
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let verified_config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(system_roots())
        .with_no_client_auth();
    let (certs, result) = handshake(host, port, verified_config);
    let (certs, verified) = match certs {
        Some(certs) if !certs.is_empty() => (certs, result.is_ok()),
        _ => {
            let config = rustls::ClientConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()?
                .dangerous()
                .with_custom_certificate_verifier(std::sync::Arc::new(RecordAnyCert {
                    provider: provider.clone(),
                }))
                .with_no_client_auth();
            let (certs, _) = handshake(host, port, config);
            (certs.unwrap_or_default(), false)
        }
    };
    if let Some(leaf) = certs.first() {
        if let Some(mut info) = parse_der_cert(leaf.as_ref()) {
            info.source = format!("live:{}:{}", host, port);
            info.verified = Some(verified);
            return Ok(info);
        }
    }
    result.map_err(|e| anyhow!("{}", e))?;
    Err(anyhow!("server presented no certificate"))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CertbotStatus {
    pub installed: bool,
    pub timer_active: bool,
}

pub fn valid_hostname(host: &str) -> bool {
    let host = host.trim();
    if host.is_empty() || host.len() > 253 || host.starts_with('-') || host.contains("..") {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

pub fn validate_domains(raw: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for token in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let token = token.trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        if token.chars().any(|c| c.is_control()) || !valid_hostname(&token) {
            return Err(format!("invalid domain '{}'", token));
        }
        if !token.contains('.') {
            return Err(format!("'{}' is not a fully qualified domain", token));
        }
        if !out.contains(&token) {
            out.push(token);
        }
    }
    if out.is_empty() {
        return Err("enter at least one domain".into());
    }
    Ok(out)
}

pub fn validate_email(raw: &str) -> Result<String, String> {
    let email = raw.trim();
    if email.is_empty() || email.len() > 254 || email.chars().any(|c| c.is_control()) {
        return Err("invalid email address".into());
    }
    let (local, domain) = email
        .split_once('@')
        .ok_or_else(|| "email must contain @".to_string())?;
    if local.is_empty()
        || !local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-'))
    {
        return Err("invalid email local part".into());
    }
    if !valid_hostname(domain) || !domain.contains('.') {
        return Err("invalid email domain".into());
    }
    Ok(email.to_string())
}

pub fn valid_webroot(path: &str) -> bool {
    let path = path.trim();
    path.starts_with('/')
        && path.len() > 1
        && !path.contains("..")
        && !path.chars().any(|c| c.is_control() || c.is_whitespace())
}

pub fn parse_issue_input(text: &str) -> Result<(Vec<String>, String, String), String> {
    let parts: Vec<&str> = text.split('|').collect();
    if parts.len() != 3 {
        return Err("expected: <domains> | <email> | <standalone|nginx|apache|/webroot>".into());
    }
    let domains = validate_domains(parts[0])?;
    let email = validate_email(parts[1])?;
    let mode = parts[2].trim().to_string();
    let mode_ok = matches!(mode.as_str(), "standalone" | "nginx" | "apache")
        || (mode.starts_with('/') && valid_webroot(&mode));
    if !mode_ok {
        return Err(format!(
            "invalid mode '{}' (standalone | nginx | apache | /webroot/path)",
            mode
        ));
    }
    Ok((domains, email, mode))
}

pub fn certbot_args(domains: &[String], email: &str, mode: &str) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "certbot".into(),
        "certonly".into(),
        "--non-interactive".into(),
        "--agree-tos".into(),
        "-m".into(),
        email.to_string(),
    ];
    match mode.trim() {
        "standalone" => args.push("--standalone".into()),
        "nginx" => args.push("--nginx".into()),
        "apache" => args.push("--apache".into()),
        other => {
            args.push("--webroot".into());
            args.push("-w".into());
            args.push(other.to_string());
        }
    }
    for domain in domains {
        args.push("-d".into());
        args.push(domain.clone());
    }
    args
}

pub fn valid_cert_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Extract the Let's Encrypt certificate name from a live path such as
/// `/etc/letsencrypt/live/<name>/fullchain.pem`.
pub fn letsencrypt_cert_name(source: &str) -> Option<String> {
    let source = source.trim();
    for marker in ["/etc/letsencrypt/live/", "/etc/letsencrypt/archive/"] {
        if let Some(pos) = source.find(marker) {
            let rest = &source[pos + marker.len()..];
            let name = rest
                .split('/')
                .next()
                .unwrap_or("")
                .trim_end_matches([')', ' ', '/']);
            if valid_cert_name(name) {
                return Some(name.to_string());
            }
        }
    }
    None
}

/// Detect whether either certbot renewal timer unit is active.
fn certbot_timer_active_with(is_active: impl Fn(&str) -> bool) -> bool {
    ["certbot.timer", "certbot-renew.timer"]
        .into_iter()
        .any(is_active)
}

/// Detect certbot and its renewal timer. Runs subprocesses: call on a worker.
pub fn collect_certbot_status() -> CertbotStatus {
    let installed = have("certbot");
    let timer_active = installed
        && certbot_timer_active_with(|unit| {
            Command::new("systemctl")
                .args(["is-active", unit])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
                .unwrap_or(false)
        });
    CertbotStatus {
        installed,
        timer_active,
    }
}

fn audit_certbot(action: &str, target: &str, result: &Result<()>, dry_run: bool) {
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
    audit::append("certs", action, target, result.is_ok(), detail);
}

pub fn certbot_issue(ctx: &mut Ctx, domains: &[String], email: &str, mode: &str) -> Result<String> {
    if domains.is_empty() {
        return Err(anyhow!("no domains supplied"));
    }
    for domain in domains {
        if !valid_hostname(domain) {
            return Err(anyhow!("invalid domain '{}'", domain));
        }
    }
    validate_email(email).map_err(|e| anyhow!(e))?;
    let args = certbot_args(domains, email, mode);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = ctx
        .run_cmd(
            &format!("Issue certificate for {}", domains.join(",")),
            &refs,
        )
        .map_err(|e| anyhow!(e.to_string()));
    audit_certbot("certbot-issue", &domains.join(","), &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        format!(
            "[dry-run] would issue a certificate for {}",
            domains.join(", ")
        )
    } else {
        format!("Issued a certificate for {}", domains.join(", "))
    })
}

pub fn certbot_renew(ctx: &mut Ctx) -> Result<String> {
    let result = ctx
        .run_cmd(
            "Renew certificates",
            &["certbot", "renew", "--non-interactive"],
        )
        .map_err(|e| anyhow!(e.to_string()));
    audit_certbot("certbot-renew", "all", &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        "[dry-run] would renew certificates".into()
    } else {
        "Certificate renewal finished".into()
    })
}

pub fn certbot_delete(ctx: &mut Ctx, cert_name: &str) -> Result<String> {
    let name = cert_name.trim();
    if !valid_cert_name(name) {
        return Err(anyhow!("invalid certificate name '{}'", name));
    }
    if !Path::new(&format!("/etc/letsencrypt/live/{}", name)).exists() {
        return Err(anyhow!(
            "refusing to delete '{}': not a Let's Encrypt certificate",
            name
        ));
    }
    let result = ctx
        .run_cmd(
            &format!("Delete certificate {}", name),
            &[
                "certbot",
                "delete",
                "--non-interactive",
                "--cert-name",
                name,
            ],
        )
        .map_err(|e| anyhow!(e.to_string()));
    audit_certbot("certbot-delete", name, &result, ctx.dry_run);
    result?;
    Ok(if ctx.dry_run {
        format!("[dry-run] would delete {}", name)
    } else {
        format!("Deleted certificate {}", name)
    })
}

/// Install certbot (EPEL first on the RHEL family). Honors `--dry-run`.
pub fn install_certbot(ctx: &mut Ctx) -> Result<String> {
    if ctx.env.supports_epel() && !crate::sys::pkg::pkg_is_installed(ctx, "epel-release") {
        let _ = crate::sys::pkg::pm_install(ctx, &["epel-release".to_string()]);
    }
    crate::sys::pkg::pm_install(ctx, &["certbot".to_string()])?;
    audit::append(
        "ssl",
        "install",
        "certbot",
        true,
        if ctx.dry_run { "dry-run" } else { "installed" },
    );
    Ok(if ctx.dry_run {
        "[dry-run] would install certbot".into()
    } else {
        "certbot installed".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Self-signed demo certificate (CN=demo.example.com, SANs, valid to 2036).
    const PEM: &str = r#"-----BEGIN CERTIFICATE-----
MIIDVTCCAj2gAwIBAgIUd445ZcP2cdO2MKmPYCcbn4pZwGQwDQYJKoZIhvcNAQEL
BQAwMTEZMBcGA1UEAwwQZGVtby5leGFtcGxlLmNvbTEUMBIGA1UECgwLVGVtcGVy
IFRlc3QwHhcNMjYxMjE5MjMxNjMwWhcNMzYxMjE2MjMxNjMwWjAxMRkwFwYDVQQD
DBBkZW1vLmV4YW1wbGUuY29tMRQwEgYDVQQKDAtUZW1wZXIgVGVzdDCCASIwDQYJ
KoZIhvcNAQEBBQADggEPADCCAQoCggEBALhuVDB/MfWUoq/ssTjN0SVVx6UTymjV
gmOKP1Wende6Lx0KEG+vevUtqM//rtrH6h/rUc0djmds1Y7c0zBqNRTUblY7REot
lxlVsyPMNRubBcE0Y9Rzi6GpcluMmyzm2HNHBDrq4OBJ/0HhaPMaLx8hZC5q5R9L
++8nUT5QZgQwJIyDVRLSz7jm/8yCRWVt4i0hMmOvIEu8JmDdDGP3M0z1pWvB5jLa
w/B2yUHtPiHX/Ibkvy1uQK0JY6pt1w1SOkUoyQy5DEc/p+n7FWXqrRqbe8/Q5Ped
gw1efSOunZOxuXgkaUpgysOwG5AULCv5jZrNoht9W+KJtkE1+CYSbq8CAwEAAaNl
MGMwHQYDVR0OBBYEFEIeVb2sVDc2VDiH94kkOJZRu9UcMA8GA1UdEwEB/wQFMAMB
Af8wMQYDVR0RBCowKIIQZGVtby5leGFtcGxlLmNvbYIUd3d3LmRlbW8uZXhhbXBs
ZS5jb20wDQYJKoZIhvcNAQELBQADggEBAExwuq0Ii7Y1lwRqN0p3Q85tu+VIkwIE
aYo1n8mvL98dADYvL+bXU1fw51rZNvNGsJFr/Md4IfqwZ47Cz8HbN+G2lz+XPqIF
on6byEHtTt2Mdc+GDnXn6lHnzkXZza4Y0y68jUpEGA3orFdbiN5byUat/cCQdPPK
mlJ+B2p3isi1B/6/B+QRvk7u4X+UQi1Uue01BCo0NDHKdCyFWNC1mwm0LIaxgcrD
jebSIy+ii/ss4wdEKoeSSHWcQsaMETDWc02mtoUP93VJReHcoTCX2/QhVnCu1pL2
sYEfNX+MEoKpm/Kmcl4A8XHDKcloqPHN5wOi4SYd/lzQ860q6VCxlIo=
-----END CERTIFICATE-----"#;

    #[test]
    fn der_parser_reads_cn_issuer_sans_and_dates() {
        let info = parse_pem_cert(PEM).expect("certificate parses");
        assert_eq!(info.subject_cn, "demo.example.com");
        assert_eq!(info.issuer_cn, "demo.example.com");
        assert!(info.sans.contains(&"demo.example.com".to_string()));
        assert!(info.sans.contains(&"www.demo.example.com".to_string()));
        assert!(info.not_after.is_some());
        assert!(info.days_left > 0);
        assert_eq!(info.urgency, Urgency::Ok);
    }

    #[test]
    fn host_port_parsing() {
        assert_eq!(parse_host_port("example.com"), ("example.com".into(), 443));
        assert_eq!(
            parse_host_port("example.com:8443"),
            ("example.com".into(), 8443)
        );
        assert_eq!(parse_host_port("[::1]:9443"), ("::1".into(), 9443));
        assert_eq!(parse_host_port("2001:db8::1"), ("2001:db8::1".into(), 443));
    }

    #[test]
    fn urgency_classification() {
        assert_eq!(Urgency::classify(-1), Urgency::Expired);
        assert_eq!(Urgency::classify(0), Urgency::Critical);
        assert_eq!(Urgency::classify(14), Urgency::Critical);
        assert_eq!(Urgency::classify(15), Urgency::Warning);
        assert_eq!(Urgency::classify(30), Urgency::Warning);
        assert_eq!(Urgency::classify(31), Urgency::Ok);
    }

    #[test]
    fn nginx_and_apache_directives_are_extracted() {
        let text = "ssl_certificate /etc/letsencrypt/live/a/fullchain.pem;\n# ssl_certificate ignored;\nSSLCertificateFile \"/etc/pki/tls/certs/localhost.crt\"\n";
        assert_eq!(
            cert_paths_from_config(text),
            vec![
                "/etc/letsencrypt/live/a/fullchain.pem".to_string(),
                "/etc/pki/tls/certs/localhost.crt".to_string()
            ]
        );
    }

    #[test]
    fn certbot_validators_parse_input_and_reject_injection() {
        assert_eq!(
            validate_domains("Example.com, www.example.com").unwrap(),
            vec!["example.com", "www.example.com"]
        );
        assert!(validate_domains("").is_err());
        assert!(validate_domains("-bad.com").is_err());
        assert!(validate_domains("localhost").is_err());
        assert!(validate_domains("bad;rm.com").is_err());
        assert!(validate_domains("a..b.com").is_err());
        assert!(validate_email("admin@example.com").is_ok());
        assert!(validate_email("admin").is_err());
        assert!(validate_email("a@b").is_err());
        assert!(validate_email("a b@example.com").is_err());
        let (domains, email, mode) =
            parse_issue_input("example.com | admin@example.com | nginx").unwrap();
        assert_eq!(domains, vec!["example.com"]);
        assert_eq!(email, "admin@example.com");
        assert_eq!(mode, "nginx");
        assert!(parse_issue_input("example.com | admin@example.com | /var/www/html").is_ok());
        assert!(parse_issue_input("example.com | admin@example.com | badmode").is_err());
        assert!(parse_issue_input("example.com | admin@example.com").is_err());
        let args = certbot_args(&["example.com".into()], "a@example.com", "/var/www");
        assert!(args.contains(&"--webroot".to_string()));
        assert!(args.contains(&"-w".to_string()));
        assert!(!args.contains(&"--nginx".to_string()));
        assert!(args.contains(&"example.com".to_string()));
    }

    #[test]
    fn letsencrypt_cert_names_are_extracted_safely() {
        assert_eq!(
            letsencrypt_cert_name("/etc/letsencrypt/live/example.com/fullchain.pem").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            letsencrypt_cert_name("/etc/letsencrypt/live/example.com/privkey.pem").as_deref(),
            Some("example.com")
        );
        assert_eq!(letsencrypt_cert_name("/etc/ssl/certs/demo.pem"), None);
        assert_eq!(
            letsencrypt_cert_name("/etc/letsencrypt/live/../x/fullchain.pem"),
            None
        );
        assert_eq!(
            letsencrypt_cert_name(
                "letsencrypt (/etc/letsencrypt/archive/example.com/fullchain1.pem)"
            )
            .as_deref(),
            Some("example.com")
        );
        assert_eq!(
            letsencrypt_cert_name("letsencrypt (/etc/letsencrypt/live/example.com/fullchain.pem)")
                .as_deref(),
            Some("example.com")
        );
        assert_eq!(
            letsencrypt_cert_name("/etc/letsencrypt/archive/demo.example.com/cert2.pem)")
                .as_deref(),
            Some("demo.example.com")
        );
        assert!(valid_cert_name("example.com-0001"));
        assert!(!valid_cert_name("-bad"));
        assert!(!valid_cert_name("../x"));
    }

    #[test]
    fn certbot_timer_active_with_matches_both_timers() {
        assert!(certbot_timer_active_with(|unit| unit == "certbot.timer"));
        assert!(certbot_timer_active_with(
            |unit| unit == "certbot-renew.timer"
        ));
        assert!(!certbot_timer_active_with(|_| false));
        assert!(!certbot_timer_active_with(|unit| unit == "other.timer"));
    }

    #[test]
    fn certbot_actions_honor_dry_run() {
        let mut ctx = Ctx::new(crate::config::Settings::default(), false, true, false);
        assert!(certbot_issue(
            &mut ctx,
            &["example.com".into()],
            "a@example.com",
            "standalone"
        )
        .is_ok());
        assert!(certbot_issue(
            &mut ctx,
            &["bad domain".into()],
            "a@example.com",
            "standalone"
        )
        .is_err());
        assert!(certbot_issue(&mut ctx, &["example.com".into()], "bad", "standalone").is_err());
        assert!(certbot_renew(&mut ctx).is_ok());
        assert!(certbot_delete(&mut ctx, "temper-nonexistent-cert").is_err());
        assert!(certbot_delete(&mut ctx, "-bad").is_err());
    }
}
