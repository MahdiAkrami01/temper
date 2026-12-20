// SPDX-License-Identifier: AGPL-3.0-or-later

//! SSL / TLS certificate radar: a small DER X.509 reader, local discovery and
//! an optional live TLS probe.

use crate::b64;
use anyhow::{anyhow, Result};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use std::fs;
use std::path::{Path, PathBuf};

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
}
