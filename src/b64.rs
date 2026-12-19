// SPDX-License-Identifier: AGPL-3.0-or-later

//! Minimal base64 helpers shared by presets, SSH fingerprints and OSC 52.

use anyhow::{anyhow, Result};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode_with(data: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(alphabet[((n >> 18) & 63) as usize] as char);
        out.push(alphabet[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(alphabet[((n >> 6) & 63) as usize] as char);
        } else if pad {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(alphabet[(n & 63) as usize] as char);
        } else if pad {
            out.push('=');
        }
    }
    out
}

pub fn encode(data: &[u8]) -> String {
    encode_with(data, ALPHABET, true)
}

pub fn encode_nopad(data: &[u8]) -> String {
    encode_with(data, ALPHABET, false)
}

pub fn decode(text: &str) -> Result<Vec<u8>> {
    let mut values = Vec::new();
    for ch in text.chars() {
        if ch.is_whitespace() || ch == '=' {
            continue;
        }
        let v = match ch {
            'A'..='Z' => ch as u8 - b'A',
            'a'..='z' => ch as u8 - b'a' + 26,
            '0'..='9' => ch as u8 - b'0' + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            _ => return Err(anyhow!("invalid base64 character '{}'", ch)),
        };
        values.push(v);
    }
    if values.len() % 4 == 1 {
        return Err(anyhow!("truncated base64 payload"));
    }
    let mut out = Vec::with_capacity(values.len() * 3 / 4);
    for chunk in values.chunks(4) {
        let n = ((chunk[0] as u32) << 18)
            | ((chunk.get(1).copied().unwrap_or(0) as u32) << 12)
            | ((chunk.get(2).copied().unwrap_or(0) as u32) << 6)
            | chunk.get(3).copied().unwrap_or(0) as u32;
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_standard_and_url_safe() {
        for raw in [
            b"".as_slice(),
            b"f",
            b"fo",
            b"foo",
            b"foobar",
            b"\x00\xff\x10",
        ] {
            let enc = encode(raw);
            assert_eq!(decode(&enc).unwrap(), raw);
            assert_eq!(decode(enc.trim_end_matches('=')).unwrap(), raw);
        }
        assert_eq!(encode(b"hi"), "aGk=");
        assert_eq!(encode_nopad(b"hi"), "aGk");
        // The decoder accepts URL-safe input too (imports may carry it).
        assert_eq!(decode("-_8").unwrap(), decode("+/8").unwrap());
        // Standard alphabet (not URL-safe) for OpenSSH fingerprints.
        assert_eq!(encode_nopad(&[0xfb, 0xff]), "+/8");
        assert_eq!(encode(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn rejects_invalid_input() {
        assert!(decode("!!!!").is_err());
        assert!(decode("a").is_err());
    }
}
