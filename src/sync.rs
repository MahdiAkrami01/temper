// SPDX-License-Identifier: AGPL-3.0-or-later

//! Export / import of the selected modules and non-default settings.
//!
//! Three deterministic formats share one `Preset` model: JSON, a `curl + env`
//! one-liner and a `curl + base64` one-liner. Secrets are stripped unless the
//! caller explicitly opts in.

use crate::b64;
use crate::config::Settings;
use anyhow::{anyhow, Result};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 1;
pub const LAUNCHER_URL: &str =
    "https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh";
pub const SECRET_FIELDS: &[&str] = &["admin_password", "ssh_pubkey"];

/// Fields that describe this run rather than the desired configuration.
const EPHEMERAL: &[&str] = &[
    "config_url",
    "state_file",
    "last_run",
    "last_modules",
    "log_file",
    "dry_run",
    "verbose",
    "modules",
    "preset_name",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub schema_version: u32,
    pub preset_name: String,
    pub modules: Option<Vec<String>>,
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub label: String,
    pub current: String,
    pub incoming: String,
}

pub fn is_secret_field(field: &str) -> bool {
    let name = field
        .trim()
        .strip_prefix("TEMPER_")
        .unwrap_or(field)
        .to_ascii_lowercase();
    SECRET_FIELDS.contains(&name.as_str())
}

/// Strip credentials embedded in a proxy URL (`scheme://user:pass@host`).
pub fn sanitize_proxy_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if let Some(at) = authority.rfind('@') {
        return format!(
            "{}{}{}",
            &url[..scheme_end + 3],
            &authority[at + 1..],
            &rest[authority_end..]
        );
    }
    url.to_string()
}

pub fn display_value(field: &str, value: &str) -> String {
    if is_secret_field(field) {
        if value.is_empty() {
            "(empty)".to_string()
        } else {
            "(set, hidden)".to_string()
        }
    } else if field == "proxy_url" || field == "TEMPER_PROXY_URL" {
        sanitize_proxy_url(value)
    } else {
        value.to_string()
    }
}

impl Preset {
    pub fn from_settings(settings: &Settings, modules: &[String], include_secrets: bool) -> Self {
        let defaults = Settings::default();
        let mut map = BTreeMap::new();
        for (env, field, value) in settings.list_fields() {
            if EPHEMERAL.contains(&field) {
                continue;
            }
            if defaults.get_by_key(env) == Some(value) {
                continue;
            }
            if !include_secrets && is_secret_field(field) {
                continue;
            }
            let value = if !include_secrets && field == "proxy_url" {
                sanitize_proxy_url(value)
            } else {
                value.to_string()
            };
            map.insert(env.to_string(), value);
        }
        let mut modules = modules.to_vec();
        modules.sort_by_key(|m| {
            crate::sys::MODULE_ORDER
                .iter()
                .position(|known| known == m)
                .unwrap_or(usize::MAX)
        });
        Self {
            schema_version: SCHEMA_VERSION,
            preset_name: settings.preset_name.clone(),
            modules: Some(modules),
            settings: map,
        }
    }

    fn to_value(&self) -> Value {
        let mut root = Map::new();
        root.insert("schema_version".into(), Value::from(self.schema_version));
        root.insert("preset_name".into(), Value::from(self.preset_name.clone()));
        if let Some(modules) = &self.modules {
            root.insert(
                "modules".into(),
                Value::Array(modules.iter().map(|m| Value::from(m.clone())).collect()),
            );
        }
        let mut settings = Map::new();
        for (key, value) in &self.settings {
            settings.insert(key.clone(), Value::from(value.clone()));
        }
        root.insert("settings".into(), Value::Object(settings));
        Value::Object(root)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.to_value()).unwrap_or_default()
    }

    pub fn to_json_compact(&self) -> String {
        serde_json::to_string(&self.to_value()).unwrap_or_default()
    }

    fn env_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = vec![("TEMPER_PRESET_NAME".to_string(), self.preset_name.clone())];
        if let Some(modules) = &self.modules {
            pairs.push(("TEMPER_MODULES".to_string(), modules.join(",")));
        }
        pairs.extend(self.settings.clone());
        pairs
    }

    pub fn to_env_command(&self) -> String {
        let assigns = self
            .env_pairs()
            .into_iter()
            .map(|(k, v)| format!("{}={}", k, sh_quote(&v)))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "curl -fsSL {} | sudo env {} sh -s -- --unattended",
            LAUNCHER_URL, assigns
        )
    }

    pub fn to_b64_payload(&self) -> String {
        b64::encode(self.to_json_compact().as_bytes())
    }

    pub fn to_b64_command(&self) -> String {
        format!(
            "curl -fsSL {} | sudo sh -s -- --config-b64 '{}' --unattended",
            LAUNCHER_URL,
            self.to_b64_payload()
        )
    }

    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.is_empty() {
            return Err(anyhow!("empty preset payload"));
        }
        if text.starts_with('{') {
            return Self::from_json(text);
        }
        if text.contains("--config-b64") {
            let payload = extract_b64(text);
            return Self::from_b64(&payload);
        }
        if text.contains("TEMPER_") && text.contains('=') {
            return Self::from_env_text(text);
        }
        match Self::from_b64(text) {
            Ok(preset) => Ok(preset),
            Err(_) => Self::from_env_text(text),
        }
    }

    pub fn from_b64(text: &str) -> Result<Self> {
        let raw = b64::decode(text.trim())?;
        let json = String::from_utf8(raw).map_err(|e| anyhow!("preset is not UTF-8: {}", e))?;
        Self::from_json(&json)
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| anyhow!("invalid preset JSON: {}", e))?;
        let schema_version = value
            .get("schema_version")
            .and_then(Value::as_u64)
            .unwrap_or(SCHEMA_VERSION as u64) as u32;
        let preset_name = value
            .get("preset_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let modules = value.get("modules").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let mut settings = BTreeMap::new();
        if let Some(map) = value.get("settings").and_then(Value::as_object) {
            for (key, raw) in map {
                let text = match raw {
                    Value::String(s) => s.clone(),
                    Value::Bool(b) => {
                        if *b {
                            "1".to_string()
                        } else {
                            "0".to_string()
                        }
                    }
                    Value::Number(n) => n.to_string(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                settings.insert(key.clone(), text);
            }
        }
        Ok(Self {
            schema_version,
            preset_name,
            modules,
            settings,
        })
    }

    pub fn from_env_text(text: &str) -> Result<Self> {
        let mut map = crate::config::parse_shell_kv(text);
        if !map.keys().any(|k| k.starts_with("TEMPER_")) {
            map = env_words(text);
        }
        if map.is_empty() {
            return Err(anyhow!("no TEMPER_* settings found"));
        }
        let preset_name = map.remove("TEMPER_PRESET_NAME").unwrap_or_default();
        let modules = map.remove("TEMPER_MODULES").map(|v| split_modules(&v));
        Ok(Self {
            schema_version: SCHEMA_VERSION,
            preset_name,
            modules,
            settings: map,
        })
    }

    /// Apply settings and (when present) the module list to a `Settings`.
    pub fn apply(&self, settings: &mut Settings) -> usize {
        settings.preset_name = self.preset_name.clone();
        if let Some(modules) = &self.modules {
            settings.modules = modules.join(",");
        }
        let mut applied = 0;
        for (key, value) in &self.settings {
            if settings.set_dotted(key, value.clone()) {
                applied += 1;
            }
        }
        applied
    }

    pub fn apply_selection(&self, selected: &mut [bool; 9]) {
        let Some(modules) = &self.modules else {
            return;
        };
        *selected = [false; 9];
        for (idx, module) in crate::sys::MODULE_ORDER.iter().enumerate() {
            if modules.iter().any(|m| m == module) {
                selected[idx] = true;
            }
        }
    }

    pub fn diff(&self, settings: &Settings, selected: &[bool; 9]) -> Vec<DiffRow> {
        let mut rows = Vec::new();
        if settings.preset_name != self.preset_name {
            rows.push(DiffRow {
                label: "preset_name".into(),
                current: if settings.preset_name.is_empty() {
                    "(empty)".into()
                } else {
                    settings.preset_name.clone()
                },
                incoming: if self.preset_name.is_empty() {
                    "(empty)".into()
                } else {
                    self.preset_name.clone()
                },
            });
        }
        if let Some(modules) = &self.modules {
            let current: Vec<String> = crate::sys::MODULE_ORDER
                .iter()
                .enumerate()
                .filter(|(i, _)| selected.get(*i).copied().unwrap_or(false))
                .map(|(_, m)| m.to_string())
                .collect();
            if current != *modules {
                rows.push(DiffRow {
                    label: "modules".into(),
                    current: current.join(","),
                    incoming: modules.join(","),
                });
            }
        }
        for (key, incoming) in &self.settings {
            let current = settings.get(key).to_string();
            if current != *incoming {
                rows.push(DiffRow {
                    label: key.clone(),
                    current: display_value(key, &current),
                    incoming: display_value(key, incoming),
                });
            }
        }
        rows
    }
}

fn split_modules(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Small POSIX-ish tokenizer good enough for the commands we emit.
fn shell_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let mut single = false;
    let mut double = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            c if c.is_whitespace() && !single && !double => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn env_words(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut after_env = false;
    for word in shell_words(text) {
        if word == "env" {
            after_env = true;
            continue;
        }
        if after_env {
            if word == "sh" || !word.contains('=') {
                break;
            }
            if let Some((k, v)) = word.split_once('=') {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    map
}

fn extract_b64(text: &str) -> String {
    let Some(idx) = text.find("--config-b64") else {
        return text.trim().to_string();
    };
    let rest = text[idx + "--config-b64".len()..].trim();
    let rest = rest.trim_start_matches('=').trim();
    match rest.chars().next() {
        Some(q @ ('\'' | '"')) => rest[1..].split(q).next().unwrap_or("").to_string(),
        _ => rest.split_whitespace().next().unwrap_or("").to_string(),
    }
}

fn osc52_wrapped(payload: &str, tmux: bool, screen: bool) -> String {
    let seq = format!("\x1b]52;c;{}\x07", b64::encode(payload.as_bytes()));
    if tmux {
        format!("\x1bPtmux;\x1b{}\x1b\\", seq)
    } else if screen {
        format!("\x1bP{}\x1b\\", seq)
    } else {
        seq
    }
}

/// OSC 52 clipboard sequence, with tmux/screen passthrough when needed.
pub fn osc52(payload: &str) -> String {
    let tmux = std::env::var_os("TMUX").is_some();
    let screen = std::env::var("TERM")
        .map(|t| t.starts_with("screen"))
        .unwrap_or(false);
    osc52_wrapped(payload, tmux, screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Settings, Vec<String>) {
        let s = Settings {
            preset_name: "Docker Host".into(),
            ssh_port: "2222".into(),
            timezone: "Europe/Berlin".into(),
            no_proxy: "localhost,10.0.0.0/8".into(),
            admin_password: "hunter2".into(),
            ssh_pubkey: "ssh-ed25519 AAAA secret".into(),
            proxy_url: "http://user:pass@10.1.2.3:8080".into(),
            ..Settings::default()
        };
        (s, vec!["system".into(), "ssh".into()])
    }

    #[test]
    fn json_roundtrip_preserves_preset_and_modules() {
        let (s, modules) = sample();
        let p = Preset::from_settings(&s, &modules, false);
        let parsed = Preset::parse(&p.to_json()).unwrap();
        assert_eq!(parsed.preset_name, "Docker Host");
        assert_eq!(
            parsed.modules.as_deref(),
            Some(&["system".to_string(), "ssh".to_string()][..])
        );
        let mut applied = Settings::default();
        parsed.apply(&mut applied);
        assert_eq!(applied.preset_name, "Docker Host");
        assert_eq!(applied.ssh_port, "2222");
        assert_eq!(applied.timezone, "Europe/Berlin");
        assert_eq!(applied.modules, "system,ssh");
    }

    #[test]
    fn auto_update_check_is_exported_and_diffed() {
        let s = Settings {
            auto_update_check: "0".into(),
            ..Settings::default()
        };
        let preset = Preset::from_settings(&s, &["system".into()], false);
        assert_eq!(
            preset
                .settings
                .get("TEMPER_AUTO_UPDATE_CHECK")
                .map(String::as_str),
            Some("0")
        );
        let mut applied = Settings::default();
        preset.apply(&mut applied);
        assert_eq!(applied.auto_update_check, "0");
        let rows = preset.diff(&Settings::default(), &[false; 9]);
        assert!(rows
            .iter()
            .any(|row| row.label == "TEMPER_AUTO_UPDATE_CHECK"));
    }

    #[test]
    fn env_command_roundtrips_with_spaces_and_quotes() {
        let (mut s, modules) = sample();
        s.preset_name = "it's a preset".into();
        s.no_proxy = "a b,c".into();
        let p = Preset::from_settings(&s, &modules, false);
        let cmd = p.to_env_command();
        assert!(cmd.starts_with("curl -fsSL https://raw.githubusercontent.com/"));
        assert!(cmd.contains("--unattended"));
        let parsed = Preset::parse(&cmd).unwrap();
        assert_eq!(parsed.preset_name, "it's a preset");
        assert_eq!(
            parsed.modules.as_deref(),
            Some(&["system".to_string(), "ssh".to_string()][..])
        );
        assert_eq!(parsed.settings.get("TEMPER_NO_PROXY").unwrap(), "a b,c");
    }

    #[test]
    fn b64_command_roundtrips() {
        let (s, modules) = sample();
        let p = Preset::from_settings(&s, &modules, false);
        let cmd = p.to_b64_command();
        assert!(cmd.contains("--config-b64"));
        let parsed = Preset::parse(&cmd).unwrap();
        assert_eq!(parsed.preset_name, "Docker Host");
        assert_eq!(parsed.settings.get("TEMPER_SSH_PORT").unwrap(), "2222");
        // Raw payload works as well.
        assert_eq!(Preset::parse(&p.to_b64_payload()).unwrap(), parsed);
    }

    #[test]
    fn secrets_are_stripped_by_default_and_opt_in_works() {
        let (s, modules) = sample();
        let text = Preset::from_settings(&s, &modules, false).to_json();
        assert!(!text.contains("hunter2"));
        assert!(!text.contains("secret"));
        assert!(!text.contains("user:pass"));
        assert!(text.contains("10.1.2.3:8080"));
        let full = Preset::from_settings(&s, &modules, true).to_json();
        assert!(full.contains("hunter2"));
    }

    #[test]
    fn diff_reports_only_real_changes() {
        let (s, modules) = sample();
        let p = Preset::from_settings(&s, &modules, false);
        let current = Settings {
            ssh_port: "22".into(),
            admin_password: "old-secret".into(),
            ..Settings::default()
        };
        let selected = [false; 9];
        let rows = p.diff(&current, &selected);
        assert!(rows.iter().any(|r| r.label == "TEMPER_SSH_PORT"));
        assert!(rows.iter().any(|r| r.label == "preset_name"));
        assert!(rows.iter().any(|r| r.label == "modules"));
        assert!(rows.iter().all(|r| !r.incoming.contains("hunter2")));
        // Secrets are hidden even when an incoming payload names them by env.
        let mut secret = Preset {
            schema_version: SCHEMA_VERSION,
            preset_name: String::new(),
            modules: None,
            settings: BTreeMap::new(),
        };
        secret
            .settings
            .insert("TEMPER_ADMIN_PASSWORD".into(), "new-secret".into());
        let rows = secret.diff(&current, &selected);
        let row = rows
            .iter()
            .find(|r| r.label == "TEMPER_ADMIN_PASSWORD")
            .expect("password diff");
        assert!(row.current.contains("hidden"));
        assert!(row.incoming.contains("hidden"));
        assert!(!row.current.contains("hunter2"));
        assert!(!row.incoming.contains("new-secret"));
    }

    #[test]
    fn legacy_admin_user_presets_map_to_target_user() {
        let legacy = Preset::from_json(
            r#"{"schema_version":1,"preset_name":"Old","modules":["ssh"],"settings":{"TEMPER_ADMIN_USER":"deploy"}}"#,
        )
        .unwrap();
        let mut applied = Settings::default();
        legacy.apply(&mut applied);
        assert_eq!(applied.admin_user, "deploy");

        let exported = Preset::from_settings(
            &Settings {
                admin_user: "deploy".into(),
                ..Settings::default()
            },
            &["ssh".into()],
            false,
        );
        assert!(exported.settings.contains_key("TEMPER_TARGET_USER"));
        assert!(!exported.settings.contains_key("TEMPER_ADMIN_USER"));

        // Primary TEMPER_TARGET_USER wins when both keys are present.
        let mut both = BTreeMap::new();
        both.insert("TEMPER_ADMIN_USER".to_string(), "legacy".to_string());
        both.insert("TEMPER_TARGET_USER".to_string(), "primary".to_string());
        let preset = Preset {
            schema_version: SCHEMA_VERSION,
            preset_name: String::new(),
            modules: None,
            settings: both,
        };
        let mut target = Settings::default();
        preset.apply(&mut target);
        assert_eq!(target.admin_user, "primary");
    }

    #[test]
    fn osc52_sequence_is_well_formed() {
        assert_eq!(osc52_wrapped("hi", false, false), "\x1b]52;c;aGk=\x07");
        assert!(osc52_wrapped("hi", true, false).starts_with("\x1bPtmux;\x1b\x1b]52;c;"));
        assert!(osc52_wrapped("hi", false, true).starts_with("\x1bP\x1b]52;c;"));
    }
}
