// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{self, is_truthy, Settings};
use crate::health::{self, HealthReport};
use crate::modules::{self, ModuleOutcome};
use crate::sys::{valid_proxy_url, Ctx, EnvInfo, LogLevel, MODULE_ORDER};
use crate::tui::glyphs::Glyphs;
use crate::tui::hitmap::{HitAction, HitMap, ScrollArea};
use crate::tui::meta::{self, build_tree, SettingKind, SettingMeta, TreeRow, PRESETS};
use crate::tui::views::system::SystemDashboard;
use crate::tui::widgets::input::TextInput;
use crate::tui::TuiOptions;
use crate::uninstall;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    System,
    Setup,
    Services,
    Network,
    Logs,
    Tools,
    About,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::System,
        Tab::Setup,
        Tab::Services,
        Tab::Network,
        Tab::Logs,
        Tab::Tools,
        Tab::About,
    ];

    pub fn index(self) -> usize {
        match self {
            Tab::System => 0,
            Tab::Setup => 1,
            Tab::Services => 2,
            Tab::Network => 3,
            Tab::Logs => 4,
            Tab::Tools => 5,
            Tab::About => 6,
        }
    }

    pub fn from_index(idx: usize) -> Tab {
        Self::ALL
            .get(idx % Self::ALL.len())
            .copied()
            .unwrap_or(Tab::System)
    }
}

/// Sidebar sections — 15 destinations grouped under six headings. Every
/// section maps onto one of the preserved backend views and its subviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Dashboard,
    Health,
    Processes,
    Setup,
    HostTime,
    Services,
    CronJobs,
    Network,
    Firewall,
    Ssh,
    Logs,
    Cleanup,
    Vps,
    Revert,
    Config,
    Audit,
    Tools,
    About,
}

pub const SIDEBAR_GROUPS: &[(&str, &[Section])] = &[
    (
        "MONITOR",
        &[Section::Dashboard, Section::Health, Section::Processes],
    ),
    (
        "SYSTEM",
        &[
            Section::Setup,
            Section::HostTime,
            Section::Services,
            Section::CronJobs,
        ],
    ),
    (
        "NETWORK",
        &[Section::Network, Section::Firewall, Section::Ssh],
    ),
    (
        "OPERATIONS",
        &[Section::Logs, Section::Cleanup, Section::Vps],
    ),
    (
        "CONFIG",
        &[Section::Revert, Section::Config, Section::Audit],
    ),
];

/// Every section reachable from the sidebar, in display order.
pub fn sidebar_sections() -> Vec<Section> {
    SIDEBAR_GROUPS
        .iter()
        .flat_map(|(_, sections)| sections.iter().copied())
        .collect()
}

impl Section {
    #[allow(dead_code)]
    pub const ALL: [Section; 18] = [
        Section::Dashboard,
        Section::Health,
        Section::Processes,
        Section::Setup,
        Section::HostTime,
        Section::Services,
        Section::CronJobs,
        Section::Network,
        Section::Firewall,
        Section::Ssh,
        Section::Logs,
        Section::Cleanup,
        Section::Vps,
        Section::Revert,
        Section::Config,
        Section::Audit,
        Section::Tools,
        Section::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::Dashboard => "Dashboard",
            Section::Health => "Health",
            Section::Processes => "Processes",
            Section::Setup => "Setup",
            Section::HostTime => "Host & Time",
            Section::Services => "Services",
            Section::CronJobs => "Cron Jobs",
            Section::Network => "Network",
            Section::Firewall => "Firewall",
            Section::Logs => "Logs",
            Section::Ssh => "SSH Access",
            Section::Revert => "Revert / Uninstall",
            Section::Cleanup => "Disk Cleanup",
            Section::Vps => "VPS Diagnostics",
            Section::Config => "Config & Manifest",
            Section::Audit => "Audit Trail",
            Section::Tools => "Tools",
            Section::About => "About",
        }
    }

    pub fn group(self) -> &'static str {
        for (title, sections) in SIDEBAR_GROUPS {
            if sections.contains(&self) {
                return title;
            }
        }
        if self == Section::Tools {
            "TOOLS"
        } else if self == Section::About {
            "ABOUT"
        } else {
            "MONITOR"
        }
    }

    pub fn tab(self) -> Tab {
        match self {
            Section::Dashboard | Section::Health | Section::Processes => Tab::System,
            Section::Setup => Tab::Setup,
            Section::Services => Tab::Services,
            Section::Network | Section::Firewall | Section::Ssh => Tab::Network,
            Section::Logs => Tab::Logs,
            Section::HostTime
            | Section::CronJobs
            | Section::Revert
            | Section::Tools
            | Section::Cleanup
            | Section::Vps
            | Section::Config
            | Section::Audit => Tab::Tools,
            Section::About => Tab::About,
        }
    }

    /// Uniform single-cell glyph. Wide color emoji are deliberately avoided:
    /// they render at different widths across terminal fonts and break
    /// alignment in the sidebar and lists.
    pub fn icon(self, utf8: bool) -> &'static str {
        if !utf8 {
            return "";
        }
        match self {
            Section::Dashboard => "▦",
            Section::Health => "♥",
            Section::Processes => "▥",
            Section::Setup => "✦",
            Section::HostTime => "◷",
            Section::Services => "▶",
            Section::CronJobs => "↻",
            Section::Network => "⇄",
            Section::Firewall => "▣",
            Section::Ssh => "⌁",
            Section::Logs => "≡",
            Section::Cleanup => "⌫",
            Section::Vps => "▤",
            Section::Revert => "↺",
            Section::Config => "⚙",
            Section::Audit => "≣",
            Section::Tools => "⌘",
            Section::About => "ℹ",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FirewallPreset {
    pub name: &'static str,
    pub desc: &'static str,
    pub ports: &'static [&'static str],
}

pub const FIREWALL_PRESETS: &[FirewallPreset] = &[
    FirewallPreset {
        name: "Web",
        desc: "HTTP and HTTPS web traffic",
        ports: &["80/tcp", "443/tcp"],
    },
    FirewallPreset {
        name: "SSH",
        desc: "Remote shell access",
        ports: &["22/tcp"],
    },
    FirewallPreset {
        name: "Mail",
        desc: "SMTP, submission and mailbox access",
        ports: &["25/tcp", "587/tcp", "465/tcp", "993/tcp", "110/tcp"],
    },
    FirewallPreset {
        name: "DNS",
        desc: "Domain name resolution (TCP and UDP)",
        ports: &["53/tcp", "53/udp"],
    },
    FirewallPreset {
        name: "Docker API",
        desc: "Docker daemon management ports",
        ports: &["2375/tcp", "2376/tcp"],
    },
];

pub fn firewall_preset_enabled(settings: &Settings, preset: &FirewallPreset) -> bool {
    let tokens = firewall_ports_tokens(&settings.firewall_ports);
    preset.ports.iter().all(|p| tokens.iter().any(|t| t == p))
}

pub fn firewall_ports_tokens(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn toggle_firewall_preset(settings: &mut Settings, preset: &FirewallPreset) {
    let mut tokens = firewall_ports_tokens(&settings.firewall_ports);
    let enabled = preset.ports.iter().all(|p| tokens.iter().any(|t| t == p));
    if enabled {
        tokens.retain(|t| !preset.ports.contains(&t.as_str()));
    } else {
        for port in preset.ports {
            if !tokens.iter().any(|t| t == port) {
                tokens.push((*port).to_string());
            }
        }
    }
    settings.firewall_ports = tokens.join(",");
}

/// Proxy target settings exposed through the checkbox checklist modal.
pub const PROXY_TARGET_KEYS: &[(&str, &str, &str)] = &[
    (
        "proxy_apt",
        "APT",
        "Write /etc/apt/apt.conf.d/99proxy on Debian family systems.",
    ),
    (
        "proxy_dnf",
        "DNF / YUM",
        "Write /etc/dnf/dnf.conf proxy settings on RedHat family systems.",
    ),
    (
        "proxy_env",
        "Shell environment",
        "Export proxy variables in the managed profile for future sessions.",
    ),
    (
        "proxy_containers",
        "Containers",
        "Configure Docker/Podman daemon proxy drop-in files.",
    ),
    (
        "proxy_proxychains",
        "proxychains4",
        "Write a proxychains4 configuration for the proxy.",
    ),
];

fn step_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return current;
    }
    if delta >= 0 {
        (current + delta as usize).min(len - 1)
    } else {
        current.saturating_sub(delta.unsigned_abs())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct StatusMsg {
    pub text: String,
    pub kind: StatusKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Modules,
    Tree,
}

/// Which pane owns keyboard focus. Mouse works everywhere regardless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavFocus {
    Sidebar,
    Content,
}

#[derive(Debug, Clone)]
pub struct SetupState {
    pub module_idx: usize,
    pub focus: Focus,
    pub selected_row: usize,
    pub tree_scroll: usize,
    pub module_scroll: usize,
    /// Selection positions the scroll offsets were last synced to. Wheel
    /// scrolling changes only the offsets, so comparing against these keeps a
    /// render from snapping the viewport back to the selection every frame.
    pub last_tree_row: usize,
    pub last_module_pos: usize,
    pub collapsed: BTreeSet<String>,
    pub filter: String,
    pub filter_editing: bool,
}

impl Default for SetupState {
    fn default() -> Self {
        Self {
            module_idx: 1,
            focus: Focus::Modules,
            selected_row: 0,
            tree_scroll: 0,
            module_scroll: 0,
            last_tree_row: usize::MAX,
            last_module_pos: usize::MAX,
            collapsed: BTreeSet::new(),
            filter: String::new(),
            filter_editing: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InputModal {
    pub title: String,
    pub prompt: String,
    pub input: TextInput,
    pub masked: bool,
    pub multiline: bool,
    pub key: String,
    pub env: Option<String>,
    pub default: Option<String>,
    pub hint: Option<String>,
}

impl InputModal {
    pub fn value(&self) -> &str {
        self.input.value()
    }
}

#[derive(Debug, Clone)]
pub struct SelectModal {
    pub title: String,
    pub meta: &'static SettingMeta,
    pub selected: usize,
    pub scroll: usize,
}

#[derive(Debug, Clone)]
pub struct PresetModal {
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct PlanModal {
    pub scroll: usize,
}

#[derive(Debug, Clone, Default)]
pub struct HelpModal {
    pub scroll: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageRow {
    Group(usize),
    Item(usize, usize),
    AddCustom,
    Custom(String),
}

#[derive(Debug, Clone, Default)]
pub struct PackagesModal {
    pub selected: BTreeSet<String>,
    /// Names from TEMPER_PACKAGES that are not in the curated checklist.
    /// They are shown under "Custom packages" and carried through untouched.
    pub custom: BTreeSet<String>,
    pub installed: BTreeSet<String>,
    pub cursor: usize,
    pub adding_custom: bool,
    pub new_custom: TextInput,
}

impl PackagesModal {
    pub fn open(packages_csv: &str) -> Self {
        let all = crate::pkglist::parse_selected(packages_csv);
        let selected = all
            .iter()
            .filter(|p| crate::pkglist::is_known(p))
            .cloned()
            .collect();
        let custom = all
            .iter()
            .filter(|p| !crate::pkglist::is_known(p))
            .cloned()
            .collect();
        let installed = crate::pkglist::all_items()
            .iter()
            .filter(|i| crate::sys::cmd::have(i.binary))
            .map(|i| i.name.to_string())
            .collect();
        Self {
            selected,
            custom,
            installed,
            cursor: 0,
            adding_custom: false,
            new_custom: TextInput::new(""),
        }
    }

    pub fn flat_items() -> Vec<crate::pkglist::PackageItem> {
        crate::pkglist::all_items().into_iter().copied().collect()
    }

    /// Flattened checkbox tree rows: group header, items, add-custom row and
    /// any custom entries.
    pub fn rows(&self) -> Vec<PackageRow> {
        let mut rows = Vec::new();
        for (gi, group) in crate::pkglist::GROUPS.iter().enumerate() {
            rows.push(PackageRow::Group(gi));
            for ii in 0..group.items.len() {
                rows.push(PackageRow::Item(gi, ii));
            }
        }
        rows.push(PackageRow::AddCustom);
        for name in &self.custom {
            rows.push(PackageRow::Custom(name.clone()));
        }
        rows
    }

    pub fn toggle(&mut self) {
        if let Some(row) = self.rows().get(self.cursor).cloned() {
            self.activate_row(row);
        }
    }

    pub fn activate_row(&mut self, row: PackageRow) {
        match row {
            PackageRow::Group(gi) => {
                let Some(group) = crate::pkglist::GROUPS.get(gi) else {
                    return;
                };
                let all_on = group.items.iter().all(|i| self.selected.contains(i.name));
                for item in group.items {
                    if all_on {
                        self.selected.remove(item.name);
                    } else {
                        self.selected.insert(item.name.to_string());
                    }
                }
            }
            PackageRow::Item(gi, ii) => {
                if let Some(item) = crate::pkglist::GROUPS.get(gi).and_then(|g| g.items.get(ii)) {
                    if !self.selected.remove(item.name) {
                        self.selected.insert(item.name.to_string());
                    }
                }
            }
            PackageRow::AddCustom => {
                self.adding_custom = true;
                self.new_custom = TextInput::new("");
            }
            PackageRow::Custom(_) => {}
        }
    }

    pub fn commit_custom(&mut self) {
        let name = self.new_custom.value().trim().to_string();
        if !name.is_empty() {
            if crate::pkglist::is_known(&name) {
                self.selected.insert(name);
            } else {
                self.custom.insert(name);
            }
        }
        self.new_custom.clear();
        self.adding_custom = false;
    }

    /// The TEMPER_PACKAGES value this checklist saves: curated names in
    /// display order, then every custom entry.
    pub fn to_csv(&self) -> String {
        let mut out = crate::pkglist::sync_to_csv(&self.selected, "");
        for custom in &self.custom {
            if !out.split(',').any(|t| t.trim() == custom) {
                if !out.is_empty() {
                    out.push(',');
                }
                out.push_str(custom);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecklistKind {
    ProxyTargets,
    FirewallPresets,
}

#[derive(Debug, Clone)]
pub struct ChecklistEntry {
    pub label: String,
    pub desc: String,
    pub checked: bool,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct ChecklistModal {
    pub kind: ChecklistKind,
    pub cursor: usize,
}

impl ChecklistModal {
    pub fn title(&self) -> &'static str {
        match self.kind {
            ChecklistKind::ProxyTargets => "Proxy Targets — checkbox configuration",
            ChecklistKind::FirewallPresets => "Firewall Presets — checkbox port groups",
        }
    }

    pub fn entries(&self, settings: &Settings) -> Vec<ChecklistEntry> {
        match self.kind {
            ChecklistKind::ProxyTargets => PROXY_TARGET_KEYS
                .iter()
                .map(|(key, label, desc)| {
                    let meta = meta::setting_meta_by_key(key);
                    ChecklistEntry {
                        label: (*label).to_string(),
                        desc: (*desc).to_string(),
                        checked: is_truthy(settings.get(key)),
                        detail: meta
                            .map(|m| format!("{}  •  default: {}", m.env, meta::default_value(m)))
                            .unwrap_or_default(),
                    }
                })
                .collect(),
            ChecklistKind::FirewallPresets => FIREWALL_PRESETS
                .iter()
                .map(|preset| ChecklistEntry {
                    label: preset.name.to_string(),
                    desc: preset.desc.to_string(),
                    checked: firewall_preset_enabled(settings, preset),
                    detail: format!("ports: {}", preset.ports.join(", ")),
                })
                .collect(),
        }
    }

    pub fn toggle(&self, settings: &mut Settings, idx: usize) {
        match self.kind {
            ChecklistKind::ProxyTargets => {
                if let Some((key, _, _)) = PROXY_TARGET_KEYS.get(idx) {
                    let next = if is_truthy(settings.get(key)) {
                        "0"
                    } else {
                        "1"
                    };
                    settings.set(key, next);
                }
            }
            ChecklistKind::FirewallPresets => {
                if let Some(preset) = FIREWALL_PRESETS.get(idx) {
                    toggle_firewall_preset(settings, preset);
                }
            }
        }
    }

    pub fn len(&self, settings: &Settings) -> usize {
        self.entries(settings).len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Section(Section),
    Refresh,
    Help,
    Quit,
    ToggleSidebar,
    Packages,
    Presets,
    ProxyTargets,
    FirewallPresets,
}

impl Command {
    pub const ALL: &'static [Command] = &[
        Command::Section(Section::Dashboard),
        Command::Section(Section::Health),
        Command::Section(Section::Processes),
        Command::Section(Section::Setup),
        Command::Section(Section::HostTime),
        Command::Section(Section::Services),
        Command::Section(Section::CronJobs),
        Command::Section(Section::Network),
        Command::Section(Section::Firewall),
        Command::Section(Section::Ssh),
        Command::Section(Section::Logs),
        Command::Section(Section::Cleanup),
        Command::Section(Section::Vps),
        Command::Section(Section::Revert),
        Command::Section(Section::Config),
        Command::Section(Section::Audit),
        Command::Section(Section::About),
        Command::Refresh,
        Command::Help,
        Command::Packages,
        Command::Presets,
        Command::ProxyTargets,
        Command::FirewallPresets,
        Command::ToggleSidebar,
        Command::Quit,
    ];

    pub fn label(self) -> String {
        match self {
            Command::Section(section) => format!("Go to {}", section.title()),
            Command::Refresh => "Refresh current view".into(),
            Command::Help => "Open keybindings help".into(),
            Command::Quit => "Quit temper".into(),
            Command::ToggleSidebar => "Toggle sidebar".into(),
            Command::Packages => "Edit packages checklist".into(),
            Command::Presets => "Apply a preset".into(),
            Command::ProxyTargets => "Edit proxy targets".into(),
            Command::FirewallPresets => "Edit firewall presets".into(),
        }
    }

    pub fn desc(self) -> &'static str {
        match self {
            Command::Section(section) => section.group(),
            Command::Refresh => "Reload metrics, logs, services or the active view",
            Command::Help => "Show every keybinding and mouse shortcut",
            Command::Quit => "Exit the interface",
            Command::ToggleSidebar => "Collapse or expand the navigation sidebar",
            Command::Packages => "Choose curated packages and add custom entries",
            Command::Presets => "Pick a quick starting point for selected modules",
            Command::ProxyTargets => "Toggle proxy targets with checkboxes",
            Command::FirewallPresets => "Toggle firewall port groups with checkboxes",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Command::Section(_) => "section",
            Command::Refresh => "r",
            Command::Help => "?",
            Command::Quit => "q",
            Command::ToggleSidebar => "Ctrl+B",
            Command::Packages => "k",
            Command::Presets => "p",
            Command::ProxyTargets => "t",
            Command::FirewallPresets => "p",
        }
    }

    pub fn matches(self, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        self.label().to_ascii_lowercase().contains(&q)
            || self.desc().to_ascii_lowercase().contains(&q)
    }
}

#[derive(Debug, Clone)]
pub struct CommandModal {
    pub query: TextInput,
    pub selected: usize,
}

impl CommandModal {
    pub fn new() -> Self {
        Self {
            query: TextInput::new(""),
            selected: 0,
        }
    }

    pub fn filtered(&self) -> Vec<Command> {
        Command::ALL
            .iter()
            .copied()
            .filter(|cmd| cmd.matches(self.query.value()))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    ResetModule,
    ResetConfig,
    RevertSelected,
    FullUninstall,
    Cleanup,
    ServiceAction,
}

#[derive(Debug, Clone)]
pub struct ConfirmModal {
    pub title: String,
    pub lines: Vec<String>,
    pub action: ConfirmAction,
    pub scroll: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshGuardStatus {
    Active,
    ConfirmedAuto,
    ConfirmedManual,
    RolledBack,
}

#[derive(Debug, Clone)]
pub struct SshGuardModal {
    pub deadline_epoch: u64,
    pub port: String,
    pub user: String,
    pub log_offset: u64,
    pub log_file: Option<PathBuf>,
    pub status: SshGuardStatus,
    pub message: String,
}

#[derive(Debug, Clone)]
pub enum Overlay {
    Input(InputModal),
    Select(SelectModal),
    Presets(PresetModal),
    Plan(PlanModal),
    Help(HelpModal),
    Confirm(ConfirmModal),
    SshGuard(SshGuardModal),
    Packages(PackagesModal),
    Checklist(ChecklistModal),
    Commands(CommandModal),
}

#[derive(Debug, Clone, Default)]
pub struct HealthState {
    pub report: Option<HealthReport>,
    pub scroll: usize,
    pub reminder: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    Config,
    Manifest,
}

impl ConfigFile {
    pub fn path(self) -> PathBuf {
        match self {
            ConfigFile::Config => config::default_state_path(),
            ConfigFile::Manifest => crate::manifest::manifest_path(),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ConfigFile::Config => "config.toml",
            ConfigFile::Manifest => "manifest.toml",
        }
    }
    pub fn toggle(self) -> Self {
        match self {
            ConfigFile::Config => ConfigFile::Manifest,
            ConfigFile::Manifest => ConfigFile::Config,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigState {
    pub file: ConfigFile,
    pub scroll: usize,
    /// Last read of the selected file, refreshed on enter, toggle and reset
    /// instead of hitting the disk on every frame.
    pub content: String,
}

impl Default for ConfigState {
    fn default() -> Self {
        Self {
            file: ConfigFile::Config,
            scroll: 0,
            content: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RevertState {
    pub index: usize,
    pub selected: [bool; 9],
    pub purge_packages: bool,
    /// Cached per-module "managed files present" state, refreshed on enter.
    pub module_states: [bool; 9],
}

#[derive(Debug, Default)]
pub struct SystemState {
    /// 0 Overview, 1 Health, 2 Processes
    pub subview: usize,
    pub scroll: usize,
    pub dashboard: Option<SystemDashboard>,
    pub dashboard_rx: Option<Receiver<SystemDashboard>>,
    pub processes: Vec<crate::procs::ProcInfo>,
    pub process_rx: Option<Receiver<Vec<crate::procs::ProcInfo>>>,
}

#[derive(Debug, Default)]
pub struct ServicesState {
    pub rows: Vec<crate::services::ServiceRow>,
    pub rx: Option<Receiver<Vec<crate::services::ServiceRow>>>,
    pub selected: usize,
    pub scroll: usize,
    pub action_rx: Option<Receiver<Result<(), String>>>,
    pub action_label: Option<String>,
}

#[derive(Debug, Default)]
pub struct NetworkState {
    /// 0 Interfaces, 1 Ports, 2 Connections, 3 Firewall, 4 SSH
    pub subview: usize,
    pub snapshot: Option<crate::netinfo::NetworkSnapshot>,
    pub rx: Option<Receiver<crate::netinfo::NetworkSnapshot>>,
    pub selected: usize,
    pub scroll: usize,
    /// Selection the scroll offset was last synced to; wheel scrolling leaves
    /// the selection alone, so the viewport must not snap back to it.
    pub last_selected: usize,
}

#[derive(Debug)]
pub struct LogsState {
    pub sources: Vec<crate::logs::LogSource>,
    pub source_idx: usize,
    pub severity: crate::logs::SeverityFilter,
    pub lines: Vec<String>,
    pub rx: Option<Receiver<Vec<String>>>,
    pub scroll: usize,
}

impl Default for LogsState {
    fn default() -> Self {
        Self {
            sources: crate::logs::log_sources(),
            source_idx: 0,
            severity: crate::logs::SeverityFilter::All,
            lines: Vec::new(),
            rx: None,
            scroll: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Quick,
    Cron,
    Cleanup,
    Vps,
    Revert,
    Config,
    Audit,
}

pub const TOOL_ITEMS: &[(ToolKind, &str, &str)] = &[
    (
        ToolKind::Quick,
        "Host & Time",
        "Hostname, DNS, /etc/hosts, timezone, NTP and admin password",
    ),
    (
        ToolKind::Cron,
        "Cron Jobs",
        "Inspect user and system cron schedules in plain English (read-only)",
    ),
    (
        ToolKind::Cleanup,
        "Disk Cleanup",
        "Reclaim package caches, old logs, temp files and old backups safely",
    ),
    (
        ToolKind::Vps,
        "VPS Diagnostics",
        "CPU, virtualization, disks, kernel command line and init system",
    ),
    (
        ToolKind::Revert,
        "Revert / Uninstall",
        "Restore modified files from backups and optionally purge packages",
    ),
    (
        ToolKind::Config,
        "Config & Manifest",
        "Inspect config.toml and manifest.toml; reset saved config",
    ),
    (
        ToolKind::Audit,
        "Audit Trail",
        "Timestamped record of every change temper performed",
    ),
];

#[derive(Debug, Clone, Default)]
pub struct QuickState {
    pub selected: usize,
    /// Current values of `QUICK_FIELDS`, refreshed on enter and after each
    /// change so rendering never re-reads the disk every frame.
    pub values: Vec<String>,
}

pub const QUICK_FIELDS: &[(&str, &str, &str)] = &[
    (
        "hostname",
        "Hostname",
        "Set the system hostname and 127.0.1.1 hosts entry",
    ),
    (
        "hosts",
        "/etc/hosts entry",
        "Format: <ip> <hostname> [aliases...]",
    ),
    (
        "dns",
        "DNS servers",
        "Comma or space separated IPv4/IPv6 resolver addresses",
    ),
    (
        "timezone",
        "Timezone",
        "IANA timezone such as UTC or Europe/Berlin",
    ),
    ("ntp", "NTP server", "NTP server hostname or address"),
    (
        "password",
        "Admin password",
        "Change the admin user's password (min 6 chars)",
    ),
];

#[derive(Debug, Default)]
pub struct CleanupState {
    pub plan: Option<crate::cleanup::CleanupPlan>,
    pub rx: Option<Receiver<crate::cleanup::CleanupPlan>>,
    pub cursor: usize,
    pub scroll: usize,
    pub message: Option<String>,
}

#[derive(Debug, Default)]
pub struct CronState {
    pub entries: Vec<crate::cronjobs::CronEntry>,
    pub rx: Option<Receiver<Vec<crate::cronjobs::CronEntry>>>,
    pub selected: usize,
    pub scroll: usize,
    pub loaded: bool,
}

#[derive(Debug, Default)]
pub struct VpsState {
    pub info: Option<crate::vpsinfo::VpsInfo>,
    pub rx: Option<Receiver<crate::vpsinfo::VpsInfo>>,
    pub scroll: usize,
}

#[derive(Debug, Clone)]
pub struct AuditState {
    pub records: Vec<crate::audit::AuditRecord>,
    pub filter: crate::audit::StatusFilter,
    pub selected: usize,
    pub scroll: usize,
}

impl Default for AuditState {
    fn default() -> Self {
        Self {
            records: crate::audit::read(500),
            filter: crate::audit::StatusFilter::All,
            selected: 0,
            scroll: 0,
        }
    }
}

#[derive(Debug, Default)]
pub struct UpdateState {
    pub latest: Option<String>,
    pub message: String,
    pub checking: bool,
    pub rx: Option<Receiver<Result<Option<String>, String>>>,
    pub installing: bool,
    pub install_rx: Option<Receiver<Result<String, String>>>,
}

#[derive(Debug, Default)]
pub struct ToolsState {
    pub selected: usize,
    pub active: Option<ToolKind>,
    pub quick: QuickState,
    pub cron: CronState,
    pub cleanup: CleanupState,
    pub vps: VpsState,
    pub audit: AuditState,
    pub update: UpdateState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Pending,
    Running,
    Ok,
    Fail,
}

#[derive(Debug, Clone)]
pub struct RunnerModule {
    pub module: String,
    pub status: RunStatus,
    pub elapsed_ms: Option<u128>,
}

#[derive(Debug, Clone)]
pub enum RunnerJob {
    Apply {
        selected: Vec<String>,
    },
    Revert {
        selected: Vec<String>,
        purge_packages: bool,
        remove_temper: bool,
    },
}

impl RunnerJob {
    pub fn selected(&self) -> &[String] {
        match self {
            RunnerJob::Apply { selected } | RunnerJob::Revert { selected, .. } => selected,
        }
    }
    pub fn title(&self) -> &'static str {
        match self {
            RunnerJob::Apply { .. } => "Running modules",
            RunnerJob::Revert { .. } => "Reverting modules",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RunFinished {
    pub settings: Settings,
    pub selected: Vec<String>,
    pub outcomes: Vec<ModuleOutcome>,
    pub all_ok: bool,
    pub backup_initialized: bool,
    pub backup_root: PathBuf,
    pub log_file: Option<PathBuf>,
    pub reboot_required: bool,
    pub ssh_port_effective: String,
    pub dry_run: bool,
    pub tmpdir: PathBuf,
    pub ssh_guard_armed: bool,
    pub revert: bool,
    pub full_uninstall: bool,
}

pub enum RunnerMsg {
    Started {
        index: usize,
        total: usize,
        module: String,
    },
    Finished {
        index: usize,
        ok: bool,
        elapsed_ms: u128,
    },
    Done(Box<RunFinished>),
}

pub struct RunnerState {
    pub title: String,
    pub modules: Vec<RunnerModule>,
    pub logs: Vec<(LogLevel, String)>,
    pub log_scroll: usize,
    pub auto_scroll: bool,
    pub started: Instant,
    pub current: Option<usize>,
    pub total: usize,
    pub log_rx: Receiver<crate::sys::LogLine>,
    pub msg_rx: Receiver<RunnerMsg>,
}

pub struct TuiOutcome {
    pub aborted: bool,
    pub last_run: Option<RunFinished>,
    pub temp_dirs: Vec<PathBuf>,
}

pub struct App {
    pub settings: Settings,
    pub env: EnvInfo,
    pub glyphs: Glyphs,
    pub dry_run: bool,
    pub verbose: bool,
    pub no_state: bool,
    pub state_loaded: bool,
    pub config_set_proxy_url: bool,
    pub proxy_disabled_for_run: bool,
    pub active_tab: Tab,
    pub selected: [bool; 9],
    pub setup: SetupState,
    pub system_state: SystemState,
    pub health: HealthState,
    pub health_rx: Option<Receiver<HealthReport>>,
    pub services: ServicesState,
    pub network: NetworkState,
    pub logs: LogsState,
    pub tools: ToolsState,
    pub revert: RevertState,
    pub config_view: ConfigState,
    pub overlay: Option<Overlay>,
    pub runner: Option<RunnerState>,
    pub status: Option<StatusMsg>,
    pub last_run: Option<RunFinished>,
    pub temp_dirs: Vec<PathBuf>,
    pending_ctx: Option<Ctx>,
    pub should_quit: bool,
    pub aborted: bool,
    pub hitmap: HitMap,
    pub scroll_max: BTreeMap<ScrollArea, usize>,
    pub section: Section,
    pub sidebar_collapsed: bool,
    pub sidebar_scroll: usize,
    pub sidebar_max_scroll: usize,
    pub sidebar_view_height: usize,
    pub sidebar_groups_collapsed: BTreeSet<&'static str>,
    pub nav_focus: NavFocus,
    pub sidebar_cursor: usize,
    /// Unit and verb awaiting confirmation before a dangerous service action.
    pending_service: Option<(String, String)>,
}

fn initial_selection(settings: &Settings) -> [bool; 9] {
    let mut sel = [false; 9];
    let raw = settings.modules.trim();
    let seed = if raw.is_empty() || raw.eq_ignore_ascii_case("all") {
        let last = settings.last_modules.trim();
        if last.is_empty() {
            "system,packages,memory,tuned,systemd,ssh,security"
        } else {
            last
        }
    } else {
        raw
    };
    for token in seed.split(|c: char| c == ',' || c.is_whitespace()) {
        let token = token.to_ascii_lowercase();
        if let Some(idx) = MODULE_ORDER.iter().position(|m| *m == token) {
            sel[idx] = true;
        }
    }
    sel
}

fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_appended_log(path: &Option<PathBuf>, offset: u64) -> (String, u64) {
    use std::io::{Read, Seek, SeekFrom};
    let Some(path) = path else {
        return (String::new(), offset);
    };
    // Seek instead of reading the whole (possibly huge) log on every frame.
    let Ok(mut file) = fs::File::open(path) else {
        return (String::new(), offset);
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len <= offset {
        return (String::new(), offset);
    }
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return (String::new(), offset);
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return (String::new(), offset);
    }
    (String::from_utf8_lossy(&buf).into_owned(), len)
}

/// Left-arrow navigation in the Setup settings tree. An expanded group
/// collapses in place; an already-collapsed group or a leaf row moves focus
/// back to the Modules pane on the left.
fn tree_left_navigation(row: Option<TreeRow>, collapsed: &mut BTreeSet<String>, focus: &mut Focus) {
    if *focus != Focus::Tree {
        return;
    }
    if let Some(TreeRow::Group { group, .. }) = row {
        if collapsed.contains(group.id) {
            *focus = Focus::Modules;
        } else {
            collapsed.insert(group.id.to_string());
        }
    } else {
        *focus = Focus::Modules;
    }
}

impl App {
    pub fn new(ctx: Ctx, opts: TuiOptions) -> Self {
        let settings = ctx.settings.clone();
        let env = ctx.env.clone();
        let selected = initial_selection(&settings);
        let first_selected = selected.iter().position(|b| *b).unwrap_or(1);
        let temp_dirs = vec![ctx.tmpdir.clone()];
        let mut app = Self {
            settings,
            env,
            glyphs: Glyphs::detect(),
            dry_run: opts.dry_run,
            verbose: opts.verbose,
            no_state: opts.no_state,
            state_loaded: opts.state_loaded,
            config_set_proxy_url: opts.config_set_proxy_url,
            proxy_disabled_for_run: false,
            active_tab: Tab::System,
            selected,
            setup: SetupState {
                module_idx: first_selected,
                ..SetupState::default()
            },
            system_state: SystemState::default(),
            health: HealthState::default(),
            health_rx: None,
            services: ServicesState::default(),
            network: NetworkState::default(),
            logs: LogsState::default(),
            tools: ToolsState::default(),
            revert: RevertState::default(),
            config_view: ConfigState::default(),
            overlay: None,
            runner: None,
            status: None,
            last_run: None,
            temp_dirs,
            pending_ctx: Some(ctx),
            should_quit: false,
            aborted: false,
            hitmap: HitMap::new(),
            scroll_max: BTreeMap::new(),
            section: Section::Dashboard,
            sidebar_collapsed: false,
            sidebar_scroll: 0,
            sidebar_max_scroll: 0,
            sidebar_view_height: 0,
            sidebar_groups_collapsed: BTreeSet::new(),
            nav_focus: NavFocus::Content,
            sidebar_cursor: 0,
            pending_service: None,
        };
        crate::sys::metrics::start();
        app.refresh_dashboard();
        app.refresh_health();
        app.refresh_processes();
        app
    }

    pub fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMsg {
            text: text.into(),
            kind,
        });
    }

    pub fn selected_modules(&self) -> Vec<String> {
        MODULE_ORDER
            .iter()
            .enumerate()
            .filter(|(i, _)| self.selected[*i])
            .map(|(_, m)| m.to_string())
            .collect()
    }

    pub fn selection_count(&self) -> usize {
        self.selected.iter().filter(|b| **b).count()
    }

    pub fn current_module(&self) -> &'static str {
        MODULE_ORDER
            .get(self.setup.module_idx)
            .copied()
            .unwrap_or(MODULE_ORDER[0])
    }

    pub fn visible_modules(&self) -> Vec<usize> {
        MODULE_ORDER
            .iter()
            .enumerate()
            .filter(|(_, m)| meta::module_matches_filter(&self.settings, m, &self.setup.filter))
            .map(|(i, _)| i)
            .collect()
    }

    /// Flattened sidebar rows: `(is_group, label, section)`, honouring which
    /// groups the user collapsed.
    pub fn sidebar_rows(&self) -> Vec<(bool, &'static str, Option<Section>)> {
        let mut rows = Vec::new();
        for (title, sections) in SIDEBAR_GROUPS {
            rows.push((true, *title, None));
            if !self.sidebar_groups_collapsed.contains(title) {
                for section in *sections {
                    rows.push((false, section.title(), Some(*section)));
                }
            }
        }
        rows
    }

    fn sidebar_nav_rows(&self) -> Vec<(bool, &'static str, Option<Section>)> {
        if self.sidebar_collapsed {
            sidebar_sections()
                .into_iter()
                .map(|s| (false, s.title(), Some(s)))
                .collect()
        } else {
            self.sidebar_rows()
        }
    }

    pub fn content_focused(&self) -> bool {
        self.nav_focus == NavFocus::Content
    }

    /// Border style for content panes: bright while content owns the keys,
    /// dim while the sidebar does.
    pub fn content_border(&self) -> ratatui::style::Style {
        if self.content_focused() {
            crate::tui::theme::border_focus()
        } else {
            crate::tui::theme::border()
        }
    }

    pub fn focus_sidebar(&mut self) {
        self.nav_focus = NavFocus::Sidebar;
        let rows = self.sidebar_nav_rows();
        self.sidebar_cursor = rows
            .iter()
            .position(|(is_group, _, section)| !*is_group && *section == Some(self.section))
            .unwrap_or(0);
        self.ensure_sidebar_cursor_visible();
    }

    fn ensure_sidebar_cursor_visible(&mut self) {
        let h = self.sidebar_view_height.max(1);
        if self.sidebar_cursor < self.sidebar_scroll {
            self.sidebar_scroll = self.sidebar_cursor;
        } else if self.sidebar_cursor >= self.sidebar_scroll + h {
            self.sidebar_scroll = self.sidebar_cursor + 1 - h;
        }
        self.sidebar_scroll = self.sidebar_scroll.min(self.sidebar_max_scroll);
    }

    fn collapse_sidebar_group(&mut self, label: &'static str) {
        self.sidebar_groups_collapsed.insert(label);
        let rows = self.sidebar_nav_rows();
        self.sidebar_cursor = self.sidebar_cursor.min(rows.len().saturating_sub(1));
        self.ensure_sidebar_cursor_visible();
    }

    fn expand_sidebar_group(&mut self, label: &'static str) {
        self.sidebar_groups_collapsed.remove(label);
        self.ensure_sidebar_cursor_visible();
    }

    fn sidebar_parent_group(
        rows: &[(bool, &'static str, Option<Section>)],
        cursor: usize,
    ) -> Option<&'static str> {
        rows.iter()
            .take(cursor + 1)
            .rev()
            .find(|(is_group, _, _)| *is_group)
            .map(|(_, label, _)| *label)
    }

    fn key_sidebar(&mut self, key: KeyEvent) {
        let rows = self.sidebar_nav_rows();
        if rows.is_empty() {
            return;
        }
        self.sidebar_cursor = self.sidebar_cursor.min(rows.len() - 1);
        let current_is_group = rows[self.sidebar_cursor].0;
        match key.code {
            KeyCode::Up => self.sidebar_cursor = self.sidebar_cursor.saturating_sub(1),
            KeyCode::Down => {
                if self.sidebar_cursor + 1 < rows.len() {
                    self.sidebar_cursor += 1;
                }
            }
            KeyCode::Home => self.sidebar_cursor = 0,
            KeyCode::End => self.sidebar_cursor = rows.len() - 1,
            KeyCode::PageUp => self.sidebar_cursor = self.sidebar_cursor.saturating_sub(10),
            KeyCode::PageDown => {
                self.sidebar_cursor = (self.sidebar_cursor + 10).min(rows.len() - 1)
            }
            KeyCode::Enter => match rows[self.sidebar_cursor] {
                (true, label, _) => {
                    if self.sidebar_groups_collapsed.contains(label) {
                        self.expand_sidebar_group(label);
                    } else {
                        self.collapse_sidebar_group(label);
                    }
                }
                (false, _, Some(section)) => {
                    self.switch_section(section);
                    self.nav_focus = NavFocus::Content;
                }
                _ => {}
            },
            KeyCode::Char(' ') => {
                let label = if current_is_group {
                    rows[self.sidebar_cursor].1
                } else {
                    Self::sidebar_parent_group(&rows, self.sidebar_cursor).unwrap_or("")
                };
                if !label.is_empty() {
                    if self.sidebar_groups_collapsed.contains(label) {
                        self.expand_sidebar_group(label);
                    } else {
                        self.collapse_sidebar_group(label);
                    }
                }
            }
            KeyCode::Left => {
                if current_is_group {
                    self.collapse_sidebar_group(rows[self.sidebar_cursor].1);
                } else if let Some(label) = Self::sidebar_parent_group(&rows, self.sidebar_cursor) {
                    self.collapse_sidebar_group(label);
                    let after = self.sidebar_nav_rows();
                    if let Some(pos) = after.iter().position(|(g, l, _)| *g && *l == label) {
                        self.sidebar_cursor = pos;
                    }
                }
                self.ensure_sidebar_cursor_visible();
            }
            KeyCode::Right => {
                if current_is_group {
                    self.expand_sidebar_group(rows[self.sidebar_cursor].1);
                } else if let (false, _, Some(section)) = rows[self.sidebar_cursor] {
                    self.switch_section(section);
                    self.nav_focus = NavFocus::Content;
                }
            }
            KeyCode::Tab | KeyCode::Esc => self.nav_focus = NavFocus::Content,
            KeyCode::Char('q') => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
        self.ensure_sidebar_cursor_visible();
    }

    pub(crate) fn ensure_visible_module(&mut self) {
        let visible = self.visible_modules();
        if visible.is_empty() {
            self.setup.selected_row = 0;
            return;
        }
        if !visible.contains(&self.setup.module_idx) {
            self.setup.module_idx = visible[0];
            self.setup.selected_row = 0;
            self.setup.tree_scroll = 0;
        }
    }

    pub fn current_tree_rows(&self) -> Vec<TreeRow> {
        build_tree(
            &self.settings,
            self.current_module(),
            &self.setup.collapsed,
            &self.setup.filter,
        )
    }

    pub(crate) fn clamp_tree_selection(&mut self) {
        let len = self.current_tree_rows().len();
        meta::clamp_index(&mut self.setup.selected_row, len);
    }

    pub fn plan_text(&self) -> String {
        let ctx = Ctx::preview(self.settings.clone(), self.dry_run);
        let selected = self.selected_modules();
        format!(
            "{}\nNothing has been changed yet.",
            modules::plan_summary(&ctx, &selected)
        )
    }

    /// Collect the health report on a worker thread: checks such as
    /// `podman compose -v` can take seconds and must never freeze the UI.
    fn refresh_dashboard(&mut self) {
        if self.system_state.dashboard_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<SystemDashboard>();
        self.system_state.dashboard_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(SystemDashboard::collect());
        });
    }

    fn refresh_processes(&mut self) {
        if self.system_state.process_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::procs::ProcInfo>>();
        self.system_state.process_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::procs::list_processes());
        });
    }

    fn refresh_services(&mut self) {
        if self.services.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::services::ServiceRow>>();
        self.services.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::services::collect());
        });
    }

    fn refresh_network(&mut self) {
        if self.network.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::netinfo::NetworkSnapshot>();
        self.network.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::netinfo::collect_snapshot());
        });
    }

    fn refresh_logs(&mut self) {
        if self.logs.rx.is_some() {
            return;
        }
        if self.logs.sources.is_empty() {
            self.logs.sources = crate::logs::log_sources();
        }
        let Some(source) = self.logs.sources.get(self.logs.source_idx).cloned() else {
            return;
        };
        let severity = self.logs.severity;
        let (tx, rx) = channel::<Vec<String>>();
        self.logs.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::logs::read_system_log(&source, severity));
        });
    }

    fn backup_base(&self) -> PathBuf {
        let raw = self
            .pending_ctx
            .as_ref()
            .map(|c| c.settings.backup_dir.clone())
            .unwrap_or_else(|| self.settings.backup_dir.clone());
        if raw.trim().is_empty() {
            PathBuf::from("/var/backups")
        } else {
            PathBuf::from(raw)
        }
    }

    fn refresh_cleanup(&mut self) {
        if self.tools.cleanup.rx.is_some() {
            return;
        }
        let base = self.backup_base();
        let (tx, rx) = channel::<crate::cleanup::CleanupPlan>();
        self.tools.cleanup.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::cleanup::scan(&base));
        });
    }

    fn refresh_revert_state(&mut self) {
        for (idx, module) in MODULE_ORDER.iter().enumerate() {
            self.revert.module_states[idx] = crate::uninstall::module_has_state(module);
        }
    }

    fn refresh_config_view(&mut self) {
        let path = self.config_view.file.path();
        self.config_view.content = fs::read_to_string(&path).unwrap_or_default();
    }

    fn refresh_quick_values(&mut self) {
        self.tools.quick.values = QUICK_FIELDS
            .iter()
            .map(|(field, _, _)| match *field {
                // Never render a secret, and NTP is applied on keypress.
                "password" => "(hidden)".to_string(),
                "ntp" => "(keypress applies)".to_string(),
                _ => self.quick_current_value(field),
            })
            .collect();
    }

    fn refresh_vps(&mut self) {
        if self.tools.vps.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::vpsinfo::VpsInfo>();
        self.tools.vps.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::vpsinfo::collect());
        });
    }

    fn refresh_cron(&mut self) {
        if self.tools.cron.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::cronjobs::CronEntry>>();
        self.tools.cron.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::cronjobs::collect());
        });
    }

    fn current_proxy(&self) -> Option<String> {
        if self.settings.flag("proxy_enabled") && !self.settings.proxy_url.trim().is_empty() {
            Some(self.settings.proxy_url.clone())
        } else {
            None
        }
    }

    fn refresh_update_check(&mut self) {
        if self.tools.update.rx.is_some() {
            return;
        }
        self.tools.update.checking = true;
        self.tools.update.message = "Checking GitHub releases…".into();
        let proxy = self.current_proxy();
        let (tx, rx) = channel::<Result<Option<String>, String>>();
        self.tools.update.rx = Some(rx);
        std::thread::spawn(move || {
            let current = env!("CARGO_PKG_VERSION");
            let res = crate::selfupdate::check_latest(current, proxy.as_deref())
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn install_update(&mut self, version: String) {
        if self.dry_run {
            self.tools.update.message = format!("[dry-run] would install v{}", version);
            self.set_status(
                format!("[dry-run] would install temper v{}", version),
                StatusKind::Info,
            );
            return;
        }
        if self.tools.update.install_rx.is_some() {
            return;
        }
        self.tools.update.installing = true;
        self.tools.update.message = format!("Installing v{}…", version);
        let proxy = self.current_proxy();
        let (tx, rx) = channel::<Result<String, String>>();
        self.tools.update.install_rx = Some(rx);
        std::thread::spawn(move || {
            let log = crate::sys::Logger::new(None, false, true, None);
            let res = crate::selfupdate::perform_update(&version, proxy.as_deref(), &log)
                .map(|_| version)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn refresh_health(&mut self) {
        if self.health_rx.is_some() {
            return;
        }
        let settings = self.settings.clone();
        let (tx, rx) = channel::<HealthReport>();
        self.health_rx = Some(rx);
        std::thread::spawn(move || {
            let report = health::collect(&settings);
            let _ = tx.send(report);
        });
    }

    pub fn poll_background(&mut self) {
        if let Some(rx) = &self.health_rx {
            match rx.try_recv() {
                Ok(report) => {
                    self.health.report = Some(report);
                    self.health_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.health_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.system_state.dashboard_rx {
            match rx.try_recv() {
                Ok(dash) => {
                    self.system_state.dashboard = Some(dash);
                    self.system_state.dashboard_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.system_state.dashboard_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.system_state.process_rx {
            match rx.try_recv() {
                Ok(procs) => {
                    self.system_state.processes = procs;
                    self.system_state.process_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.system_state.process_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.services.rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.services.rows = rows;
                    self.services.rx = None;
                }
                Err(TryRecvError::Disconnected) => self.services.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.network.rx {
            match rx.try_recv() {
                Ok(snap) => {
                    self.network.snapshot = Some(snap);
                    self.network.rx = None;
                }
                Err(TryRecvError::Disconnected) => self.network.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.logs.rx {
            match rx.try_recv() {
                Ok(lines) => {
                    self.logs.lines = lines;
                    self.logs.rx = None;
                    self.logs.scroll = 0;
                }
                Err(TryRecvError::Disconnected) => self.logs.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools.cleanup.rx {
            match rx.try_recv() {
                Ok(plan) => {
                    self.tools.cleanup.plan = Some(plan);
                    self.tools.cleanup.rx = None;
                    self.tools.cleanup.cursor = 0;
                    self.tools.cleanup.scroll = 0;
                }
                Err(TryRecvError::Disconnected) => self.tools.cleanup.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools.cron.rx {
            match rx.try_recv() {
                Ok(entries) => {
                    self.tools.cron.entries = entries;
                    self.tools.cron.loaded = true;
                    self.tools.cron.rx = None;
                    self.tools.cron.selected = 0;
                    self.tools.cron.scroll = 0;
                }
                Err(TryRecvError::Disconnected) => self.tools.cron.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools.vps.rx {
            match rx.try_recv() {
                Ok(info) => {
                    self.tools.vps.info = Some(info);
                    self.tools.vps.rx = None;
                }
                Err(TryRecvError::Disconnected) => self.tools.vps.rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut service_done: Option<Result<(), String>> = None;
        if let Some(rx) = &self.services.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    service_done = Some(res);
                    self.services.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.services.action_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = service_done {
            let label = self
                .services
                .action_label
                .take()
                .unwrap_or_else(|| "Service action".into());
            match res {
                Ok(()) => {
                    self.set_status(format!("{} ok", label), StatusKind::Ok);
                    self.services.rx = None;
                    self.refresh_services();
                }
                Err(e) => {
                    self.set_status(format!("{} failed: {}", label, e), StatusKind::Error);
                }
            }
        }
        let mut update_checked: Option<Result<Option<String>, String>> = None;
        if let Some(rx) = &self.tools.update.rx {
            match rx.try_recv() {
                Ok(res) => {
                    update_checked = Some(res);
                    self.tools.update.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.tools.update.checking = false;
                    self.tools.update.rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = update_checked {
            self.tools.update.checking = false;
            match res {
                Ok(Some(v)) => {
                    self.tools.update.message =
                        format!("Update available: v{} (press U to install)", v);
                    self.tools.update.latest = Some(v);
                }
                Ok(None) => {
                    self.tools.update.message =
                        format!("temper v{} is up to date", env!("CARGO_PKG_VERSION"));
                    self.tools.update.latest = None;
                }
                Err(e) => {
                    self.tools.update.message = format!("Update check failed: {}", e);
                }
            }
        }
        let mut update_installed: Option<Result<String, String>> = None;
        if let Some(rx) = &self.tools.update.install_rx {
            match rx.try_recv() {
                Ok(res) => {
                    update_installed = Some(res);
                    self.tools.update.install_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.tools.update.installing = false;
                    self.tools.update.install_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = update_installed {
            self.tools.update.installing = false;
            match res {
                Ok(v) => {
                    self.tools.update.message = format!("Updated temper to v{}", v);
                    self.set_status(format!("Updated temper to v{}", v), StatusKind::Ok);
                }
                Err(e) => {
                    self.tools.update.message = format!("Update failed: {}", e);
                    self.set_status(format!("Update failed: {}", e), StatusKind::Error);
                }
            }
        }
    }

    pub fn switch_section(&mut self, section: Section) {
        self.section = section;
        self.active_tab = section.tab();
        self.nav_focus = NavFocus::Content;
        self.status = None;
        match section {
            Section::Dashboard => {
                self.system_state.subview = 0;
                self.system_state.scroll = 0;
                if self.system_state.dashboard.is_none() {
                    self.refresh_dashboard();
                }
            }
            Section::Health => {
                self.system_state.subview = 1;
                self.health.scroll = 0;
                if self.health.report.is_none() || self.health_rx.is_none() {
                    self.refresh_health();
                }
            }
            Section::Processes => {
                self.system_state.subview = 2;
                self.system_state.scroll = 0;
                self.refresh_processes();
            }
            Section::Setup => {}
            Section::HostTime => self.open_tool(ToolKind::Quick),
            Section::Services => {
                if self.services.rows.is_empty() && self.services.rx.is_none() {
                    self.refresh_services();
                }
            }
            Section::CronJobs => self.open_tool(ToolKind::Cron),
            Section::Network => {
                self.network.subview = 0;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            Section::Firewall => {
                self.network.subview = 3;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            Section::Ssh => {
                self.network.subview = 4;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            Section::Logs => {
                if self.logs.lines.is_empty() && self.logs.rx.is_none() {
                    self.refresh_logs();
                }
            }
            Section::Cleanup => self.open_tool(ToolKind::Cleanup),
            Section::Vps => self.open_tool(ToolKind::Vps),
            Section::Revert => {
                self.tools.active = Some(ToolKind::Revert);
                self.refresh_revert_state();
            }
            Section::Config => {
                self.tools.active = Some(ToolKind::Config);
                self.config_view.scroll = 0;
                self.refresh_config_view();
            }
            Section::Audit => {
                self.tools.active = Some(ToolKind::Audit);
                self.tools.audit.records = crate::audit::read(500);
                self.tools.audit.selected = 0;
                self.tools.audit.scroll = 0;
            }
            Section::Tools => {
                self.tools.active = None;
                self.tools.audit.records = crate::audit::read(500);
            }
            Section::About => {}
        }
    }

    fn switch_tab(&mut self, tab: Tab) {
        let section = match tab {
            Tab::System => Section::Dashboard,
            Tab::Setup => Section::Setup,
            Tab::Services => Section::Services,
            Tab::Network => Section::Network,
            Tab::Logs => Section::Logs,
            Tab::Tools => Section::Tools,
            Tab::About => Section::About,
        };
        self.switch_section(section);
    }

    fn open_help(&mut self) {
        self.overlay = Some(Overlay::Help(HelpModal::default()));
    }

    fn open_presets(&mut self) {
        self.overlay = Some(Overlay::Presets(PresetModal { selected: 0 }));
    }

    fn open_packages(&mut self) {
        self.overlay = Some(Overlay::Packages(PackagesModal::open(
            &self.settings.packages,
        )));
    }

    fn open_checklist(&mut self, kind: ChecklistKind) {
        self.overlay = Some(Overlay::Checklist(ChecklistModal { kind, cursor: 0 }));
    }

    fn open_commands(&mut self) {
        self.overlay = Some(Overlay::Commands(CommandModal::new()));
    }

    fn open_plan(&mut self) {
        if self.selection_count() == 0 {
            self.set_status("Select at least one module first", StatusKind::Warn);
            return;
        }
        self.overlay = Some(Overlay::Plan(PlanModal { scroll: 0 }));
    }

    fn open_setting_input(&mut self, meta: &'static SettingMeta) {
        self.overlay = Some(Overlay::Input(InputModal {
            title: format!("{} — {}", meta.module, meta.label),
            prompt: meta.desc.to_string(),
            input: if matches!(meta.kind, SettingKind::MultilineText) {
                TextInput::multiline(self.settings.get(meta.key))
            } else {
                TextInput::new(self.settings.get(meta.key))
            },
            masked: matches!(meta.kind, SettingKind::Password),
            multiline: matches!(meta.kind, SettingKind::MultilineText),
            key: meta.key.to_string(),
            env: Some(meta.env.to_string()),
            default: Some(meta::default_value(meta)),
            hint: Some(meta.hint.to_string()),
        }));
    }

    fn open_enum_picker(&mut self, meta: &'static SettingMeta) {
        let SettingKind::Enum(options) = meta.kind else {
            return;
        };
        let current = self.settings.get(meta.key).to_ascii_lowercase();
        let selected = options
            .iter()
            .position(|o| o.value.eq_ignore_ascii_case(&current))
            .unwrap_or(0);
        self.overlay = Some(Overlay::Select(SelectModal {
            title: format!("{} — {}", meta.module, meta.label),
            meta,
            selected,
            scroll: 0,
        }));
    }

    fn toggle_bool_key(&mut self, key: &str) {
        let current = self.settings.get(key);
        let next = if is_truthy(current) { "0" } else { "1" };
        self.settings.set(key, next);
    }

    fn activate_tree_row(&mut self) {
        let rows = self.current_tree_rows();
        let Some(row) = rows.get(self.setup.selected_row).cloned() else {
            return;
        };
        match row {
            TreeRow::Group {
                group,
                toggle,
                open,
                ..
            } => {
                if group.id == "packages_packages" {
                    self.open_packages();
                    return;
                }
                if let Some(meta) = toggle {
                    if matches!(meta.kind, SettingKind::Bool) {
                        self.toggle_bool_key(meta.key);
                    } else {
                        self.open_enum_picker(meta);
                    }
                } else if open {
                    self.setup.collapsed.insert(group.id.to_string());
                } else {
                    self.setup.collapsed.remove(group.id);
                }
                self.clamp_tree_selection();
            }
            TreeRow::Setting { meta, .. } => {
                if meta.key == "packages" {
                    // The CSV text field is backed by the checkbox tree.
                    self.open_packages();
                    return;
                }
                match meta.kind {
                    SettingKind::Bool => self.toggle_bool_key(meta.key),
                    SettingKind::Enum(_) => self.open_enum_picker(meta),
                    SettingKind::Text | SettingKind::Password | SettingKind::MultilineText => {
                        self.open_setting_input(meta)
                    }
                }
            }
        }
    }

    fn space_tree_row(&mut self) {
        let rows = self.current_tree_rows();
        let Some(row) = rows.get(self.setup.selected_row).cloned() else {
            return;
        };
        match row {
            TreeRow::Group {
                group,
                toggle,
                open,
                ..
            } => {
                if group.id == "packages_packages" {
                    self.open_packages();
                    return;
                }
                if let Some(meta) = toggle {
                    if matches!(meta.kind, SettingKind::Bool) {
                        self.toggle_bool_key(meta.key);
                    } else if matches!(meta.kind, SettingKind::Enum(_)) {
                        meta::cycle_enum(&mut self.settings, meta, true);
                    }
                } else if open {
                    self.setup.collapsed.insert(group.id.to_string());
                } else {
                    self.setup.collapsed.remove(group.id);
                }
                self.clamp_tree_selection();
            }
            TreeRow::Setting { meta, .. } => {
                if meta.key == "packages" {
                    self.open_packages();
                    return;
                }
                match meta.kind {
                    SettingKind::Bool => self.toggle_bool_key(meta.key),
                    SettingKind::Enum(_) => {
                        meta::cycle_enum(&mut self.settings, meta, true);
                    }
                    SettingKind::Text | SettingKind::Password | SettingKind::MultilineText => {
                        self.open_setting_input(meta)
                    }
                }
            }
        }
    }

    fn reset_highlighted(&mut self) {
        let rows = self.current_tree_rows();
        let Some(row) = rows.get(self.setup.selected_row).cloned() else {
            return;
        };
        let key = match row {
            TreeRow::Group { toggle, .. } => toggle.map(|m| m.key),
            TreeRow::Setting { meta, .. } => Some(meta.key),
        };
        if let Some(key) = key {
            if meta::reset_setting(&mut self.settings, key) {
                self.set_status(format!("Reset {} to default", key), StatusKind::Ok);
            } else {
                self.set_status(format!("{} is already at default", key), StatusKind::Info);
            }
        } else {
            self.set_status(
                "Highlight a setting or toggle group to reset",
                StatusKind::Info,
            );
        }
    }

    fn open_reset_module_confirm(&mut self) {
        let module = self.current_module().to_string();
        let count = meta::module_modified_count(&self.settings, &module);
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("Reset module — {}", module),
            lines: vec![
                format!(
                    "Reset all {} modified setting(s) in '{}' to their defaults?",
                    count, module
                ),
                "This only changes the current form values; nothing on disk changes yet."
                    .to_string(),
            ],
            action: ConfirmAction::ResetModule,
            scroll: 0,
        }));
    }

    fn make_action_ctx(&mut self) -> Ctx {
        let mut ctx = if let Some(mut c) = self.pending_ctx.take() {
            c.settings = self.settings.clone();
            c.dry_run = self.dry_run;
            c.verbose = self.verbose;
            c.ssh_port_effective = if self.settings.ssh_port.trim().is_empty() {
                "22".into()
            } else {
                self.settings.ssh_port.clone()
            };
            c
        } else {
            let ctx = Ctx::new(self.settings.clone(), false, self.dry_run, self.verbose);
            self.temp_dirs.push(ctx.tmpdir.clone());
            ctx
        };
        ctx.proxy_disabled_for_run = self.proxy_disabled_for_run;
        ctx.config_set_proxy_url = self.config_set_proxy_url;
        ctx.log.console = false;
        ctx.log.tx = None;
        ctx
    }

    fn save_state_after_action(&mut self) -> Result<(), String> {
        if self.dry_run || self.no_state {
            return Ok(());
        }
        config::save_state(&mut self.settings, false, false).map_err(|e| e.to_string())
    }

    fn proxy_quick_action(&mut self, on: bool) {
        if self.current_module() != "proxy" {
            return;
        }
        if on {
            let url = modules::proxy::effective_proxy_url(&self.settings);
            if url.is_empty() {
                self.set_status("Set a Proxy URL first", StatusKind::Warn);
                return;
            }
            if !valid_proxy_url(&url) {
                self.set_status(format!("Invalid proxy URL: {}", url), StatusKind::Error);
                return;
            }
            self.settings.proxy_url = url;
            self.settings.proxy_enabled = "1".into();
            self.proxy_disabled_for_run = false;
        } else {
            self.settings.proxy_enabled = "0".into();
            self.proxy_disabled_for_run = true;
        }
        let mut ctx = self.make_action_ctx();
        let result = if on {
            modules::proxy::run(&mut ctx)
        } else {
            modules::proxy::proxy_remove_all(&mut ctx).map(|_| {
                ctx.settings.proxy_enabled = "0".into();
            })
        };
        match result {
            Ok(()) => {
                self.settings = ctx.settings;
                let badge = modules::proxy::proxy_badge_text(&self.settings);
                let save_note = match self.save_state_after_action() {
                    Ok(()) => String::new(),
                    Err(e) => format!(" (state not saved: {})", e),
                };
                let msg = if on {
                    format!("Proxy applied: {}{}", badge, save_note)
                } else {
                    format!("Proxy removed (URL kept saved): {}{}", badge, save_note)
                };
                self.set_status(msg, StatusKind::Ok);
            }
            Err(e) => {
                self.set_status(format!("Proxy action failed: {}", e), StatusKind::Error);
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        match self.overlay.as_mut() {
            Some(Overlay::Input(modal)) => modal.input.handle_paste(text),
            Some(Overlay::Commands(modal)) => modal.query.handle_paste(text),
            Some(Overlay::Packages(modal)) if modal.adding_custom => {
                modal.new_custom.handle_paste(text)
            }
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            if self.runner.is_some() {
                // Exiting now would kill the worker thread mid-apply and could
                // leave the system half-configured; wait for it to finish.
                self.set_status(
                    "Wait for the current run to finish before quitting",
                    StatusKind::Warn,
                );
                return;
            }
            self.should_quit = true;
            if self.last_run.is_none() {
                self.aborted = true;
            }
            return;
        }
        if self.overlay.is_some() {
            self.handle_overlay_key(key);
            return;
        }
        if self.runner.is_some() {
            self.key_runner(key);
            return;
        }
        let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let is_alt = key.modifiers.contains(KeyModifiers::ALT);
        if is_ctrl && matches!(key.code, KeyCode::Char('k') | KeyCode::Char('K')) {
            self.open_commands();
            return;
        }
        if is_ctrl && matches!(key.code, KeyCode::Char('b') | KeyCode::Char('B')) {
            self.sidebar_collapsed = !self.sidebar_collapsed;
            let rows = self.sidebar_nav_rows();
            self.sidebar_cursor = self.sidebar_cursor.min(rows.len().saturating_sub(1));
            return;
        }
        // While editing the Setup filter every printable key belongs to the
        // filter: `1`-`7`, `[`, `]` and `?` must not switch tabs or open help.
        let editing_filter = self.active_tab == Tab::Setup && self.setup.filter_editing;
        if !editing_filter {
            if key.code == KeyCode::F(1) || (key.code == KeyCode::Char('i') && !is_ctrl && !is_alt)
            {
                self.switch_section(Section::About);
                return;
            }
            if matches!(key.code, KeyCode::Char('?')) {
                self.open_help();
                return;
            }
            match key.code {
                KeyCode::Char(c @ '1'..='7') if !is_ctrl => {
                    let idx = (c as u8 - b'1') as usize;
                    self.switch_tab(Tab::from_index(idx));
                    return;
                }
                KeyCode::Char('[') => {
                    let idx = (self.active_tab.index() + Tab::ALL.len() - 1) % Tab::ALL.len();
                    self.switch_tab(Tab::from_index(idx));
                    return;
                }
                KeyCode::Char(']') => {
                    let idx = (self.active_tab.index() + 1) % Tab::ALL.len();
                    self.switch_tab(Tab::from_index(idx));
                    return;
                }
                _ => {}
            }
        }
        // Keyboard-only pane switching: Sidebar <-> Content.
        if key.code == KeyCode::F(2)
            || key.code == KeyCode::BackTab
            || (key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::SHIFT))
            || (is_ctrl && key.code == KeyCode::Left)
        {
            if self.nav_focus == NavFocus::Sidebar {
                self.nav_focus = NavFocus::Content;
            } else {
                self.focus_sidebar();
            }
            return;
        }
        if self.nav_focus == NavFocus::Sidebar {
            self.key_sidebar(key);
            return;
        }
        match self.active_tab {
            Tab::System => self.key_system(key),
            Tab::Setup => self.key_setup(key),
            Tab::Services => self.key_services(key),
            Tab::Network => self.key_network(key),
            Tab::Logs => self.key_logs(key),
            Tab::Tools => self.key_tools(key),
            Tab::About => self.key_about(key),
        }
    }

    pub fn handle_mouse(&mut self, event: MouseEvent) {
        if matches!(event.kind, MouseEventKind::Moved) {
            return;
        }
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(action) = self.hitmap.hit(event.column, event.row).cloned() else {
                    return;
                };
                if self.runner.is_some() {
                    return;
                }
                self.handle_hit(action);
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let down = matches!(event.kind, MouseEventKind::ScrollDown);
                let Some((area, delta)) = self.hitmap.route_wheel(event.column, event.row, down)
                else {
                    return;
                };
                self.apply_scroll(area, delta);
            }
            _ => {}
        }
    }

    fn scroll_clamped(&self, value: usize, delta: isize, area: ScrollArea) -> usize {
        let max = self.scroll_max.get(&area).copied();
        match max {
            Some(m) => HitMap::scroll_delta(value, delta, m),
            None => HitMap::scroll_delta(value, delta, usize::MAX / 4),
        }
    }

    fn apply_scroll(&mut self, area: ScrollArea, delta: isize) {
        match area {
            ScrollArea::Sidebar => {
                let m = self.sidebar_max_scroll;
                self.sidebar_scroll = HitMap::scroll_delta(self.sidebar_scroll, delta, m);
            }
            ScrollArea::System | ScrollArea::Processes => {
                let next = self.scroll_clamped(self.system_state.scroll, delta, area);
                self.system_state.scroll = next;
            }
            ScrollArea::Health => {
                let next = self.scroll_clamped(self.health.scroll, delta, area);
                self.health.scroll = next;
            }
            ScrollArea::SetupTree => {
                let next = self.scroll_clamped(self.setup.tree_scroll, delta, area);
                self.setup.tree_scroll = next;
            }
            ScrollArea::SetupModules => {
                // Wheel scrolls the list viewport; it must not move the
                // selection (which would fight the user's scrolling).
                let next = self.scroll_clamped(self.setup.module_scroll, delta, area);
                self.setup.module_scroll = next;
            }
            ScrollArea::Services => {
                let len = self.services.rows.len();
                if len > 0 {
                    let next = if delta >= 0 {
                        (self.services.selected + delta as usize).min(len - 1)
                    } else {
                        self.services.selected.saturating_sub(delta.unsigned_abs())
                    };
                    self.services.selected = next;
                    self.services.scroll = next.saturating_sub(2);
                }
            }
            ScrollArea::Network => {
                let next = self.scroll_clamped(self.network.scroll, delta, area);
                self.network.scroll = next;
            }
            ScrollArea::Logs => {
                let next = self.scroll_clamped(self.logs.scroll, delta, area);
                self.logs.scroll = next;
            }
            ScrollArea::ToolsMenu => {
                let len = TOOL_ITEMS.len();
                if len > 0 {
                    let next = if delta >= 0 {
                        (self.tools.selected + delta as usize).min(len - 1)
                    } else {
                        self.tools.selected.saturating_sub(delta.unsigned_abs())
                    };
                    self.tools.selected = next;
                }
            }
            ScrollArea::ToolsBody => match self.tools.active {
                Some(ToolKind::Vps) => {
                    let next = self.scroll_clamped(self.tools.vps.scroll, delta, area);
                    self.tools.vps.scroll = next;
                }
                Some(ToolKind::Config) => {
                    let next = self.scroll_clamped(self.config_view.scroll, delta, area);
                    self.config_view.scroll = next;
                }
                Some(ToolKind::Cleanup) => {
                    let len = self
                        .tools
                        .cleanup
                        .plan
                        .as_ref()
                        .map(|p| p.candidates.len())
                        .unwrap_or(0);
                    if len > 0 {
                        let next = if delta >= 0 {
                            (self.tools.cleanup.cursor + delta as usize).min(len - 1)
                        } else {
                            self.tools
                                .cleanup
                                .cursor
                                .saturating_sub(delta.unsigned_abs())
                        };
                        self.tools.cleanup.cursor = next;
                    }
                }
                Some(ToolKind::Cron) => {
                    let len = self.tools.cron.entries.len();
                    if len > 0 {
                        let next = if delta >= 0 {
                            (self.tools.cron.selected + delta as usize).min(len - 1)
                        } else {
                            self.tools
                                .cron
                                .selected
                                .saturating_sub(delta.unsigned_abs())
                        };
                        self.tools.cron.selected = next;
                    }
                }
                Some(ToolKind::Audit) => {
                    let len = crate::audit::filter(
                        &self.tools.audit.records,
                        "",
                        self.tools.audit.filter,
                    )
                    .len();
                    if len > 0 {
                        let next = if delta >= 0 {
                            (self.tools.audit.selected + delta as usize).min(len - 1)
                        } else {
                            self.tools
                                .audit
                                .selected
                                .saturating_sub(delta.unsigned_abs())
                        };
                        self.tools.audit.selected = next;
                    }
                }
                Some(ToolKind::Revert) => {
                    let len = MODULE_ORDER.len() + 1;
                    let next = if delta >= 0 {
                        (self.revert.index + delta as usize).min(len - 1)
                    } else {
                        self.revert.index.saturating_sub(delta.unsigned_abs())
                    };
                    self.revert.index = next;
                }
                Some(ToolKind::Quick) => {
                    let len = QUICK_FIELDS.len() + 1;
                    let next = if delta >= 0 {
                        (self.tools.quick.selected + delta as usize).min(len - 1)
                    } else {
                        self.tools
                            .quick
                            .selected
                            .saturating_sub(delta.unsigned_abs())
                    };
                    self.tools.quick.selected = next;
                }
                _ => {}
            },
            ScrollArea::Modal => {
                let checklist_len = match &self.overlay {
                    Some(Overlay::Checklist(m)) => m.len(&self.settings),
                    _ => 0,
                };
                let modal_max = self
                    .scroll_max
                    .get(&ScrollArea::Modal)
                    .copied()
                    .unwrap_or(0);
                let Some(overlay) = self.overlay.as_mut() else {
                    return;
                };
                match overlay {
                    Overlay::Plan(modal) => {
                        modal.scroll = HitMap::scroll_delta(modal.scroll, delta, modal_max);
                    }
                    Overlay::Help(modal) => {
                        modal.scroll = HitMap::scroll_delta(modal.scroll, delta, modal_max);
                    }
                    Overlay::Confirm(modal) => {
                        modal.scroll = HitMap::scroll_delta(modal.scroll, delta, modal_max);
                    }
                    Overlay::Select(modal) => {
                        let len = match modal.meta.kind {
                            SettingKind::Enum(options) => options.len(),
                            _ => 0,
                        };
                        modal.selected = step_index(modal.selected, len, delta);
                    }
                    Overlay::Presets(modal) => {
                        modal.selected = step_index(modal.selected, PRESETS.len(), delta);
                    }
                    Overlay::Checklist(modal) => {
                        modal.cursor = step_index(modal.cursor, checklist_len, delta);
                    }
                    Overlay::Packages(modal) => {
                        let len = modal.rows().len();
                        modal.cursor = step_index(modal.cursor, len, delta);
                    }
                    Overlay::Commands(modal) => {
                        let len = modal.filtered().len();
                        modal.selected = step_index(modal.selected, len, delta);
                    }
                    _ => {}
                }
            }
            ScrollArea::Runner => {
                if let Some(r) = self.runner.as_mut() {
                    let max = self
                        .scroll_max
                        .get(&ScrollArea::Runner)
                        .copied()
                        .unwrap_or(0);
                    r.auto_scroll = false;
                    r.log_scroll = HitMap::scroll_delta(r.log_scroll, delta, max);
                }
            }
            ScrollArea::PackageList => {
                if let Some(Overlay::Packages(modal)) = self.overlay.as_mut() {
                    let len = modal.rows().len();
                    modal.cursor = step_index(modal.cursor, len, delta);
                }
            }
            ScrollArea::ChecklistList => {
                let len = match &self.overlay {
                    Some(Overlay::Checklist(m)) => m.len(&self.settings),
                    _ => 0,
                };
                if let Some(Overlay::Checklist(modal)) = self.overlay.as_mut() {
                    modal.cursor = step_index(modal.cursor, len, delta);
                }
            }
            ScrollArea::CommandList => {
                if let Some(Overlay::Commands(modal)) = self.overlay.as_mut() {
                    let len = modal.filtered().len();
                    modal.selected = step_index(modal.selected, len, delta);
                }
            }
            ScrollArea::SelectList => {
                if let Some(Overlay::Select(modal)) = self.overlay.as_mut() {
                    let len = match modal.meta.kind {
                        SettingKind::Enum(options) => options.len(),
                        _ => 0,
                    };
                    modal.selected = step_index(modal.selected, len, delta);
                }
            }
            ScrollArea::PresetsList => {
                if let Some(Overlay::Presets(modal)) = self.overlay.as_mut() {
                    modal.selected = step_index(modal.selected, PRESETS.len(), delta);
                }
            }
        }
    }

    pub fn handle_hit(&mut self, action: HitAction) {
        // Any click on content or a footer key hands keyboard focus back to
        // the content pane; sidebar destinations keep their own routing.
        if matches!(
            &action,
            HitAction::SystemSubview(_)
                | HitAction::NetworkSubview(_)
                | HitAction::LogsSource(_)
                | HitAction::SetupSubtab(_)
                | HitAction::SetupModule(_)
                | HitAction::SetupModuleToggle(_)
                | HitAction::SetupRow(_)
                | HitAction::ServiceRow(_)
                | HitAction::NetworkRow(_)
                | HitAction::QuickRow(_)
                | HitAction::CronRow(_)
                | HitAction::AuditRow(_)
                | HitAction::ToolsItem(_)
                | HitAction::CleanupRow(_)
                | HitAction::RevertRow(_)
                | HitAction::PackageRow(_)
                | HitAction::PackageAddCustom
                | HitAction::ChecklistRow(_)
                | HitAction::CommandRow(_)
                | HitAction::SelectOption(_)
                | HitAction::PresetOption(_)
                | HitAction::OpenFirewallPresets
                | HitAction::OpenProxyTargets
                | HitAction::OpenPackages
                | HitAction::OpenPresets
                | HitAction::OpenHelp
                | HitAction::FooterKey(_)
        ) {
            self.nav_focus = NavFocus::Content;
        }
        match action {
            HitAction::Noop => {}
            HitAction::Section(section) => self.switch_section(section),
            HitAction::SidebarGroup(title) => {
                if let Some(pos) = self
                    .sidebar_rows()
                    .iter()
                    .position(|(is_group, label, _)| *is_group && *label == title)
                {
                    self.sidebar_cursor = pos;
                }
                if self.sidebar_groups_collapsed.contains(title) {
                    self.expand_sidebar_group(title);
                } else {
                    self.collapse_sidebar_group(title);
                }
            }
            HitAction::SidebarCollapse => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
            }
            HitAction::SystemSubview(idx) => {
                let section = match idx {
                    0 => Section::Dashboard,
                    1 => Section::Health,
                    _ => Section::Processes,
                };
                self.switch_section(section);
            }
            HitAction::NetworkSubview(idx) => {
                let section = match idx {
                    0 => Section::Network,
                    1 | 2 => Section::Network,
                    3 => Section::Firewall,
                    _ => Section::Ssh,
                };
                self.section = section;
                self.active_tab = Tab::Network;
                self.network.subview = idx;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            HitAction::LogsSource(idx) => {
                if idx < self.logs.sources.len() {
                    self.logs.source_idx = idx;
                    self.logs.scroll = 0;
                    self.logs.rx = None;
                    self.refresh_logs();
                }
            }
            HitAction::SetupSubtab(idx) => {
                self.setup.focus = if idx == 0 {
                    Focus::Modules
                } else {
                    Focus::Tree
                };
            }
            HitAction::FooterKey(key) => self.activate_footer_key(&key),
            HitAction::SelectOption(_) | HitAction::PresetOption(_) => {
                self.handle_modal_click(action);
            }
            HitAction::PackageRow(idx) => {
                if let Some(Overlay::Packages(modal)) = self.overlay.as_mut() {
                    let rows = modal.rows();
                    if let Some(row) = rows.get(idx).cloned() {
                        modal.cursor = idx;
                        modal.activate_row(row);
                    }
                }
            }
            HitAction::PackageAddCustom => {
                if let Some(Overlay::Packages(modal)) = self.overlay.as_mut() {
                    modal.activate_row(PackageRow::AddCustom);
                }
            }
            HitAction::ChecklistRow(idx) => {
                if let Some(Overlay::Checklist(modal)) = self.overlay.as_mut() {
                    modal.cursor = idx;
                }
                if let Some(Overlay::Checklist(modal)) = self.overlay.as_mut() {
                    modal.toggle(&mut self.settings, idx);
                }
            }
            HitAction::CleanupRow(idx) => {
                self.tools.cleanup.cursor = idx;
                if let Some(plan) = self.tools.cleanup.plan.as_mut() {
                    if let Some(c) = plan.candidates.get_mut(idx) {
                        c.selected = !c.selected;
                    }
                }
            }
            HitAction::RevertRow(idx) => {
                if idx < MODULE_ORDER.len() {
                    self.revert.index = idx;
                    self.revert.selected[idx] = !self.revert.selected[idx];
                } else if idx == MODULE_ORDER.len() {
                    self.revert.index = idx;
                    self.revert.purge_packages = !self.revert.purge_packages;
                }
            }
            HitAction::CommandRow(idx) => {
                let command = match &self.overlay {
                    Some(Overlay::Commands(modal)) => modal.filtered().get(idx).copied(),
                    _ => None,
                };
                if let Some(cmd) = command {
                    self.overlay = None;
                    self.execute_command(cmd);
                }
            }
            HitAction::OpenFirewallPresets => self.open_checklist(ChecklistKind::FirewallPresets),
            HitAction::OpenProxyTargets => self.open_checklist(ChecklistKind::ProxyTargets),
            HitAction::OpenPackages => self.open_packages(),
            HitAction::OpenPresets => self.open_presets(),
            HitAction::OpenHelp => self.open_help(),
            HitAction::SetupModule(idx) => {
                // `idx` is a real module index (the renderer walks
                // MODULE_ORDER), never a position in the filtered list.
                if MODULE_ORDER.get(idx).is_some() {
                    self.setup.module_idx = idx;
                    self.setup.selected_row = 0;
                    self.setup.tree_scroll = 0;
                    self.setup.focus = Focus::Tree;
                }
            }
            HitAction::SetupModuleToggle(idx) => {
                if MODULE_ORDER.get(idx).is_some() {
                    self.setup.module_idx = idx;
                    self.selected[idx] = !self.selected[idx];
                }
            }
            HitAction::SetupRow(idx) => {
                if idx < self.current_tree_rows().len() {
                    let was_selected = self.setup.selected_row == idx;
                    self.setup.selected_row = idx;
                    self.setup.focus = Focus::Tree;
                    if let Some(row) = self.current_tree_rows().get(idx).cloned() {
                        let activate = match &row {
                            TreeRow::Group { .. } => true,
                            TreeRow::Setting { meta, .. } => {
                                matches!(meta.kind, SettingKind::Bool) || was_selected
                            }
                        };
                        if activate {
                            self.activate_tree_row();
                        }
                    }
                }
            }
            HitAction::ServiceRow(idx) => {
                if idx < self.services.rows.len() {
                    self.services.selected = idx;
                }
            }
            HitAction::NetworkRow(idx) => {
                if idx < self.network_len() {
                    self.network.selected = idx;
                }
            }
            HitAction::QuickRow(idx) => {
                let total = QUICK_FIELDS.len() + 1;
                if idx < total {
                    self.tools.quick.selected = idx;
                    self.quick_activate_selected();
                }
            }
            HitAction::CronRow(idx) => {
                if idx < self.tools.cron.entries.len() {
                    self.tools.cron.selected = idx;
                }
            }
            HitAction::AuditRow(idx) => {
                let len =
                    crate::audit::filter(&self.tools.audit.records, "", self.tools.audit.filter)
                        .len();
                if idx < len {
                    self.tools.audit.selected = idx;
                }
            }
            HitAction::ToolsItem(idx) => {
                if let Some((kind, _, _)) = TOOL_ITEMS.get(idx) {
                    self.open_tool(*kind);
                    self.section = match kind {
                        ToolKind::Quick => Section::HostTime,
                        ToolKind::Cron => Section::CronJobs,
                        ToolKind::Cleanup => Section::Cleanup,
                        ToolKind::Vps => Section::Vps,
                        ToolKind::Revert => Section::Revert,
                        ToolKind::Config => Section::Config,
                        ToolKind::Audit => Section::Audit,
                    };
                }
            }
        }
    }

    fn activate_footer_key(&mut self, key: &str) {
        let event = match key {
            "Ctrl+K" => KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
            "Ctrl+B" => KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
            "Ctrl+C" => KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            "Space" => KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            "Enter" => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            "Tab" => KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            "Esc" => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            "PgUp" => KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE),
            "PgDn" => KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            "↑" => KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            "↓" => KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            "←" => KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            "→" => KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
            other if other.chars().count() == 1 => {
                let c = other.chars().next().unwrap();
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
            }
            _ => return,
        };
        self.handle_key(event);
    }

    fn handle_modal_click(&mut self, action: HitAction) {
        match action {
            HitAction::SelectOption(idx) => {
                if let Some(Overlay::Select(modal)) = self.overlay.as_mut() {
                    if let SettingKind::Enum(options) = modal.meta.kind {
                        if let Some(opt) = options.get(idx) {
                            let value = opt.value;
                            let key = modal.meta.key;
                            self.settings.set(key, value);
                            self.overlay = None;
                        }
                    }
                }
            }
            HitAction::PresetOption(idx) => {
                if let Some(preset) = PRESETS.get(idx) {
                    meta::apply_preset(&mut self.settings, &mut self.selected, preset);
                    self.set_status(format!("Preset applied: {}", preset.name), StatusKind::Ok);
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                    self.overlay = None;
                }
            }
            _ => {}
        }
    }

    fn execute_command(&mut self, cmd: Command) {
        match cmd {
            Command::Section(section) => self.switch_section(section),
            Command::Refresh => match self.active_tab {
                Tab::System => self.refresh_system_force(),
                Tab::Services => {
                    self.services.rx = None;
                    self.refresh_services();
                }
                Tab::Network => {
                    self.network.rx = None;
                    self.refresh_network();
                }
                Tab::Logs => {
                    self.logs.rx = None;
                    self.refresh_logs();
                }
                Tab::Tools => match self.tools.active {
                    Some(ToolKind::Cleanup) => {
                        self.tools.cleanup.rx = None;
                        self.refresh_cleanup();
                    }
                    Some(ToolKind::Vps) => {
                        self.tools.vps.rx = None;
                        self.refresh_vps();
                    }
                    Some(ToolKind::Cron) => {
                        self.tools.cron.rx = None;
                        self.tools.cron.loaded = false;
                        self.refresh_cron();
                    }
                    Some(ToolKind::Quick) => self.refresh_quick_values(),
                    Some(ToolKind::Revert) => self.refresh_revert_state(),
                    Some(ToolKind::Config) => self.refresh_config_view(),
                    Some(ToolKind::Audit) => {
                        self.tools.audit.records = crate::audit::read(500);
                    }
                    _ => {}
                },
                Tab::About => self.refresh_update_check(),
                Tab::Setup => {}
            },
            Command::Help => self.open_help(),
            Command::Quit => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            Command::ToggleSidebar => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
            }
            Command::Packages => self.open_packages(),
            Command::Presets => self.open_presets(),
            Command::ProxyTargets => self.open_checklist(ChecklistKind::ProxyTargets),
            Command::FirewallPresets => self.open_checklist(ChecklistKind::FirewallPresets),
        }
    }

    fn handle_overlay_key(&mut self, key: KeyEvent) {
        let Some(overlay) = self.overlay.take() else {
            return;
        };
        match overlay {
            Overlay::Help(mut modal) => {
                if !matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Enter
                ) {
                    match key.code {
                        KeyCode::Up => modal.scroll = modal.scroll.saturating_sub(1),
                        KeyCode::Down => modal.scroll = modal.scroll.saturating_add(1),
                        KeyCode::PageUp => modal.scroll = modal.scroll.saturating_sub(10),
                        KeyCode::PageDown => modal.scroll = modal.scroll.saturating_add(10),
                        _ => {}
                    }
                    self.overlay = Some(Overlay::Help(modal));
                }
            }
            Overlay::Input(mut modal) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    let raw = if modal.multiline {
                        modal.value().trim_end().to_string()
                    } else {
                        modal.value().trim().to_string()
                    };
                    if let Some(field) = modal.key.strip_prefix("quick:").map(str::to_string) {
                        self.apply_quick_input(&field, &raw);
                    } else {
                        self.settings.set(&modal.key, raw);
                    }
                }
                _ => {
                    let _ = modal.input.handle_key(key);
                    self.overlay = Some(Overlay::Input(modal));
                }
            },
            Overlay::Select(mut modal) => {
                let SettingKind::Enum(options) = modal.meta.kind else {
                    return;
                };
                let len = options.len();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up | KeyCode::Left | KeyCode::Char('k') => {
                        if modal.selected > 0 {
                            modal.selected -= 1;
                        } else {
                            modal.selected = len.saturating_sub(1);
                        }
                        self.overlay = Some(Overlay::Select(modal));
                    }
                    KeyCode::Down | KeyCode::Right | KeyCode::Tab | KeyCode::Char('j') => {
                        if modal.selected + 1 < len {
                            modal.selected += 1;
                        } else {
                            modal.selected = 0;
                        }
                        self.overlay = Some(Overlay::Select(modal));
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        if let Some(opt) = options.get(modal.selected) {
                            self.settings.set(modal.meta.key, opt.value);
                        }
                    }
                    _ => self.overlay = Some(Overlay::Select(modal)),
                }
            }
            Overlay::Presets(mut modal) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Up => {
                    if modal.selected > 0 {
                        modal.selected -= 1;
                    }
                    self.overlay = Some(Overlay::Presets(modal));
                }
                KeyCode::Down => {
                    if modal.selected + 1 < PRESETS.len() {
                        modal.selected += 1;
                    } else {
                        modal.selected = 0;
                    }
                    self.overlay = Some(Overlay::Presets(modal));
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(preset) = PRESETS.get(modal.selected) {
                        meta::apply_preset(&mut self.settings, &mut self.selected, preset);
                        self.set_status(format!("Preset applied: {}", preset.name), StatusKind::Ok);
                        self.ensure_visible_module();
                        self.clamp_tree_selection();
                    }
                }
                _ => self.overlay = Some(Overlay::Presets(modal)),
            },
            Overlay::Plan(mut modal) => match key.code {
                KeyCode::Esc | KeyCode::Char('b') | KeyCode::Char('q') => {}
                KeyCode::Up => {
                    modal.scroll = modal.scroll.saturating_sub(1);
                    self.overlay = Some(Overlay::Plan(modal));
                }
                KeyCode::Down => {
                    modal.scroll = modal.scroll.saturating_add(1);
                    self.overlay = Some(Overlay::Plan(modal));
                }
                KeyCode::PageUp => {
                    modal.scroll = modal.scroll.saturating_sub(10);
                    self.overlay = Some(Overlay::Plan(modal));
                }
                KeyCode::PageDown => {
                    modal.scroll = modal.scroll.saturating_add(10);
                    self.overlay = Some(Overlay::Plan(modal));
                }
                KeyCode::Enter | KeyCode::Char('y') => {
                    let selected = self.selected_modules();
                    if selected.is_empty() {
                        self.set_status("No modules selected", StatusKind::Warn);
                    } else {
                        self.start_runner(RunnerJob::Apply { selected });
                    }
                }
                _ => self.overlay = Some(Overlay::Plan(modal)),
            },
            Overlay::Confirm(mut modal) => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter | KeyCode::Char(' ') => {
                    self.execute_confirm(modal.action);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.set_status("Cancelled", StatusKind::Info);
                }
                KeyCode::Up => {
                    modal.scroll = modal.scroll.saturating_sub(1);
                    self.overlay = Some(Overlay::Confirm(modal));
                }
                KeyCode::Down => {
                    modal.scroll = modal.scroll.saturating_add(1);
                    self.overlay = Some(Overlay::Confirm(modal));
                }
                _ => self.overlay = Some(Overlay::Confirm(modal)),
            },
            Overlay::SshGuard(mut modal) => {
                if modal.status == SshGuardStatus::Active {
                    match key.code {
                        KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                            match crate::modules::ssh::watchdog_action("--confirm") {
                                Ok(()) => {
                                    modal.status = SshGuardStatus::ConfirmedManual;
                                    modal.message =
                                        "✔ SSH change confirmed — guard disarmed!".into();
                                    self.set_status("SSH guard confirmed", StatusKind::Ok);
                                    self.refresh_health();
                                    self.overlay = Some(Overlay::SshGuard(modal));
                                }
                                Err(e) => {
                                    self.set_status(
                                        format!("Could not confirm SSH guard: {}", e),
                                        StatusKind::Error,
                                    );
                                    self.overlay = Some(Overlay::SshGuard(modal));
                                }
                            }
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => {
                            match crate::modules::ssh::watchdog_action("--rollback") {
                                Ok(()) => {
                                    modal.status = SshGuardStatus::RolledBack;
                                    modal.message =
                                        "↺ SSH configuration rolled back to the previous state!"
                                            .into();
                                    self.set_status(
                                        "SSH configuration rolled back",
                                        StatusKind::Warn,
                                    );
                                    self.refresh_health();
                                    self.overlay = Some(Overlay::SshGuard(modal));
                                }
                                Err(e) => {
                                    self.set_status(
                                        format!("Could not roll back SSH: {}", e),
                                        StatusKind::Error,
                                    );
                                    self.overlay = Some(Overlay::SshGuard(modal));
                                }
                            }
                        }
                        _ => self.overlay = Some(Overlay::SshGuard(modal)),
                    }
                } else {
                    match key.code {
                        KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' ') | KeyCode::Char('q') => {
                        }
                        _ => self.overlay = Some(Overlay::SshGuard(modal)),
                    }
                }
            }
            Overlay::Packages(mut modal) => {
                let row_count = modal.rows().len();
                if modal.adding_custom {
                    match key.code {
                        KeyCode::Esc => {
                            modal.adding_custom = false;
                            modal.new_custom.clear();
                        }
                        KeyCode::Enter => modal.commit_custom(),
                        _ => {
                            let _ = modal.new_custom.handle_key(key);
                        }
                    }
                    self.overlay = Some(Overlay::Packages(modal));
                    return;
                }
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.cursor = modal.cursor.saturating_sub(1);
                        self.overlay = Some(Overlay::Packages(modal));
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if modal.cursor + 1 < row_count {
                            modal.cursor += 1;
                        }
                        self.overlay = Some(Overlay::Packages(modal));
                    }
                    KeyCode::Char(' ') => {
                        modal.toggle();
                        self.overlay = Some(Overlay::Packages(modal));
                    }
                    KeyCode::Char('a') => {
                        modal.selected = PackagesModal::flat_items()
                            .iter()
                            .map(|i| i.name.to_string())
                            .collect();
                        self.overlay = Some(Overlay::Packages(modal));
                    }
                    KeyCode::Char('n') => {
                        modal.selected.clear();
                        self.overlay = Some(Overlay::Packages(modal));
                    }
                    KeyCode::Char('d') => {
                        let rows = modal.rows();
                        if let Some(PackageRow::Custom(name)) = rows.get(modal.cursor).cloned() {
                            modal.custom.remove(&name);
                            modal.cursor = modal.cursor.min(modal.rows().len().saturating_sub(1));
                        }
                        self.overlay = Some(Overlay::Packages(modal));
                    }
                    KeyCode::Enter => {
                        self.settings.packages = modal.to_csv();
                        self.set_status(
                            format!(
                                "Saved {} package(s) to TEMPER_PACKAGES",
                                self.settings
                                    .packages
                                    .split(',')
                                    .filter(|s| !s.is_empty())
                                    .count()
                            ),
                            StatusKind::Ok,
                        );
                    }
                    _ => self.overlay = Some(Overlay::Packages(modal)),
                }
            }
            Overlay::Checklist(mut modal) => {
                let len = modal.len(&self.settings);
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {}
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.cursor = modal.cursor.saturating_sub(1);
                        self.overlay = Some(Overlay::Checklist(modal));
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if modal.cursor + 1 < len {
                            modal.cursor += 1;
                        }
                        self.overlay = Some(Overlay::Checklist(modal));
                    }
                    KeyCode::Char(' ') | KeyCode::Enter => {
                        let cursor = modal.cursor;
                        modal.toggle(&mut self.settings, cursor);
                        self.overlay = Some(Overlay::Checklist(modal));
                    }
                    _ => self.overlay = Some(Overlay::Checklist(modal)),
                }
            }
            Overlay::Commands(mut modal) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Up => {
                    modal.selected = modal.selected.saturating_sub(1);
                    self.overlay = Some(Overlay::Commands(modal));
                }
                KeyCode::Down => {
                    let len = modal.filtered().len();
                    if modal.selected + 1 < len {
                        modal.selected += 1;
                    }
                    self.overlay = Some(Overlay::Commands(modal));
                }
                KeyCode::Enter => {
                    let selected = modal.selected;
                    if let Some(cmd) = modal.filtered().get(selected).copied() {
                        self.execute_command(cmd);
                    }
                }
                _ => {
                    let before = modal.query.value().to_string();
                    let _ = modal.query.handle_key(key);
                    if modal.query.value() != before {
                        modal.selected = 0;
                    }
                    self.overlay = Some(Overlay::Commands(modal));
                }
            },
        }
    }

    fn execute_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::ResetModule => {
                let module = self.current_module().to_string();
                let changed = meta::reset_module(&mut self.settings, &module);
                self.set_status(
                    format!("Reset {} setting(s) in {}", changed, module),
                    StatusKind::Ok,
                );
                self.clamp_tree_selection();
            }
            ConfirmAction::ResetConfig => {
                if self.dry_run {
                    self.set_status(
                        format!(
                            "[dry-run] would delete saved config {}",
                            config::default_state_path().display()
                        ),
                        StatusKind::Ok,
                    );
                } else {
                    match config::delete_state(false) {
                        Ok(()) => {
                            self.state_loaded = false;
                            self.refresh_config_view();
                            self.set_status(
                                "Deleted saved config; next run starts from defaults",
                                StatusKind::Ok,
                            );
                        }
                        Err(e) => {
                            self.set_status(
                                format!("Could not delete saved config: {}", e),
                                StatusKind::Error,
                            );
                        }
                    }
                }
            }
            ConfirmAction::RevertSelected => {
                let selected: Vec<String> = MODULE_ORDER
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.revert.selected[*i])
                    .map(|(_, m)| m.to_string())
                    .collect();
                if selected.is_empty() {
                    self.set_status("Select at least one module to revert", StatusKind::Warn);
                    return;
                }
                let purge = self.revert.purge_packages;
                self.start_runner(RunnerJob::Revert {
                    selected,
                    purge_packages: purge,
                    remove_temper: false,
                });
            }
            ConfirmAction::FullUninstall => {
                let selected = MODULE_ORDER.iter().map(|m| m.to_string()).collect();
                let purge = self.revert.purge_packages;
                self.start_runner(RunnerJob::Revert {
                    selected,
                    purge_packages: purge,
                    remove_temper: true,
                });
            }
            ConfirmAction::Cleanup => self.apply_cleanup(),
            ConfirmAction::ServiceAction => {
                if let Some((unit, verb)) = self.pending_service.take() {
                    self.run_service_action(unit, verb);
                }
            }
        }
    }

    fn key_setup(&mut self, key: KeyEvent) {
        if self.setup.filter_editing {
            match key.code {
                KeyCode::Esc => {
                    self.setup.filter.clear();
                    self.setup.filter_editing = false;
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                }
                KeyCode::Enter | KeyCode::Tab => {
                    self.setup.filter_editing = false;
                }
                KeyCode::Backspace => {
                    self.setup.filter.pop();
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.setup.filter.push(c);
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                }
                KeyCode::Up | KeyCode::Down => {
                    self.move_module_selection(key.code == KeyCode::Down)
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('/') => {
                self.setup.filter_editing = true;
            }
            KeyCode::Esc => {
                if !self.setup.filter.is_empty() {
                    self.setup.filter.clear();
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                } else if self.setup.focus == Focus::Tree {
                    self.setup.focus = Focus::Modules;
                }
            }
            KeyCode::Tab => {
                self.setup.focus = match self.setup.focus {
                    Focus::Modules => Focus::Tree,
                    Focus::Tree => Focus::Modules,
                };
            }
            KeyCode::Char('p') => self.open_presets(),
            KeyCode::Char('k') => {
                self.overlay = Some(Overlay::Packages(PackagesModal::open(
                    &self.settings.packages,
                )));
            }
            KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.open_reset_module_confirm();
            }
            KeyCode::Char('r') => self.open_plan(),
            KeyCode::Char('R') => self.open_reset_module_confirm(),
            KeyCode::Char('o') => self.proxy_quick_action(true),
            KeyCode::Char('f') => self.proxy_quick_action(false),
            KeyCode::Char('t') if self.current_module() == "proxy" => {
                self.open_checklist(ChecklistKind::ProxyTargets);
            }
            KeyCode::Up => match self.setup.focus {
                Focus::Modules => self.move_module_selection(false),
                Focus::Tree => {
                    self.setup.selected_row = self.setup.selected_row.saturating_sub(1);
                }
            },
            KeyCode::Down => match self.setup.focus {
                Focus::Modules => self.move_module_selection(true),
                Focus::Tree => {
                    let len = self.current_tree_rows().len();
                    if self.setup.selected_row + 1 < len {
                        self.setup.selected_row += 1;
                    }
                }
            },
            KeyCode::Right => match self.setup.focus {
                Focus::Modules => self.setup.focus = Focus::Tree,
                Focus::Tree => {
                    if let Some(TreeRow::Group { group, .. }) = self
                        .current_tree_rows()
                        .get(self.setup.selected_row)
                        .cloned()
                    {
                        self.setup.collapsed.remove(group.id);
                        self.clamp_tree_selection();
                    }
                }
            },
            KeyCode::Left => {
                let row = self
                    .current_tree_rows()
                    .get(self.setup.selected_row)
                    .cloned();
                tree_left_navigation(row, &mut self.setup.collapsed, &mut self.setup.focus);
                self.clamp_tree_selection();
            }
            KeyCode::Char('c') => {
                if let Some(TreeRow::Group { group, .. }) = self
                    .current_tree_rows()
                    .get(self.setup.selected_row)
                    .cloned()
                {
                    if !self.setup.collapsed.remove(group.id) {
                        self.setup.collapsed.insert(group.id.to_string());
                    }
                    self.clamp_tree_selection();
                }
            }
            KeyCode::Char(' ') => match self.setup.focus {
                Focus::Modules => {
                    let idx = self.setup.module_idx;
                    self.selected[idx] = !self.selected[idx];
                }
                Focus::Tree => self.space_tree_row(),
            },
            KeyCode::Enter => match self.setup.focus {
                Focus::Modules => self.setup.focus = Focus::Tree,
                Focus::Tree => self.activate_tree_row(),
            },
            KeyCode::Backspace | KeyCode::Char('d') => self.reset_highlighted(),
            KeyCode::Char('a') if self.setup.focus == Focus::Modules => {
                self.selected = [true; 9];
                self.set_status("All modules selected", StatusKind::Info);
            }
            KeyCode::Char('n') if self.setup.focus == Focus::Modules => {
                self.selected = [false; 9];
                self.set_status("No modules selected", StatusKind::Warn);
            }
            _ => {}
        }
    }

    fn move_module_selection(&mut self, down: bool) {
        let visible = self.visible_modules();
        if visible.is_empty() {
            return;
        }
        let pos = visible
            .iter()
            .position(|i| *i == self.setup.module_idx)
            .unwrap_or(0);
        let next_pos = if down {
            (pos + 1).min(visible.len() - 1)
        } else {
            pos.saturating_sub(1)
        };
        let next_idx = visible[next_pos];
        if next_idx != self.setup.module_idx {
            self.setup.module_idx = next_idx;
            self.setup.selected_row = 0;
            self.setup.tree_scroll = 0;
        }
    }

    fn key_system(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left => {
                self.system_state.subview = (self.system_state.subview + 2) % 3;
                self.system_state.scroll = 0;
                self.refresh_system_subview();
            }
            KeyCode::Right | KeyCode::Tab => {
                self.system_state.subview = (self.system_state.subview + 1) % 3;
                self.system_state.scroll = 0;
                self.refresh_system_subview();
            }
            KeyCode::Char('r') => {
                self.refresh_system_force();
                self.set_status("System metrics refreshed", StatusKind::Ok);
            }
            KeyCode::Up => self.scroll_system(-1),
            KeyCode::Down => self.scroll_system(1),
            KeyCode::PageUp => self.scroll_system(-10),
            KeyCode::PageDown => self.scroll_system(10),
            KeyCode::Home => self.scroll_system_to(0),
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn scroll_system(&mut self, delta: isize) {
        if self.system_state.subview == 1 {
            if delta < 0 {
                self.health.scroll = self.health.scroll.saturating_sub((-delta) as usize);
            } else {
                self.health.scroll = self.health.scroll.saturating_add(delta as usize);
            }
        } else if delta < 0 {
            self.system_state.scroll = self.system_state.scroll.saturating_sub((-delta) as usize);
        } else {
            self.system_state.scroll = self.system_state.scroll.saturating_add(delta as usize);
        }
    }

    fn scroll_system_to(&mut self, value: usize) {
        if self.system_state.subview == 1 {
            self.health.scroll = value;
        } else {
            self.system_state.scroll = value;
        }
    }

    fn refresh_system_subview(&mut self) {
        match self.system_state.subview {
            0 => {
                if self.system_state.dashboard.is_none() {
                    self.refresh_dashboard();
                }
            }
            1 => {
                if self.health.report.is_none() {
                    self.refresh_health();
                }
            }
            _ => {
                if self.system_state.processes.is_empty() {
                    self.refresh_processes();
                }
            }
        }
    }

    fn refresh_system_force(&mut self) {
        match self.system_state.subview {
            0 => {
                self.system_state.dashboard_rx = None;
                self.refresh_dashboard();
            }
            1 => {
                self.health_rx = None;
                self.refresh_health();
            }
            _ => {
                self.system_state.process_rx = None;
                self.refresh_processes();
            }
        }
    }

    fn key_services(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => {
                self.services.selected = self.services.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                let len = self.services.rows.len();
                if self.services.selected + 1 < len {
                    self.services.selected += 1;
                }
            }
            KeyCode::PageUp => self.services.selected = self.services.selected.saturating_sub(10),
            KeyCode::PageDown => {
                let len = self.services.rows.len();
                if len > 0 {
                    self.services.selected = (self.services.selected + 10).min(len - 1);
                }
            }
            KeyCode::Home => self.services.selected = 0,
            KeyCode::End => {
                self.services.selected = self.services.rows.len().saturating_sub(1);
            }
            KeyCode::Char('s') => {
                let verb = match self.services.rows.get(self.services.selected) {
                    Some(row) if row.is_active() => "stop",
                    Some(_) => "start",
                    None => return,
                };
                self.service_action(verb);
            }
            KeyCode::Char('e') => {
                let verb = match self.services.rows.get(self.services.selected) {
                    Some(row) if row.is_enabled() => "disable",
                    Some(_) => "enable",
                    None => return,
                };
                self.service_action(verb);
            }
            KeyCode::Char('R') => self.service_action("restart"),
            KeyCode::Char('r') => {
                self.services.rx = None;
                self.refresh_services();
                self.set_status("Refreshing services…", StatusKind::Info);
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn service_action(&mut self, verb: &str) {
        let Some(row) = self.services.rows.get(self.services.selected).cloned() else {
            self.set_status("No service selected", StatusKind::Warn);
            return;
        };
        if !crate::services::valid_unit(&row.unit) {
            self.set_status(
                format!("Invalid unit name: {}", row.unit),
                StatusKind::Error,
            );
            return;
        }
        // One keystroke must not be able to lock the operator out of SSH or
        // blind the journal without an explicit confirmation.
        if matches!(verb, "stop" | "disable") && crate::services::is_critical_unit(&row.unit) {
            let warn = if crate::sys::current_ssh_client_ip().is_some() {
                "You are connected over SSH right now: this can drop your session."
            } else {
                "This can lock you out of the server or break logging."
            };
            self.pending_service = Some((row.unit.clone(), verb.to_string()));
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: format!("Critical service: {} {}", verb, row.unit),
                lines: vec![
                    format!("This will run: systemctl {} {}", verb, row.unit),
                    warn.to_string(),
                    "If access is lost, recover from your provider's console.".to_string(),
                    format!("Really {} {}?", verb, row.unit),
                ],
                action: ConfirmAction::ServiceAction,
                scroll: 0,
            }));
            return;
        }
        self.run_service_action(row.unit, verb.to_string());
    }

    fn run_service_action(&mut self, unit: String, verb: String) {
        if self.services.action_rx.is_some() {
            self.set_status("Another service action is still running", StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<(), String>>();
        self.services.action_rx = Some(rx);
        self.services.action_label = Some(format!("systemctl {} {}", verb, unit));
        self.set_status(format!("systemctl {} {}…", verb, unit), StatusKind::Info);
        std::thread::spawn(move || {
            let res = crate::services::action(&mut ctx, &unit, &verb).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn key_network(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left => {
                self.network.subview = (self.network.subview + 4) % 5;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.sync_network_section();
                self.ensure_network();
            }
            KeyCode::Right | KeyCode::Tab => {
                self.network.subview = (self.network.subview + 1) % 5;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.sync_network_section();
                self.ensure_network();
            }
            KeyCode::Up => self.network.selected = self.network.selected.saturating_sub(1),
            KeyCode::Down => self.network_move_selection(1),
            KeyCode::PageUp => self.network_move_selection(-10),
            KeyCode::PageDown => self.network_move_selection(10),
            KeyCode::Home => self.network.selected = 0,
            KeyCode::Char('d') => self.network_delete_selected(),
            KeyCode::Char('b') => self.network_ban_selected(),
            KeyCode::Char('p') if self.network.subview == 3 => {
                self.open_checklist(ChecklistKind::FirewallPresets);
            }
            KeyCode::Char('r') => {
                self.network.rx = None;
                self.refresh_network();
                self.set_status("Refreshing network data…", StatusKind::Info);
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn ensure_network(&mut self) {
        if self.network.snapshot.is_none() && self.network.rx.is_none() {
            self.refresh_network();
        }
    }

    /// Keep the sidebar's active section in step with the Network sub-view
    /// (Firewall and SSH Access are separate sidebar destinations).
    fn sync_network_section(&mut self) {
        self.section = match self.network.subview {
            3 => Section::Firewall,
            4 => Section::Ssh,
            _ => Section::Network,
        };
        self.active_tab = Tab::Network;
        self.nav_focus = NavFocus::Content;
    }

    fn network_len(&self) -> usize {
        let Some(snap) = &self.network.snapshot else {
            return 0;
        };
        match self.network.subview {
            0 => snap.interfaces.len(),
            1 => snap.ports.len(),
            2 => snap.remotes.len(),
            3 => snap.firewall.len(),
            _ => snap.logins.len(),
        }
    }

    fn network_move_selection(&mut self, delta: isize) {
        let len = self.network_len();
        if len == 0 {
            self.network.selected = 0;
            return;
        }
        if delta < 0 {
            self.network.selected = self.network.selected.saturating_sub((-delta) as usize);
        } else {
            self.network.selected =
                (self.network.selected.saturating_add(delta as usize)).min(len - 1);
        }
    }

    fn network_delete_selected(&mut self) {
        if self.network.subview != 3 {
            self.set_status(
                "Switch to the Firewall section to delete a rule",
                StatusKind::Info,
            );
            return;
        }
        let Some(rule) = self
            .network
            .snapshot
            .as_ref()
            .and_then(|s| s.firewall.get(self.network.selected))
            .cloned()
        else {
            self.set_status("No firewall rule selected", StatusKind::Warn);
            return;
        };
        let port = if self.settings.ssh_port.trim().is_empty() {
            "22".to_string()
        } else {
            self.settings.ssh_port.trim().to_string()
        };
        let client = self
            .network
            .snapshot
            .as_ref()
            .and_then(|s| s.ssh_client.clone());
        if let Err(e) = crate::firewall::guard_delete(&rule, &port, client.as_deref()) {
            self.set_status(e.to_string(), StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        match crate::firewall::delete_rule(&mut ctx, &rule) {
            Ok(()) => {
                self.set_status(
                    format!("Deleted firewall rule #{}", rule.num),
                    StatusKind::Ok,
                );
                self.network.snapshot = None;
                self.network.selected = 0;
                self.refresh_network();
            }
            Err(e) => self.set_status(format!("Delete failed: {}", e), StatusKind::Error),
        }
    }

    fn network_ban_selected(&mut self) {
        let ip = match self.network.subview {
            2 => self
                .network
                .snapshot
                .as_ref()
                .and_then(|s| s.remotes.get(self.network.selected))
                .map(|r| r.ip.clone()),
            3 => self
                .network
                .snapshot
                .as_ref()
                .and_then(|s| s.firewall.get(self.network.selected))
                .map(|r| r.from.clone())
                .filter(|f| !crate::firewall::is_blanket(f)),
            _ => {
                self.set_status(
                    "Select a remote IP in Connections or Firewall to ban",
                    StatusKind::Info,
                );
                return;
            }
        };
        let Some(ip) = ip else {
            self.set_status("No remote IP selected", StatusKind::Warn);
            return;
        };
        let client = self
            .network
            .snapshot
            .as_ref()
            .and_then(|s| s.ssh_client.clone());
        if let Err(e) = crate::firewall::guard_ban(&ip, client.as_deref()) {
            self.set_status(e.to_string(), StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        match crate::firewall::ban_ip(&mut ctx, &ip) {
            Ok(()) => {
                self.set_status(format!("Banned {}", ip), StatusKind::Ok);
                self.network.snapshot = None;
                self.refresh_network();
            }
            Err(e) => self.set_status(format!("Ban failed: {}", e), StatusKind::Error),
        }
    }

    fn key_logs(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                if !self.logs.sources.is_empty() {
                    let n = self.logs.sources.len();
                    self.logs.source_idx = if key.code == KeyCode::Left {
                        (self.logs.source_idx + n - 1) % n
                    } else {
                        (self.logs.source_idx + 1) % n
                    };
                }
                self.logs.scroll = 0;
                self.logs.rx = None;
                self.refresh_logs();
            }
            KeyCode::Char('f') => {
                self.logs.severity = self.logs.severity.next();
                self.logs.scroll = 0;
                self.logs.rx = None;
                self.refresh_logs();
                self.set_status(
                    format!("Severity filter: {}", self.logs.severity.label()),
                    StatusKind::Info,
                );
            }
            KeyCode::Char('r') => {
                self.logs.rx = None;
                self.refresh_logs();
                self.set_status("Refreshing logs…", StatusKind::Info);
            }
            KeyCode::Up => self.logs.scroll = self.logs.scroll.saturating_sub(1),
            KeyCode::Down => self.logs.scroll = self.logs.scroll.saturating_add(1),
            KeyCode::PageUp => self.logs.scroll = self.logs.scroll.saturating_sub(10),
            KeyCode::PageDown => self.logs.scroll = self.logs.scroll.saturating_add(10),
            KeyCode::Home => self.logs.scroll = 0,
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn key_tools(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('q') {
            self.should_quit = true;
            self.aborted = self.last_run.is_none();
            return;
        }
        if key.code == KeyCode::Esc {
            if self.tools.active.is_some() {
                self.tools.active = None;
                self.section = Section::Tools;
                self.status = None;
            } else {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            return;
        }
        let Some(kind) = self.tools.active else {
            match key.code {
                KeyCode::Up => self.tools.selected = self.tools.selected.saturating_sub(1),
                KeyCode::Down => {
                    if self.tools.selected + 1 < TOOL_ITEMS.len() {
                        self.tools.selected += 1;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some((kind, _, _)) = TOOL_ITEMS.get(self.tools.selected) {
                        self.open_tool(*kind);
                    }
                }
                _ => {}
            }
            return;
        };
        match kind {
            ToolKind::Quick => self.key_quick(key),
            ToolKind::Cron => self.key_cron(key),
            ToolKind::Cleanup => self.key_cleanup(key),
            ToolKind::Vps => self.key_vps(key),
            ToolKind::Revert => self.key_revert(key),
            ToolKind::Config => self.key_config(key),
            ToolKind::Audit => self.key_audit(key),
        }
    }

    fn open_tool(&mut self, kind: ToolKind) {
        self.tools.active = Some(kind);
        self.status = None;
        match kind {
            ToolKind::Quick => {
                self.quick_prefill_selected();
                self.refresh_quick_values();
            }
            ToolKind::Cron => {
                self.tools.cron.selected = 0;
                self.tools.cron.scroll = 0;
                if !self.tools.cron.loaded {
                    self.refresh_cron();
                }
            }
            ToolKind::Cleanup => {
                self.tools.cleanup.rx = None;
                self.tools.cleanup.cursor = 0;
                self.tools.cleanup.scroll = 0;
                self.refresh_cleanup();
            }
            ToolKind::Vps => {
                self.tools.vps.scroll = 0;
                if self.tools.vps.info.is_none() {
                    self.refresh_vps();
                }
            }
            ToolKind::Audit => {
                self.tools.audit.records = crate::audit::read(500);
                self.tools.audit.selected = 0;
                self.tools.audit.scroll = 0;
            }
            ToolKind::Revert => self.refresh_revert_state(),
            ToolKind::Config => self.refresh_config_view(),
        }
    }

    fn key_quick(&mut self, key: KeyEvent) {
        let total = QUICK_FIELDS.len() + 1;
        match key.code {
            KeyCode::Up => {
                self.tools.quick.selected = self.tools.quick.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.tools.quick.selected + 1 < total {
                    self.tools.quick.selected += 1;
                }
            }
            KeyCode::Enter => {
                self.quick_activate_selected();
            }
            KeyCode::Char(' ') => self.quick_sync_now(),
            KeyCode::Char('s') => self.quick_sync_now(),
            KeyCode::Char('r') => {
                self.refresh_quick_values();
                self.set_status("Host & time values refreshed", StatusKind::Info);
            }
            _ => {}
        }
    }

    fn quick_prefill_selected(&mut self) {}

    fn quick_activate_selected(&mut self) {
        self.quick_prefill_selected();
        if let Some((field, label, desc)) = QUICK_FIELDS.get(self.tools.quick.selected) {
            let value = self.quick_current_value(field);
            self.overlay = Some(Overlay::Input(InputModal {
                title: format!("Quick Host Settings — {}", label),
                prompt: desc.to_string(),
                input: TextInput::new(value),
                masked: *field == "password",
                multiline: false,
                key: format!("quick:{}", field),
                env: None,
                default: None,
                hint: None,
            }));
        } else {
            self.quick_sync_now();
        }
    }

    fn quick_current_value(&self, field: &str) -> String {
        match field {
            "hostname" => crate::quick::read_hostname(),
            "hosts" => {
                let text = fs::read_to_string("/etc/hosts").unwrap_or_default();
                for line in crate::quick::parse_hosts(&text) {
                    if let crate::quick::HostsLine::Entry(entry) = line {
                        if entry.ip == "127.0.1.1" {
                            return format!("{} {}", entry.ip, entry.names.join(" "));
                        }
                    }
                }
                format!("127.0.1.1 {}", crate::quick::read_hostname())
            }
            "dns" => crate::quick::read_dns_servers().join(", "),
            "timezone" => self
                .system_state
                .dashboard
                .as_ref()
                .map(|d| d.timezone.clone())
                .or_else(|| {
                    fs::read_to_string("/etc/timezone")
                        .ok()
                        .map(|t| t.trim().to_string())
                })
                .unwrap_or_else(|| "UTC".into()),
            "ntp" => String::new(),
            _ => String::new(),
        }
    }

    fn quick_sync_now(&mut self) {
        let mut ctx = self.make_action_ctx();
        match crate::quick::sync_now(&mut ctx) {
            Ok(()) => {
                self.set_status("Clock sync triggered", StatusKind::Ok);
                self.health_rx = None;
                self.refresh_health();
            }
            Err(e) => self.set_status(format!("Clock sync failed: {}", e), StatusKind::Error),
        }
    }

    fn apply_quick_input(&mut self, field: &str, value: &str) {
        let mut ctx = self.make_action_ctx();
        let result = match field {
            "hostname" => crate::quick::set_hostname(&mut ctx, value),
            "hosts" => {
                let entry_line = crate::quick::parse_hosts(value);
                let entry = entry_line.into_iter().find_map(|l| match l {
                    crate::quick::HostsLine::Entry(e) => Some(e),
                    _ => None,
                });
                match entry {
                    Some(entry)
                        if entry.ip.parse::<std::net::IpAddr>().is_ok()
                            && !entry.names.is_empty() =>
                    {
                        let existing = fs::read_to_string("/etc/hosts").unwrap_or_default();
                        let mut lines = crate::quick::parse_hosts(&existing);
                        let mut replaced = false;
                        for line in lines.iter_mut() {
                            if let crate::quick::HostsLine::Entry(old) = line {
                                if old.ip == entry.ip {
                                    *old = entry.clone();
                                    replaced = true;
                                }
                            }
                        }
                        if !replaced {
                            lines.push(crate::quick::HostsLine::Entry(entry));
                        }
                        crate::quick::set_hosts(&mut ctx, &lines)
                    }
                    _ => Err(anyhow::anyhow!(
                        "expected '<ip> <hostname> [aliases...]' with a valid IP"
                    )),
                }
            }
            "dns" => {
                let res = crate::quick::validate_dns_servers(value);
                match res {
                    Ok(servers) => crate::quick::set_dns(&mut ctx, &servers),
                    Err(e) => Err(e),
                }
            }
            "timezone" => crate::quick::set_timezone(&mut ctx, value),
            "ntp" => crate::quick::set_ntp(&mut ctx, value),
            "password" => {
                let user = if self.settings.admin_user.trim().is_empty() {
                    "root".to_string()
                } else {
                    self.settings.admin_user.clone()
                };
                crate::quick::change_password(&mut ctx, &user, value)
            }
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                self.set_status(format!("Updated {}", field), StatusKind::Ok);
                self.health_rx = None;
                self.refresh_health();
                self.system_state.dashboard_rx = None;
                self.refresh_dashboard();
            }
            Err(e) => self.set_status(format!("{} failed: {}", field, e), StatusKind::Error),
        }
        self.refresh_quick_values();
    }

    fn key_cron(&mut self, key: KeyEvent) {
        let len = self.tools.cron.entries.len();
        match key.code {
            KeyCode::Up => {
                self.tools.cron.selected = self.tools.cron.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.tools.cron.selected + 1 < len {
                    self.tools.cron.selected += 1;
                }
            }
            KeyCode::PageUp => {
                self.tools.cron.selected = self.tools.cron.selected.saturating_sub(10);
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.tools.cron.selected = (self.tools.cron.selected + 10).min(len - 1);
                }
            }
            KeyCode::Home => self.tools.cron.selected = 0,
            KeyCode::End => self.tools.cron.selected = len.saturating_sub(1),
            KeyCode::Char('r') => {
                self.tools.cron.rx = None;
                self.tools.cron.loaded = false;
                self.refresh_cron();
            }
            _ => {}
        }
    }

    fn key_cleanup(&mut self, key: KeyEvent) {
        let len = self
            .tools
            .cleanup
            .plan
            .as_ref()
            .map(|p| p.candidates.len())
            .unwrap_or(0);
        match key.code {
            KeyCode::Up => {
                self.tools.cleanup.cursor = self.tools.cleanup.cursor.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.tools.cleanup.cursor + 1 < len {
                    self.tools.cleanup.cursor += 1;
                }
            }
            KeyCode::Char(' ') => {
                let cursor = self.tools.cleanup.cursor;
                if let Some(plan) = self.tools.cleanup.plan.as_mut() {
                    if let Some(c) = plan.candidates.get_mut(cursor) {
                        c.selected = !c.selected;
                    }
                }
            }
            KeyCode::Char('a') => {
                if let Some(plan) = self.tools.cleanup.plan.as_mut() {
                    plan.select_all(true);
                }
            }
            KeyCode::Char('n') => {
                if let Some(plan) = self.tools.cleanup.plan.as_mut() {
                    plan.select_all(false);
                }
            }
            KeyCode::Char('r') => {
                self.tools.cleanup.rx = None;
                self.refresh_cleanup();
            }
            KeyCode::Enter => {
                let Some(plan) = self.tools.cleanup.plan.as_ref() else {
                    self.set_status("Cleanup scan still running…", StatusKind::Info);
                    return;
                };
                if !plan.candidates.iter().any(|c| c.selected) {
                    self.set_status("Select at least one cleanup item", StatusKind::Warn);
                    return;
                }
                let total = crate::cleanup::format_size(plan.total_bytes());
                let count = plan.candidates.iter().filter(|c| c.selected).count();
                let mut lines = vec![
                    format!("Clean {} selected item(s), reclaiming ~{}.", count, total),
                    "Only provably disposable caches, old logs, stale temp files and old backups are touched."
                        .to_string(),
                    "Running containers, named volumes and the earliest backup baseline are never touched."
                        .to_string(),
                ];
                if self.dry_run {
                    lines.push("[DRY-RUN] preview only — nothing will be deleted.".to_string());
                }
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Review & Confirm Disk Cleanup".into(),
                    lines,
                    action: ConfirmAction::Cleanup,
                    scroll: 0,
                }));
            }
            _ => {}
        }
    }

    fn apply_cleanup(&mut self) {
        let Some(plan) = self.tools.cleanup.plan.clone() else {
            return;
        };
        let mut ctx = self.make_action_ctx();
        match crate::cleanup::apply(&mut ctx, &plan) {
            Ok(n) => {
                let msg = if self.dry_run {
                    format!(
                        "[dry-run] cleanup previewed {} action(s) — nothing deleted",
                        n
                    )
                } else {
                    format!(
                        "Cleanup completed: {} action(s) reclaimed ~{}",
                        n,
                        crate::cleanup::format_size(plan.total_bytes())
                    )
                };
                self.tools.cleanup.message = Some(msg.clone());
                self.set_status(msg, StatusKind::Ok);
                self.tools.cleanup.rx = None;
                self.refresh_cleanup();
            }
            Err(e) => {
                self.tools.cleanup.message = Some(format!("Cleanup failed: {}", e));
                self.set_status(format!("Cleanup failed: {}", e), StatusKind::Error);
            }
        }
    }

    fn key_vps(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => self.tools.vps.scroll = self.tools.vps.scroll.saturating_sub(1),
            KeyCode::Down => self.tools.vps.scroll = self.tools.vps.scroll.saturating_add(1),
            KeyCode::PageUp => self.tools.vps.scroll = self.tools.vps.scroll.saturating_sub(10),
            KeyCode::PageDown => self.tools.vps.scroll = self.tools.vps.scroll.saturating_add(10),
            KeyCode::Home => self.tools.vps.scroll = 0,
            KeyCode::Char('r') => {
                self.tools.vps.rx = None;
                self.refresh_vps();
                self.set_status("Refreshing VPS diagnostics…", StatusKind::Info);
            }
            _ => {}
        }
    }

    fn key_audit(&mut self, key: KeyEvent) {
        let len =
            crate::audit::filter(&self.tools.audit.records, "", self.tools.audit.filter).len();
        match key.code {
            KeyCode::Up => {
                self.tools.audit.selected = self.tools.audit.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.tools.audit.selected + 1 < len {
                    self.tools.audit.selected += 1;
                }
            }
            KeyCode::PageUp => {
                self.tools.audit.selected = self.tools.audit.selected.saturating_sub(10);
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.tools.audit.selected = (self.tools.audit.selected + 10).min(len - 1);
                }
            }
            KeyCode::Char('f') => {
                self.tools.audit.filter = self.tools.audit.filter.next();
                self.tools.audit.selected = 0;
                self.tools.audit.scroll = 0;
                self.set_status(
                    format!("Audit filter: {}", self.tools.audit.filter.label()),
                    StatusKind::Info,
                );
            }
            KeyCode::Char('r') => {
                self.tools.audit.records = crate::audit::read(500);
                self.tools.audit.selected = 0;
                self.tools.audit.scroll = 0;
                self.set_status("Audit trail refreshed", StatusKind::Ok);
            }
            _ => {}
        }
    }

    fn key_revert(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => {
                if self.revert.index > 0 {
                    self.revert.index -= 1;
                }
            }
            KeyCode::Down => {
                if self.revert.index + 1 < MODULE_ORDER.len() + 1 {
                    self.revert.index += 1;
                }
            }
            KeyCode::Char(' ') => {
                if self.revert.index < MODULE_ORDER.len() {
                    let idx = self.revert.index;
                    self.revert.selected[idx] = !self.revert.selected[idx];
                } else {
                    self.revert.purge_packages = !self.revert.purge_packages;
                }
            }
            KeyCode::Char('p') => {
                self.revert.purge_packages = !self.revert.purge_packages;
                self.set_status(
                    format!(
                        "Remove installed packages: {}",
                        if self.revert.purge_packages {
                            "ON"
                        } else {
                            "OFF"
                        }
                    ),
                    StatusKind::Info,
                );
            }
            KeyCode::Char('a') => {
                self.revert.selected = [true; 9];
                self.set_status("All modules selected for revert", StatusKind::Info);
            }
            KeyCode::Char('n') => {
                self.revert.selected = [false; 9];
                self.set_status("No modules selected for revert", StatusKind::Info);
            }
            KeyCode::Char('r') => {
                let selected: Vec<String> = MODULE_ORDER
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.revert.selected[*i])
                    .map(|(_, m)| m.to_string())
                    .collect();
                if selected.is_empty() {
                    self.set_status("Select at least one module to revert", StatusKind::Warn);
                } else {
                    let lines = vec![
                        format!("Revert these modules: {}", selected.join(", ")),
                        format!(
                            "Remove packages installed by temper: {}",
                            if self.revert.purge_packages {
                                "YES"
                            } else {
                                "no"
                            }
                        ),
                        "Files created by temper will be removed; backups restored where available."
                            .to_string(),
                        "User accounts and home directories are never deleted.".to_string(),
                    ];
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: "Review & Confirm Revert Plan".into(),
                        lines,
                        action: ConfirmAction::RevertSelected,
                        scroll: 0,
                    }));
                }
            }
            KeyCode::Char('u') => {
                let mut lines = vec![
                    "Full uninstall: revert ALL modules and remove temper.".to_string(),
                    "This removes /etc/temper/, /usr/local/bin/temper and /var/log/temper.log."
                        .to_string(),
                    format!(
                        "Also remove packages installed by temper: {}",
                        if self.revert.purge_packages {
                            "YES"
                        } else {
                            "no"
                        }
                    ),
                    "User accounts and home directories are never deleted.".to_string(),
                ];
                if self.dry_run {
                    lines.push("[DRY-RUN] nothing will actually be removed.".to_string());
                }
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Full Uninstall".into(),
                    lines,
                    action: ConfirmAction::FullUninstall,
                    scroll: 0,
                }));
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn key_config(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Tab | KeyCode::Char('m') => {
                self.config_view.file = self.config_view.file.toggle();
                self.config_view.scroll = 0;
                self.refresh_config_view();
            }
            KeyCode::Char('d') => {
                let path = config::default_state_path();
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Reset saved config".into(),
                    lines: vec![
                        format!("Delete saved config {}?", path.display()),
                        "The next run starts from built-in defaults.".to_string(),
                    ],
                    action: ConfirmAction::ResetConfig,
                    scroll: 0,
                }));
            }
            KeyCode::Up => self.config_view.scroll = self.config_view.scroll.saturating_sub(1),
            KeyCode::Down => self.config_view.scroll = self.config_view.scroll.saturating_add(1),
            KeyCode::PageUp => self.config_view.scroll = self.config_view.scroll.saturating_sub(10),
            KeyCode::PageDown => {
                self.config_view.scroll = self.config_view.scroll.saturating_add(10);
            }
            KeyCode::Home => self.config_view.scroll = 0,
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn key_about(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('u') => self.refresh_update_check(),
            KeyCode::Char('U') => {
                if let Some(version) = self.tools.update.latest.clone() {
                    self.install_update(version);
                } else {
                    self.set_status(
                        "No update available — press u to check first",
                        StatusKind::Info,
                    );
                }
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn key_runner(&mut self, key: KeyEvent) {
        let Some(r) = self.runner.as_mut() else {
            return;
        };
        let max_scroll = r.logs.len().saturating_sub(1);
        match key.code {
            KeyCode::Up => {
                r.auto_scroll = false;
                r.log_scroll = r.log_scroll.saturating_sub(1);
            }
            KeyCode::Down => {
                r.auto_scroll = false;
                r.log_scroll = (r.log_scroll + 1).min(max_scroll);
            }
            KeyCode::PageUp => {
                r.auto_scroll = false;
                r.log_scroll = r.log_scroll.saturating_sub(10);
            }
            KeyCode::PageDown => {
                r.auto_scroll = false;
                r.log_scroll = (r.log_scroll + 10).min(max_scroll);
            }
            KeyCode::Home => {
                r.auto_scroll = false;
                r.log_scroll = 0;
            }
            KeyCode::End => {
                r.auto_scroll = true;
            }
            _ => {}
        }
    }

    fn start_runner(&mut self, job: RunnerJob) {
        let selected = job.selected().to_vec();
        if selected.is_empty() {
            self.set_status("No modules selected", StatusKind::Warn);
            return;
        }
        if matches!(job, RunnerJob::Apply { .. }) {
            self.settings.last_modules = selected.join(",");
            if !self.dry_run && !self.no_state {
                if let Err(e) = config::save_state(&mut self.settings, false, false) {
                    self.set_status(
                        format!("Saved config could not be written: {}", e),
                        StatusKind::Warn,
                    );
                }
            }
        }
        let title = job.title().to_string();
        let mut ctx = if let Some(mut c) = self.pending_ctx.take() {
            c.settings = self.settings.clone();
            c.dry_run = self.dry_run;
            c.verbose = self.verbose;
            c.unattended = false;
            c.ssh_port_effective = if self.settings.ssh_port.trim().is_empty() {
                "22".into()
            } else {
                self.settings.ssh_port.clone()
            };
            c
        } else {
            let ctx = Ctx::new(self.settings.clone(), false, self.dry_run, self.verbose);
            self.temp_dirs.push(ctx.tmpdir.clone());
            ctx
        };
        ctx.proxy_disabled_for_run = self.proxy_disabled_for_run;
        ctx.config_set_proxy_url = self.config_set_proxy_url;
        ctx.log.console = false;
        let (log_tx, log_rx) = channel::<crate::sys::LogLine>();
        ctx.log.tx = Some(log_tx);
        let (msg_tx, msg_rx) = channel::<RunnerMsg>();
        let modules_list: Vec<RunnerModule> = selected
            .iter()
            .map(|m| RunnerModule {
                module: m.clone(),
                status: RunStatus::Pending,
                elapsed_ms: None,
            })
            .collect();
        let total = selected.len();
        self.runner = Some(RunnerState {
            title,
            modules: modules_list,
            logs: Vec::new(),
            log_scroll: 0,
            auto_scroll: true,
            started: Instant::now(),
            current: None,
            total,
            log_rx,
            msg_rx,
        });
        self.overlay = None;
        self.status = None;

        let selected_thread = selected.clone();
        std::thread::spawn(move || {
            let tx_start = msg_tx.clone();
            let tx_finish = msg_tx.clone();
            let start_cb = move |idx: usize, total: usize, module: &str| {
                let _ = tx_start.send(RunnerMsg::Started {
                    index: idx,
                    total,
                    module: module.to_string(),
                });
            };
            let finish_cb = move |idx: usize, ok: bool, elapsed_ms: u128| {
                let _ = tx_finish.send(RunnerMsg::Finished {
                    index: idx,
                    ok,
                    elapsed_ms,
                });
            };
            let (outcomes, all_ok, revert, full_uninstall) = match job {
                RunnerJob::Apply { selected } => {
                    let (outcomes, all_ok) =
                        modules::run_selected(&mut ctx, &selected, start_cb, finish_cb);
                    (outcomes, all_ok, false, false)
                }
                RunnerJob::Revert {
                    selected,
                    purge_packages,
                    remove_temper,
                } => {
                    let (outcomes, all_ok) = uninstall::run_uninstall(
                        &mut ctx,
                        &selected,
                        purge_packages,
                        remove_temper,
                        start_cb,
                        finish_cb,
                    );
                    (outcomes, all_ok, true, remove_temper)
                }
            };
            ctx.log.tx = None;
            let log_file = ctx.log.file.clone();
            let tmpdir = ctx.tmpdir.clone();
            let finished = RunFinished {
                settings: ctx.settings,
                selected: selected_thread,
                outcomes,
                all_ok,
                backup_initialized: ctx.backup_initialized,
                backup_root: ctx.backup_root,
                log_file,
                reboot_required: ctx.reboot_required,
                ssh_port_effective: ctx.ssh_port_effective,
                dry_run: ctx.dry_run,
                tmpdir,
                ssh_guard_armed: ctx.ssh_guard_armed,
                revert,
                full_uninstall,
            };
            let _ = msg_tx.send(RunnerMsg::Done(Box::new(finished)));
        });
    }

    pub fn poll_runner(&mut self) {
        let mut done: Option<RunFinished> = None;
        if let Some(r) = self.runner.as_mut() {
            loop {
                match r.log_rx.try_recv() {
                    Ok(line) => {
                        r.logs.push((line.level, line.text));
                        if r.logs.len() > 5000 {
                            r.logs.remove(0);
                        }
                        if r.auto_scroll {
                            r.log_scroll = r.logs.len().saturating_sub(1);
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
            loop {
                match r.msg_rx.try_recv() {
                    Ok(RunnerMsg::Started {
                        index,
                        total,
                        module,
                    }) => {
                        r.current = Some(index.saturating_sub(1));
                        r.total = total;
                        if let Some(m) = r.modules.get_mut(index.saturating_sub(1)) {
                            m.status = RunStatus::Running;
                            m.module = module;
                        }
                    }
                    Ok(RunnerMsg::Finished {
                        index,
                        ok,
                        elapsed_ms,
                    }) => {
                        if let Some(m) = r.modules.get_mut(index.saturating_sub(1)) {
                            m.status = if ok { RunStatus::Ok } else { RunStatus::Fail };
                            m.elapsed_ms = Some(elapsed_ms);
                        }
                    }
                    Ok(RunnerMsg::Done(finished)) => {
                        done = Some(*finished);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        if let Some(finished) = done {
            self.finish_run(finished);
        }
    }

    fn finish_run(&mut self, finished: RunFinished) {
        self.settings = finished.settings.clone();
        if !self.temp_dirs.contains(&finished.tmpdir) {
            self.temp_dirs.push(finished.tmpdir.clone());
        }
        let mut reminder = Vec::new();
        if finished.revert {
            if finished.all_ok {
                reminder.push(if finished.full_uninstall {
                    "Full uninstall complete: all modules reverted and temper files removed."
                        .to_string()
                } else {
                    "Revert finished successfully.".to_string()
                });
            } else {
                let failed: Vec<String> = finished
                    .outcomes
                    .iter()
                    .filter(|o| !o.ok)
                    .map(|o| o.module.clone())
                    .collect();
                reminder.push(format!("Revert finished with errors: {}", failed.join(" ")));
            }
        } else if finished.all_ok {
            reminder.push("Run finished successfully.".to_string());
        } else {
            let failed: Vec<String> = finished
                .outcomes
                .iter()
                .filter(|o| !o.ok)
                .map(|o| o.module.clone())
                .collect();
            reminder.push(format!("Run finished with errors: {}", failed.join(" ")));
        }
        if !finished.revert {
            if finished.backup_initialized {
                reminder.push(format!(
                    "Backups of modified files: {}",
                    finished.backup_root.display()
                ));
            } else {
                reminder.push("No system files were modified (nothing to back up)".into());
            }
        }
        if let Some(log_file) = &finished.log_file {
            reminder.push(format!("Full log: {}", log_file.display()));
        }
        if !finished.revert {
            if finished.reboot_required {
                reminder.push(
                    "REBOOT REQUIRED: reboot manually during a maintenance window.".to_string(),
                );
            }
            reminder.push(format!(
                "IMPORTANT: keep this session open and verify a NEW SSH login (port {}) before closing it.",
                if finished.ssh_port_effective.is_empty() {
                    "22"
                } else {
                    &finished.ssh_port_effective
                }
            ));
            if finished.ssh_guard_armed {
                reminder.push(
                    "SSH auto-rollback guard is armed; confirm within the countdown or log in from a second terminal."
                        .to_string(),
                );
            }
        }
        self.health.reminder = reminder;
        self.health.scroll = 0;
        self.refresh_health();
        let ssh_guard_armed = finished.ssh_guard_armed;
        let log_file = finished.log_file.clone();
        let port = finished.ssh_port_effective.clone();
        let user = if self.settings.admin_user.trim().is_empty() {
            "root".to_string()
        } else {
            self.settings.admin_user.clone()
        };
        let full_uninstall = finished.full_uninstall;
        self.last_run = Some(finished.clone());
        self.runner = None;
        // A run may have changed files, packages and saved config: drop the
        // cached views so the next frame shows the real state.
        self.refresh_revert_state();
        self.refresh_quick_values();
        self.refresh_config_view();
        self.active_tab = Tab::System;
        self.section = Section::Health;
        self.system_state.subview = 1;
        self.system_state.scroll = 0;
        if ssh_guard_armed && !self.dry_run && modules::ssh::guard_active() {
            let deadline = modules::ssh::guard_deadline_epoch()
                .unwrap_or_else(|| epoch_now().saturating_add(120));
            let log_offset = log_file
                .as_ref()
                .and_then(|p| fs::metadata(p).ok())
                .map(|m| m.len())
                .unwrap_or(0);
            self.overlay = Some(Overlay::SshGuard(SshGuardModal {
                deadline_epoch: deadline,
                port,
                user,
                log_offset,
                log_file,
                status: SshGuardStatus::Active,
                message: "Log in from a second terminal to verify the new SSH config.".into(),
            }));
        }
        if finished.all_ok {
            self.set_status(
                if full_uninstall {
                    "Full uninstall completed"
                } else if finished.revert {
                    "Revert complete"
                } else {
                    "Health check ready"
                },
                StatusKind::Ok,
            );
        } else {
            self.set_status("Finished with errors", StatusKind::Error);
        }
    }

    pub fn poll_overlays(&mut self) {
        let Some(Overlay::SshGuard(modal)) = self.overlay.as_mut() else {
            return;
        };
        if modal.status != SshGuardStatus::Active {
            return;
        }
        let (new_text, new_offset) = read_appended_log(&modal.log_file, modal.log_offset);
        if new_offset != modal.log_offset {
            modal.log_offset = new_offset;
        }
        let lower = new_text.to_ascii_lowercase();
        if lower.contains("new ssh login detected") || lower.contains("disarmed automatically") {
            modal.status = SshGuardStatus::ConfirmedAuto;
            modal.message = "✔ New SSH login detected — guard disarmed!".into();
            self.refresh_health();
            return;
        }
        if lower.contains("rollback completed")
            || lower.contains("rolling back")
            || lower.contains("rollback triggered manually")
        {
            modal.status = SshGuardStatus::RolledBack;
            modal.message = "↺ SSH configuration rolled back to the previous state!".into();
            self.refresh_health();
            return;
        }
        if lower.contains("confirmed manually") || lower.contains("guard confirmed") {
            modal.status = SshGuardStatus::ConfirmedManual;
            modal.message = "✔ SSH change confirmed — guard disarmed!".into();
            self.refresh_health();
            return;
        }
        if !modules::ssh::guard_active() {
            if epoch_now() >= modal.deadline_epoch {
                modal.status = SshGuardStatus::RolledBack;
                modal.message = "↺ SSH configuration rolled back after timeout!".into();
                self.refresh_health();
            } else {
                modal.status = SshGuardStatus::ConfirmedManual;
                modal.message = "✔ SSH rollback guard disarmed!".into();
                self.refresh_health();
            }
        }
    }

    pub fn take_outcome(mut self) -> TuiOutcome {
        TuiOutcome {
            aborted: self.aborted || (self.last_run.is_none() && self.should_quit),
            last_run: self.last_run.take(),
            temp_dirs: std::mem::take(&mut self.temp_dirs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_row(group: &'static meta::GroupMeta) -> TreeRow {
        TreeRow::Group {
            group,
            toggle: None,
            open: true,
            dimmed: false,
            modified_count: 0,
        }
    }

    #[test]
    fn appended_log_read_seeks_from_offset() {
        let dir = std::env::temp_dir().join(format!("temper-app-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("temper.log");
        fs::write(&path, "first line\n").unwrap();
        let offset = fs::metadata(&path).unwrap().len();
        fs::write(&path, "first line\nsecond line\n").unwrap();
        let (text, new_offset) = read_appended_log(&Some(path.clone()), offset);
        assert_eq!(text, "second line\n");
        assert_eq!(new_offset, fs::metadata(&path).unwrap().len());
        let (text, same) = read_appended_log(&Some(path.clone()), new_offset);
        assert!(text.is_empty());
        assert_eq!(same, new_offset);
        assert!(read_appended_log(&None, 7).1 == 7);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn left_arrow_collapses_expanded_parent_then_leaves_to_modules() {
        let mut collapsed = BTreeSet::new();
        let mut focus = Focus::Tree;
        let group = &meta::GROUPS[0];
        // Expanded parent: collapse in place, focus stays in the tree.
        tree_left_navigation(Some(group_row(group)), &mut collapsed, &mut focus);
        assert!(collapsed.contains(group.id));
        assert_eq!(focus, Focus::Tree);
        // Collapsed parent: second ← moves focus to the Modules pane.
        tree_left_navigation(Some(group_row(group)), &mut collapsed, &mut focus);
        assert_eq!(focus, Focus::Modules);
    }

    #[test]
    fn left_arrow_on_non_group_row_moves_focus_to_modules() {
        let mut collapsed = BTreeSet::new();
        let mut focus = Focus::Tree;
        tree_left_navigation(None, &mut collapsed, &mut focus);
        assert_eq!(focus, Focus::Modules);
        assert!(collapsed.is_empty());
    }

    #[test]
    fn packages_modal_checklist_syncs_to_csv_and_preserves_custom_entries() {
        let mut modal = PackagesModal::open("curl,jq,custom-tool");
        assert!(modal.selected.contains("curl"));
        assert!(modal.selected.contains("jq"));
        assert!(!modal.selected.contains("tmux"));
        // Custom entries live outside the curated checklist but are kept.
        assert!(modal.custom.contains("custom-tool"));
        let tmux_idx = modal
            .rows()
            .iter()
            .position(|row| match row {
                PackageRow::Item(gi, ii) => crate::pkglist::GROUPS[*gi].items[*ii].name == "tmux",
                _ => false,
            })
            .unwrap();
        modal.cursor = tmux_idx;
        modal.toggle();
        assert!(modal.selected.contains("tmux"));
        modal.selected.remove("jq");
        let csv = modal.to_csv();
        assert!(csv.contains("curl"));
        assert!(csv.contains("tmux"));
        assert!(csv.contains("custom-tool"));
        assert!(!csv.contains("jq"));
        // Select-all / select-none only touch the visible checklist.
        modal.selected = PackagesModal::flat_items()
            .iter()
            .map(|i| i.name.to_string())
            .collect();
        assert!(modal.to_csv().contains("custom-tool"));
        modal.selected.clear();
        assert_eq!(modal.to_csv(), "custom-tool");
    }

    #[test]
    fn command_palette_filters_by_label_and_description() {
        let mut modal = CommandModal::new();
        assert_eq!(modal.filtered().len(), Command::ALL.len());
        modal.query.handle_paste("proxy");
        assert!(modal.filtered().contains(&Command::ProxyTargets));
        assert!(!modal.filtered().contains(&Command::Quit));
        modal.query.clear();
        modal.query.handle_paste("sidebar");
        assert!(modal.filtered().contains(&Command::ToggleSidebar));
        modal.query.clear();
        modal.query.handle_paste("firewall");
        let hits = modal.filtered();
        assert!(hits.contains(&Command::Section(Section::Firewall)));
        assert!(hits.contains(&Command::FirewallPresets));
        modal.query.clear();
        modal.query.handle_paste("no-such-command-zzz");
        assert!(modal.filtered().is_empty());
    }

    #[test]
    fn checklist_modal_toggles_proxy_targets_and_firewall_presets() {
        let mut settings = Settings::default();
        let proxy = ChecklistModal {
            kind: ChecklistKind::ProxyTargets,
            cursor: 0,
        };
        assert!(proxy.entries(&settings)[0].checked);
        proxy.toggle(&mut settings, 0);
        assert!(!crate::config::is_truthy(&settings.proxy_apt));
        assert!(!proxy.entries(&settings)[0].checked);
        proxy.toggle(&mut settings, 0);
        assert!(crate::config::is_truthy(&settings.proxy_apt));

        let firewall = ChecklistModal {
            kind: ChecklistKind::FirewallPresets,
            cursor: 0,
        };
        let web_idx = FIREWALL_PRESETS
            .iter()
            .position(|p| p.name == "Web")
            .unwrap();
        assert!(!firewall.entries(&settings)[web_idx].checked);
        firewall.toggle(&mut settings, web_idx);
        let entry = &firewall.entries(&settings)[web_idx];
        assert!(entry.checked);
        assert_eq!(entry.detail, "ports: 80/tcp, 443/tcp");
        assert!(settings.firewall_ports.contains("443/tcp"));
        firewall.toggle(&mut settings, web_idx);
        assert!(!firewall.entries(&settings)[web_idx].checked);
        assert!(!settings.firewall_ports.contains("443/tcp"));
    }
}
