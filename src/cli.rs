// SPDX-License-Identifier: AGPL-3.0-or-later

use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "temper",
    version,
    about = "Set up, harden, and tune a fresh Linux VPS (Debian & RedHat)",
    long_about = "temper - set up, secure and tune a fresh Linux server.\n\nWorks on Debian 12/13, Ubuntu 22.04/24.04+, RHEL 9+, AlmaLinux 9+,\nRocky Linux 9+ and Fedora."
)]
pub struct Cli {
    /// Run without the interactive UI (uses saved config, env and flags)
    #[arg(
        short = 'y',
        long = "unattended",
        visible_alias = "yes",
        alias = "non-interactive"
    )]
    pub unattended: bool,

    /// Show what would be changed without modifying the system
    #[arg(long)]
    pub dry_run: bool,

    /// Load settings from a shell/TOML file or an http(s) URL
    #[arg(long, value_name = "FILE_OR_URL")]
    pub config: Option<String>,

    /// Apply an exported preset payload (base64 of the JSON preset)
    #[arg(long = "config-b64", value_name = "BASE64")]
    pub config_b64: Option<String>,

    /// Print the current preset as JSON and exit
    #[arg(long = "export-json")]
    pub export_json: bool,

    /// Print the current preset as a curl + TEMPER_* env command and exit
    #[arg(long = "export-env")]
    pub export_env: bool,

    /// Print the current preset as a curl + --config-b64 command and exit
    #[arg(long = "export-b64")]
    pub export_b64: bool,

    /// Turn the proxy on now, optionally with a URL
    #[arg(long = "proxy-on", value_name = "URL", num_args = 0..=1, default_missing_value = "")]
    pub proxy_on: Option<String>,

    /// Turn the proxy off (keeps the saved URL, removes managed proxy config)
    #[arg(long = "proxy-off")]
    pub proxy_off: bool,

    /// Print the system health/verification report and exit
    #[arg(long)]
    pub health: bool,

    /// Run the read-only security audit, print the score and exit
    #[arg(long)]
    pub audit: bool,

    /// Ignore and do not write the saved configuration
    #[arg(long)]
    pub no_state: bool,

    /// Delete the saved configuration and start from defaults
    #[arg(long)]
    pub reset_state: bool,

    /// Install this binary to /usr/local/bin/temper
    #[arg(long)]
    pub install: bool,

    /// Confirm and disarm an active SSH rollback safety guard
    #[arg(long = "confirm-ssh")]
    pub confirm_ssh: bool,

    /// Revert modules and uninstall temper (optionally a comma list of modules)
    #[arg(
        long = "uninstall",
        value_name = "MODULES",
        num_args = 0..=1,
        default_missing_value = "all"
    )]
    pub uninstall: Option<String>,

    /// Also remove packages installed by temper during --uninstall
    #[arg(long = "purge-packages")]
    pub purge_packages: bool,

    /// Check GitHub releases for a newer temper version and exit
    #[arg(long = "check-update")]
    pub check_update: bool,

    /// Download, verify and install the latest temper release (pair with --dry-run to preview)
    #[arg(long = "update")]
    pub update: bool,

    /// Scan and reclaim safe disk space (caches, old logs, temp files, old backups; pair with --dry-run to preview)
    #[arg(long = "cleanup")]
    pub cleanup: bool,

    /// Verbose output
    #[arg(short = 'v', long)]
    pub verbose: bool,
}

impl Cli {
    pub fn config_source(&self) -> Option<String> {
        self.config.clone().map(|s| {
            if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("file://") {
                s
            } else {
                PathBuf::from(s).to_string_lossy().to_string()
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parses_config_b64_and_export_flags() {
        let cli = Cli::try_parse_from([
            "temper",
            "--config-b64",
            "eyJwcmVzZXRfbmFtZSI6IngifQ==",
            "--export-json",
        ])
        .unwrap();
        assert_eq!(
            cli.config_b64.as_deref(),
            Some("eyJwcmVzZXRfbmFtZSI6IngifQ==")
        );
        assert!(cli.export_json);
        assert!(!cli.export_env);
        assert!(!cli.export_b64);
        let audit = Cli::try_parse_from(["temper", "--audit"]).unwrap();
        assert!(audit.audit);
    }
}
