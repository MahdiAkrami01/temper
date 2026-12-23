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

/// Sidebar destinations grouped under MONITOR, SYSTEM, NETWORK, OPERATIONS and
/// CONFIG. About is reachable from the header instead of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Dashboard,
    Diagnostics,
    Logs,
    Host,
    Packages,
    Storage,
    Services,
    Cron,
    Containers,
    Kernel,
    Interfaces,
    Ports,
    DnsHosts,
    Proxy,
    Vpn,
    Firewall,
    Fail2ban,
    Mac,
    Ssh,
    Users,
    Certs,
    Audit,
    Setup,
    Presets,
    Revert,
    State,
    About,
}

pub const SIDEBAR_GROUPS: &[(&str, &[Section])] = &[
    (
        "MONITOR",
        &[Section::Dashboard, Section::Diagnostics, Section::Logs],
    ),
    (
        "SYSTEM",
        &[
            Section::Host,
            Section::Packages,
            Section::Storage,
            Section::Services,
            Section::Cron,
            Section::Containers,
            Section::Kernel,
        ],
    ),
    (
        "NETWORK",
        &[
            Section::Interfaces,
            Section::Ports,
            Section::DnsHosts,
            Section::Proxy,
            Section::Vpn,
        ],
    ),
    (
        "SECURITY",
        &[
            Section::Firewall,
            Section::Fail2ban,
            Section::Mac,
            Section::Ssh,
            Section::Users,
            Section::Certs,
            Section::Audit,
        ],
    ),
    (
        "TEMPER",
        &[
            Section::Setup,
            Section::Presets,
            Section::Revert,
            Section::State,
        ],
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
    /// Stable identifier persisted in `ui-state.json`.
    pub fn id(self) -> &'static str {
        match self {
            Section::Dashboard => "dashboard",
            Section::Diagnostics => "diagnostics",
            Section::Logs => "logs",
            Section::Host => "host",
            Section::Packages => "packages",
            Section::Storage => "storage",
            Section::Services => "services",
            Section::Cron => "cron",
            Section::Containers => "containers",
            Section::Kernel => "kernel",
            Section::Interfaces => "interfaces",
            Section::Ports => "ports",
            Section::DnsHosts => "dns_hosts",
            Section::Proxy => "proxy",
            Section::Vpn => "vpn",
            Section::Firewall => "firewall",
            Section::Fail2ban => "fail2ban",
            Section::Mac => "mac",
            Section::Ssh => "ssh",
            Section::Users => "users",
            Section::Certs => "certs",
            Section::Audit => "audit",
            Section::Setup => "setup",
            Section::Presets => "presets",
            Section::Revert => "revert",
            Section::State => "state",
            Section::About => "about",
        }
    }

    pub fn from_id(id: &str) -> Option<Section> {
        Section::ALL.iter().copied().find(|s| s.id() == id)
    }

    #[allow(dead_code)]
    pub const ALL: [Section; 27] = [
        Section::Dashboard,
        Section::Diagnostics,
        Section::Logs,
        Section::Host,
        Section::Packages,
        Section::Storage,
        Section::Services,
        Section::Cron,
        Section::Containers,
        Section::Kernel,
        Section::Interfaces,
        Section::Ports,
        Section::DnsHosts,
        Section::Proxy,
        Section::Vpn,
        Section::Firewall,
        Section::Fail2ban,
        Section::Mac,
        Section::Ssh,
        Section::Users,
        Section::Certs,
        Section::Audit,
        Section::Setup,
        Section::Presets,
        Section::Revert,
        Section::State,
        Section::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Section::Dashboard => "Dashboard",
            Section::Diagnostics => "Diagnostics",
            Section::Logs => "Logs",
            Section::Host => "Host & Time",
            Section::Packages => "Packages",
            Section::Storage => "Storage",
            Section::Services => "Services",
            Section::Cron => "Schedules",
            Section::Containers => "Containers",
            Section::Kernel => "Kernel",
            Section::Interfaces => "Interfaces",
            Section::Ports => "Ports",
            Section::DnsHosts => "DNS & Hosts",
            Section::Proxy => "Proxy",
            Section::Vpn => "VPN",
            Section::Firewall => "Firewall",
            Section::Fail2ban => "Fail2ban",
            Section::Mac => "SELinux/MAC",
            Section::Ssh => "SSH",
            Section::Users => "Users",
            Section::Certs => "Certs",
            Section::Audit => "Audit",
            Section::Setup => "Setup",
            Section::Presets => "Import/Exp",
            Section::Revert => "Revert",
            Section::State => "State",
            Section::About => "About",
        }
    }

    pub fn group(self) -> &'static str {
        for (title, sections) in SIDEBAR_GROUPS {
            if sections.contains(&self) {
                return title;
            }
        }
        if self == Section::About {
            "ABOUT"
        } else {
            "TEMPER"
        }
    }

    pub fn tab(self) -> Tab {
        match self {
            Section::Dashboard | Section::Diagnostics => Tab::System,
            Section::Logs => Tab::Logs,
            Section::Services => Tab::Services,
            Section::Interfaces | Section::Ports | Section::Firewall | Section::Ssh => Tab::Network,
            Section::Setup => Tab::Setup,
            Section::About => Tab::About,
            _ => Tab::Tools,
        }
    }

    /// Compact labels for the collapsed sidebar (plain text only).
    pub fn short(self) -> &'static str {
        match self {
            Section::Dashboard => "Da",
            Section::Diagnostics => "Dg",
            Section::Logs => "Lg",
            Section::Host => "Ho",
            Section::Packages => "Pk",
            Section::Storage => "St",
            Section::Services => "Sv",
            Section::Cron => "Cr",
            Section::Containers => "Ct",
            Section::Kernel => "Kn",
            Section::Interfaces => "If",
            Section::Ports => "Po",
            Section::DnsHosts => "DN",
            Section::Proxy => "Px",
            Section::Vpn => "VN",
            Section::Firewall => "Fw",
            Section::Fail2ban => "Fb",
            Section::Mac => "SE",
            Section::Ssh => "SS",
            Section::Users => "Us",
            Section::Certs => "Ce",
            Section::Audit => "Au",
            Section::Setup => "Se",
            Section::Presets => "Ps",
            Section::Revert => "Rv",
            Section::State => "Sg",
            Section::About => "Ab",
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

fn click_sort(
    col: &mut usize,
    dir: &mut crate::tui::hitmap::SortDir,
    idx: usize,
    default: impl Fn(usize) -> crate::tui::hitmap::SortDir,
) {
    if *col == idx {
        *dir = dir.toggle();
    } else {
        *col = idx;
        *dir = default(idx);
    }
}

fn nav_index(selected: &mut usize, len: usize, code: KeyCode) -> bool {
    if len == 0 {
        *selected = 0;
        return matches!(
            code,
            KeyCode::Up
                | KeyCode::Char('k')
                | KeyCode::Down
                | KeyCode::Char('j')
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End
        );
    }
    match code {
        KeyCode::Up | KeyCode::Char('k') => {
            *selected = selected.saturating_sub(1);
            true
        }
        KeyCode::Down | KeyCode::Char('j') => {
            *selected = (*selected + 1).min(len - 1);
            true
        }
        KeyCode::PageUp => {
            *selected = selected.saturating_sub(10);
            true
        }
        KeyCode::PageDown => {
            *selected = (*selected + 10).min(len - 1);
            true
        }
        KeyCode::Home => {
            *selected = 0;
            true
        }
        KeyCode::End => {
            *selected = len - 1;
            true
        }
        _ => false,
    }
}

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
    pub expires_at: Instant,
    pub tag: Option<&'static str>,
}

fn status_ttl(kind: StatusKind) -> std::time::Duration {
    match kind {
        StatusKind::Info | StatusKind::Ok => std::time::Duration::from_secs(4),
        StatusKind::Warn => std::time::Duration::from_secs(6),
        StatusKind::Error => std::time::Duration::from_secs(8),
    }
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
pub struct ChoiceModal {
    pub title: String,
    pub prompt: String,
    /// `(value, label, description)`.
    pub options: Vec<(String, String, String)>,
    pub allow_custom: bool,
    pub custom_input: Option<InputModal>,
    pub selected: usize,
    pub scroll: usize,
    pub target_key: String,
}

fn make_choice_modal(
    title: &str,
    prompt: &str,
    target_key: &str,
    current: &str,
    options: Vec<(String, String, String)>,
    allow_custom: bool,
) -> ChoiceModal {
    let selected = options
        .iter()
        .position(|(value, _, _)| value.eq_ignore_ascii_case(current))
        .unwrap_or(0);
    let custom_input = if allow_custom {
        Some(InputModal {
            title: title.to_string(),
            prompt: prompt.to_string(),
            input: TextInput::new(current),
            masked: false,
            multiline: false,
            key: target_key.to_string(),
            env: None,
            default: None,
            hint: None,
        })
    } else {
        None
    };
    ChoiceModal {
        title: title.to_string(),
        prompt: prompt.to_string(),
        options,
        allow_custom,
        custom_input,
        selected,
        scroll: 0,
        target_key: target_key.to_string(),
    }
}

fn simple_choice_modal(
    title: &str,
    prompt: &str,
    target_key: &str,
    current: &str,
    values: &[&str],
    allow_custom: bool,
) -> ChoiceModal {
    let options = values
        .iter()
        .map(|v| {
            let label = if v.is_empty() {
                "(none)".to_string()
            } else {
                (*v).to_string()
            };
            let value = (*v).to_string();
            (value, label, String::new())
        })
        .collect();
    make_choice_modal(title, prompt, target_key, current, options, allow_custom)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerAction {
    Shell,
    Groups,
    Sudo,
    Keys,
}

#[derive(Debug, Clone)]
pub struct PickerModal {
    pub title: String,
    pub user: String,
    pub items: Vec<String>,
    pub checked: Vec<bool>,
    pub selected: usize,
    pub action: PickerAction,
}

#[derive(Debug, Clone)]
pub struct PresetModal {
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct DnsPresetModal {
    pub selected: usize,
}

#[derive(Debug, Clone, Default)]
pub struct DnsModeModal {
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
    /// `[k] Curated` installs the checked packages on confirm; the Setup
    /// checklist only saves the list for the next apply.
    pub install_on_confirm: bool,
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
            install_on_confirm: false,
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
    NewService,
}

impl Command {
    pub const ALL: &'static [Command] = &[
        Command::Section(Section::Dashboard),
        Command::Section(Section::Diagnostics),
        Command::Section(Section::Logs),
        Command::Section(Section::Host),
        Command::Section(Section::Packages),
        Command::Section(Section::Storage),
        Command::Section(Section::Services),
        Command::Section(Section::Cron),
        Command::Section(Section::Containers),
        Command::Section(Section::Kernel),
        Command::Section(Section::Interfaces),
        Command::Section(Section::Ports),
        Command::Section(Section::DnsHosts),
        Command::Section(Section::Proxy),
        Command::Section(Section::Vpn),
        Command::Section(Section::Firewall),
        Command::Section(Section::Fail2ban),
        Command::Section(Section::Mac),
        Command::Section(Section::Ssh),
        Command::Section(Section::Users),
        Command::Section(Section::Certs),
        Command::Section(Section::Audit),
        Command::Section(Section::Setup),
        Command::Section(Section::Presets),
        Command::Section(Section::Revert),
        Command::Section(Section::State),
        Command::Section(Section::About),
        Command::Refresh,
        Command::Help,
        Command::Packages,
        Command::Presets,
        Command::ProxyTargets,
        Command::FirewallPresets,
        Command::NewService,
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
            Command::NewService => "Create a systemd service".into(),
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
            Command::NewService => "Open the guided unit-file wizard",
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
            Command::NewService => "n",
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmAction {
    ResetModule,
    ResetConfig,
    RevertSelected,
    FullUninstall,
    Cleanup,
    ServiceAction,
    SyncIncludeSecrets,
    ApplyImport,
    UserLock {
        idx: usize,
        lock: bool,
        force: bool,
    },
    UserDelete {
        idx: usize,
    },
    UserKeyRemove {
        account_idx: usize,
        key_idx: usize,
    },
    PortAllow,
    PortBlock,
    PortRemoveRule,
    PortKill,
    StackDown {
        idx: usize,
    },
    TogglePing,
    FirewallDeleteRule {
        idx: usize,
    },
    SecAuditFix {
        idx: usize,
    },
    HostsDelete {
        line_idx: usize,
    },
    Fail2banUnban {
        jail: String,
        ip: String,
    },
    ContainerStop {
        idx: usize,
    },
    TimerAction {
        unit: String,
        verb: String,
    },
    CronDelete {
        slug: String,
    },
    SshApplyForce,
    PackagesUpgradeAll,
    PackagesRemove {
        name: String,
    },
    StorageMount {
        target: String,
    },
    StorageUmount {
        target: String,
    },
    SwapToggle {
        path: String,
        enable: bool,
    },
    HostReboot,
    HostPoweroff,
    BackupEtcConfigs,
    InstallBinary,
    RepoToggle {
        idx: usize,
        enable: bool,
    },
    RepoRemove {
        idx: usize,
    },
    Fail2banInstall,
    Fail2banStart,
    FirewallInstall,
    CertbotInstall,
    WireguardInstall,
    TunedInstall,
    ContainerRuntimeInstall {
        runtime: String,
    },
    EnableEpel,
    IfaceToggle {
        iface: String,
        up: bool,
    },
    RouteDelete {
        raw: String,
        dest: String,
    },
    ArpFlush,
    FirewallToggle {
        enable: bool,
    },
    FirewallPolicy {
        policy: String,
    },
    CertbotRenew,
    CertbotDelete {
        name: String,
    },
    WgPeerRemove {
        iface: String,
        pubkey: String,
    },
    WgIfaceToggle {
        iface: String,
        up: bool,
    },
    WgIfaceDelete {
        iface: String,
    },
    WgIfaceBoot {
        iface: String,
        enable: bool,
    },
    ImageRemove {
        runtime: String,
        owner: String,
        id: String,
    },
    ImagePrune {
        runtime: String,
        owner: String,
    },
    MacSetRuntime {
        enforcing: bool,
    },
    MacSetBootMode {
        mode: String,
    },
    MacSetBoolean {
        name: String,
        enabled: bool,
    },
    MacSetProfile {
        profile: String,
        mode: String,
    },
    MacDelPort {
        port_type: String,
        proto: String,
        port: String,
    },
    MacRestorecon {
        path: String,
    },
    MacInstallSemanage,
    MacInstallAppArmorUtils,
    Noop,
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
enum PackagesAction {
    RefreshCache,
    Upgrade(String),
    UpgradeAll,
    Install(String),
    Remove(String),
    Hold {
        name: String,
        hold: bool,
    },
    ToggleRepo {
        repo: crate::packages::RepoEntry,
        enable: bool,
    },
    AddRepo(String),
    RemoveRepo(crate::packages::RepoEntry),
    InstallMany(Vec<String>),
}

#[derive(Debug, Clone)]
enum KernelAction {
    ApplySysctl { key: String, value: String },
    ApplySysctlPreset(usize),
    LoadModule(String),
    TunedProfile(String),
    ToggleBbr(bool),
    JournaldLimits { max_use: String, retention: String },
    FileLimit(String),
}

#[derive(Debug, Clone)]
enum StorageAction {
    Mount(String),
    Umount(String),
    AddFstab(String),
    CreateSwap(String, u64),
    SwapToggle(String, bool),
}

#[derive(Debug, Clone)]
enum ImageAction {
    Pull {
        runtime: String,
        reference: String,
        owner: String,
    },
    Remove {
        row: crate::containers::ImageRow,
    },
    Prune {
        runtime: String,
        owner: String,
    },
}

#[derive(Debug, Clone)]
enum CertbotAction {
    Issue {
        domains: Vec<String>,
        email: String,
        mode: String,
    },
    Renew,
    Delete(String),
}

#[derive(Debug, Clone)]
enum NetAction {
    Link { iface: String, up: bool },
    AddIp { iface: String, cidr: String },
    DelIp { iface: String, cidr: String },
    AddRoute { spec: String },
    DelRoute { route: crate::netcfg::RouteRow },
    ArpFlush,
}

#[derive(Debug, Clone)]
enum MacAction {
    SetRuntime(bool),
    SetBootMode(String),
    SetBoolean {
        name: String,
        enabled: bool,
    },
    SetProfile {
        profile: String,
        mode: String,
    },
    AddPort {
        port_type: String,
        proto: String,
        port: String,
    },
    DelPort {
        port_type: String,
        proto: String,
        port: String,
    },
    Restorecon(String),
    InstallSemanage,
    InstallAppArmorUtils,
}

fn resolve_container_apply_runtime(
    configured: &str,
    scope: &crate::containers::PodmanConfigScope,
    podman_available: bool,
    docker_available: bool,
    docker_is_shim: bool,
) -> anyhow::Result<String> {
    let configured = configured.trim();
    if !configured.is_empty() && !configured.eq_ignore_ascii_case("none") {
        return Ok(configured.to_string());
    }
    if matches!(scope, crate::containers::PodmanConfigScope::User(_)) || podman_available {
        return Ok("podman".to_string());
    }
    if docker_available && !docker_is_shim {
        return Ok("docker".to_string());
    }
    Err(anyhow::anyhow!("no container runtime installed"))
}

fn default_pull_runtime(have_docker: bool, docker_is_shim: bool) -> &'static str {
    if have_docker && !docker_is_shim {
        "docker"
    } else {
        "podman"
    }
}

fn map_install_names(family: &str, names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|name| crate::sys::pkg::map_package_name(family, name))
        .collect()
}

#[derive(Debug, Clone)]
struct ZramFields {
    zram: String,
    size: String,
    algo: String,
    priority: String,
}

#[derive(Debug, Clone)]
struct GuidedOutcome {
    message: String,
    zram: Option<ZramFields>,
}

#[derive(Debug, Clone)]
enum GuidedJob {
    Fail2banInstall,
    Fail2banStart,
    FirewallInstall,
    CertbotInstall,
    WireguardInstall,
    TunedInstall,
    ContainerRuntime(String),
    ContainerApply {
        scope: crate::containers::PodmanConfigScope,
    },
    EnableEpel,
    AutoUpdates,
    Zram {
        enable: bool,
        size: String,
        algo: String,
        priority: String,
    },
}

impl GuidedJob {
    fn label(&self) -> &'static str {
        match self {
            GuidedJob::Fail2banInstall => "Installing fail2ban",
            GuidedJob::Fail2banStart => "Starting fail2ban",
            GuidedJob::FirewallInstall => "Installing firewall",
            GuidedJob::CertbotInstall => "Installing certbot",
            GuidedJob::WireguardInstall => "Installing WireGuard",
            GuidedJob::TunedInstall => "Installing tuned",
            GuidedJob::ContainerRuntime(_) => "Installing container runtime",
            GuidedJob::ContainerApply { .. } => "Applying container runtime settings",
            GuidedJob::EnableEpel => "Enabling EPEL",
            GuidedJob::AutoUpdates => "Applying automatic update policy",
            GuidedJob::Zram { .. } => "Applying ZRAM configuration",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Overlay {
    Input(InputModal),
    Select(SelectModal),
    Choice(ChoiceModal),
    Presets(PresetModal),
    DnsPresets(DnsPresetModal),
    DnsMode(DnsModeModal),
    Plan(PlanModal),
    Help(HelpModal),
    Confirm(ConfirmModal),
    SshGuard(SshGuardModal),
    Packages(PackagesModal),
    Checklist(ChecklistModal),
    Commands(CommandModal),
    Picker(PickerModal),
    ServiceWizard(ServiceWizardModal),
    WgInterfaceWizard(WgInterfaceWizardModal),
    WgPeerWizard(WgPeerWizardModal),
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

#[derive(Debug)]
pub struct ConfigState {
    pub file: ConfigFile,
    pub scroll: usize,
    /// Last read of the selected file, refreshed on enter, toggle and reset
    /// instead of hitting the disk on every frame.
    pub content: String,
    pub backup_rx: Option<Receiver<Result<(String, usize), String>>>,
}

impl Default for ConfigState {
    fn default() -> Self {
        Self {
            file: ConfigFile::Config,
            scroll: 0,
            content: String::new(),
            backup_rx: None,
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
    /// 0 Overview, 1 Health
    pub subview: usize,
    pub scroll: usize,
    /// Independent scroll offsets for the dashboard cards so wrapped values
    /// stay readable when a card is taller than its pane.
    pub hw_scroll: usize,
    pub net_scroll: usize,
    pub dashboard: Option<SystemDashboard>,
    pub dashboard_rx: Option<Receiver<SystemDashboard>>,
}

#[derive(Debug, Default)]
pub struct ServicesState {
    pub rows: Vec<crate::services::ServiceRow>,
    pub rx: Option<Receiver<Vec<crate::services::ServiceRow>>>,
    pub selected: usize,
    pub scroll: usize,
    pub last_selected: Option<usize>,
    pub filter: TextInput,
    pub filter_editing: bool,
    pub state_filter: crate::services::ServiceStateFilter,
    pub sort_col: usize,
    pub sort_dir: crate::tui::hitmap::SortDir,
    pub action_rx: Option<Receiver<Result<(), String>>>,
    pub action_label: Option<String>,
    pub override_rx: Option<Receiver<Result<String, String>>>,
    pub unit_view_rx: Option<Receiver<(String, Result<String, String>)>>,
    pub message: Option<String>,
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
    pub iface_selected: usize,
    pub iface_last_selected: Option<usize>,
    pub iface_scroll: usize,
    pub routes: Vec<crate::netcfg::RouteRow>,
    pub routes_rx: Option<Receiver<Vec<crate::netcfg::RouteRow>>>,
    pub route_selected: usize,
    pub route_last_selected: Option<usize>,
    pub route_scroll: usize,
    pub arp: Vec<crate::netcfg::ArpRow>,
    pub arp_rx: Option<Receiver<Vec<crate::netcfg::ArpRow>>>,
    pub arp_selected: usize,
    pub arp_last_selected: Option<usize>,
    pub arp_scroll: usize,
    pub net_action_rx: Option<Receiver<Result<String, String>>>,
    pub message: Option<String>,
    pub port_sort_col: usize,
    pub port_sort_dir: crate::tui::hitmap::SortDir,
    pub remote_sort_col: usize,
    pub remote_sort_dir: crate::tui::hitmap::SortDir,
    pub fw_sort_col: usize,
    pub fw_sort_dir: crate::tui::hitmap::SortDir,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogsFocus {
    #[default]
    Sources,
    Viewer,
}

pub struct LogsState {
    pub sources: Vec<crate::logs::LogSource>,
    pub sources_rx: Option<Receiver<Vec<crate::logs::LogSource>>>,
    pub source_idx: usize,
    pub severity: crate::logs::SeverityFilter,
    pub search: TextInput,
    pub search_editing: bool,
    pub lines: Vec<String>,
    pub rx: Option<Receiver<(u64, Vec<String>)>>,
    pub load_gen: u64,
    pub live: bool,
    pub live_rx: Option<Receiver<String>>,
    pub live_guard: Option<crate::logs::LiveFollowGuard>,
    pub auto_scroll: bool,
    pub scroll: usize,
    pub sources_scroll: usize,
    pub last_source_idx: usize,
    pub focus: LogsFocus,
}

impl Default for LogsState {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            sources_rx: None,
            source_idx: 0,
            severity: crate::logs::SeverityFilter::All,
            search: TextInput::new(""),
            search_editing: false,
            lines: Vec::new(),
            rx: None,
            load_gen: 0,
            live: false,
            live_rx: None,
            live_guard: None,
            auto_scroll: true,
            scroll: 0,
            sources_scroll: 0,
            last_source_idx: usize::MAX,
            focus: LogsFocus::Sources,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Quick,
    Cron,
    Cleanup,
    Vps,
    Users,
    Stacks,
    Fail2ban,
    Packages,
    Kernel,
    Storage,
    DnsHosts,
    Proxy,
    State,
    Vpn,
    SecurityAudit,
    Ssl,
    Revert,
    Sync,
    Config,
    Audit,
}

#[derive(Debug, Clone, Default)]
pub struct QuickState {
    pub selected: usize,
    /// Current values of `QUICK_FIELDS`, refreshed on enter and after each
    /// change so rendering never re-reads the disk every frame.
    pub values: Vec<String>,
    pub scroll: usize,
    pub last_selected: Option<usize>,
}

pub const QUICK_FIELDS: &[(&str, &str, &str)] = &[
    (
        "hostname",
        "Hostname",
        "Set the system hostname and 127.0.1.1 hosts entry",
    ),
    (
        "timezone",
        "Timezone",
        "IANA timezone such as UTC or Europe/Berlin",
    ),
    (
        "locale",
        "Locale",
        "System locale written to /etc/locale.conf (LANG)",
    ),
    ("ntp", "NTP server", "NTP server hostname or address"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsersFocus {
    #[default]
    Accounts,
    Details,
}

#[derive(Debug, Default)]
pub struct UsersState {
    pub accounts: Vec<crate::users::UserAccount>,
    pub rx: Option<Receiver<Vec<crate::users::UserAccount>>>,
    pub selected: usize,
    pub focus: UsersFocus,
    pub action: usize,
    pub show_system: bool,
    pub detail_scroll: usize,
    pub last_action: usize,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StacksFocus {
    #[default]
    List,
    Details,
}

#[derive(Debug, Default)]
pub struct StacksState {
    pub stacks: Vec<crate::stacks::Stack>,
    pub rx: Option<Receiver<Vec<crate::stacks::Stack>>>,
    pub selected: usize,
    pub focus: StacksFocus,
    pub action: usize,
    pub detail_scroll: usize,
    pub logs: Option<String>,
    pub message: Option<String>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
    pub pending_logs: bool,
    pub last_action: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fail2banFocus {
    #[default]
    Jails,
    BannedIps,
}

#[derive(Debug, Default)]
pub struct Fail2banState {
    pub snapshot: Option<crate::fail2ban::Fail2banSnapshot>,
    /// Editable view of the managed jail drop-in.
    pub config: crate::fail2ban::Fail2banConfig,
    pub config_selected: usize,
    pub rx: Option<Receiver<crate::fail2ban::Fail2banSnapshot>>,
    pub selected: usize,
    pub focus: Fail2banFocus,
    pub ip_selected: usize,
    pub last_ip_selected: Option<usize>,
    pub detail_scroll: usize,
    pub message: Option<String>,
    pub action_rx: Option<Receiver<Result<(), String>>>,
}

/// Settings edited from `Containers > Runtime`.
pub const RUNTIME_SETTINGS: &[(&str, &str)] = &[
    ("podman_config_scope", "Podman config scope"),
    ("registry_mirror", "Registry mirror"),
    ("registry_mirror_insecure", "Insecure mirror"),
    ("podman_unprivileged_ports", "Podman unprivileged ports"),
    ("podman_pasta", "Podman pasta"),
    ("docker_log_max_size", "Docker log max-size"),
    ("docker_log_max_file", "Docker log max-file"),
];

#[derive(Debug)]
pub struct MacState {
    pub snapshot: Option<crate::mac::MacSnapshot>,
    pub rx: Option<Receiver<crate::mac::MacSnapshot>>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
    pub explain_rx: Option<Receiver<Option<String>>>,
    pub status_selected: usize,
    pub status_scroll: usize,
    pub booleans_selected: usize,
    pub profiles_selected: usize,
    pub ports_selected: usize,
    pub denials_selected: usize,
    pub list_scroll: usize,
    pub filter: TextInput,
    pub filter_editing: bool,
    pub message: Option<String>,
    pub explanation: Option<String>,
}

impl Default for MacState {
    fn default() -> Self {
        Self {
            snapshot: None,
            rx: None,
            action_rx: None,
            explain_rx: None,
            status_selected: 0,
            status_scroll: 0,
            booleans_selected: 0,
            profiles_selected: 0,
            ports_selected: 0,
            denials_selected: 0,
            list_scroll: 0,
            filter: TextInput::new(""),
            filter_editing: false,
            message: None,
            explanation: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct ContainersState {
    pub rows: Vec<crate::containers::ContainerRow>,
    pub rx: Option<Receiver<Vec<crate::containers::ContainerRow>>>,
    pub selected: usize,
    pub scroll: usize,
    pub logs: Option<String>,
    pub logs_scroll: usize,
    pub message: Option<String>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
    pub pending_logs: bool,
    pub images: Vec<crate::containers::ImageRow>,
    pub images_rx: Option<Receiver<Vec<crate::containers::ImageRow>>>,
    pub images_loaded: bool,
    pub image_selected: usize,
    pub image_last_selected: Option<usize>,
    pub image_scroll: usize,
    pub image_action_rx: Option<Receiver<Result<String, String>>>,
    pub runtime: Option<crate::containers::RuntimeSnapshot>,
    pub runtime_selected: usize,
    pub runtime_last_selected: Option<usize>,
    pub runtime_rx: Option<Receiver<crate::containers::RuntimeSnapshot>>,
    pub runtime_scroll: usize,
    pub podman_scope: Option<crate::containers::PodmanConfigScope>,
}

#[derive(Debug, Default)]
pub struct TriageState {
    pub report: Option<crate::triage::TriageReport>,
    pub rx: Option<Receiver<crate::triage::TriageReport>>,
    pub scroll: usize,
}

#[derive(Debug, Default)]
pub struct SecAuditState {
    pub report: Option<crate::secaudit::SecurityAuditReport>,
    pub rx: Option<Receiver<crate::secaudit::SecurityAuditReport>>,
    pub selected: usize,
    pub scroll: usize,
    pub message: Option<String>,
}

#[derive(Debug, Default)]
pub struct SslState {
    pub certs: Vec<crate::ssl::CertInfo>,
    pub rx: Option<Receiver<Vec<crate::ssl::CertInfo>>>,
    pub probe_rx: Option<Receiver<Result<crate::ssl::CertInfo, String>>>,
    pub selected: usize,
    pub scroll: usize,
    pub message: Option<String>,
    pub certbot: Option<crate::ssl::CertbotStatus>,
    pub certbot_rx: Option<Receiver<crate::ssl::CertbotStatus>>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
}

/// `(name, up, address, port, peers, boot, rx, tx)` for one VPN interface row.
pub type VpnIfaceRow = (String, bool, String, String, usize, bool, u64, u64);

#[derive(Debug, Default)]
pub struct VpnState {
    pub snapshot: Option<crate::vpn::VpnSnapshot>,
    pub rx: Option<Receiver<crate::vpn::VpnSnapshot>>,
    pub scroll: usize,
    pub iface_selected: usize,
    pub iface_scroll: usize,
    pub selected_peer: usize,
    pub last_selected: Option<usize>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
    pub gen_rx: Option<Receiver<Result<(String, String), String>>>,
    pub psk_rx: Option<Receiver<Result<String, String>>>,
    pub generated_client_privkey: Option<(String, String)>,
    pub message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ServiceWizardModal {
    pub name: String,
    pub description: String,
    pub exec_start: String,
    pub working_dir: String,
    pub user: String,
    pub restart: String,
    pub env_file: String,
    pub enable_now: bool,
    pub selected: usize,
    pub editing: Option<TextInput>,
    pub error: Option<String>,
}

impl Default for ServiceWizardModal {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            exec_start: String::new(),
            working_dir: String::new(),
            user: String::new(),
            restart: "on-failure".into(),
            env_file: String::new(),
            enable_now: true,
            selected: 0,
            editing: None,
            error: None,
        }
    }
}

impl ServiceWizardModal {
    pub fn field_count() -> usize {
        8
    }
    pub fn field_label(idx: usize) -> &'static str {
        match idx {
            0 => "Name",
            1 => "Description",
            2 => "ExecStart",
            3 => "WorkingDirectory",
            4 => "User",
            5 => "Restart",
            6 => "EnvironmentFile",
            _ => "Enable & start now",
        }
    }
    pub fn value(&self, idx: usize) -> String {
        match idx {
            0 => self.name.clone(),
            1 => self.description.clone(),
            2 => self.exec_start.clone(),
            3 => self.working_dir.clone(),
            4 => self.user.clone(),
            5 => self.restart.clone(),
            6 => self.env_file.clone(),
            _ => if self.enable_now { "yes" } else { "no" }.to_string(),
        }
    }
    pub fn commit_edit(&mut self) {
        let Some(input) = self.editing.take() else {
            return;
        };
        let value = input.value().to_string();
        match self.selected {
            0 => self.name = value,
            1 => self.description = value,
            2 => self.exec_start = value,
            3 => self.working_dir = value,
            4 => self.user = value,
            6 => self.env_file = value,
            _ => {}
        }
        self.error = None;
    }

    pub fn spec(&self) -> crate::services::ServiceSpec {
        crate::services::ServiceSpec {
            name: self.name.clone(),
            description: self.description.clone(),
            exec_start: self.exec_start.clone(),
            working_dir: self.working_dir.clone(),
            user: self.user.clone(),
            restart: self.restart.clone(),
            env_file: self.env_file.clone(),
            enable_now: self.enable_now,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WgInterfaceWizardModal {
    pub editing: Option<TextInput>,
    pub editing_existing: bool,
    pub name: String,
    pub address: String,
    pub listen_port: String,
    pub private_key: String,
    pub public_key: String,
    pub dns: String,
    pub mtu: String,
    pub table: String,
    pub pre_up: String,
    pub post_up: String,
    pub pre_down: String,
    pub post_down: String,
    pub save_config: bool,
    pub enable_start: bool,
    pub peers: Vec<crate::vpn::WgPeerConfig>,
    pub comments: Vec<String>,
    pub selected: usize,
    pub error: Option<String>,
}

impl Default for WgInterfaceWizardModal {
    fn default() -> Self {
        Self {
            editing: None,
            editing_existing: false,
            name: "wg0".into(),
            address: "10.8.0.1/24".into(),
            listen_port: "51820".into(),
            private_key: String::new(),
            public_key: String::new(),
            dns: String::new(),
            mtu: String::new(),
            table: String::new(),
            pre_up: String::new(),
            post_up: String::new(),
            pre_down: String::new(),
            post_down: String::new(),
            save_config: false,
            enable_start: true,
            peers: Vec::new(),
            comments: Vec::new(),
            selected: 0,
            error: None,
        }
    }
}

impl WgInterfaceWizardModal {
    pub fn field_count() -> usize {
        13
    }
    pub fn field_label(idx: usize) -> &'static str {
        match idx {
            0 => "Name",
            1 => "Address",
            2 => "ListenPort",
            3 => "PrivateKey",
            4 => "DNS",
            5 => "MTU",
            6 => "Table",
            7 => "PreUp",
            8 => "PostUp",
            9 => "PreDown",
            10 => "PostDown",
            11 => "SaveConfig",
            _ => "Enable & start now",
        }
    }
    pub fn value(&self, idx: usize) -> String {
        match idx {
            0 => self.name.clone(),
            1 => self.address.clone(),
            2 => self.listen_port.clone(),
            3 => self.private_key.clone(),
            4 => self.dns.clone(),
            5 => self.mtu.clone(),
            6 => self.table.clone(),
            7 => self.pre_up.clone(),
            8 => self.post_up.clone(),
            9 => self.pre_down.clone(),
            10 => self.post_down.clone(),
            11 => if self.save_config { "yes" } else { "no" }.to_string(),
            _ => if self.enable_start { "yes" } else { "no" }.to_string(),
        }
    }
    pub fn from_config(name: &str, cfg: &crate::vpn::WgInterfaceConfig) -> Self {
        Self {
            editing_existing: true,
            name: name.to_string(),
            address: cfg.address.clone(),
            listen_port: cfg.listen_port.clone(),
            private_key: cfg.private_key.clone(),
            public_key: cfg.public_key.clone(),
            dns: cfg.dns.clone(),
            mtu: cfg.mtu.clone(),
            table: cfg.table.clone(),
            pre_up: cfg.pre_up.clone(),
            post_up: cfg.post_up.clone(),
            pre_down: cfg.pre_down.clone(),
            post_down: cfg.post_down.clone(),
            save_config: cfg.save_config,
            enable_start: false,
            peers: cfg.peers.clone(),
            comments: cfg.comments.clone(),
            ..Self::default()
        }
    }
    pub fn commit_edit(&mut self) {
        let Some(input) = self.editing.take() else {
            return;
        };
        let value = input.value().to_string();
        match self.selected {
            0 if !self.editing_existing => self.name = value,
            1 => self.address = value,
            2 => self.listen_port = value,
            3 => self.private_key = value,
            4 => self.dns = value,
            5 => self.mtu = value,
            6 => self.table = value,
            7 => self.pre_up = value,
            8 => self.post_up = value,
            9 => self.pre_down = value,
            10 => self.post_down = value,
            _ => {}
        }
        self.error = None;
    }
    pub fn to_config(&self) -> crate::vpn::WgInterfaceConfig {
        crate::vpn::WgInterfaceConfig {
            name: self.name.trim().to_string(),
            address: self.address.trim().to_string(),
            listen_port: self.listen_port.trim().to_string(),
            private_key: self.private_key.trim().to_string(),
            public_key: self.public_key.clone(),
            dns: self.dns.trim().to_string(),
            mtu: self.mtu.trim().to_string(),
            table: self.table.trim().to_string(),
            pre_up: self.pre_up.trim().to_string(),
            post_up: self.post_up.trim().to_string(),
            pre_down: self.pre_down.trim().to_string(),
            post_down: self.post_down.trim().to_string(),
            save_config: self.save_config,
            peers: self.peers.clone(),
            comments: self.comments.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WgPeerWizardModal {
    pub editing: Option<TextInput>,
    pub interfaces: Vec<String>,
    pub iface_idx: usize,
    pub name: String,
    pub public_key: String,
    pub preshared_key: String,
    pub allowed_ips: String,
    pub endpoint: String,
    pub persistent_keepalive: String,
    pub original_pubkey: Option<String>,
    pub selected: usize,
    pub error: Option<String>,
}

impl Default for WgPeerWizardModal {
    fn default() -> Self {
        Self {
            editing: None,
            interfaces: vec!["wg0".into()],
            iface_idx: 0,
            name: String::new(),
            public_key: String::new(),
            preshared_key: String::new(),
            allowed_ips: String::new(),
            endpoint: String::new(),
            persistent_keepalive: "25".into(),
            original_pubkey: None,
            selected: 0,
            error: None,
        }
    }
}

impl WgPeerWizardModal {
    pub fn field_count() -> usize {
        7
    }
    pub fn field_label(idx: usize) -> &'static str {
        match idx {
            0 => "Interface",
            1 => "Name",
            2 => "PublicKey",
            3 => "PresharedKey",
            4 => "AllowedIPs",
            5 => "Endpoint",
            _ => "PersistentKeepalive",
        }
    }
    pub fn interface(&self) -> String {
        self.interfaces
            .get(self.iface_idx)
            .cloned()
            .unwrap_or_else(|| "wg0".into())
    }
    pub fn value(&self, idx: usize) -> String {
        match idx {
            0 => self.interface(),
            1 => self.name.clone(),
            2 => self.public_key.clone(),
            3 => self.preshared_key.clone(),
            4 => self.allowed_ips.clone(),
            5 => self.endpoint.clone(),
            _ => self.persistent_keepalive.clone(),
        }
    }
    pub fn commit_edit(&mut self) {
        let Some(input) = self.editing.take() else {
            return;
        };
        let value = input.value().to_string();
        match self.selected {
            1 => self.name = value,
            2 => self.public_key = value,
            3 => self.preshared_key = value,
            4 => self.allowed_ips = value,
            5 => self.endpoint = value,
            6 => self.persistent_keepalive = value,
            _ => {}
        }
        self.error = None;
    }
    pub fn to_peer(&self) -> crate::vpn::WgPeerConfig {
        crate::vpn::WgPeerConfig {
            name: self.name.trim().to_string(),
            public_key: self.public_key.trim().to_string(),
            preshared_key: self.preshared_key.trim().to_string(),
            allowed_ips: self.allowed_ips.trim().to_string(),
            endpoint: self.endpoint.trim().to_string(),
            persistent_keepalive: self.persistent_keepalive.trim().to_string(),
        }
    }
}

#[derive(Debug, Default)]
pub struct StorageState {
    pub snapshot: Option<crate::storage::StorageSnapshot>,
    pub rx: Option<Receiver<crate::storage::StorageSnapshot>>,
    pub loaded: bool,
    pub show_virtual: bool,
    pub disks_scroll: usize,
    pub mounts_selected: usize,
    pub mounts_last_selected: Option<usize>,
    pub mounts_scroll: usize,
    pub swap_selected: usize,
    pub swap_last_selected: Option<usize>,
    pub swap_scroll: usize,
    pub message: Option<String>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
}

#[derive(Debug, Default)]
pub struct DnsHostsLoaded {
    pub snapshot: crate::dns::DnsSnapshot,
    pub entries: Vec<(usize, crate::quick::HostEntry)>,
}

#[derive(Debug, Default)]
pub struct DnsHostsState {
    pub dns_servers: Vec<String>,
    pub backend: String,
    pub entries: Vec<(usize, crate::quick::HostEntry)>,
    pub selected: usize,
    pub scroll: usize,
    pub message: Option<String>,
    pub dns_selected: usize,
    pub dns_scroll: usize,
    pub last_selected: Option<usize>,
    pub last_dns_selected: Option<usize>,
    pub snapshot: Option<crate::dns::DnsSnapshot>,
    pub rx: Option<Receiver<DnsHostsLoaded>>,
    /// Edited `[Resolve]` configuration shown in the DNS sub-tab.
    pub resolved: crate::dns::ResolvedConfig,
    /// On-disk configuration used to detect unsaved edits.
    pub loaded: crate::dns::ResolvedConfig,
    /// Edited `/etc/resolv.conf` fallback.
    pub resolv: crate::dns::ResolvConf,
    /// On-disk `/etc/resolv.conf` fallback used to detect unsaved edits.
    pub loaded_resolv: crate::dns::ResolvConf,
    /// Resolver-mode switch running on a worker thread.
    pub action_rx: Option<Receiver<Result<String, String>>>,
}

#[derive(Debug, Default)]
pub struct ProxyState {
    pub detected: String,
    pub scroll: usize,
    pub selected: usize,
    pub last_selected: Option<usize>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncFormat {
    #[default]
    Json,
    Env,
    B64,
}

impl SyncFormat {
    pub fn label(self) -> &'static str {
        match self {
            SyncFormat::Json => "JSON",
            SyncFormat::Env => "curl+env",
            SyncFormat::B64 => "curl+b64",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncFocus {
    #[default]
    Controls,
    Preview,
}

#[derive(Debug, Default)]
pub struct SyncState {
    pub format: SyncFormat,
    pub include_secrets: bool,
    pub scroll: usize,
    pub controls_scroll: usize,
    pub focus: SyncFocus,
    /// Highlighted control row: 0 Preset, 1..=3 formats, 4 Secrets,
    /// 5 Copy, 6 Save, 7 Import.
    pub selected: usize,
    pub message: Option<String>,
    pub pending_import: Option<crate::sync::Preset>,
}

#[derive(Debug, Default)]
pub struct CleanupState {
    pub plan: Option<crate::cleanup::CleanupPlan>,
    pub rx: Option<Receiver<crate::cleanup::CleanupPlan>>,
    pub cursor: usize,
    pub scroll: usize,
    pub last_cursor: usize,
    pub message: Option<String>,
}

pub type PkgModalPayload = (String, Vec<String>);
pub type PkgModalResult = Result<PkgModalPayload, String>;

#[derive(Debug, Default)]
pub struct PackagesState {
    pub updates: Vec<crate::packages::UpdatePkg>,
    pub updates_rx: Option<Receiver<Vec<crate::packages::UpdatePkg>>>,
    pub updates_loaded: bool,
    pub update_selected: usize,
    pub update_last_selected: Option<usize>,
    pub update_scroll: usize,
    pub installed: Vec<crate::packages::InstalledPkg>,
    pub installed_rx: Option<Receiver<Vec<crate::packages::InstalledPkg>>>,
    pub installed_loaded: bool,
    pub installed_selected: usize,
    pub installed_last_selected: Option<usize>,
    pub installed_scroll: usize,
    pub filter: TextInput,
    pub filter_editing: bool,
    pub repos: Vec<crate::packages::RepoEntry>,
    pub repos_rx: Option<Receiver<Vec<crate::packages::RepoEntry>>>,
    pub repos_loaded: bool,
    pub repos_scroll: usize,
    pub repo_selected: usize,
    pub repo_last_selected: Option<usize>,
    pub repo_sort_col: usize,
    pub repo_sort_dir: crate::tui::hitmap::SortDir,
    pub message: Option<String>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
    pub modal_rx: Option<Receiver<PkgModalResult>>,
}

#[derive(Debug, Default)]
pub struct KernelState {
    pub sysctl: Vec<crate::kernel::SysctlRow>,
    pub sysctl_rx: Option<Receiver<crate::kernel::SysctlSnapshot>>,
    pub sysctl_active_tuned: String,
    pub sysctl_tuned_count: usize,
    pub sysctl_loaded: bool,
    pub sysctl_selected: usize,
    pub sysctl_last_selected: Option<usize>,
    pub sysctl_scroll: usize,
    pub modules: Vec<crate::kernel::ModuleRow>,
    pub modules_rx: Option<Receiver<Vec<crate::kernel::ModuleRow>>>,
    pub modules_loaded: bool,
    pub modules_selected: usize,
    pub modules_last_selected: Option<usize>,
    pub modules_scroll: usize,
    pub limits: Option<crate::kernel::LimitsSnapshot>,
    pub limits_rx: Option<Receiver<crate::kernel::LimitsSnapshot>>,
    pub limits_loaded: bool,
    pub limits_selected: usize,
    pub limits_last_selected: Option<usize>,
    pub limits_scroll: usize,
    pub filter: TextInput,
    pub filter_editing: bool,
    pub message: Option<String>,
    pub action_rx: Option<Receiver<Result<String, String>>>,
}

#[derive(Debug, Default)]
pub struct CronState {
    pub entries: Vec<crate::cronjobs::CronEntry>,
    pub rx: Option<Receiver<Vec<crate::cronjobs::CronEntry>>>,
    pub selected: usize,
    pub scroll: usize,
    pub loaded: bool,
    pub managed: Vec<crate::cronjobs::ManagedCron>,
    pub managed_rx: Option<Receiver<Vec<crate::cronjobs::ManagedCron>>>,
    pub cron_last_selected: Option<usize>,
    pub timers: Vec<crate::cronjobs::TimerRow>,
    pub timers_rx: Option<Receiver<Vec<crate::cronjobs::TimerRow>>>,
    pub timers_loaded: bool,
    pub timer_selected: usize,
    pub timer_last_selected: Option<usize>,
    pub timer_scroll: usize,
    pub action_rx: Option<Receiver<Result<String, String>>>,
    pub message: Option<String>,
}

#[derive(Debug, Default)]
pub struct SshState {
    pub load: Option<crate::sshcfg::SshConfigLoad>,
    pub rx: Option<Receiver<crate::sshcfg::SshConfigLoad>>,
    pub draft: crate::sshcfg::SshConfig,
    pub loaded: crate::sshcfg::SshConfig,
    pub selected: usize,
    pub last_selected: Option<usize>,
    pub scroll: usize,
    pub message: Option<String>,
    pub test_rx: Option<Receiver<Result<String, String>>>,
    pub apply_rx: Option<Receiver<Result<String, String>>>,
    pub apply_force: bool,
    pub login_selected: usize,
    pub login_last_selected: Option<usize>,
    pub login_scroll: usize,
}

impl SshState {
    pub fn penalty_supported(&self) -> bool {
        self.load
            .as_ref()
            .map(|l| l.penalty_supported)
            .unwrap_or(false)
    }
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
    pub sort_col: usize,
    pub sort_dir: crate::tui::hitmap::SortDir,
    pub last_selected: Option<usize>,
}

impl Default for AuditState {
    fn default() -> Self {
        Self {
            records: crate::audit::read(500),
            filter: crate::audit::StatusFilter::All,
            selected: 0,
            scroll: 0,
            sort_col: 0,
            sort_dir: crate::tui::hitmap::SortDir::Asc,
            last_selected: None,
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
    /// Whether the running binary is the installed one.
    pub install_status: crate::selfupdate::InstallStatus,
    /// Path of the running executable, shown in the About banner.
    pub current_exe: String,
    /// An in-TUI `[I]` install to /usr/local/bin/temper is in flight.
    pub installing_binary: bool,
    pub binary_install_rx: Option<Receiver<Result<String, String>>>,
    /// Startup check runs quietly: no transient errors when offline.
    pub silent_check: bool,
}

#[derive(Debug, Default)]
pub struct ToolsState {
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
    /// Cached resolution of the global target user (refreshed on startup and
    /// whenever `settings.admin_user` changes; never probed during render).
    pub resolved_target_user: crate::sys::TargetUser,
    pub env: EnvInfo,
    pub glyphs: Glyphs,
    /// 50ms poll counter driving animated spinners.
    pub tick: u64,
    pub dry_run: bool,
    pub verbose: bool,
    pub no_state: bool,
    pub state_loaded: bool,
    pub config_set_proxy_url: bool,
    pub proxy_disabled_for_run: bool,
    pub active_tab: Tab,
    pub selected: [bool; 9],
    /// Settings as last applied to the server: the dirty-tracking baseline.
    pub applied_settings: Settings,
    /// Modules already executed / carrying managed state on this server.
    pub applied_modules: [bool; 9],
    pub setup: SetupState,
    pub system_state: SystemState,
    pub health: HealthState,
    pub health_rx: Option<Receiver<HealthReport>>,
    pub services: ServicesState,
    pub network: NetworkState,
    pub logs: LogsState,
    pub tools: ToolsState,
    pub revert: RevertState,
    pub users: UsersState,
    pub stacks: StacksState,
    pub fail2ban: Fail2banState,
    pub mac_kind: crate::mac::MacKind,
    pub mac: MacState,
    pub containers: ContainersState,
    pub ssh_view: SshState,
    pub packages: PackagesState,
    pub kernel: KernelState,
    pub triage: TriageState,
    pub storage: StorageState,
    pub dns_hosts: DnsHostsState,
    pub proxy_view: ProxyState,
    pub secaudit: SecAuditState,
    pub ssl_view: SslState,
    pub vpn: VpnState,
    pub sync_view: SyncState,
    pub delete_home: bool,
    pub config_view: ConfigState,
    pub overlay: Option<Overlay>,
    pub runner: Option<RunnerState>,
    pub status: Option<StatusMsg>,
    pub last_run: Option<RunFinished>,
    pub temp_dirs: Vec<PathBuf>,
    pending_ctx: Option<Ctx>,
    /// One shared worker channel for guided install/start actions.
    guided_rx: Option<Receiver<Result<GuidedOutcome, String>>>,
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
    /// Where About returns to when it was opened as a toggle.
    pub about_return: Option<(Section, NavFocus)>,
    pub about_scroll: usize,
    pub diagnostics_sub: usize,
    pub storage_sub: usize,
    pub ports_sub: usize,
    pub dns_sub: usize,
    pub state_sub: usize,
    pub containers_sub: usize,
    pub cron_sub: usize,
    pub fail2ban_sub: usize,
    pub mac_sub: usize,
    pub vpn_sub: usize,
    pub interfaces_sub: usize,
    pub packages_sub: usize,
    pub kernel_sub: usize,
    pub ssh_sub: usize,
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
        let resolved_target_user = ctx.target_user.clone();
        let selected = initial_selection(&settings);
        let first_selected = selected.iter().position(|b| *b).unwrap_or(1);
        let temp_dirs = vec![ctx.tmpdir.clone()];
        let mut app = Self {
            settings,
            resolved_target_user,
            env,
            glyphs: Glyphs::detect(),
            tick: 0,
            dry_run: opts.dry_run,
            verbose: opts.verbose,
            no_state: opts.no_state,
            state_loaded: opts.state_loaded,
            config_set_proxy_url: opts.config_set_proxy_url,
            proxy_disabled_for_run: false,
            active_tab: Tab::System,
            selected,
            applied_settings: Settings::default(),
            applied_modules: [false; 9],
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
            users: UsersState::default(),
            stacks: StacksState::default(),
            fail2ban: Fail2banState::default(),
            mac_kind: crate::mac::detect_mac_kind(),
            mac: MacState::default(),
            containers: ContainersState::default(),
            ssh_view: SshState::default(),
            packages: PackagesState::default(),
            kernel: KernelState::default(),
            triage: TriageState::default(),
            storage: StorageState::default(),
            dns_hosts: DnsHostsState::default(),
            proxy_view: ProxyState::default(),
            secaudit: SecAuditState::default(),
            ssl_view: SslState::default(),
            vpn: VpnState::default(),
            sync_view: SyncState::default(),
            delete_home: false,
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
            about_return: None,
            about_scroll: 0,
            diagnostics_sub: 0,
            storage_sub: 0,
            ports_sub: 0,
            dns_sub: 0,
            state_sub: 0,
            containers_sub: 0,
            cron_sub: 0,
            fail2ban_sub: 0,
            mac_sub: 0,
            vpn_sub: 0,
            interfaces_sub: 0,
            packages_sub: 0,
            kernel_sub: 0,
            ssh_sub: 0,
            pending_service: None,
            guided_rx: None,
        };
        if opts.state_loaded {
            app.applied_settings = app.settings.clone();
        }
        app.refresh_target_user();
        app.refresh_applied_modules();
        app.network.remote_sort_col = 1;
        app.network.remote_sort_dir = crate::tui::hitmap::SortDir::Desc;
        app.tools.audit.sort_dir = crate::tui::hitmap::SortDir::Desc;
        app.packages.repo_sort_col = 2;
        app.packages.repo_sort_dir = crate::tui::hitmap::SortDir::Asc;
        app.refresh_install_status();
        if !app.no_state {
            if let Some(saved) = crate::uistate::load() {
                app.restore_ui_state(&saved);
            }
        }
        crate::sys::metrics::start();
        app.refresh_dashboard();
        app.refresh_health();
        #[cfg(not(test))]
        if is_truthy(&app.settings.auto_update_check) {
            app.refresh_update_check_silent();
        }
        // Keyboard-first: the sidebar owns the keys from the first frame so
        // ↑/↓ work immediately on the read-only dashboard.
        app.focus_sidebar();
        app
    }

    /// Manual refresh is single-flight: dropping a live Receiver does not
    /// stop its worker, so a second press would only spawn a duplicate job.
    fn refresh_single(&mut self, tag: &'static str, busy: bool, refresh: fn(&mut Self)) {
        if busy {
            self.set_status_tagged("Refresh already in progress…", StatusKind::Info, tag);
        } else {
            self.set_status_tagged("Refreshing…", StatusKind::Info, tag);
            refresh(self);
        }
    }

    /// Silent background reload: never clobbers the status toast, and skips
    /// when a refresh is already in flight.
    fn refresh_if_idle(&mut self, busy: bool, refresh: fn(&mut Self)) {
        if !busy {
            refresh(self);
        }
    }

    fn set_status_with_ttl(
        &mut self,
        text: String,
        kind: StatusKind,
        ttl: std::time::Duration,
        tag: Option<&'static str>,
    ) {
        self.status = Some(StatusMsg {
            text,
            kind,
            expires_at: Instant::now() + ttl,
            tag,
        });
    }

    pub fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        let ttl = status_ttl(kind);
        self.set_status_with_ttl(text.into(), kind, ttl, None);
    }

    pub fn set_status_tagged(
        &mut self,
        text: impl Into<String>,
        kind: StatusKind,
        tag: &'static str,
    ) {
        let ttl = status_ttl(kind);
        self.set_status_with_ttl(text.into(), kind, ttl, Some(tag));
    }

    /// Complete a tagged progress toast. Only a matching live tag is replaced,
    /// so silent background loads (with no matching tag) stay silent.
    pub fn finish_status_tag(
        &mut self,
        tag: &'static str,
        done_text: impl Into<String>,
        kind: StatusKind,
    ) {
        if self.status.as_ref().is_some_and(|msg| msg.tag == Some(tag)) {
            self.set_status_with_ttl(
                done_text.into(),
                kind,
                std::time::Duration::from_secs(3),
                Some(tag),
            );
        }
    }

    pub fn clear_status_tag(&mut self, tag: &'static str) {
        if self.status.as_ref().is_some_and(|msg| msg.tag == Some(tag)) {
            self.status = None;
        }
    }

    pub fn poll_status(&mut self) {
        if self
            .status
            .as_ref()
            .is_some_and(|msg| Instant::now() >= msg.expires_at)
        {
            self.status = None;
        }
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

    fn subview_len(&self) -> Option<usize> {
        match self.section {
            Section::Mac => Some(self.mac_tab_count()),
            Section::Storage | Section::Containers => Some(4),
            Section::Diagnostics
            | Section::State
            | Section::Packages
            | Section::Kernel
            | Section::Interfaces => Some(3),
            Section::Ports
            | Section::DnsHosts
            | Section::Cron
            | Section::Ssh
            | Section::Fail2ban => Some(2),
            Section::Vpn => Some(3),
            _ => None,
        }
    }

    fn active_sub(&self) -> usize {
        match self.section {
            Section::Diagnostics => self.diagnostics_sub,
            Section::Storage => self.storage_sub,
            Section::Ports => self.ports_sub,
            Section::DnsHosts => self.dns_sub,
            Section::State => self.state_sub,
            Section::Containers => self.containers_sub,
            Section::Cron => self.cron_sub,
            Section::Interfaces => self.interfaces_sub,
            Section::Packages => self.packages_sub,
            Section::Kernel => self.kernel_sub,
            Section::Ssh => self.ssh_sub,
            Section::Fail2ban => self.fail2ban_sub,
            Section::Mac => self.mac_sub,
            Section::Vpn => self.vpn_sub,
            _ => 0,
        }
    }

    pub fn set_active_sub(&mut self, idx: usize) {
        self.clear_transient_view_messages();
        match self.section {
            Section::Diagnostics => {
                self.diagnostics_sub = idx;
                match idx {
                    0 if self.health.report.is_none() => self.refresh_health(),
                    1 if self.triage.report.is_none() => self.refresh_triage(),
                    2 if self.tools.vps.info.is_none() => self.refresh_vps(),
                    _ => {}
                }
            }
            Section::Storage => {
                self.storage_sub = idx;
                match idx {
                    0 => self.storage.disks_scroll = 0,
                    1 => {
                        self.storage.mounts_selected = 0;
                        self.storage.mounts_last_selected = None;
                        self.storage.mounts_scroll = 0;
                    }
                    2 => {
                        self.storage.swap_selected = 0;
                        self.storage.swap_last_selected = None;
                        self.storage.swap_scroll = 0;
                    }
                    _ => {
                        if self.tools.cleanup.plan.is_none() {
                            self.refresh_cleanup();
                        }
                    }
                }
                if idx < 3 && !self.storage.loaded && self.storage.rx.is_none() {
                    self.refresh_storage();
                }
            }
            Section::Interfaces => {
                self.interfaces_sub = idx;
                match idx {
                    0 => self.ensure_network(),
                    1 => self.refresh_routes(),
                    _ => self.refresh_arp(),
                }
            }
            Section::Ports => {
                self.ports_sub = idx;
                self.network.subview = 1 + idx;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            Section::DnsHosts => {
                self.dns_sub = idx;
                if idx == 0 {
                    self.dns_hosts.dns_scroll = 0;
                    if self.dns_hosts.snapshot.is_none() {
                        self.refresh_dns_snapshot();
                    }
                } else {
                    self.dns_hosts.scroll = 0;
                }
            }
            Section::State => {
                self.state_sub = idx;
                match idx {
                    0 | 1 => {
                        self.config_view.file = if idx == 0 {
                            ConfigFile::Config
                        } else {
                            ConfigFile::Manifest
                        };
                        self.config_view.scroll = 0;
                        self.refresh_config_view();
                    }
                    _ => self.tools.audit.records = crate::audit::read(500),
                }
            }
            Section::Containers => {
                self.containers_sub = idx;
                match idx {
                    0 => {
                        if self.stacks.stacks.is_empty() {
                            self.refresh_stacks();
                        }
                    }
                    1 => {
                        self.containers.scroll = 0;
                        self.refresh_containers();
                    }
                    2 => {
                        self.containers.image_scroll = 0;
                        self.refresh_images();
                    }
                    _ => self.refresh_runtime(),
                }
            }
            Section::Cron => {
                self.cron_sub = idx;
                if idx == 0 {
                    if self.tools.cron.managed.is_empty() {
                        self.refresh_cron();
                    }
                } else if !self.tools.cron.timers_loaded {
                    self.refresh_timers();
                }
            }
            Section::Vpn => {
                self.vpn_sub = idx;
                if idx < 2 && self.vpn.snapshot.is_none() {
                    self.refresh_vpn();
                }
            }
            Section::Fail2ban => {
                self.fail2ban_sub = idx;
                if idx == 1 {
                    self.fail2ban.config = crate::fail2ban::read_config();
                    self.fail2ban.config_selected = 0;
                }
            }
            Section::Mac => {
                self.mac_sub = idx.min(self.mac_tab_count().saturating_sub(1));
                self.mac.filter.clear();
                self.mac.filter_editing = false;
                self.mac.explanation = None;
                self.mac.list_scroll = 0;
                if self.mac.snapshot.is_none() && self.mac.rx.is_none() {
                    self.refresh_mac();
                }
            }
            Section::Ssh => {
                self.ssh_sub = idx;
                match idx {
                    0 => {
                        self.ssh_view.scroll = 0;
                        self.refresh_ssh_config();
                    }
                    _ => {
                        self.ssh_view.login_scroll = 0;
                        self.ensure_network();
                    }
                }
            }
            Section::Packages => {
                self.packages_sub = idx;
                if idx == 1 || idx == 2 {
                    self.packages.filter_editing = false;
                }
                match idx {
                    0 => {
                        if !self.packages.updates_loaded {
                            self.refresh_packages_updates();
                        }
                    }
                    1 => {
                        if !self.packages.installed_loaded {
                            self.refresh_packages_installed();
                        }
                    }
                    _ => {
                        if !self.packages.repos_loaded {
                            self.refresh_packages_repos();
                        }
                    }
                }
            }
            Section::Kernel => {
                self.kernel_sub = idx;
                self.kernel.filter.clear();
                self.kernel.filter_editing = false;
                match idx {
                    0 => {
                        if !self.kernel.sysctl_loaded {
                            self.refresh_kernel_sysctl();
                        }
                    }
                    1 => {
                        if !self.kernel.modules_loaded {
                            self.refresh_kernel_modules();
                        }
                    }
                    _ => {
                        if !self.kernel.limits_loaded {
                            self.refresh_kernel_limits();
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn key_diagnostics(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.diagnostics_sub + 1) % 3);
            return;
        }
        match self.diagnostics_sub {
            0 => match key.code {
                KeyCode::Up => self.health.scroll = self.health.scroll.saturating_sub(1),
                KeyCode::Down => self.health.scroll = self.health.scroll.saturating_add(1),
                KeyCode::PageUp => self.health.scroll = self.health.scroll.saturating_sub(10),
                KeyCode::PageDown => self.health.scroll = self.health.scroll.saturating_add(10),
                KeyCode::Home => self.health.scroll = 0,
                KeyCode::Char('r') => {
                    self.refresh_single("health", self.health_rx.is_some(), Self::refresh_health);
                }
                _ => {}
            },
            1 => match key.code {
                KeyCode::Up => self.triage.scroll = self.triage.scroll.saturating_sub(1),
                KeyCode::Down => self.triage.scroll = self.triage.scroll.saturating_add(1),
                KeyCode::PageUp => self.triage.scroll = self.triage.scroll.saturating_sub(10),
                KeyCode::PageDown => self.triage.scroll = self.triage.scroll.saturating_add(10),
                KeyCode::Home => self.triage.scroll = 0,
                KeyCode::Char('r') => {
                    self.refresh_single("triage", self.triage.rx.is_some(), Self::refresh_triage);
                }
                _ => {}
            },
            _ => match key.code {
                KeyCode::Up => self.tools.vps.scroll = self.tools.vps.scroll.saturating_sub(1),
                KeyCode::Down => self.tools.vps.scroll = self.tools.vps.scroll.saturating_add(1),
                KeyCode::PageUp => self.tools.vps.scroll = self.tools.vps.scroll.saturating_sub(10),
                KeyCode::PageDown => {
                    self.tools.vps.scroll = self.tools.vps.scroll.saturating_add(10)
                }
                KeyCode::Home => self.tools.vps.scroll = 0,
                KeyCode::Char('r') => {
                    self.refresh_single("vps", self.tools.vps.rx.is_some(), Self::refresh_vps);
                }
                _ => {}
            },
        }
    }

    fn key_storage(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.storage_sub + 1) % 4);
            return;
        }
        if self.storage_sub == 3 {
            self.key_cleanup(key);
            return;
        }
        match self.storage_sub {
            0 => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.storage.disks_scroll = self.scroll_clamped(
                        self.storage.disks_scroll,
                        -1,
                        ScrollArea::StorageDisks,
                    );
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.storage.disks_scroll =
                        self.scroll_clamped(self.storage.disks_scroll, 1, ScrollArea::StorageDisks);
                }
                KeyCode::PageUp => {
                    self.storage.disks_scroll = self.scroll_clamped(
                        self.storage.disks_scroll,
                        -10,
                        ScrollArea::StorageDisks,
                    );
                }
                KeyCode::PageDown => {
                    self.storage.disks_scroll = self.scroll_clamped(
                        self.storage.disks_scroll,
                        10,
                        ScrollArea::StorageDisks,
                    );
                }
                KeyCode::Home => self.storage.disks_scroll = 0,
                KeyCode::End => {
                    self.storage.disks_scroll = self.scroll_clamped(
                        self.storage.disks_scroll,
                        100_000,
                        ScrollArea::StorageDisks,
                    );
                }
                KeyCode::Char('r') => {
                    self.refresh_single(
                        "storage",
                        self.storage.rx.is_some(),
                        Self::refresh_storage,
                    );
                }
                _ => {}
            },
            1 => {
                let len = self.visible_mounts().len();
                if len > 0 {
                    self.storage.mounts_selected = self.storage.mounts_selected.min(len - 1);
                } else {
                    self.storage.mounts_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.storage.mounts_selected =
                            self.storage.mounts_selected.saturating_sub(1);
                        self.storage.mounts_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.storage.mounts_selected =
                                (self.storage.mounts_selected + 1).min(len - 1);
                            self.storage.mounts_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.storage.mounts_selected =
                            self.storage.mounts_selected.saturating_sub(10);
                        self.storage.mounts_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.storage.mounts_selected =
                                (self.storage.mounts_selected + 10).min(len - 1);
                            self.storage.mounts_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.storage.mounts_selected = 0;
                        self.storage.mounts_last_selected = None;
                    }
                    KeyCode::End => {
                        self.storage.mounts_selected = len.saturating_sub(1);
                        self.storage.mounts_last_selected = None;
                    }
                    KeyCode::Char('v') => {
                        self.storage.show_virtual = !self.storage.show_virtual;
                        self.storage.mounts_selected = 0;
                        self.storage.mounts_last_selected = None;
                        self.storage.mounts_scroll = 0;
                        self.set_status(
                            format!(
                                "Virtual mounts: {}",
                                if self.storage.show_virtual {
                                    "ON"
                                } else {
                                    "OFF"
                                }
                            ),
                            StatusKind::Info,
                        );
                    }
                    KeyCode::Char('m') => {
                        if let Some(row) = self
                            .visible_mounts()
                            .get(self.storage.mounts_selected)
                            .cloned()
                        {
                            if row.mounted {
                                if crate::storage::is_protected_mount(&row.target) {
                                    let msg = format!(
                                        "Refusing to unmount protected mount point '{}'",
                                        row.target
                                    );
                                    self.storage.message = Some(msg.clone());
                                    self.set_status(msg, StatusKind::Warn);
                                } else {
                                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                        title: format!("Unmount {}", row.target),
                                        lines: vec![
                                            format!("Unmount {} ({})?", row.target, row.source),
                                            "Any process using this mount may be disrupted."
                                                .to_string(),
                                        ],
                                        action: ConfirmAction::StorageUmount { target: row.target },
                                        scroll: 0,
                                    }));
                                }
                            } else {
                                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                    title: format!("Mount {}", row.target),
                                    lines: vec![
                                        format!("Mount {} from /etc/fstab?", row.target),
                                        format!("Source: {}  ({})", row.source, row.fstype),
                                    ],
                                    action: ConfirmAction::StorageMount { target: row.target },
                                    scroll: 0,
                                }));
                            }
                        }
                    }
                    KeyCode::Char('a') => {
                        self.overlay = Some(Overlay::Input(InputModal {
                            title: "Add fstab entry".into(),
                            prompt: "<source> <mountpoint> <fstype> <options> <dump> <pass>".into(),
                            input: TextInput::new(""),
                            masked: false,
                            multiline: false,
                            key: "fstab-add".into(),
                            env: None,
                            default: None,
                            hint: None,
                        }));
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "storage",
                            self.storage.rx.is_some(),
                            Self::refresh_storage,
                        );
                    }
                    _ => {}
                }
            }
            2 => {
                let len = self
                    .storage
                    .snapshot
                    .as_ref()
                    .map(|s| s.swaps.len())
                    .unwrap_or(0);
                if len > 0 {
                    self.storage.swap_selected = self.storage.swap_selected.min(len - 1);
                } else {
                    self.storage.swap_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.storage.swap_selected = self.storage.swap_selected.saturating_sub(1);
                        self.storage.swap_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.storage.swap_selected =
                                (self.storage.swap_selected + 1).min(len - 1);
                            self.storage.swap_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.storage.swap_selected = self.storage.swap_selected.saturating_sub(10);
                        self.storage.swap_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.storage.swap_selected =
                                (self.storage.swap_selected + 10).min(len - 1);
                            self.storage.swap_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.storage.swap_selected = 0;
                        self.storage.swap_last_selected = None;
                    }
                    KeyCode::End => {
                        self.storage.swap_selected = len.saturating_sub(1);
                        self.storage.swap_last_selected = None;
                    }
                    KeyCode::Char('z') => {
                        let spec = format!(
                            "{} | {} | {}",
                            self.settings.zram_size,
                            self.settings.zram_algo,
                            self.settings.zram_priority
                        );
                        self.overlay = Some(Overlay::Choice(simple_choice_modal(
                            "Configure ZRAM",
                            "'off', 'on', or '<size> | <algorithm> | <priority> (e.g. ram / 2 | zstd | 100)'.",
                            "zram-config",
                            &spec,
                            &[
                                "min(ram / 2, 4096) | zstd | 100",
                                "ram / 4 | lz4 | 100",
                                "ram / 2 | zstd | 100",
                                "ram / 2 | lz4 | 100",
                                "off",
                            ],
                            true,
                        )));
                    }
                    KeyCode::Char('a') => {
                        self.overlay = Some(Overlay::Choice(simple_choice_modal(
                            "New swapfile",
                            "<path> <size>, for example /swapfile 2G",
                            "swap-create",
                            "/swapfile 2G",
                            &[
                                "/swapfile 1G",
                                "/swapfile 2G",
                                "/swapfile 4G",
                                "/swapfile 8G",
                            ],
                            true,
                        )));
                    }
                    KeyCode::Char('s') => {
                        if let Some(row) = self
                            .storage
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.swaps.get(self.storage.swap_selected))
                            .cloned()
                        {
                            let enable = !row.active;
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: if enable {
                                    format!("Enable swap {}", row.filename)
                                } else {
                                    format!("Disable swap {}", row.filename)
                                },
                                lines: vec![
                                    format!(
                                        "{} {}?",
                                        if enable {
                                            "Run swapon on"
                                        } else {
                                            "Run swapoff on"
                                        },
                                        row.filename
                                    ),
                                    "This honors --dry-run and is recorded in the audit trail."
                                        .to_string(),
                                ],
                                action: ConfirmAction::SwapToggle {
                                    path: row.filename,
                                    enable,
                                },
                                scroll: 0,
                            }));
                        }
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "storage",
                            self.storage.rx.is_some(),
                            Self::refresh_storage,
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn key_interfaces(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.interfaces_sub + 1) % 3);
            return;
        }
        match self.interfaces_sub {
            0 => {
                let len = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| s.interfaces.len())
                    .unwrap_or(0);
                if len > 0 {
                    self.network.iface_selected = self.network.iface_selected.min(len - 1);
                } else {
                    self.network.iface_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.network.iface_selected = self.network.iface_selected.saturating_sub(1);
                        self.network.iface_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.network.iface_selected =
                                (self.network.iface_selected + 1).min(len - 1);
                            self.network.iface_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.network.iface_selected = 0;
                        self.network.iface_last_selected = None;
                    }
                    KeyCode::End => {
                        self.network.iface_selected = len.saturating_sub(1);
                        self.network.iface_last_selected = None;
                    }
                    KeyCode::Char('s') => {
                        let Some(iface) = self
                            .network
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.interfaces.get(self.network.iface_selected))
                            .cloned()
                        else {
                            return;
                        };
                        let up = !iface.up;
                        if !up {
                            let ssh_iface = crate::sys::current_ssh_client_ip()
                                .and_then(|ip| crate::netcfg::ssh_interface(&ip));
                            if let Err(e) = crate::netcfg::guard_interface_down(
                                &iface.name,
                                ssh_iface.as_deref(),
                            ) {
                                self.set_status(e.to_string(), StatusKind::Warn);
                                return;
                            }
                        }
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: format!(
                                "{} interface {}",
                                if up { "Bring up" } else { "Bring down" },
                                iface.name
                            ),
                            lines: vec![
                                format!(
                                    "Run: ip link set {} {}",
                                    iface.name,
                                    if up { "up" } else { "down" }
                                ),
                                if up {
                                    "This enables the interface immediately.".to_string()
                                } else {
                                    "Traffic on this interface stops; SSH-carrying and loopback interfaces are refused."
                                        .to_string()
                                },
                            ],
                            action: ConfirmAction::IfaceToggle {
                                iface: iface.name,
                                up,
                            },
                            scroll: 0,
                        }));
                    }
                    KeyCode::Char('a') => {
                        if let Some(iface) = self
                            .network
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.interfaces.get(self.network.iface_selected))
                        {
                            self.overlay = Some(Overlay::Input(InputModal {
                                title: format!("Add IP to {}", iface.name),
                                prompt: "Address with prefix, for example 10.0.0.5/24".into(),
                                input: TextInput::new(""),
                                masked: false,
                                multiline: false,
                                key: format!("iface-add-ip:{}", iface.name),
                                env: None,
                                default: None,
                                hint: None,
                            }));
                        }
                    }
                    KeyCode::Char('d') => {
                        if let Some(iface) = self
                            .network
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.interfaces.get(self.network.iface_selected))
                        {
                            let first = iface
                                .ipv4
                                .first()
                                .or_else(|| iface.ipv6.first())
                                .cloned()
                                .unwrap_or_default();
                            self.overlay = Some(Overlay::Input(InputModal {
                                title: format!("Delete IP from {}", iface.name),
                                prompt: "Address with prefix (guarded against loopback and SSH)"
                                    .into(),
                                input: TextInput::new(first),
                                masked: false,
                                multiline: false,
                                key: format!("iface-del-ip:{}", iface.name),
                                env: None,
                                default: None,
                                hint: None,
                            }));
                        }
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "network",
                            self.network.rx.is_some(),
                            Self::refresh_network,
                        );
                    }
                    _ => {}
                }
            }
            1 => {
                let len = self.network.routes.len();
                if len > 0 {
                    self.network.route_selected = self.network.route_selected.min(len - 1);
                } else {
                    self.network.route_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.network.route_selected = self.network.route_selected.saturating_sub(1);
                        self.network.route_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.network.route_selected =
                                (self.network.route_selected + 1).min(len - 1);
                            self.network.route_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.network.route_selected = 0;
                        self.network.route_last_selected = None;
                    }
                    KeyCode::End => {
                        self.network.route_selected = len.saturating_sub(1);
                        self.network.route_last_selected = None;
                    }
                    KeyCode::Char('a') => {
                        self.overlay = Some(Overlay::Input(InputModal {
                            title: "Add route".into(),
                            prompt: "<dest_cidr> via <gateway_ip> [dev <iface>]".into(),
                            input: TextInput::new(""),
                            masked: false,
                            multiline: false,
                            key: "route-add".into(),
                            env: None,
                            default: None,
                            hint: None,
                        }));
                    }
                    KeyCode::Char('x') => {
                        let Some(route) = self
                            .network
                            .routes
                            .get(self.network.route_selected)
                            .cloned()
                        else {
                            return;
                        };
                        if let Err(e) = crate::netcfg::guard_route_delete(&route) {
                            self.set_status(e.to_string(), StatusKind::Warn);
                            return;
                        }
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: format!("Delete route {}", route.dest),
                            lines: vec![
                                format!("Run: ip route del {}", route.raw),
                                "This can cut connectivity; the default route is refused while connected over SSH."
                                    .to_string(),
                            ],
                            action: ConfirmAction::RouteDelete {
                                raw: route.raw,
                                dest: route.dest,
                            },
                            scroll: 0,
                        }));
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "routes",
                            self.network.routes_rx.is_some(),
                            Self::refresh_routes,
                        );
                    }
                    _ => {}
                }
            }
            _ => {
                let len = self.network.arp.len();
                if len > 0 {
                    self.network.arp_selected = self.network.arp_selected.min(len - 1);
                } else {
                    self.network.arp_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.network.arp_selected = self.network.arp_selected.saturating_sub(1);
                        self.network.arp_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.network.arp_selected =
                                (self.network.arp_selected + 1).min(len - 1);
                            self.network.arp_last_selected = None;
                        }
                    }
                    KeyCode::Char('f') => {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: "Flush stale ARP entries".into(),
                            lines: vec![
                                "Run: ip neigh flush nud stale".to_string(),
                                "Only STALE neighbour entries are dropped; active ones stay."
                                    .to_string(),
                            ],
                            action: ConfirmAction::ArpFlush,
                            scroll: 0,
                        }));
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "arp",
                            self.network.arp_rx.is_some(),
                            Self::refresh_arp,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn key_dns_hosts(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            let next = (self.dns_sub + 1) % 2;
            self.set_active_sub(next);
            return;
        }
        if self.dns_sub == 0 {
            self.key_dns_dns(key);
        } else {
            self.key_hosts(key);
        }
    }

    fn key_dns_dns(&mut self, key: KeyEvent) {
        let active = self.dns_resolved_active();
        let len = if active {
            crate::dns::FIELDS.len()
        } else {
            crate::dns::RESOLV_FIELDS.len()
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.dns_hosts.dns_selected = self.dns_hosts.dns_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.dns_hosts.dns_selected = (self.dns_hosts.dns_selected + 1).min(len - 1);
                }
            }
            KeyCode::PageUp => {
                self.dns_hosts.dns_selected = self.dns_hosts.dns_selected.saturating_sub(10)
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.dns_hosts.dns_selected = (self.dns_hosts.dns_selected + 10).min(len - 1);
                }
            }
            KeyCode::Home => self.dns_hosts.dns_selected = 0,
            KeyCode::End => self.dns_hosts.dns_selected = len.saturating_sub(1),
            KeyCode::Enter | KeyCode::Char(' ') => self.dns_activate_field(),
            KeyCode::Char('a') => self.dns_apply_config(),
            KeyCode::Char('P') => {
                self.overlay = Some(Overlay::DnsPresets(DnsPresetModal { selected: 0 }));
            }
            KeyCode::Char('F') => self.dns_flush_cache(),
            KeyCode::Char('m') => {
                self.overlay = Some(Overlay::DnsMode(DnsModeModal { selected: 0 }));
            }
            KeyCode::Char('r') => self.refresh_dns_hosts(),
            _ => {}
        }
    }

    fn dns_activate_field(&mut self) {
        let idx = self.dns_hosts.dns_selected;
        if self.dns_resolved_active() {
            let Some(field) = crate::dns::FIELDS.get(idx) else {
                return;
            };
            if field.options.is_empty() {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: field.label.into(),
                    prompt: field.hint.into(),
                    input: TextInput::new(self.dns_hosts.resolved.get(field.key)),
                    masked: false,
                    multiline: false,
                    key: format!("dns-field:{}", field.key),
                    env: None,
                    default: None,
                    hint: None,
                }));
            } else {
                let cur = self.dns_hosts.resolved.get(field.key).to_string();
                let pos = field.options.iter().position(|o| *o == cur).unwrap_or(0);
                let next = field.options[(pos + 1) % field.options.len()];
                self.dns_hosts.resolved.set(field.key, next);
            }
        } else {
            let Some(field) = crate::dns::RESOLV_FIELDS.get(idx) else {
                return;
            };
            self.overlay = Some(Overlay::Input(InputModal {
                title: field.label.into(),
                prompt: field.hint.into(),
                input: TextInput::new(self.dns_hosts.resolv.get(field.key)),
                masked: false,
                multiline: false,
                key: format!("resolv-field:{}", field.key),
                env: None,
                default: None,
                hint: None,
            }));
        }
    }

    fn dns_apply_config(&mut self) {
        let active = self.dns_resolved_active();
        let mut ctx = self.make_action_ctx();
        let result = if active {
            let cfg = self.dns_hosts.resolved.clone();
            crate::dns::apply_resolved_config(&mut ctx, &cfg)
        } else {
            let conf = self.dns_hosts.resolv.clone();
            crate::dns::apply_resolv_conf(&mut ctx, &conf)
        };
        match result {
            Ok(()) => {
                if active {
                    self.dns_hosts.loaded = self.dns_hosts.resolved.clone();
                } else {
                    self.dns_hosts.loaded_resolv = self.dns_hosts.resolv.clone();
                }
                self.set_status("DNS configuration applied", StatusKind::Ok);
                self.refresh_dns_hosts();
            }
            Err(e) => self.set_status(format!("DNS apply failed: {}", e), StatusKind::Error),
        }
    }

    fn dns_flush_cache(&mut self) {
        let mut ctx = self.make_action_ctx();
        match crate::dns::flush_caches(&mut ctx) {
            Ok(()) => {
                self.set_status("DNS cache flushed", StatusKind::Ok);
                self.refresh_dns_snapshot();
            }
            Err(e) => self.set_status(format!("Flush failed: {}", e), StatusKind::Error),
        }
    }

    pub fn dns_mode_options(&self) -> Vec<(crate::dns::DnsMode, bool, &'static str)> {
        use crate::dns::DnsMode;
        let mode = self.dns_hosts.snapshot.as_ref().map(|s| s.mode).unwrap_or(
            if self.dns_resolved_active() {
                DnsMode::SystemdResolved
            } else {
                DnsMode::PlainResolvConf
            },
        );
        match mode {
            DnsMode::SystemdResolved => vec![
                (
                    DnsMode::PlainResolvConf,
                    false,
                    "Plain /etc/resolv.conf (disable systemd-resolved)",
                ),
                (
                    DnsMode::PlainResolvConf,
                    true,
                    "Plain /etc/resolv.conf (disable & remove systemd-resolved)",
                ),
                (DnsMode::SystemdResolved, false, "Keep systemd-resolved"),
            ],
            DnsMode::PlainResolvConf => vec![
                (
                    DnsMode::SystemdResolved,
                    false,
                    "systemd-resolved (install & enable)",
                ),
                (
                    DnsMode::PlainResolvConf,
                    false,
                    "Keep plain /etc/resolv.conf",
                ),
            ],
        }
    }

    fn activate_dns_mode_option(&mut self, idx: usize) {
        let Some((target, remove, _)) = self.dns_mode_options().get(idx).copied() else {
            return;
        };
        let current = self.dns_hosts.snapshot.as_ref().map(|s| s.mode).unwrap_or(
            if self.dns_resolved_active() {
                crate::dns::DnsMode::SystemdResolved
            } else {
                crate::dns::DnsMode::PlainResolvConf
            },
        );
        if target == current && !remove {
            // "Keep ..." is a no-op: close without spawning a worker.
            self.overlay = None;
            return;
        }
        self.spawn_dns_mode_switch(target, remove);
    }

    fn spawn_dns_mode_switch(&mut self, target: crate::dns::DnsMode, remove_resolved: bool) {
        if self.dns_hosts.action_rx.is_some() {
            self.dns_hosts.message = Some("A DNS action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.dns_hosts.action_rx = Some(rx);
        self.dns_hosts.message = Some("Switching DNS mode".into());
        std::thread::spawn(move || {
            let res = crate::dns::switch_dns_mode(&mut ctx, target, remove_resolved)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn dns_apply_preset(&mut self, idx: usize) {
        if let Some(preset) = crate::dns::DNS_PRESETS.get(idx) {
            crate::dns::apply_preset(
                &mut self.dns_hosts.resolved,
                &mut self.dns_hosts.resolv,
                idx,
            );
            self.set_status(
                format!("Preset loaded: {} (press a to apply)", preset.name),
                StatusKind::Ok,
            );
        }
    }

    fn key_hosts(&mut self, key: KeyEvent) {
        let len = self.dns_hosts.entries.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.dns_hosts.selected = self.dns_hosts.selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.dns_hosts.selected = (self.dns_hosts.selected + 1).min(len - 1);
                }
            }
            KeyCode::PageUp => self.dns_hosts.selected = self.dns_hosts.selected.saturating_sub(10),
            KeyCode::PageDown => {
                if len > 0 {
                    self.dns_hosts.selected = (self.dns_hosts.selected + 10).min(len - 1);
                }
            }
            KeyCode::Home => self.dns_hosts.selected = 0,
            KeyCode::End => self.dns_hosts.selected = len.saturating_sub(1),
            KeyCode::Char('a') => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Add host entry".into(),
                    prompt: "<ip> <hostname> [aliases...]".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "hosts-add".into(),
                    env: None,
                    default: None,
                    hint: None,
                }));
            }
            KeyCode::Enter | KeyCode::Char('e') => {
                if let Some((line_idx, entry)) = self.dns_hosts.entries.get(self.dns_hosts.selected)
                {
                    self.overlay = Some(Overlay::Input(InputModal {
                        title: "Edit host entry".into(),
                        prompt: "<ip> <hostname> [aliases...]".into(),
                        input: TextInput::new(format!("{} {}", entry.ip, entry.names.join(" "))),
                        masked: false,
                        multiline: false,
                        key: format!("hosts-edit:{}", line_idx),
                        env: None,
                        default: None,
                        hint: None,
                    }));
                }
            }
            KeyCode::Delete | KeyCode::Char('x') => {
                if let Some((line_idx, entry)) = self.dns_hosts.entries.get(self.dns_hosts.selected)
                {
                    if crate::quick::is_protected_host_ip(&entry.ip) {
                        self.set_status("Refusing to delete the localhost entry", StatusKind::Warn);
                    } else {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: "Delete /etc/hosts entry".into(),
                            lines: vec![format!("{} {}", entry.ip, entry.names.join(" "))],
                            action: ConfirmAction::HostsDelete {
                                line_idx: *line_idx,
                            },
                            scroll: 0,
                        }));
                    }
                }
            }
            KeyCode::Char('r') => self.refresh_dns_hosts(),
            _ => {}
        }
    }

    fn open_proxy_url_input(&mut self) {
        let url = self.settings.proxy_url.clone();
        self.overlay = Some(Overlay::Input(InputModal {
            title: "Proxy URL".into(),
            prompt: "http://, https://, socks5:// or socks5h:// (optional user:pass@).".into(),
            input: TextInput::new(url),
            masked: true,
            multiline: false,
            key: "proxy_url".into(),
            env: Some("TEMPER_PROXY_URL".into()),
            default: None,
            hint: None,
        }));
    }

    fn open_proxy_noproxy_input(&mut self) {
        let value = self.settings.no_proxy.clone();
        self.overlay = Some(Overlay::Input(InputModal {
            title: "no_proxy".into(),
            prompt: "Comma separated hosts and CIDRs that bypass the proxy.".into(),
            input: TextInput::new(value),
            masked: false,
            multiline: false,
            key: "no_proxy".into(),
            env: Some("TEMPER_NO_PROXY".into()),
            default: None,
            hint: None,
        }));
    }

    fn open_proxy_scope_choice(&mut self) {
        let current = self.settings.proxy_scope.clone();
        let options = vec![
            (
                "persistent".to_string(),
                "persistent".to_string(),
                String::new(),
            ),
            ("session".to_string(), "session".to_string(), String::new()),
        ];
        self.overlay = Some(Overlay::Choice(make_choice_modal(
            "Proxy scope",
            "Apply the proxy persistently or only for this session.",
            "proxy_scope",
            &current,
            options,
            false,
        )));
    }

    fn toggle_proxy_scope(&mut self) {
        self.settings.proxy_scope = if self.settings.proxy_scope == "persistent" {
            "session".into()
        } else {
            "persistent".into()
        };
        self.set_status(
            format!("Proxy scope: {}", self.settings.proxy_scope),
            StatusKind::Info,
        );
    }

    fn activate_proxy_row(&mut self, idx: usize, space: bool) {
        match idx {
            0 => {
                let enabled = is_truthy(&self.settings.proxy_enabled);
                self.proxy_quick_action(!enabled);
                self.refresh_proxy_view();
            }
            1 => self.open_proxy_url_input(),
            2 => {
                if space {
                    self.toggle_proxy_scope();
                } else {
                    self.open_proxy_scope_choice();
                }
            }
            3 => self.open_proxy_noproxy_input(),
            4..=8 => {
                let target = idx - 4;
                if let Some((key, _, _)) = PROXY_TARGET_KEYS.get(target) {
                    let next = if is_truthy(self.settings.get(key)) {
                        "0"
                    } else {
                        "1"
                    };
                    self.settings.set(key, next);
                }
            }
            _ => {}
        }
    }

    fn key_proxy(&mut self, key: KeyEvent) {
        self.proxy_view.selected = self.proxy_view.selected.min(8);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.proxy_view.selected = self.proxy_view.selected.saturating_sub(1);
                self.proxy_view.last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.proxy_view.selected = (self.proxy_view.selected + 1).min(8);
                self.proxy_view.last_selected = None;
            }
            KeyCode::Home => {
                self.proxy_view.selected = 0;
                self.proxy_view.last_selected = None;
            }
            KeyCode::End => {
                self.proxy_view.selected = 8;
                self.proxy_view.last_selected = None;
            }
            KeyCode::PageUp => self.proxy_view.scroll = self.proxy_view.scroll.saturating_sub(10),
            KeyCode::PageDown => self.proxy_view.scroll = self.proxy_view.scroll.saturating_add(10),
            KeyCode::Enter => self.activate_proxy_row(self.proxy_view.selected, false),
            KeyCode::Char(' ') => self.activate_proxy_row(self.proxy_view.selected, true),
            KeyCode::Char('o') => {
                self.proxy_quick_action(true);
                self.refresh_proxy_view();
            }
            KeyCode::Char('f') => {
                self.proxy_quick_action(false);
                self.refresh_proxy_view();
            }
            KeyCode::Char('u') => self.open_proxy_url_input(),
            KeyCode::Char('n') => self.open_proxy_noproxy_input(),
            KeyCode::Char('t') => self.open_checklist(ChecklistKind::ProxyTargets),
            KeyCode::Char('s') => self.toggle_proxy_scope(),
            KeyCode::Char('r') => self.refresh_proxy_view(),
            _ => {}
        }
    }

    fn key_state(&mut self, key: KeyEvent) {
        if matches!(key.code, KeyCode::Tab | KeyCode::Char('m')) {
            self.set_active_sub((self.state_sub + 1) % 3);
            return;
        }
        if self.state_sub == 2 {
            self.key_audit(key);
        } else {
            self.key_config(key);
        }
    }

    /// Whether a plain ← would leave the content area instead of moving
    /// inside it. Used to make ← walk back to the sidebar at the left edge.
    fn content_left_boundary(&self) -> bool {
        match self.active_tab {
            Tab::Setup => self.setup.focus == Focus::Modules,
            Tab::Network => match self.section {
                Section::Ports => self.ports_sub == 0,
                Section::Ssh => self.ssh_sub == 0,
                Section::Interfaces => self.interfaces_sub == 0,
                _ => true,
            },
            Tab::Logs => self.logs.focus == LogsFocus::Sources,
            _ if self.subview_len().is_some() => {
                if self.section == Section::Containers && self.containers_sub == 0 {
                    self.stacks.focus == StacksFocus::List
                } else {
                    self.active_sub() == 0
                }
            }
            Tab::Tools => {
                !((self.tools.active == Some(ToolKind::Users)
                    && self.users.focus == UsersFocus::Details)
                    || (self.tools.active == Some(ToolKind::Stacks)
                        && self.stacks.focus == StacksFocus::Details)
                    || (self.tools.active == Some(ToolKind::Fail2ban)
                        && self.fail2ban.focus == Fail2banFocus::BannedIps)
                    || (self.tools.active == Some(ToolKind::Sync)
                        && self.sync_view.focus == SyncFocus::Preview))
            }
            _ => true,
        }
    }

    /// Restore the last open page from persisted UI state. Unknown section
    /// ids and out-of-range sub-tab indexes fall back safely.
    pub fn restore_ui_state(&mut self, saved: &crate::uistate::UiState) {
        self.sidebar_collapsed = saved.sidebar_collapsed;
        if let Some(sec) = Section::from_id(&saved.section) {
            if sec != Section::About {
                self.switch_section(sec);
                let max = self.subview_len().map(|n| n.saturating_sub(1)).unwrap_or(0);
                self.set_active_sub(saved.sub.min(max));
            }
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
            KeyCode::Up | KeyCode::Char('k') => {
                self.sidebar_cursor = self.sidebar_cursor.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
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
            KeyCode::Left | KeyCode::Char('h') => {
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
            KeyCode::Right | KeyCode::Char('l') => {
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
            &self.applied_settings,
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

    fn refresh_log_sources(&mut self) {
        if self.logs.sources_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::logs::LogSource>>();
        self.logs.sources_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::logs::discover_sources());
        });
    }

    fn refresh_logs(&mut self) {
        // Single-flight with a generation counter: a source/severity change
        // while a read is in flight invalidates its result (and starts a new
        // read once it lands) instead of spawning a parallel journalctl.
        let gen = self.logs.load_gen.wrapping_add(1);
        self.logs.load_gen = gen;
        if self.logs.rx.is_some() {
            return;
        }
        let Some(source) = self.logs.sources.get(self.logs.source_idx).cloned() else {
            return;
        };
        let severity = self.logs.severity;
        let (tx, rx) = channel::<(u64, Vec<String>)>();
        self.logs.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send((gen, crate::logs::read_source(&source, severity)));
        });
    }

    fn stop_live_follow(&mut self) {
        self.logs.live = false;
        self.logs.live_rx = None;
        if let Some(guard) = self.logs.live_guard.take() {
            drop(guard);
        }
    }

    fn start_live_follow(&mut self) {
        self.stop_live_follow();
        let Some(source) = self.logs.sources.get(self.logs.source_idx).cloned() else {
            return;
        };
        match crate::logs::start_live(&source, self.logs.severity) {
            Ok((guard, rx)) => {
                // The followed command re-sends the last 100 lines; drop the
                // snapshot so they are not shown twice.
                self.logs.lines.clear();
                self.logs.scroll = 0;
                self.logs.live = true;
                self.logs.live_guard = Some(guard);
                self.logs.live_rx = Some(rx);
                self.logs.auto_scroll = true;
            }
            Err(e) => {
                self.set_status(format!("Live follow failed: {}", e), StatusKind::Error);
            }
        }
    }

    fn toggle_live_follow(&mut self) {
        if self.logs.live {
            self.stop_live_follow();
            self.set_status("Live follow stopped", StatusKind::Info);
        } else {
            self.start_live_follow();
            if self.logs.live {
                self.set_status("Live follow started", StatusKind::Ok);
            }
        }
    }

    fn select_log_source(&mut self, idx: usize) {
        if idx >= self.logs.sources.len() || idx == self.logs.source_idx {
            return;
        }
        self.stop_live_follow();
        self.logs.source_idx = idx;
        self.logs.lines.clear();
        self.logs.scroll = 0;
        self.logs.auto_scroll = true;
        self.refresh_logs();
    }

    fn set_log_severity(&mut self, severity: crate::logs::SeverityFilter) {
        if self.logs.severity == severity {
            return;
        }
        self.stop_live_follow();
        self.logs.severity = severity;
        self.logs.scroll = 0;
        self.refresh_logs();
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

    fn refresh_users(&mut self) {
        if self.users.rx.is_some() {
            return;
        }
        let show_system = self.users.show_system;
        let (tx, rx) = channel::<Vec<crate::users::UserAccount>>();
        self.users.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::users::collect_accounts(show_system));
        });
    }

    pub fn user_actions() -> [&'static str; 9] {
        [
            "Change password",
            "Lock / Unlock",
            "Change shell",
            "SSH keys",
            "Groups",
            "Sudo policy",
            "Delete user",
            "Create user",
            "Toggle linger",
        ]
    }

    fn current_account(&self) -> Option<&crate::users::UserAccount> {
        self.users.accounts.get(self.users.selected)
    }

    fn key_users(&mut self, key: KeyEvent) {
        if self.users.accounts.is_empty() {
            if key.code == KeyCode::Char('r') {
                self.refresh_users();
            }
            return;
        }
        self.users.selected = self.users.selected.min(self.users.accounts.len() - 1);
        match self.users.focus {
            UsersFocus::Accounts => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.users.selected = self.users.selected.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.users.selected + 1 < self.users.accounts.len() {
                        self.users.selected += 1;
                    }
                }
                KeyCode::PageUp => self.users.selected = self.users.selected.saturating_sub(10),
                KeyCode::PageDown => {
                    self.users.selected =
                        (self.users.selected + 10).min(self.users.accounts.len() - 1)
                }
                KeyCode::Home => self.users.selected = 0,
                KeyCode::End => self.users.selected = self.users.accounts.len() - 1,
                KeyCode::Enter | KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    self.users.focus = UsersFocus::Details;
                    self.users.last_action = usize::MAX;
                }
                KeyCode::Char('s') => {
                    self.users.show_system = !self.users.show_system;
                    self.refresh_users();
                }
                KeyCode::Char('r') => self.refresh_users(),
                _ => {}
            },
            UsersFocus::Details => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.users.action = self.users.action.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.users.action + 1 < Self::user_actions().len() {
                        self.users.action += 1;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.activate_user_action(),
                KeyCode::Left | KeyCode::Tab | KeyCode::Char('h') => {
                    self.users.focus = UsersFocus::Accounts
                }
                KeyCode::Char('s') => {
                    self.users.show_system = !self.users.show_system;
                    self.refresh_users();
                }
                KeyCode::Char('r') => self.refresh_users(),
                _ => {}
            },
        }
    }

    fn activate_user_action(&mut self) {
        let Some(acct) = self.current_account().cloned() else {
            return;
        };
        match self.users.action {
            0 => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: format!("Password for {}", acct.name),
                    prompt: "Minimum 6 characters; never echoed, logged or stored.".into(),
                    input: TextInput::new(""),
                    masked: true,
                    multiline: false,
                    key: format!("user-password:{}", acct.name),
                    env: None,
                    default: None,
                    hint: None,
                }));
            }
            1 => {
                let lock = !acct.locked;
                if acct.is_root || acct.is_current {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("{} {}", if lock { "Lock" } else { "Unlock" }, acct.name),
                        lines: vec![
                            format!(
                                "This is the {} account.",
                                if acct.is_root {
                                    "root"
                                } else {
                                    "currently logged-in"
                                }
                            ),
                            if lock {
                                "Locking it can lock you out of this server immediately."
                                    .to_string()
                            } else {
                                "Unlocking restores password login for this account.".to_string()
                            },
                            "Make sure you have a second working SSH key or console access."
                                .to_string(),
                            "Really continue?".to_string(),
                        ],
                        action: ConfirmAction::UserLock {
                            idx: self.users.selected,
                            lock,
                            force: true,
                        },
                        scroll: 0,
                    }));
                } else {
                    self.run_user_lock(self.users.selected, lock, false);
                }
            }
            2 => self.open_user_picker(PickerAction::Shell),
            3 => self.open_user_picker(PickerAction::Keys),
            4 => self.open_user_picker(PickerAction::Groups),
            5 => self.open_user_picker(PickerAction::Sudo),
            6 => {
                self.delete_home = false;
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: format!("Delete user {}", acct.name),
                    lines: vec![
                        format!("Permanently delete '{}' (UID {})?", acct.name, acct.uid),
                        "The home directory is kept unless the checkbox is enabled.".to_string(),
                        "This cannot be undone.".to_string(),
                    ],
                    action: ConfirmAction::UserDelete {
                        idx: self.users.selected,
                    },
                    scroll: 0,
                }));
            }
            7 => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Create user".into(),
                    prompt: "Lowercase login name (a-z, 0-9, _ and -, max 32).".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "user-create".into(),
                    env: None,
                    default: None,
                    hint: Some(
                        "Creates a home directory; set shell, groups and keys afterwards.".into(),
                    ),
                }));
            }
            8 => {
                let enable = !acct.linger;
                let mut ctx = self.make_action_ctx();
                match crate::users::set_linger(&mut ctx, &acct.name, enable) {
                    Ok(()) => {
                        let msg = format!(
                            "Linger {} for {}",
                            if enable { "enabled" } else { "disabled" },
                            acct.name
                        );
                        self.users.message = Some(msg.clone());
                        self.set_status(msg, StatusKind::Ok);
                    }
                    Err(e) => {
                        self.users.message = Some(format!("Linger change failed: {}", e));
                        self.set_status(format!("Linger change failed: {}", e), StatusKind::Error);
                    }
                }
                self.refresh_users();
            }
            _ => {}
        }
    }

    fn open_user_picker(&mut self, action: PickerAction) {
        let Some(acct) = self.current_account().cloned() else {
            return;
        };
        let (title, items, checked, selected) = match action {
            PickerAction::Shell => {
                let items = crate::users::shell_choices();
                let selected = items.iter().position(|s| s == &acct.shell).unwrap_or(0);
                (
                    format!("Shell for {}", acct.name),
                    items,
                    Vec::new(),
                    selected,
                )
            }
            PickerAction::Sudo => {
                let items = vec![
                    "None".to_string(),
                    "Password sudo".to_string(),
                    "NOPASSWD sudo".to_string(),
                ];
                let selected = match acct.sudo {
                    crate::users::SudoPolicy::None => 0,
                    crate::users::SudoPolicy::Password => 1,
                    crate::users::SudoPolicy::Nopasswd => 2,
                };
                (
                    format!("Sudo policy for {}", acct.name),
                    items,
                    Vec::new(),
                    selected,
                )
            }
            PickerAction::Groups => {
                let all = crate::users::parse_group(
                    &fs::read_to_string("/etc/group").unwrap_or_default(),
                );
                let mut names: Vec<String> = [
                    "sudo",
                    "wheel",
                    "docker",
                    "podman",
                    "adm",
                    "systemd-journal",
                    "www-data",
                    "render",
                    "video",
                ]
                .iter()
                .filter(|n| all.iter().any(|g| g.name == **n))
                .map(|n| n.to_string())
                .collect();
                for g in &acct.groups {
                    if !names.contains(g) {
                        names.push(g.clone());
                    }
                }
                names.sort();
                names.dedup();
                let checked = names.iter().map(|n| acct.groups.contains(n)).collect();
                (format!("Groups for {}", acct.name), names, checked, 0)
            }
            PickerAction::Keys => {
                let items = acct
                    .keys
                    .iter()
                    .map(|k| format!("{}  {}  {}", k.kind, k.fingerprint, k.comment))
                    .collect();
                (format!("SSH keys for {}", acct.name), items, Vec::new(), 0)
            }
        };
        self.overlay = Some(Overlay::Picker(PickerModal {
            title,
            user: acct.name,
            items,
            checked,
            selected,
            action,
        }));
    }

    fn run_user_lock(&mut self, idx: usize, lock: bool, force: bool) {
        let Some(name) = self.users.accounts.get(idx).map(|a| a.name.clone()) else {
            return;
        };
        let mut ctx = self.make_action_ctx();
        match crate::users::set_locked(&mut ctx, &name, lock, force) {
            Ok(()) => {
                self.users.message = Some(format!(
                    "{} {}",
                    if lock { "Locked" } else { "Unlocked" },
                    name
                ));
                self.set_status(
                    format!("{} {}", if lock { "Locked" } else { "Unlocked" }, name),
                    StatusKind::Ok,
                );
            }
            Err(e) => {
                self.users.message = Some(format!("Account change failed: {}", e));
                self.set_status(format!("Account change failed: {}", e), StatusKind::Error);
            }
        }
        self.refresh_users();
    }

    fn apply_picker(&mut self, modal: &PickerModal) {
        let user = modal.user.clone();
        let mut ctx = self.make_action_ctx();
        let result = match modal.action {
            PickerAction::Shell => {
                let shell = modal.items.get(modal.selected).cloned().unwrap_or_default();
                crate::users::set_shell(&mut ctx, &user, &shell)
            }
            PickerAction::Groups => {
                let groups: Vec<String> = modal
                    .items
                    .iter()
                    .zip(modal.checked.iter())
                    .filter(|(_, on)| **on)
                    .map(|(g, _)| g.clone())
                    .collect();
                crate::users::set_groups(&mut ctx, &user, &groups)
            }
            PickerAction::Sudo => {
                let policy = match modal.selected {
                    0 => crate::users::SudoPolicy::None,
                    1 => crate::users::SudoPolicy::Password,
                    _ => crate::users::SudoPolicy::Nopasswd,
                };
                crate::users::set_sudo_policy(&mut ctx, &user, policy)
            }
            PickerAction::Keys => Ok(()),
        };
        match result {
            Ok(()) => {
                self.overlay = None;
                self.users.message = Some(format!("Updated {}", user));
                self.set_status(format!("Updated {}", user), StatusKind::Ok);
                self.refresh_users();
            }
            Err(e) => {
                self.users.message = Some(format!("Update failed: {}", e));
                self.set_status(format!("Update failed: {}", e), StatusKind::Error);
            }
        }
    }

    pub fn sync_preset(&self) -> crate::sync::Preset {
        crate::sync::Preset::from_settings(
            &self.settings,
            &self.selected_modules(),
            self.sync_view.include_secrets,
        )
    }

    pub fn sync_payload(&self) -> String {
        let preset = self.sync_preset();
        match self.sync_view.format {
            SyncFormat::Json => preset.to_json(),
            SyncFormat::Env => preset.to_env_command(),
            SyncFormat::B64 => preset.to_b64_command(),
        }
    }

    pub fn stack_actions() -> [&'static str; 7] {
        [
            "Up (start)",
            "Stop",
            "Restart",
            "Pull images",
            "Down (keep volumes)",
            "Logs",
            "Edit .env",
        ]
    }

    fn refresh_stacks(&mut self) {
        if self.stacks.rx.is_some() {
            return;
        }
        let admin = self.resolved_target_user.name.clone();
        let (tx, rx) = channel::<Vec<crate::stacks::Stack>>();
        self.stacks.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::stacks::discover_stacks(&admin));
        });
    }

    fn spawn_stack_action(&mut self, action: crate::stacks::StackAction, idx: usize) {
        if self.stacks.action_rx.is_some() {
            self.set_status("Another stack action is still running", StatusKind::Warn);
            return;
        }
        let Some(stack) = self.stacks.stacks.get(idx).cloned() else {
            return;
        };
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.stacks.action_rx = Some(rx);
        self.stacks.pending_logs = action == crate::stacks::StackAction::Logs;
        std::thread::spawn(move || {
            let result = match action {
                crate::stacks::StackAction::Logs => {
                    crate::stacks::capture_logs(&mut ctx, &stack).map_err(|e| e.to_string())
                }
                _ => crate::stacks::run_action(&mut ctx, &stack, action).map_err(|e| e.to_string()),
            };
            let _ = tx.send(result);
        });
    }

    fn select_stack(&mut self, idx: usize) {
        if self.stacks.stacks.is_empty() {
            return;
        }
        let idx = idx.min(self.stacks.stacks.len() - 1);
        if idx != self.stacks.selected {
            self.stacks.selected = idx;
            self.stacks.logs = None;
            self.stacks.detail_scroll = 0;
        }
        self.stacks.last_action = usize::MAX;
    }

    fn edit_stack_env(&mut self) {
        let Some(stack) = self.stacks.stacks.get(self.stacks.selected) else {
            return;
        };
        let idx = self.stacks.selected;
        let env = crate::stacks::read_env(stack);
        self.overlay = Some(Overlay::Input(InputModal {
            title: format!("Edit .env for {}", stack.name),
            prompt: "Saved atomically with mode 0600. Contents are never logged.".into(),
            input: TextInput::multiline(&env),
            masked: false,
            multiline: true,
            key: format!("stack-env:{}", idx),
            env: None,
            default: None,
            hint: None,
        }));
    }

    fn refresh_fail2ban(&mut self) {
        if self.fail2ban.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::fail2ban::Fail2banSnapshot>();
        self.fail2ban.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::fail2ban::collect());
        });
    }

    fn refresh_mac(&mut self) {
        if self.mac.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::mac::MacSnapshot>();
        self.mac.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::mac::collect_mac_snapshot());
        });
    }

    fn refresh_containers(&mut self) {
        if self.containers.rx.is_some() {
            return;
        }
        let admin = self.resolved_target_user.name.clone();
        let (tx, rx) = channel::<Vec<crate::containers::ContainerRow>>();
        self.containers.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::containers::collect_containers(&admin));
        });
    }

    fn refresh_runtime(&mut self) {
        if self.containers.runtime_rx.is_some() {
            return;
        }
        let admin = self.resolved_target_user.name.clone();
        let (tx, rx) = channel::<crate::containers::RuntimeSnapshot>();
        self.containers.runtime_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::containers::collect_runtime(&admin));
        });
    }

    fn refresh_images(&mut self) {
        if self.containers.images_rx.is_some() {
            return;
        }
        let admin = self.resolved_target_user.name.clone();
        let (tx, rx) = channel::<Vec<crate::containers::ImageRow>>();
        self.containers.images_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::containers::collect_images(&admin));
        });
    }

    fn spawn_image_action(&mut self, action: ImageAction) {
        if self.containers.image_action_rx.is_some() {
            self.containers.message = Some("Another image action is still running".into());
            return;
        }
        let admin = self.resolved_target_user.name.clone();
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.containers.image_action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = match action {
                ImageAction::Pull {
                    runtime,
                    reference,
                    owner,
                } => crate::containers::pull_image(&mut ctx, &runtime, &reference, &owner),
                ImageAction::Remove { row } => {
                    crate::containers::remove_image(&mut ctx, &row, &admin)
                }
                ImageAction::Prune { runtime, owner } => {
                    crate::containers::prune_dangling_images(&mut ctx, &runtime, &owner)
                }
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn key_container_images(&mut self, key: KeyEvent) {
        let rows = self.containers.images.clone();
        let len = rows.len();
        if len > 0 {
            self.containers.image_selected = self.containers.image_selected.min(len - 1);
        } else {
            self.containers.image_selected = 0;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.containers.image_selected = self.containers.image_selected.saturating_sub(1);
                self.containers.image_last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.containers.image_selected =
                        (self.containers.image_selected + 1).min(len - 1);
                    self.containers.image_last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.containers.image_selected = self.containers.image_selected.saturating_sub(10);
                self.containers.image_last_selected = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.containers.image_selected =
                        (self.containers.image_selected + 10).min(len - 1);
                    self.containers.image_last_selected = None;
                }
            }
            KeyCode::Home => {
                self.containers.image_selected = 0;
                self.containers.image_last_selected = None;
            }
            KeyCode::End => {
                self.containers.image_selected = len.saturating_sub(1);
                self.containers.image_last_selected = None;
            }
            KeyCode::Char('p') => {
                let (runtime, reference) = rows
                    .get(self.containers.image_selected)
                    .map(|r| (r.runtime.clone(), r.reference()))
                    .unwrap_or_else(|| {
                        (
                            default_pull_runtime(
                                crate::sys::cmd::have("docker"),
                                crate::containers::docker_is_podman_shim(),
                            )
                            .to_string(),
                            String::new(),
                        )
                    });
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Pull container image".into(),
                    prompt: "<runtime> <image:tag>".into(),
                    input: TextInput::new(format!("{} {}", runtime, reference).trim()),
                    masked: false,
                    multiline: false,
                    key: "image-pull".into(),
                    env: None,
                    default: None,
                    hint: None,
                }));
            }
            KeyCode::Char('x') => {
                if let Some(row) = rows.get(self.containers.image_selected).cloned() {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("Remove image {}", row.reference()),
                        lines: vec![
                            format!("Remove {} ({})?", row.reference(), row.short_id()),
                            "Containers using this image must be removed first.".to_string(),
                        ],
                        action: ConfirmAction::ImageRemove {
                            runtime: row.runtime,
                            owner: row.owner,
                            id: row.id,
                        },
                        scroll: 0,
                    }));
                }
            }
            KeyCode::Char('P') => {
                let selected_row = rows.get(self.containers.image_selected);
                let runtime = selected_row.map(|r| r.runtime.clone()).unwrap_or_else(|| {
                    default_pull_runtime(
                        crate::sys::cmd::have("docker"),
                        crate::containers::docker_is_podman_shim(),
                    )
                    .to_string()
                });
                let owner = selected_row
                    .map(|r| r.owner.clone())
                    .filter(|owner| !owner.trim().is_empty())
                    .unwrap_or_else(|| self.resolved_target_user.name.clone());
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: format!("Prune dangling images ({})", runtime),
                    lines: vec![
                        "Remove DANGLING images only (`image prune -f`).".to_string(),
                        "Tagged images and volumes are never touched.".to_string(),
                    ],
                    action: ConfirmAction::ImagePrune { runtime, owner },
                    scroll: 0,
                }));
            }
            KeyCode::Char('r') => {
                self.refresh_single(
                    "images",
                    self.containers.images_rx.is_some(),
                    Self::refresh_images,
                );
            }
            _ => {}
        }
    }

    fn selected_jail(&self) -> Option<&crate::fail2ban::JailStatus> {
        self.fail2ban
            .snapshot
            .as_ref()
            .and_then(|s| s.jails.get(self.fail2ban.selected))
    }

    fn spawn_fail2ban_action(&mut self, jail: String, ip: String, ban: bool) {
        if self.fail2ban.action_rx.is_some() {
            self.fail2ban.message = Some("Another fail2ban action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<(), String>>();
        self.fail2ban.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = if ban {
                crate::fail2ban::ban_ip(&mut ctx, &jail, &ip)
            } else {
                crate::fail2ban::unban_ip(&mut ctx, &jail, &ip)
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_container_action(&mut self, action: crate::containers::ContainerAction, idx: usize) {
        if self.containers.action_rx.is_some() {
            self.containers.message = Some("Another container action is still running".into());
            return;
        }
        let Some(row) = self.containers.rows.get(idx).cloned() else {
            return;
        };
        let admin = self.resolved_target_user.name.clone();
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.containers.action_rx = Some(rx);
        self.containers.pending_logs = false;
        std::thread::spawn(move || {
            let res = crate::containers::run_action(&mut ctx, &row, action, &admin)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_container_logs(&mut self, idx: usize) {
        if self.containers.action_rx.is_some() {
            self.containers.message = Some("Another container action is still running".into());
            return;
        }
        let Some(row) = self.containers.rows.get(idx).cloned() else {
            return;
        };
        let admin = self.resolved_target_user.name.clone();
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.containers.action_rx = Some(rx);
        self.containers.pending_logs = true;
        self.containers.logs = None;
        self.containers.logs_scroll = 0;
        std::thread::spawn(move || {
            let res =
                crate::containers::capture_logs(&mut ctx, &row, &admin).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn key_stacks(&mut self, key: KeyEvent) {
        if self.stacks.stacks.is_empty() {
            if key.code == KeyCode::Char('r') {
                self.refresh_stacks();
            }
            return;
        }
        self.stacks.selected = self.stacks.selected.min(self.stacks.stacks.len() - 1);
        match self.stacks.focus {
            StacksFocus::List => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    let next = self.stacks.selected.saturating_sub(1);
                    self.select_stack(next);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let next = (self.stacks.selected + 1).min(self.stacks.stacks.len() - 1);
                    self.select_stack(next);
                }
                KeyCode::PageUp => {
                    let next = self.stacks.selected.saturating_sub(10);
                    self.select_stack(next);
                }
                KeyCode::PageDown => {
                    let next = (self.stacks.selected + 10).min(self.stacks.stacks.len() - 1);
                    self.select_stack(next);
                }
                KeyCode::Home => self.select_stack(0),
                KeyCode::End => self.select_stack(self.stacks.stacks.len() - 1),
                KeyCode::Enter | KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    self.stacks.focus = StacksFocus::Details;
                    self.stacks.last_action = usize::MAX;
                }
                KeyCode::Char('e') => self.edit_stack_env(),
                KeyCode::Char('r') => self.refresh_stacks(),
                _ => {}
            },
            StacksFocus::Details => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.stacks.action = self.stacks.action.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.stacks.action + 1 < Self::stack_actions().len() {
                        self.stacks.action += 1;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.activate_stack_action(),
                KeyCode::Char('e') => self.edit_stack_env(),
                KeyCode::Left | KeyCode::Tab | KeyCode::Char('h') => {
                    self.stacks.focus = StacksFocus::List
                }
                KeyCode::Char('r') => self.refresh_stacks(),
                _ => {}
            },
        }
    }

    fn activate_stack_action(&mut self) {
        let idx = self.stacks.selected;
        match self.stacks.action {
            0 => self.spawn_stack_action(crate::stacks::StackAction::Up, idx),
            1 => self.spawn_stack_action(crate::stacks::StackAction::Stop, idx),
            2 => self.spawn_stack_action(crate::stacks::StackAction::Restart, idx),
            3 => self.spawn_stack_action(crate::stacks::StackAction::Pull, idx),
            4 => {
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Compose down".into(),
                    lines: vec![
                        "Stop and remove this stack's containers and networks?".into(),
                        "Named volumes are NEVER removed (no -v/--volumes).".into(),
                    ],
                    action: ConfirmAction::StackDown { idx },
                    scroll: 0,
                }));
            }
            5 => self.spawn_stack_action(crate::stacks::StackAction::Logs, idx),
            _ => self.edit_stack_env(),
        }
    }

    fn open_fail2ban_ban(&mut self) {
        let Some(jail) = self.selected_jail().map(|j| j.name.clone()) else {
            self.fail2ban.message = Some("Select a jail first".into());
            return;
        };
        self.overlay = Some(Overlay::Input(InputModal {
            title: format!("Ban IP in {}", jail),
            prompt: "Address to ban in the selected fail2ban jail.".into(),
            input: TextInput::new(""),
            masked: false,
            multiline: false,
            key: format!("fail2ban-ban:{}", jail),
            env: None,
            default: None,
            hint: Some("Loopback and your own SSH address are refused.".into()),
        }));
    }

    fn open_fail2ban_unban(&mut self) {
        let Some(jail) = self.selected_jail().cloned() else {
            return;
        };
        let Some(ip) = jail.banned_ips.get(self.fail2ban.ip_selected).cloned() else {
            self.fail2ban.message = Some("No banned IP selected".into());
            return;
        };
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("Unban {} from {}", ip, jail.name),
            lines: vec![
                format!("Run: fail2ban-client set {} unbanip {}", jail.name, ip),
                "This removes the block immediately.".to_string(),
            ],
            action: ConfirmAction::Fail2banUnban {
                jail: jail.name,
                ip,
            },
            scroll: 0,
        }));
    }

    fn key_fail2ban_config(&mut self, key: KeyEvent) {
        let rows = crate::fail2ban::CONFIG_ROWS.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.fail2ban.config_selected = self.fail2ban.config_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.fail2ban.config_selected =
                    (self.fail2ban.config_selected + 1).min(rows.saturating_sub(1))
            }
            KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Char('e') => {
                let idx = self.fail2ban.config_selected;
                let current = self
                    .fail2ban
                    .config
                    .rows()
                    .get(idx)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default();
                let label = crate::fail2ban::CONFIG_ROWS
                    .get(idx)
                    .copied()
                    .unwrap_or("value");
                let title = format!("fail2ban — {}", label);
                let prompt = "Value written to [DEFAULT] in 99-temper.local.";
                let key = format!("fail2ban-config:{}", idx);
                let choice = match idx {
                    0 => Some(("systemd", vec!["systemd", "auto", "polling"], false)),
                    1 => Some((
                        "auto",
                        vec![
                            "auto",
                            "nftables-multiport",
                            "iptables-multiport",
                            "firewallcmd-rich-rules",
                            "ufw",
                        ],
                        true,
                    )),
                    2 => Some(("1h", vec!["10m", "30m", "1h", "6h", "24h", "1w"], true)),
                    3 => Some(("10m", vec!["5m", "10m", "15m", "30m", "1h"], true)),
                    4 => Some(("5", vec!["3", "4", "5", "6", "10"], true)),
                    _ => None,
                };
                if let Some((default_cur, values, allow_custom)) = choice {
                    let cur = if current.is_empty() {
                        default_cur
                    } else {
                        current.as_str()
                    };
                    self.overlay = Some(Overlay::Choice(simple_choice_modal(
                        &title,
                        prompt,
                        &key,
                        cur,
                        &values,
                        allow_custom,
                    )));
                } else {
                    self.overlay = Some(Overlay::Input(InputModal {
                        title,
                        prompt: prompt.into(),
                        input: TextInput::new(current),
                        masked: false,
                        multiline: false,
                        key,
                        env: None,
                        default: None,
                        hint: None,
                    }));
                }
            }
            KeyCode::Char('g') => {
                if let Some(ip) = crate::sys::current_ssh_client_ip() {
                    let mut ips: Vec<String> = self
                        .fail2ban
                        .config
                        .ignoreip
                        .split_whitespace()
                        .map(str::to_string)
                        .collect();
                    if !ips.iter().any(|existing| existing == &ip) {
                        ips.push(ip);
                        self.fail2ban.config.ignoreip = ips.join(" ");
                        self.set_status("Current SSH client IP added to ignoreip", StatusKind::Ok);
                    } else {
                        self.set_status(
                            "Current SSH client IP is already ignored",
                            StatusKind::Info,
                        );
                    }
                } else {
                    self.set_status("Not an SSH session", StatusKind::Warn);
                }
            }
            KeyCode::Char('a') => self.spawn_fail2ban_config_apply(),
            KeyCode::Char('r') => {
                self.fail2ban.config = crate::fail2ban::read_config();
                self.set_status("fail2ban configuration reloaded", StatusKind::Ok);
            }
            _ => {}
        }
    }

    fn spawn_fail2ban_config_apply(&mut self) {
        if self.fail2ban.action_rx.is_some() {
            self.fail2ban.message = Some("Another fail2ban action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let cfg = self.fail2ban.config.clone();
        let (tx, rx) = channel::<Result<(), String>>();
        self.fail2ban.action_rx = Some(rx);
        self.fail2ban.message = Some("Applying fail2ban configuration".into());
        std::thread::spawn(move || {
            let res = crate::fail2ban::write_config(&mut ctx, &cfg)
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn key_fail2ban(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.fail2ban_sub + 1) % 2);
            return;
        }
        if self.fail2ban_sub == 1 {
            self.key_fail2ban_config(key);
            return;
        }
        let (installed, active) = self
            .fail2ban
            .snapshot
            .as_ref()
            .map(|s| (s.installed, s.active))
            .unwrap_or((true, true));
        if key.code == KeyCode::Char('I') && !installed {
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: "Install fail2ban".into(),
                lines: vec![
                    "Install fail2ban (EPEL is enabled first on the RHEL family)?".to_string(),
                    "The service is enabled and started, and a baseline jail is written."
                        .to_string(),
                    "Honors --dry-run and is recorded in the audit trail.".to_string(),
                ],
                action: ConfirmAction::Fail2banInstall,
                scroll: 0,
            }));
            return;
        }
        if key.code == KeyCode::Char('s') && installed && !active {
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: "Start fail2ban".into(),
                lines: vec![
                    "Enable and start the fail2ban service?".to_string(),
                    "Honors --dry-run and is recorded in the audit trail.".to_string(),
                ],
                action: ConfirmAction::Fail2banStart,
                scroll: 0,
            }));
            return;
        }
        let jail_len = self
            .fail2ban
            .snapshot
            .as_ref()
            .map(|s| s.jails.len())
            .unwrap_or(0);
        let ip_len = self
            .selected_jail()
            .map(|j| j.banned_ips.len())
            .unwrap_or(0);
        match self.fail2ban.focus {
            Fail2banFocus::Jails => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.fail2ban.selected = self.fail2ban.selected.saturating_sub(1);
                    self.fail2ban.ip_selected = 0;
                    self.fail2ban.last_ip_selected = None;
                    self.fail2ban.detail_scroll = 0;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if jail_len > 0 {
                        self.fail2ban.selected = (self.fail2ban.selected + 1).min(jail_len - 1);
                        self.fail2ban.ip_selected = 0;
                        self.fail2ban.last_ip_selected = None;
                        self.fail2ban.detail_scroll = 0;
                    }
                }
                KeyCode::PageUp => {
                    self.fail2ban.selected = self.fail2ban.selected.saturating_sub(10)
                }
                KeyCode::PageDown => {
                    if jail_len > 0 {
                        self.fail2ban.selected = (self.fail2ban.selected + 10).min(jail_len - 1);
                    }
                }
                KeyCode::Home => self.fail2ban.selected = 0,
                KeyCode::End => self.fail2ban.selected = jail_len.saturating_sub(1),
                KeyCode::Enter | KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    if jail_len > 0 {
                        self.fail2ban.focus = Fail2banFocus::BannedIps;
                        self.fail2ban.ip_selected = 0;
                    }
                }
                KeyCode::Char('b') => self.open_fail2ban_ban(),
                KeyCode::Char('u') => {
                    self.fail2ban.focus = Fail2banFocus::BannedIps;
                    self.fail2ban.ip_selected = 0;
                    self.open_fail2ban_unban();
                }
                KeyCode::Char('r') => {
                    self.refresh_single(
                        "fail2ban",
                        self.fail2ban.rx.is_some(),
                        Self::refresh_fail2ban,
                    );
                }
                _ => {}
            },
            Fail2banFocus::BannedIps => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.fail2ban.ip_selected = self.fail2ban.ip_selected.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if ip_len > 0 {
                        self.fail2ban.ip_selected = (self.fail2ban.ip_selected + 1).min(ip_len - 1);
                    }
                }
                KeyCode::PageUp => {
                    self.fail2ban.ip_selected = self.fail2ban.ip_selected.saturating_sub(10)
                }
                KeyCode::PageDown => {
                    if ip_len > 0 {
                        self.fail2ban.ip_selected =
                            (self.fail2ban.ip_selected + 10).min(ip_len - 1);
                    }
                }
                KeyCode::Home => self.fail2ban.ip_selected = 0,
                KeyCode::End => self.fail2ban.ip_selected = ip_len.saturating_sub(1),
                KeyCode::Enter | KeyCode::Char('u') => self.open_fail2ban_unban(),
                KeyCode::Char('b') => self.open_fail2ban_ban(),
                KeyCode::Left | KeyCode::Tab | KeyCode::Char('h') | KeyCode::Esc => {
                    self.fail2ban.focus = Fail2banFocus::Jails
                }
                KeyCode::Char('r') => {
                    self.refresh_single(
                        "fail2ban",
                        self.fail2ban.rx.is_some(),
                        Self::refresh_fail2ban,
                    );
                }
                _ => {}
            },
        }
    }

    fn mac_tab_count(&self) -> usize {
        if self.mac_kind == crate::mac::MacKind::AppArmor {
            3
        } else {
            4
        }
    }

    fn reset_mac_filter_selection(&mut self) {
        self.mac.booleans_selected = 0;
        self.mac.profiles_selected = 0;
        self.mac.ports_selected = 0;
    }

    pub fn mac_filtered_booleans(&self) -> Vec<crate::mac::SeBoolean> {
        let q = self.mac.filter.value().trim().to_ascii_lowercase();
        self.mac
            .snapshot
            .as_ref()
            .map(|s| {
                s.booleans
                    .iter()
                    .filter(|b| {
                        q.is_empty()
                            || b.name.to_ascii_lowercase().contains(&q)
                            || b.description.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn mac_filtered_profiles(&self) -> Vec<crate::mac::AaProfile> {
        let q = self.mac.filter.value().trim().to_ascii_lowercase();
        self.mac
            .snapshot
            .as_ref()
            .and_then(|s| s.apparmor.as_ref())
            .map(|a| {
                a.profiles
                    .iter()
                    .filter(|p| q.is_empty() || p.name.to_ascii_lowercase().contains(&q))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn mac_filtered_ports(&self) -> Vec<crate::mac::SePort> {
        let q = self.mac.filter.value().trim().to_ascii_lowercase();
        self.mac
            .snapshot
            .as_ref()
            .map(|s| {
                s.ports
                    .iter()
                    .filter(|p| {
                        q.is_empty()
                            || p.port_type.to_ascii_lowercase().contains(&q)
                            || p.proto.to_ascii_lowercase().contains(&q)
                            || p.ports.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn mac_status_len(&self) -> usize {
        match self.mac_kind {
            crate::mac::MacKind::AppArmor => 3,
            crate::mac::MacKind::SeLinux => 6,
            crate::mac::MacKind::None => 1,
        }
    }

    fn active_ssh_port_setting(&self) -> String {
        let p = self.settings.ssh_port.trim();
        if p.is_empty() {
            "22".to_string()
        } else {
            p.to_string()
        }
    }

    fn spawn_mac_action(&mut self, action: MacAction) {
        if self.mac.action_rx.is_some() {
            self.mac.message = Some("Another MAC action is still running".into());
            self.set_status("Another MAC action is still running", StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.mac.action_rx = Some(rx);
        self.mac.message = Some("Running MAC action".into());
        self.set_status("Running MAC action…", StatusKind::Info);
        std::thread::spawn(move || {
            let res = match action {
                MacAction::SetRuntime(enforcing) => {
                    crate::mac::set_selinux_runtime(&mut ctx, enforcing).map(|()| {
                        if enforcing {
                            "SELinux live mode set to Enforcing".to_string()
                        } else {
                            "SELinux live mode set to Permissive".to_string()
                        }
                    })
                }
                MacAction::SetBootMode(mode) => crate::mac::set_selinux_boot_mode(&mut ctx, &mode)
                    .map(|()| format!("SELinux boot mode set to {}", mode)),
                MacAction::SetBoolean { name, enabled } => {
                    crate::mac::set_selinux_boolean(&mut ctx, &name, enabled, true).map(|()| {
                        format!(
                            "{} persistently set to {}",
                            name,
                            if enabled { "on" } else { "off" }
                        )
                    })
                }
                MacAction::SetProfile { profile, mode } => {
                    crate::mac::set_apparmor_profile(&mut ctx, &profile, &mode)
                        .map(|()| format!("{} profile set to {}", profile, mode))
                }
                MacAction::AddPort {
                    port_type,
                    proto,
                    port,
                } => crate::mac::add_selinux_port(&mut ctx, &port_type, &proto, &port)
                    .map(|()| format!("Added {} {}/{}", port_type, proto, port)),
                MacAction::DelPort {
                    port_type,
                    proto,
                    port,
                } => crate::mac::del_selinux_port(&mut ctx, &port_type, &proto, &port)
                    .map(|()| format!("Deleted {} {}/{}", port_type, proto, port)),
                MacAction::Restorecon(path) => crate::mac::restorecon_path(&mut ctx, &path)
                    .map(|()| format!("Restored SELinux contexts on {}", path)),
                MacAction::InstallSemanage => crate::mac::install_semanage(&mut ctx)
                    .map(|()| "SELinux policy tools installed".to_string()),
                MacAction::InstallAppArmorUtils => crate::mac::install_apparmor_utils(&mut ctx)
                    .map(|()| "apparmor-utils installed".to_string()),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn open_mac_install_semanage_confirm(&mut self) {
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: "Install SELinux policy tools".into(),
            lines: vec![
                "Install policycoreutils-python-utils (RHEL/Fedora/Debian)?".to_string(),
                "Enables semanage for booleans and port labels.".to_string(),
                "Honors --dry-run and is recorded in the audit trail.".to_string(),
            ],
            action: ConfirmAction::MacInstallSemanage,
            scroll: 0,
        }));
    }

    fn open_mac_install_apparmor_confirm(&mut self) {
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: "Install apparmor-utils".into(),
            lines: vec![
                "Install apparmor-utils for aa-status, aa-enforce and aa-complain?".to_string(),
                "Honors --dry-run and is recorded in the audit trail.".to_string(),
            ],
            action: ConfirmAction::MacInstallAppArmorUtils,
            scroll: 0,
        }));
    }

    fn open_mac_restorecon_input(&mut self) {
        self.overlay = Some(Overlay::Input(InputModal {
            title: "Restore SELinux context".into(),
            prompt: "Enter an absolute path to relabel recursively (restorecon -Rv)".into(),
            input: TextInput::new(""),
            masked: false,
            multiline: false,
            key: "mac-restorecon".into(),
            env: None,
            default: None,
            hint: Some("Rejects /, .., whitespace and control characters".into()),
        }));
    }

    fn mac_activate_status_row(&mut self, idx: usize) {
        match self.mac_kind {
            crate::mac::MacKind::AppArmor => {
                if idx == 2 {
                    let installed = self
                        .mac
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.apparmor.as_ref())
                        .map(|a| a.utils_installed)
                        .unwrap_or(false);
                    if installed {
                        self.set_status("apparmor-utils is installed", StatusKind::Info);
                    } else {
                        self.open_mac_install_apparmor_confirm();
                    }
                }
            }
            crate::mac::MacKind::SeLinux | crate::mac::MacKind::None => {
                let Some(st) = self
                    .mac
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.selinux.as_ref())
                    .cloned()
                else {
                    return;
                };
                match idx {
                    0 => {
                        if st.live_mode == "Disabled" {
                            self.set_status(
                                "SELinux is Disabled — change the boot mode in /etc/selinux/config and reboot",
                                StatusKind::Warn,
                            );
                        } else {
                            let enforcing = st.live_mode != "Enforcing";
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: "Change SELinux live mode".into(),
                                lines: vec![
                                    format!(
                                        "Run setenforce {} to switch the live mode to {}?",
                                        if enforcing { "1" } else { "0" },
                                        if enforcing { "Enforcing" } else { "Permissive" }
                                    ),
                                    "This changes runtime enforcement until the next boot."
                                        .to_string(),
                                    "Honors --dry-run and is recorded in the audit trail."
                                        .to_string(),
                                ],
                                action: ConfirmAction::MacSetRuntime { enforcing },
                                scroll: 0,
                            }));
                        }
                    }
                    1 => {
                        let options = vec![
                            (
                                "enforcing".to_string(),
                                "enforcing".to_string(),
                                "Enforce SELinux policies at boot".to_string(),
                            ),
                            (
                                "permissive".to_string(),
                                "permissive".to_string(),
                                "Log denials without blocking at boot".to_string(),
                            ),
                            (
                                "disabled".to_string(),
                                "disabled".to_string(),
                                "Disable SELinux at boot".to_string(),
                            ),
                        ];
                        let modal = make_choice_modal(
                            "SELinux boot mode",
                            "Choose SELINUX= for /etc/selinux/config (enabling from disabled schedules a relabel).",
                            "mac-boot-mode",
                            &st.boot_mode,
                            options,
                            false,
                        );
                        self.overlay = Some(Overlay::Choice(modal));
                    }
                    4 => {
                        if st.semanage_installed {
                            self.set_status(
                                format!(
                                    "semanage installed · audit2why {}",
                                    if st.audit2why_installed {
                                        "installed"
                                    } else {
                                        "missing"
                                    }
                                ),
                                StatusKind::Info,
                            );
                        } else {
                            self.open_mac_install_semanage_confirm();
                        }
                    }
                    5 => self.open_mac_restorecon_input(),
                    _ => {}
                }
            }
        }
    }

    fn open_mac_profile_choice(&mut self) {
        let Some(profile) = self
            .mac_filtered_profiles()
            .get(self.mac.profiles_selected)
            .cloned()
        else {
            return;
        };
        let options = vec![
            (
                "enforce".to_string(),
                "enforce".to_string(),
                "Enforce this AppArmor profile".to_string(),
            ),
            (
                "complain".to_string(),
                "complain".to_string(),
                "Log violations without blocking".to_string(),
            ),
            (
                "disable".to_string(),
                "disable".to_string(),
                "Unload and disable this profile".to_string(),
            ),
        ];
        let modal = make_choice_modal(
            &format!("Profile mode — {}", profile.name),
            "Choose the AppArmor mode for this profile.",
            &format!("mac-profile-mode:{}", profile.name),
            &profile.mode,
            options,
            false,
        );
        self.overlay = Some(Overlay::Choice(modal));
    }

    fn open_mac_boolean_confirm(&mut self) {
        let Some(boolean) = self
            .mac_filtered_booleans()
            .get(self.mac.booleans_selected)
            .cloned()
        else {
            return;
        };
        let enabled = !boolean.persistent;
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("SELinux boolean {}", boolean.name),
            lines: vec![
                format!(
                    "Set {} to {} persistently with setsebool -P?",
                    boolean.name,
                    if enabled { "on" } else { "off" }
                ),
                format!(
                    "Live: {} · Persistent: {}",
                    if boolean.live { "on" } else { "off" },
                    if boolean.persistent { "on" } else { "off" }
                ),
                "Honors --dry-run and is recorded in the audit trail.".to_string(),
            ],
            action: ConfirmAction::MacSetBoolean {
                name: boolean.name,
                enabled,
            },
            scroll: 0,
        }));
    }

    fn open_mac_add_port_chooser(&mut self) {
        let options = vec![
            (
                "http_port_t".to_string(),
                "http_port_t".to_string(),
                "HTTP web server ports (80, 443, ...)".to_string(),
            ),
            (
                "ssh_port_t".to_string(),
                "ssh_port_t".to_string(),
                "SSH server port".to_string(),
            ),
            (
                "redis_port_t".to_string(),
                "redis_port_t".to_string(),
                "Redis server port".to_string(),
            ),
            (
                "postgresql_port_t".to_string(),
                "postgresql_port_t".to_string(),
                "PostgreSQL server port".to_string(),
            ),
            (
                "mysqld_port_t".to_string(),
                "mysqld_port_t".to_string(),
                "MySQL/MariaDB server port".to_string(),
            ),
            (
                "container_port_t".to_string(),
                "container_port_t".to_string(),
                "Container workload ports".to_string(),
            ),
        ];
        let modal = make_choice_modal(
            "Add SELinux port",
            "Choose a common port type or enter a custom SELinux type.",
            "mac-add-port-type",
            "",
            options,
            true,
        );
        self.overlay = Some(Overlay::Choice(modal));
    }

    fn open_mac_delete_port_input(&mut self) {
        let Some(port) = self
            .mac_filtered_ports()
            .get(self.mac.ports_selected)
            .cloned()
        else {
            return;
        };
        let default = port
            .ports
            .split(',')
            .next()
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        self.overlay = Some(Overlay::Input(InputModal {
            title: "Delete SELinux port".into(),
            prompt: format!(
                "Enter the {} port or range to delete from {}",
                port.proto, port.port_type
            ),
            input: TextInput::new(&default),
            masked: false,
            multiline: false,
            key: format!("mac-del-port:{}:{}", port.port_type, port.proto),
            env: None,
            default: None,
            hint: Some("The active SSH port is protected from deletion".into()),
        }));
    }

    fn open_mac_explain_selected(&mut self) {
        if self.mac_kind != crate::mac::MacKind::SeLinux {
            return;
        }
        let audit2why = self
            .mac
            .snapshot
            .as_ref()
            .and_then(|s| s.selinux.as_ref())
            .map(|s| s.audit2why_installed)
            .unwrap_or(false);
        if !audit2why {
            self.set_status("audit2why is not installed", StatusKind::Warn);
            return;
        }
        let Some(denial) = self
            .mac
            .snapshot
            .as_ref()
            .and_then(|s| s.denials.get(self.mac.denials_selected))
            .cloned()
        else {
            return;
        };
        if self.mac.explain_rx.is_some() {
            self.set_status("audit2why is already running", StatusKind::Info);
            return;
        }
        let (tx, rx) = channel::<Option<String>>();
        self.mac.explain_rx = Some(rx);
        self.mac.explanation = None;
        self.set_status("Running audit2why…", StatusKind::Info);
        std::thread::spawn(move || {
            let _ = tx.send(crate::mac::explain_denial(&denial.raw));
        });
    }

    fn key_mac(&mut self, key: KeyEvent) {
        if self.mac.filter_editing {
            match key.code {
                KeyCode::Esc => {
                    self.mac.filter.clear();
                    self.mac.filter_editing = false;
                    self.reset_mac_filter_selection();
                }
                KeyCode::Enter => {
                    self.mac.filter_editing = false;
                }
                _ => {
                    let _ = self.mac.filter.handle_key(key);
                    self.reset_mac_filter_selection();
                }
            }
            return;
        }
        if key.code == KeyCode::Tab {
            let count = self.mac_tab_count();
            self.set_active_sub((self.mac_sub + 1) % count);
            return;
        }
        if key.code == KeyCode::Char('r') {
            self.refresh_single("mac", self.mac.rx.is_some(), Self::refresh_mac);
            return;
        }
        match self.mac_sub {
            0 => match key.code {
                KeyCode::Char('I') => match self.mac_kind {
                    crate::mac::MacKind::AppArmor => {
                        let installed = self
                            .mac
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.apparmor.as_ref())
                            .map(|a| a.utils_installed)
                            .unwrap_or(false);
                        if installed {
                            self.set_status("apparmor-utils is installed", StatusKind::Info);
                        } else {
                            self.open_mac_install_apparmor_confirm();
                        }
                    }
                    _ => {
                        let installed = self
                            .mac
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.selinux.as_ref())
                            .map(|s| s.semanage_installed)
                            .unwrap_or(false);
                        if installed {
                            self.set_status("semanage is installed", StatusKind::Info);
                        } else {
                            self.open_mac_install_semanage_confirm();
                        }
                    }
                },
                KeyCode::Char('R') if self.mac_kind != crate::mac::MacKind::AppArmor => {
                    self.open_mac_restorecon_input()
                }
                code => {
                    let len = self.mac_status_len();
                    if nav_index(&mut self.mac.status_selected, len, code) {
                        return;
                    }
                    if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
                        self.mac_activate_status_row(self.mac.status_selected);
                    }
                }
            },
            1 => {
                if key.code == KeyCode::Char('/') {
                    self.mac.filter_editing = true;
                    return;
                }
                if self.mac_kind == crate::mac::MacKind::AppArmor {
                    let len = self.mac_filtered_profiles().len();
                    if nav_index(&mut self.mac.profiles_selected, len, key.code) {
                        return;
                    }
                    if self.mac.profiles_selected >= len {
                        self.mac.profiles_selected = len.saturating_sub(1);
                    }
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) && len > 0 {
                        self.open_mac_profile_choice();
                    }
                } else {
                    let len = self.mac_filtered_booleans().len();
                    if nav_index(&mut self.mac.booleans_selected, len, key.code) {
                        return;
                    }
                    if self.mac.booleans_selected >= len {
                        self.mac.booleans_selected = len.saturating_sub(1);
                    }
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) && len > 0 {
                        self.open_mac_boolean_confirm();
                    }
                }
            }
            2 if self.mac_kind == crate::mac::MacKind::AppArmor => {
                let len = self
                    .mac
                    .snapshot
                    .as_ref()
                    .map(|s| s.denials.len())
                    .unwrap_or(0);
                if nav_index(&mut self.mac.denials_selected, len, key.code) {
                    self.mac.explanation = None;
                    return;
                }
                if key.code == KeyCode::Char('w') {
                    self.open_mac_explain_selected();
                }
            }
            2 => {
                if key.code == KeyCode::Char('/') {
                    self.mac.filter_editing = true;
                    return;
                }
                if key.code == KeyCode::Char('a') {
                    self.open_mac_add_port_chooser();
                    return;
                }
                if key.code == KeyCode::Char('x') {
                    self.open_mac_delete_port_input();
                    return;
                }
                let len = self.mac_filtered_ports().len();
                if nav_index(&mut self.mac.ports_selected, len, key.code) {
                    return;
                }
                if self.mac.ports_selected >= len {
                    self.mac.ports_selected = len.saturating_sub(1);
                }
            }
            _ => {
                let len = self
                    .mac
                    .snapshot
                    .as_ref()
                    .map(|s| s.denials.len())
                    .unwrap_or(0);
                if nav_index(&mut self.mac.denials_selected, len, key.code) {
                    self.mac.explanation = None;
                    return;
                }
                if key.code == KeyCode::Char('w') {
                    self.open_mac_explain_selected();
                }
            }
        }
    }

    fn refresh_ssh_config(&mut self) {
        if self.ssh_view.rx.is_some() {
            return;
        }
        let admin = self.resolved_target_user.name.clone();
        let (tx, rx) = channel::<crate::sshcfg::SshConfigLoad>();
        self.ssh_view.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::sshcfg::collect_ssh_config(&admin));
        });
    }

    fn refresh_ssh_test(&mut self) {
        if self.ssh_view.test_rx.is_some() {
            self.ssh_view.message = Some("sshd -t is already running".into());
            return;
        }
        let (tx, rx) = channel::<Result<String, String>>();
        self.ssh_view.test_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::sshcfg::test_sshd());
        });
    }

    fn start_ssh_apply(&mut self) {
        if self.ssh_view.apply_rx.is_some() {
            self.ssh_view.message = Some("SSH apply is already running".into());
            return;
        }
        let draft = self.ssh_view.draft.clone();
        let has_keys = self
            .ssh_view
            .load
            .as_ref()
            .map(|l| l.has_authorized_keys)
            .unwrap_or(false);
        if let Some(warning) = draft.anti_lockout_warning(has_keys) {
            if !self.ssh_view.apply_force {
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "SSH anti-lockout warning".into(),
                    lines: vec![
                        warning,
                        "Applying PasswordAuthentication=no without any authorized_keys can lock you out of this server."
                            .to_string(),
                        "Really apply anyway?".to_string(),
                    ],
                    action: ConfirmAction::SshApplyForce,
                    scroll: 0,
                }));
                return;
            }
        }
        let force = self.ssh_view.apply_force;
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.ssh_view.apply_rx = Some(rx);
        self.ssh_view.message = Some("Applying SSH configuration".into());
        std::thread::spawn(move || {
            let res = crate::sshcfg::apply_ssh_config(&mut ctx, &draft, has_keys, force)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn activate_ssh_field(&mut self) {
        let idx = self.ssh_view.selected;
        let visible = crate::sshcfg::visible_field_count(self.ssh_view.penalty_supported());
        if idx >= visible {
            return;
        }
        if self.ssh_view.draft.cycle(idx) {
            self.ssh_view.apply_force = false;
            self.ssh_view.message = Some(format!(
                "{} = {} (not yet applied)",
                crate::sshcfg::FIELDS[idx].label,
                self.ssh_view.draft.get(idx)
            ));
            return;
        }
        let label = crate::sshcfg::FIELDS[idx].label;
        let prompt = match idx {
            12 | 13 => "Space-separated entries; leave empty to unset.".to_string(),
            14 => "Space-separated IP/CIDR entries; leave empty to unset.".to_string(),
            _ => "Enter the value for the selected directive.".to_string(),
        };
        let title = format!("SSH — {}", label);
        let key = format!("ssh-field:{}", idx);
        let current = self.ssh_view.draft.get(idx);
        let choices: Option<(&[&str], bool)> = match idx {
            0 => Some((&["22", "2222", "2200", "22022"], true)),
            5 => Some((&["3", "4", "5", "6"], true)),
            6 => Some((&["30", "60", "120"], true)),
            7 => Some((&["0", "60", "120", "300"], true)),
            8 => Some((&["2", "3", "5"], true)),
            _ => None,
        };
        if let Some((values, allow_custom)) = choices {
            self.overlay = Some(Overlay::Choice(simple_choice_modal(
                &title,
                &prompt,
                &key,
                &current,
                values,
                allow_custom,
            )));
        } else {
            self.overlay = Some(Overlay::Input(InputModal {
                title,
                prompt,
                input: TextInput::new(current),
                masked: false,
                multiline: false,
                key,
                env: None,
                default: None,
                hint: None,
            }));
        }
    }

    fn key_ssh(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.ssh_sub + 1) % 2);
            return;
        }
        if self.ssh_sub == 1 {
            self.key_ssh_logins(key);
            return;
        }
        let visible = crate::sshcfg::visible_field_count(self.ssh_view.penalty_supported());
        if visible > 0 {
            self.ssh_view.selected = self.ssh_view.selected.min(visible - 1);
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.ssh_view.selected = self.ssh_view.selected.saturating_sub(1);
                self.ssh_view.last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.ssh_view.selected + 1 < visible {
                    self.ssh_view.selected += 1;
                    self.ssh_view.last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.ssh_view.selected = self.ssh_view.selected.saturating_sub(10);
                self.ssh_view.last_selected = None;
            }
            KeyCode::PageDown => {
                if visible > 0 {
                    self.ssh_view.selected = (self.ssh_view.selected + 10).min(visible - 1);
                    self.ssh_view.last_selected = None;
                }
            }
            KeyCode::Home => {
                self.ssh_view.selected = 0;
                self.ssh_view.last_selected = None;
            }
            KeyCode::End => {
                self.ssh_view.selected = visible.saturating_sub(1);
                self.ssh_view.last_selected = None;
            }
            KeyCode::Enter | KeyCode::Char(' ') => self.activate_ssh_field(),
            KeyCode::Char('a') => {
                self.ssh_view.apply_force = false;
                self.start_ssh_apply();
            }
            KeyCode::Char('t') => self.refresh_ssh_test(),
            KeyCode::Char('r') => {
                self.ssh_view.test_rx = None;
                self.ssh_view.message = Some("Refreshing SSH configuration".into());
                self.refresh_single("ssh", self.ssh_view.rx.is_some(), Self::refresh_ssh_config);
            }
            _ => {}
        }
    }

    fn key_ssh_logins(&mut self, key: KeyEvent) {
        let len = self
            .network
            .snapshot
            .as_ref()
            .map(|s| s.logins.len())
            .unwrap_or(0);
        if len > 0 {
            self.ssh_view.login_selected = self.ssh_view.login_selected.min(len - 1);
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.ssh_view.login_selected = self.ssh_view.login_selected.saturating_sub(1);
                self.ssh_view.login_last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.ssh_view.login_selected = (self.ssh_view.login_selected + 1).min(len - 1);
                    self.ssh_view.login_last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.ssh_view.login_selected = self.ssh_view.login_selected.saturating_sub(10);
                self.ssh_view.login_last_selected = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.ssh_view.login_selected = (self.ssh_view.login_selected + 10).min(len - 1);
                    self.ssh_view.login_last_selected = None;
                }
            }
            KeyCode::Home => {
                self.ssh_view.login_selected = 0;
                self.ssh_view.login_last_selected = None;
            }
            KeyCode::End => {
                self.ssh_view.login_selected = len.saturating_sub(1);
                self.ssh_view.login_last_selected = None;
            }
            KeyCode::Char('r') => {
                self.refresh_single("network", self.network.rx.is_some(), Self::refresh_network);
            }
            _ => {}
        }
    }

    fn key_containers(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab && self.containers_sub != 0 {
            self.set_active_sub((self.containers_sub + 1) % 4);
            return;
        }
        {
            let runtime = match key.code {
                KeyCode::Char('I') => Some("podman"),
                KeyCode::Char('D') => Some("docker"),
                _ => None,
            };
            if let Some(runtime) = runtime {
                let installed = self
                    .containers
                    .runtime
                    .as_ref()
                    .map(|snap| {
                        if runtime == "podman" {
                            snap.podman.installed
                        } else {
                            snap.docker.installed
                        }
                    })
                    .unwrap_or_else(|| crate::sys::cmd::have(runtime));
                if installed {
                    return;
                }
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: format!(
                        "Install {}",
                        if runtime == "podman" {
                            "Podman"
                        } else {
                            "Docker"
                        }
                    ),
                    lines: vec![
                        format!(
                            "Install and configure {} on this server?",
                            if runtime == "podman" {
                                "Podman"
                            } else {
                                "Docker"
                            }
                        ),
                        "The containers module runs with that runtime selected.".to_string(),
                        "Honors --dry-run and is recorded in the audit trail.".to_string(),
                    ],
                    action: ConfirmAction::ContainerRuntimeInstall {
                        runtime: runtime.to_string(),
                    },
                    scroll: 0,
                }));
                return;
            }
        }
        match self.containers_sub {
            0 => self.key_stacks(key),
            1 => self.key_container_list(key),
            2 => self.key_container_images(key),
            _ => match key.code {
                KeyCode::Up => {
                    self.containers.runtime_selected =
                        self.containers.runtime_selected.saturating_sub(1);
                    self.containers.runtime_last_selected = None;
                }
                KeyCode::Down => {
                    self.containers.runtime_selected = (self.containers.runtime_selected + 1)
                        .min(RUNTIME_SETTINGS.len().saturating_sub(1));
                    self.containers.runtime_last_selected = None;
                }
                KeyCode::PageUp => {
                    self.containers.runtime_scroll =
                        self.containers.runtime_scroll.saturating_sub(10)
                }
                KeyCode::PageDown => self.containers.runtime_scroll += 10,
                KeyCode::Home => self.containers.runtime_scroll = 0,
                KeyCode::Char('r') => {
                    self.refresh_single(
                        "runtime",
                        self.containers.runtime_rx.is_some(),
                        Self::refresh_runtime,
                    );
                }
                KeyCode::Enter | KeyCode::Char('e') | KeyCode::Char(' ') => {
                    let idx = self
                        .containers
                        .runtime_selected
                        .min(RUNTIME_SETTINGS.len().saturating_sub(1));
                    if let Some((key, label)) = RUNTIME_SETTINGS.get(idx) {
                        let key = *key;
                        let label = *label;
                        if key == "podman_config_scope" {
                            let options = self.podman_config_scope_options();
                            let current = self.effective_podman_config_scope().choice_value();
                            self.overlay = Some(Overlay::Choice(make_choice_modal(
                                "Podman config scope",
                                "Choose whether Podman drop-ins apply system-wide or for one rootless user.",
                                "podman-config-scope",
                                &current,
                                options,
                                false,
                            )));
                        } else if matches!(
                            key,
                            "registry_mirror_insecure" | "podman_unprivileged_ports"
                        ) {
                            let current = crate::config::is_truthy(self.settings.get(key));
                            self.settings.set(key, if current { "0" } else { "1" });
                            self.set_status(
                                format!("{}: {}", label, if current { "off" } else { "on" }),
                                StatusKind::Info,
                            );
                        } else {
                            let current = self.settings.get(key).to_string();
                            let target = format!("runtime-setting:{}", key);
                            let choices: Option<(&[&str], bool)> = match key {
                                "podman_pasta" => Some((&["auto", "yes", "no"], false)),
                                "registry_mirror" => Some((
                                    &["", "docker.arvancloud.ir", "focker.ir", "mirror.gcr.io"],
                                    true,
                                )),
                                "docker_log_max_size" => {
                                    Some((&["10m", "20m", "50m", "100m"], true))
                                }
                                "docker_log_max_file" => Some((&["3", "5", "10"], true)),
                                _ => None,
                            };
                            if let Some((values, allow_custom)) = choices {
                                self.overlay = Some(Overlay::Choice(simple_choice_modal(
                                    label,
                                    "Applied to the container runtime configuration.",
                                    &target,
                                    &current,
                                    values,
                                    allow_custom,
                                )));
                            } else {
                                self.overlay = Some(Overlay::Input(InputModal {
                                    title: label.into(),
                                    prompt: "Applied to the container runtime configuration."
                                        .into(),
                                    input: TextInput::new(current),
                                    masked: false,
                                    multiline: false,
                                    key: target,
                                    env: None,
                                    default: None,
                                    hint: None,
                                }));
                            }
                        }
                    }
                }
                KeyCode::Char('a') => {
                    let scope = self.effective_podman_config_scope();
                    self.spawn_guided(GuidedJob::ContainerApply { scope });
                }
                _ => {}
            },
        }
    }

    fn key_container_list(&mut self, key: KeyEvent) {
        let len = self.containers.rows.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.containers.selected = self.containers.selected.saturating_sub(1);
                self.containers.logs = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.containers.selected = (self.containers.selected + 1).min(len - 1);
                    self.containers.logs = None;
                }
            }
            KeyCode::PageUp => {
                self.containers.selected = self.containers.selected.saturating_sub(10);
                self.containers.logs = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.containers.selected = (self.containers.selected + 10).min(len - 1);
                    self.containers.logs = None;
                }
            }
            KeyCode::Home => {
                self.containers.selected = 0;
                self.containers.logs = None;
            }
            KeyCode::End => {
                self.containers.selected = len.saturating_sub(1);
                self.containers.logs = None;
            }
            KeyCode::Char('s') | KeyCode::Char(' ') => {
                let Some(row) = self.containers.rows.get(self.containers.selected) else {
                    return;
                };
                if row.is_running() {
                    let idx = self.containers.selected;
                    let name = row.name.clone();
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("Stop container {}", name),
                        lines: vec![
                            format!("This stops {} but never removes it or its volumes.", name),
                            "Data volumes stay intact; start it again any time.".to_string(),
                            format!("Really stop {}?", name),
                        ],
                        action: ConfirmAction::ContainerStop { idx },
                        scroll: 0,
                    }));
                } else {
                    self.spawn_container_action(
                        crate::containers::ContainerAction::Start,
                        self.containers.selected,
                    );
                }
            }
            KeyCode::Char('R') => {
                self.spawn_container_action(
                    crate::containers::ContainerAction::Restart,
                    self.containers.selected,
                );
            }
            KeyCode::Char('l') => self.spawn_container_logs(self.containers.selected),
            KeyCode::Char('r') => {
                self.refresh_single(
                    "containers",
                    self.containers.rx.is_some(),
                    Self::refresh_containers,
                );
            }
            _ => {}
        }
    }

    /// Filtered installed package list used by the Installed sub-tab (no I/O).
    pub fn installed_rows(&self) -> Vec<crate::packages::InstalledPkg> {
        let q = self.packages.filter.value().trim().to_ascii_lowercase();
        self.packages
            .installed
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.version.to_ascii_lowercase().contains(&q)
                    || p.summary.to_ascii_lowercase().contains(&q)
                    || p.arch.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    /// Mounts shown in Storage > Mounts: real filesystems by default, every
    /// mount (kernel pseudo filesystems included) when `v` toggled them on.
    pub fn visible_mounts(&self) -> Vec<crate::storage::MountRow> {
        let all = self
            .storage
            .snapshot
            .as_ref()
            .map(|s| s.mounts.clone())
            .unwrap_or_default();
        if self.storage.show_virtual {
            all
        } else {
            all.into_iter()
                .filter(|m| !crate::storage::is_virtual_mount(m))
                .collect()
        }
    }

    /// Filtered and sorted repository rows used by the Repos sub-tab (no I/O).
    pub fn repo_rows(&self) -> Vec<crate::packages::RepoEntry> {
        let q = self.packages.filter.value().trim().to_ascii_lowercase();
        let mut rows: Vec<crate::packages::RepoEntry> = self
            .packages
            .repos
            .iter()
            .filter(|r| {
                q.is_empty()
                    || r.name.to_ascii_lowercase().contains(&q)
                    || r.detail.to_ascii_lowercase().contains(&q)
                    || r.source.to_ascii_lowercase().contains(&q)
                    || r.kind.to_ascii_lowercase().contains(&q)
                    || (if r.enabled { "enabled" } else { "disabled" }).contains(&q)
            })
            .cloned()
            .collect();
        let col = self.packages.repo_sort_col;
        let dir = self.packages.repo_sort_dir;
        rows.sort_by(|a, b| {
            let ord = match col {
                0 => a.enabled.cmp(&b.enabled),
                1 => a.kind.to_lowercase().cmp(&b.kind.to_lowercase()),
                2 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                _ => format!("{} {}", a.detail, a.source)
                    .to_lowercase()
                    .cmp(&format!("{} {}", b.detail, b.source).to_lowercase()),
            };
            let ord = if dir == crate::tui::hitmap::SortDir::Desc {
                ord.reverse()
            } else {
                ord
            };
            ord.then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.source.cmp(&b.source))
        });
        rows
    }

    /// Filtered curated sysctl rows used by the Sysctl sub-tab (no I/O).
    pub fn sysctl_rows(&self) -> Vec<crate::kernel::SysctlRow> {
        let q = self.kernel.filter.value().trim().to_ascii_lowercase();
        self.kernel
            .sysctl
            .iter()
            .filter(|row| {
                q.is_empty()
                    || row.key.to_ascii_lowercase().contains(&q)
                    || row.value.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    /// Filtered loaded module rows used by the Modules sub-tab (no I/O).
    pub fn module_rows(&self) -> Vec<crate::kernel::ModuleRow> {
        let q = self.kernel.filter.value().trim().to_ascii_lowercase();
        self.kernel
            .modules
            .iter()
            .filter(|m| {
                q.is_empty()
                    || m.name.to_ascii_lowercase().contains(&q)
                    || m.used_by.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }

    fn refresh_packages_updates(&mut self) {
        if self.packages.updates_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::packages::UpdatePkg>>();
        self.packages.updates_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::packages::collect_updates());
        });
    }

    fn refresh_packages_installed(&mut self) {
        if self.packages.installed_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::packages::InstalledPkg>>();
        self.packages.installed_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::packages::collect_installed());
        });
    }

    fn refresh_packages_repos(&mut self) {
        if self.packages.repos_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::packages::RepoEntry>>();
        self.packages.repos_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::packages::collect_repos());
        });
    }

    fn refresh_kernel_sysctl(&mut self) {
        if self.kernel.sysctl_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::kernel::SysctlSnapshot>();
        self.kernel.sysctl_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::kernel::collect_sysctl());
        });
    }

    fn refresh_kernel_modules(&mut self) {
        if self.kernel.modules_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::kernel::ModuleRow>>();
        self.kernel.modules_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::kernel::collect_modules());
        });
    }

    fn refresh_kernel_limits(&mut self) {
        if self.kernel.limits_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::kernel::LimitsSnapshot>();
        self.kernel.limits_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::kernel::collect_limits());
        });
    }

    fn spawn_guided(&mut self, job: GuidedJob) {
        if self.guided_rx.is_some() {
            self.set_status("Another install is still running", StatusKind::Warn);
            return;
        }
        let label = job.label();
        let mut ctx = self.make_action_ctx();
        let ssh_port = {
            let port = ctx.settings.ssh_port.trim().to_string();
            if port.is_empty() {
                "22".to_string()
            } else {
                port
            }
        };
        let (tx, rx) = channel::<Result<GuidedOutcome, String>>();
        self.guided_rx = Some(rx);
        self.set_status(format!("{}…", label), StatusKind::Info);
        std::thread::spawn(move || {
            let is_zram = matches!(job, GuidedJob::Zram { .. });
            let res = match job {
                GuidedJob::Fail2banInstall => crate::fail2ban::install_fail2ban(&mut ctx),
                GuidedJob::Fail2banStart => crate::fail2ban::start_fail2ban(&mut ctx),
                GuidedJob::FirewallInstall => {
                    crate::firewall::install_firewall(&mut ctx, &ssh_port)
                }
                GuidedJob::CertbotInstall => crate::ssl::install_certbot(&mut ctx),
                GuidedJob::WireguardInstall => crate::vpn::install_wireguard(&mut ctx),
                GuidedJob::TunedInstall => crate::kernel::install_tuned(&mut ctx),
                GuidedJob::ContainerRuntime(runtime) => {
                    ctx.settings.container_runtime = runtime;
                    crate::modules::containers::run(&mut ctx)
                        .map(|_| "Container runtime installed".to_string())
                }
                GuidedJob::ContainerApply { scope } => resolve_container_apply_runtime(
                    &ctx.settings.container_runtime,
                    &scope,
                    crate::sys::cmd::have("podman"),
                    crate::sys::cmd::have("docker"),
                    crate::containers::docker_is_podman_shim(),
                )
                .and_then(|runtime| {
                    ctx.settings.container_runtime = runtime;
                    crate::modules::containers::run_with_scope(&mut ctx, Some(scope))
                        .map(|_| "Container runtime settings applied".to_string())
                }),
                GuidedJob::EnableEpel => {
                    if !ctx.env.supports_epel() {
                        Err(anyhow::anyhow!(
                            "EPEL is not applicable on this distribution"
                        ))
                    } else {
                        crate::sys::pkg::pm_install(&mut ctx, &["epel-release".to_string()])
                            .map(|_| "EPEL enabled".to_string())
                    }
                }
                GuidedJob::AutoUpdates => {
                    crate::modules::security::unattended_upgrades_configure(&mut ctx)
                        .map(|_| "Automatic update policy applied".to_string())
                }
                GuidedJob::Zram {
                    enable,
                    size,
                    algo,
                    priority,
                } => {
                    ctx.settings.zram = if enable { "1".into() } else { "0".into() };
                    if !size.is_empty() {
                        ctx.settings.zram_size = size;
                    }
                    if !algo.is_empty() {
                        ctx.settings.zram_algo = algo;
                    }
                    if !priority.is_empty() {
                        ctx.settings.zram_priority = priority;
                    }
                    if enable {
                        crate::modules::memory::setup_zram(&mut ctx)
                            .map(|_| "ZRAM configuration applied".to_string())
                    } else {
                        crate::modules::memory::disable_zram(&mut ctx)
                            .map(|_| "ZRAM disabled".to_string())
                    }
                }
            }
            .map_err(|e| e.to_string());
            let outcome = res.map(|message| GuidedOutcome {
                message,
                zram: is_zram.then(|| ZramFields {
                    zram: ctx.settings.zram.clone(),
                    size: ctx.settings.zram_size.clone(),
                    algo: ctx.settings.zram_algo.clone(),
                    priority: ctx.settings.zram_priority.clone(),
                }),
            });
            let _ = tx.send(outcome);
        });
    }

    fn refresh_after_guided(&mut self) {
        match self.section {
            Section::Fail2ban => {
                self.refresh_if_idle(self.fail2ban.rx.is_some(), Self::refresh_fail2ban);
            }
            Section::Mac => {
                self.refresh_if_idle(self.mac.rx.is_some(), Self::refresh_mac);
            }
            Section::Firewall => {
                self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
            }
            Section::Certs => {
                self.refresh_if_idle(self.ssl_view.rx.is_some(), Self::refresh_ssl);
            }
            Section::Vpn => {
                self.refresh_if_idle(self.vpn.rx.is_some(), Self::refresh_vpn);
            }
            Section::Kernel => {
                self.refresh_if_idle(self.kernel.limits_rx.is_some(), Self::refresh_kernel_limits);
            }
            Section::Storage => {
                self.refresh_if_idle(self.storage.rx.is_some(), Self::refresh_storage);
            }
            Section::Packages => {
                self.refresh_if_idle(
                    self.packages.updates_rx.is_some(),
                    Self::refresh_packages_updates,
                );
                self.refresh_if_idle(
                    self.packages.repos_rx.is_some(),
                    Self::refresh_packages_repos,
                );
            }
            Section::Containers => {
                self.refresh_if_idle(self.containers.rx.is_some(), Self::refresh_containers);
                self.refresh_if_idle(self.containers.runtime_rx.is_some(), Self::refresh_runtime);
                self.refresh_if_idle(self.containers.images_rx.is_some(), Self::refresh_images);
            }
            _ => {}
        }
    }

    fn spawn_packages_action(&mut self, action: PackagesAction) {
        if self.packages.action_rx.is_some() {
            self.packages.message = Some("Another package action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.packages.action_rx = Some(rx);
        self.packages.message = Some("Running package action".into());
        std::thread::spawn(move || {
            let res = match action {
                PackagesAction::RefreshCache => crate::packages::refresh_cache(&mut ctx),
                PackagesAction::Upgrade(name) => crate::packages::upgrade_pkg(&mut ctx, &name),
                PackagesAction::UpgradeAll => crate::packages::upgrade_all(&mut ctx),
                PackagesAction::Install(name) => crate::packages::install_pkg(&mut ctx, &name),
                PackagesAction::Remove(name) => crate::packages::remove_pkg(&mut ctx, &name),
                PackagesAction::Hold { name, hold } => {
                    crate::packages::toggle_hold_pkg(&mut ctx, &name, hold)
                }
                PackagesAction::ToggleRepo { repo, enable } => {
                    crate::packages::toggle_repo(&mut ctx, &repo, enable)
                }
                PackagesAction::AddRepo(raw) => crate::packages::add_repo(&mut ctx, &raw),
                PackagesAction::RemoveRepo(repo) => crate::packages::remove_repo(&mut ctx, &repo),
                PackagesAction::InstallMany(names) => {
                    let mapped = map_install_names(&ctx.env.os_family, &names);
                    let mut installed = 0usize;
                    let mut errors: Vec<String> = Vec::new();
                    for name in &mapped {
                        match crate::packages::install_pkg(&mut ctx, name) {
                            Ok(_) => installed += 1,
                            Err(e) => errors.push(format!("{}: {}", name, e)),
                        }
                    }
                    if errors.is_empty() {
                        Ok(format!("Installed {} package(s)", installed))
                    } else {
                        Err(anyhow::anyhow!(
                            "Installed {} package(s), {} failed: {}",
                            installed,
                            errors.len(),
                            errors.join("; ")
                        ))
                    }
                }
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_pkg_info(&mut self, name: String) {
        if self.packages.modal_rx.is_some() {
            self.packages.message = Some("A package dialog is already loading".into());
            return;
        }
        let (tx, rx) = channel::<PkgModalResult>();
        self.packages.modal_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::packages::inspect_pkg(&name)
                .map(|text| {
                    (
                        format!("Package {}", name),
                        text.lines().map(str::to_string).collect(),
                    )
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_repo_view(&mut self, repo: crate::packages::RepoEntry) {
        if self.packages.modal_rx.is_some() {
            self.packages.message = Some("A package dialog is already loading".into());
            return;
        }
        let (tx, rx) = channel::<PkgModalResult>();
        self.packages.modal_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::packages::read_repo_file(&repo)
                .map(|text| {
                    let mut lines = vec![
                        format!(
                            "State: {}",
                            if repo.enabled { "enabled" } else { "disabled" }
                        ),
                        format!("Type: {}", repo.kind),
                        format!("Name: {}", repo.name),
                        format!("URL: {}", repo.detail),
                        format!("Source: {}", repo.source),
                        format!(
                            "Protected: {}",
                            if crate::packages::is_protected_repo(&repo) {
                                "yes (system repository)"
                            } else {
                                "no"
                            }
                        ),
                        String::new(),
                    ];
                    lines.extend(text.lines().map(str::to_string));
                    (format!("Repository {}", repo.name), lines)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_pkg_search(&mut self, query: String) {
        if self.packages.modal_rx.is_some() {
            self.packages.message = Some("A package dialog is already loading".into());
            return;
        }
        let (tx, rx) = channel::<PkgModalResult>();
        self.packages.modal_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::packages::search_repos(&query)
                .map(|rows| {
                    let lines = if rows.is_empty() {
                        vec!["No matching packages.".to_string()]
                    } else {
                        rows.iter()
                            .map(|(name, summary)| format!("{}  -  {}", name, summary))
                            .collect()
                    };
                    (format!("Repository search: {}", query), lines)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_kernel_action(&mut self, action: KernelAction) {
        if self.kernel.action_rx.is_some() {
            self.kernel.message = Some("Another kernel action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.kernel.action_rx = Some(rx);
        self.kernel.message = Some("Running kernel action".into());
        std::thread::spawn(move || {
            let res = match action {
                KernelAction::ApplySysctl { key, value } => {
                    crate::kernel::apply_sysctl(&mut ctx, &key, &value)
                }
                KernelAction::ApplySysctlPreset(idx) => {
                    crate::kernel::apply_sysctl_preset(&mut ctx, idx)
                }
                KernelAction::LoadModule(name) => crate::kernel::load_module(&mut ctx, &name),
                KernelAction::TunedProfile(profile) => {
                    crate::kernel::set_tuned_profile(&mut ctx, &profile)
                }
                KernelAction::ToggleBbr(enable) => crate::kernel::toggle_bbr(&mut ctx, enable),
                KernelAction::JournaldLimits { max_use, retention } => {
                    crate::kernel::set_journald_limits(&mut ctx, &max_use, &retention)
                }
                KernelAction::FileLimit(value) => crate::kernel::set_nofile_limit(&mut ctx, &value),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn open_auto_updates_modal(&mut self) {
        let on = |v: &str| {
            if crate::config::is_truthy(v) {
                "on"
            } else {
                "off"
            }
        };
        let spec = format!(
            "{} | reboot {} | {}",
            on(&self.settings.unattended_upgrades),
            on(&self.settings.unattended_auto_reboot),
            self.settings.unattended_reboot_time
        );
        let options = vec![
            (
                "on | reboot off | 03:30".to_string(),
                "on | reboot off | 03:30".to_string(),
                "Updates on, no automatic reboot at 03:30".to_string(),
            ),
            (
                "on | reboot on | 03:30".to_string(),
                "on | reboot on | 03:30".to_string(),
                "Updates on, automatic reboot at 03:30".to_string(),
            ),
            (
                "on | reboot on | 02:00".to_string(),
                "on | reboot on | 02:00".to_string(),
                "Updates on, automatic reboot at 02:00".to_string(),
            ),
            (
                "off | reboot off | 03:30".to_string(),
                "off | reboot off | 03:30".to_string(),
                "Automatic updates off".to_string(),
            ),
        ];
        let mut modal = make_choice_modal(
            "Automatic security updates",
            "updates on/off | reboot on/off | HH:MM",
            "auto-updates",
            &spec,
            options,
            true,
        );
        if let Some(input) = modal.custom_input.as_mut() {
            input.hint = Some("Example: on | reboot off | 03:30".into());
        }
        self.overlay = Some(Overlay::Choice(modal));
    }

    fn open_pkg_install_modal(&mut self) {
        self.overlay = Some(Overlay::Input(InputModal {
            title: "Install package".into(),
            prompt: "Package name (for apt or dnf).".into(),
            input: TextInput::new(""),
            masked: false,
            multiline: false,
            key: "pkg-install".into(),
            env: None,
            default: None,
            hint: None,
        }));
    }

    fn key_packages(&mut self, key: KeyEvent) {
        if (self.packages_sub == 1 || self.packages_sub == 2) && self.packages.filter_editing {
            match key.code {
                KeyCode::Esc => {
                    self.packages.filter.clear();
                    self.packages.filter_editing = false;
                    if self.packages_sub == 1 {
                        self.packages.installed_selected = 0;
                        self.packages.installed_last_selected = None;
                    } else {
                        self.packages.repo_selected = 0;
                        self.packages.repo_last_selected = None;
                    }
                }
                KeyCode::Enter => self.packages.filter_editing = false,
                _ => {
                    let _ = self.packages.filter.handle_key(key);
                    if self.packages_sub == 1 {
                        self.packages.installed_selected = 0;
                        self.packages.installed_last_selected = None;
                    } else {
                        self.packages.repo_selected = 0;
                        self.packages.repo_last_selected = None;
                    }
                }
            }
            return;
        }
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.packages_sub + 1) % 3);
            return;
        }
        if key.code == KeyCode::Char('k') && self.packages_sub != 2 {
            self.overlay = Some(Overlay::Packages(PackagesModal {
                install_on_confirm: true,
                ..PackagesModal::open(&self.settings.packages)
            }));
            return;
        }
        match self.packages_sub {
            0 => {
                let len = self.packages.updates.len();
                if len > 0 {
                    self.packages.update_selected = self.packages.update_selected.min(len - 1);
                } else {
                    self.packages.update_selected = 0;
                }
                match key.code {
                    KeyCode::Up => {
                        self.packages.update_selected =
                            self.packages.update_selected.saturating_sub(1);
                        self.packages.update_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.packages.update_selected =
                                (self.packages.update_selected + 1).min(len - 1);
                            self.packages.update_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.packages.update_selected =
                            self.packages.update_selected.saturating_sub(10);
                        self.packages.update_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.packages.update_selected =
                                (self.packages.update_selected + 10).min(len - 1);
                            self.packages.update_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.packages.update_selected = 0;
                        self.packages.update_last_selected = None;
                    }
                    KeyCode::End => {
                        self.packages.update_selected = len.saturating_sub(1);
                        self.packages.update_last_selected = None;
                    }
                    KeyCode::Char('u') => {
                        if let Some(pkg) = self
                            .packages
                            .updates
                            .get(self.packages.update_selected)
                            .cloned()
                        {
                            self.spawn_packages_action(PackagesAction::Upgrade(pkg.name));
                        }
                    }
                    KeyCode::Char('U') => {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: "Upgrade all packages".into(),
                            lines: vec![
                                "Upgrade every available package?".to_string(),
                                "Long-running on many packages; honors --dry-run and is audited."
                                    .to_string(),
                            ],
                            action: ConfirmAction::PackagesUpgradeAll,
                            scroll: 0,
                        }));
                    }
                    KeyCode::Char('a') => self.open_pkg_install_modal(),
                    KeyCode::Char('s') => {
                        self.overlay = Some(Overlay::Input(InputModal {
                            title: "Search repositories".into(),
                            prompt: "Package name or keyword.".into(),
                            input: TextInput::new(""),
                            masked: false,
                            multiline: false,
                            key: "pkg-search".into(),
                            env: None,
                            default: None,
                            hint: None,
                        }));
                    }
                    KeyCode::Char('v') => {
                        if let Some(pkg) = self.packages.updates.get(self.packages.update_selected)
                        {
                            self.spawn_pkg_info(pkg.name.clone());
                        }
                    }
                    KeyCode::Char('A') => self.open_auto_updates_modal(),
                    KeyCode::Char('E') if self.env.supports_epel() => {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: "Enable EPEL".into(),
                            lines: vec![
                                "Install and enable the EPEL repository for extra packages?"
                                    .to_string(),
                                "Honors --dry-run and is recorded in the audit trail.".to_string(),
                            ],
                            action: ConfirmAction::EnableEpel,
                            scroll: 0,
                        }));
                    }
                    KeyCode::Char('r') => self.spawn_packages_action(PackagesAction::RefreshCache),
                    _ => {}
                }
            }
            1 => {
                let len = self.installed_rows().len();
                if len > 0 {
                    self.packages.installed_selected =
                        self.packages.installed_selected.min(len - 1);
                } else {
                    self.packages.installed_selected = 0;
                }
                match key.code {
                    KeyCode::Up => {
                        self.packages.installed_selected =
                            self.packages.installed_selected.saturating_sub(1);
                        self.packages.installed_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.packages.installed_selected =
                                (self.packages.installed_selected + 1).min(len - 1);
                            self.packages.installed_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.packages.installed_selected =
                            self.packages.installed_selected.saturating_sub(10);
                        self.packages.installed_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.packages.installed_selected =
                                (self.packages.installed_selected + 10).min(len - 1);
                            self.packages.installed_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.packages.installed_selected = 0;
                        self.packages.installed_last_selected = None;
                    }
                    KeyCode::End => {
                        self.packages.installed_selected = len.saturating_sub(1);
                        self.packages.installed_last_selected = None;
                    }
                    KeyCode::Char('/') => {
                        self.packages.filter_editing = true;
                        self.packages.installed_selected = 0;
                        self.packages.installed_last_selected = None;
                    }
                    KeyCode::Char('a') => self.open_pkg_install_modal(),
                    KeyCode::Char('h') => {
                        if let Some(pkg) = self
                            .installed_rows()
                            .get(self.packages.installed_selected)
                            .cloned()
                        {
                            self.spawn_packages_action(PackagesAction::Hold {
                                name: pkg.name,
                                hold: !pkg.held,
                            });
                        }
                    }
                    KeyCode::Char('v') => {
                        if let Some(pkg) = self
                            .installed_rows()
                            .get(self.packages.installed_selected)
                            .cloned()
                        {
                            self.spawn_pkg_info(pkg.name);
                        }
                    }
                    KeyCode::Char('s') => {
                        self.overlay = Some(Overlay::Input(InputModal {
                            title: "Search repositories".into(),
                            prompt: "Package name or keyword.".into(),
                            input: TextInput::new(""),
                            masked: false,
                            multiline: false,
                            key: "pkg-search".into(),
                            env: None,
                            default: None,
                            hint: None,
                        }));
                    }
                    KeyCode::Char('x') => {
                        if let Some(pkg) = self
                            .installed_rows()
                            .get(self.packages.installed_selected)
                            .cloned()
                        {
                            if !crate::packages::critical_package_removal_allowed(&pkg.name) {
                                let msg =
                                    format!("Refusing to remove critical package '{}'", pkg.name);
                                self.packages.message = Some(msg.clone());
                                self.set_status(msg, StatusKind::Warn);
                            } else {
                                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                    title: format!("Remove package {}", pkg.name),
                                    lines: vec![
                                        format!("Remove {} ({})?", pkg.name, pkg.version),
                                        "This honors --dry-run and is recorded in the audit trail."
                                            .to_string(),
                                    ],
                                    action: ConfirmAction::PackagesRemove { name: pkg.name },
                                    scroll: 0,
                                }));
                            }
                        }
                    }
                    KeyCode::Char('A') => self.open_auto_updates_modal(),
                    KeyCode::Char('E') if self.env.supports_epel() => {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: "Enable EPEL".into(),
                            lines: vec![
                                "Install and enable the EPEL repository for extra packages?"
                                    .to_string(),
                                "Honors --dry-run and is recorded in the audit trail.".to_string(),
                            ],
                            action: ConfirmAction::EnableEpel,
                            scroll: 0,
                        }));
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "pkg_installed",
                            self.packages.installed_rx.is_some(),
                            Self::refresh_packages_installed,
                        );
                    }
                    _ => {}
                }
            }
            _ => {
                let len = self.repo_rows().len();
                if len > 0 {
                    self.packages.repo_selected = self.packages.repo_selected.min(len - 1);
                } else {
                    self.packages.repo_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.packages.repo_selected = self.packages.repo_selected.saturating_sub(1);
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.packages.repo_selected =
                                (self.packages.repo_selected + 1).min(len - 1);
                            self.packages.repo_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.packages.repo_selected =
                            self.packages.repo_selected.saturating_sub(10);
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.packages.repo_selected =
                                (self.packages.repo_selected + 10).min(len - 1);
                            self.packages.repo_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.packages.repo_selected = 0;
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::End => {
                        self.packages.repo_selected = len.saturating_sub(1);
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::Char('/') => {
                        self.packages.filter_editing = true;
                        self.packages.repo_selected = 0;
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::Char('t') | KeyCode::Char(' ') => {
                        if let Some(repo) =
                            self.repo_rows().get(self.packages.repo_selected).cloned()
                        {
                            let enable = !repo.enabled;
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: format!(
                                    "{} repository {}",
                                    if enable { "Enable" } else { "Disable" },
                                    repo.name
                                ),
                                lines: vec![
                                    format!(
                                        "{} {}?",
                                        if enable { "Enable" } else { "Disable" },
                                        repo.name
                                    ),
                                    format!("Source: {}", repo.source),
                                    "Honors --dry-run and is recorded in the audit trail."
                                        .to_string(),
                                ],
                                action: ConfirmAction::RepoToggle {
                                    idx: self.packages.repo_selected,
                                    enable,
                                },
                                scroll: 0,
                            }));
                        }
                    }
                    KeyCode::Char('v') | KeyCode::Enter => {
                        if let Some(repo) =
                            self.repo_rows().get(self.packages.repo_selected).cloned()
                        {
                            self.spawn_repo_view(repo);
                        }
                    }
                    KeyCode::Char('a') => {
                        let dnf = self.env.pkg_mgr == "dnf";
                        self.overlay = Some(Overlay::Input(InputModal {
                            title: "Add repository".into(),
                            prompt: if dnf {
                                "<id> | <baseurl> [| <name>] or https://host/file.repo".to_string()
                            } else {
                                "<filename> | deb https://host/suite suite main".to_string()
                            },
                            input: TextInput::new(""),
                            masked: false,
                            multiline: false,
                            key: "pkg-repo-add".into(),
                            env: None,
                            default: None,
                            hint: Some(if dnf {
                                "Example: myrepo | https://repo.example.com/rpm | My Repo"
                                    .to_string()
                            } else {
                                "Example: myrepo | deb https://deb.example.com/debian bookworm main"
                                    .to_string()
                            }),
                        }));
                    }
                    KeyCode::Char('x') => {
                        if let Some(repo) =
                            self.repo_rows().get(self.packages.repo_selected).cloned()
                        {
                            if crate::packages::is_protected_repo(&repo) {
                                let msg =
                                    format!("'{}' is a protected system repository", repo.name);
                                self.packages.message = Some(msg.clone());
                                self.set_status(msg, StatusKind::Warn);
                            } else {
                                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                    title: format!("Remove repository {}", repo.name),
                                    lines: vec![
                                        format!("Remove {}?", repo.name),
                                        format!("Source: {}", repo.source),
                                        "The drop-in stanza or file is removed. Honors --dry-run."
                                            .to_string(),
                                    ],
                                    action: ConfirmAction::RepoRemove {
                                        idx: self.packages.repo_selected,
                                    },
                                    scroll: 0,
                                }));
                            }
                        }
                    }
                    KeyCode::Char('o') => {
                        self.packages.repo_sort_col = (self.packages.repo_sort_col + 1) % 4;
                        self.packages.repo_selected = 0;
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::Char('O') => {
                        self.packages.repo_sort_dir = self.packages.repo_sort_dir.toggle();
                        self.packages.repo_last_selected = None;
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "pkg_repos",
                            self.packages.repos_rx.is_some(),
                            Self::refresh_packages_repos,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn kernel_tuned_missing(&self) -> bool {
        let Some(snapshot) = self.kernel.limits.as_ref() else {
            return true;
        };
        if snapshot.tuned_installed {
            return false;
        }
        let tuned = snapshot.tuned.trim();
        tuned.is_empty()
            || tuned.to_ascii_lowercase().contains("not installed")
            || tuned.eq_ignore_ascii_case("none")
    }

    fn kernel_active_tuned_profile(&self) -> String {
        let raw = self
            .kernel
            .limits
            .as_ref()
            .map(|l| l.tuned.as_str())
            .unwrap_or("")
            .trim();
        if raw
            .to_ascii_lowercase()
            .starts_with("current active profile")
        {
            if let Some((_, rest)) = raw.split_once(':') {
                return rest.trim().to_string();
            }
        }
        raw.to_string()
    }

    fn open_kernel_tuned_profile_choice(&mut self, confirm_if_missing: bool) {
        if confirm_if_missing && self.kernel_tuned_missing() {
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: "Install tuned".into(),
                lines: vec![
                    "Install tuned and enable its service?".to_string(),
                    "Honors --dry-run and is recorded in the audit trail.".to_string(),
                ],
                action: ConfirmAction::TunedInstall,
                scroll: 0,
            }));
            return;
        }
        let current = self.kernel_active_tuned_profile();
        let mut available = self
            .kernel
            .limits
            .as_ref()
            .map(|snapshot| snapshot.tuned_available.clone())
            .unwrap_or_default();
        if available.is_empty() {
            available = [
                "virtual-guest",
                "throughput-performance",
                "balanced",
                "powersave",
                "network-latency",
            ]
            .iter()
            .map(|profile| (*profile).to_string())
            .collect();
        }
        if !current.trim().is_empty()
            && !available
                .iter()
                .any(|profile| profile.eq_ignore_ascii_case(current.trim()))
        {
            available.insert(0, current.trim().to_string());
        }
        let values: Vec<&str> = available.iter().map(String::as_str).collect();
        self.overlay = Some(Overlay::Choice(simple_choice_modal(
            "Tuned profile",
            "Profile name to activate (available profiles from tuned-adm list).",
            "kernel-tuned-profile",
            &current,
            &values,
            true,
        )));
    }

    fn open_kernel_sysctl_presets(&mut self) {
        let options: Vec<(String, String, String)> = crate::kernel::SYSCTL_PRESETS
            .iter()
            .enumerate()
            .map(|(idx, preset)| {
                let pairs = preset
                    .values
                    .iter()
                    .map(|(key, value)| format!("{}={}", key, value))
                    .collect::<Vec<_>>()
                    .join(", ");
                (
                    idx.to_string(),
                    preset.title.to_string(),
                    format!("{}: {}", preset.desc, pairs),
                )
            })
            .collect();
        self.overlay = Some(Overlay::Choice(make_choice_modal(
            "Sysctl presets",
            "Apply a curated sysctl preset live and persist every key.",
            "sysctl-preset",
            "",
            options,
            false,
        )));
    }

    fn open_kernel_journald_choice(&mut self) {
        let current = self
            .kernel
            .limits
            .as_ref()
            .map(|snapshot| {
                let max_use = if snapshot.journald_max_use.trim().is_empty() {
                    "200M"
                } else {
                    snapshot.journald_max_use.trim()
                };
                let retention = if snapshot.journald_max_retention.trim().is_empty() {
                    "2weeks"
                } else {
                    snapshot.journald_max_retention.trim()
                };
                format!("{} | {}", max_use, retention)
            })
            .unwrap_or_else(|| "200M | 2weeks".to_string());
        self.overlay = Some(Overlay::Choice(simple_choice_modal(
            "Journald limits",
            "SystemMaxUse | MaxRetentionSec (e.g. 200M | 2weeks).",
            "kernel-journald",
            &current,
            &[
                "100M | 1week",
                "200M | 2weeks",
                "500M | 1month",
                "1G | 1month",
                "2G | 3months",
            ],
            true,
        )));
    }

    fn open_kernel_nofile_choice(&mut self) {
        let current = self
            .kernel
            .limits
            .as_ref()
            .map(|snapshot| snapshot.nofile_system.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "65535".to_string());
        self.overlay = Some(Overlay::Choice(simple_choice_modal(
            "File limits",
            "DefaultLimitNOFILE value (e.g. 65535).",
            "kernel-nofile",
            &current,
            &["65535", "131072", "262144", "524288", "1048576"],
            true,
        )));
    }

    fn activate_kernel_limit_row(&mut self, idx: usize) {
        match idx {
            0 => {
                let bbr_on = self
                    .kernel
                    .limits
                    .as_ref()
                    .map(|l| l.bbr_active)
                    .unwrap_or(false);
                self.spawn_kernel_action(KernelAction::ToggleBbr(!bbr_on));
            }
            1 => self.open_kernel_tuned_profile_choice(true),
            2 => self.open_kernel_journald_choice(),
            3 => self.open_kernel_nofile_choice(),
            _ => {}
        }
    }

    fn key_kernel(&mut self, key: KeyEvent) {
        if (self.kernel_sub == 0 || self.kernel_sub == 1) && self.kernel.filter_editing {
            match key.code {
                KeyCode::Esc => {
                    self.kernel.filter.clear();
                    self.kernel.filter_editing = false;
                    if self.kernel_sub == 0 {
                        self.kernel.sysctl_selected = 0;
                        self.kernel.sysctl_last_selected = None;
                    } else {
                        self.kernel.modules_selected = 0;
                        self.kernel.modules_last_selected = None;
                    }
                }
                KeyCode::Enter => self.kernel.filter_editing = false,
                _ => {
                    let _ = self.kernel.filter.handle_key(key);
                    if self.kernel_sub == 0 {
                        self.kernel.sysctl_selected = 0;
                        self.kernel.sysctl_last_selected = None;
                    } else {
                        self.kernel.modules_selected = 0;
                        self.kernel.modules_last_selected = None;
                    }
                }
            }
            return;
        }
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.kernel_sub + 1) % 3);
            return;
        }
        match self.kernel_sub {
            0 => {
                let rows = self.sysctl_rows();
                let len = rows.len();
                if len > 0 {
                    self.kernel.sysctl_selected = self.kernel.sysctl_selected.min(len - 1);
                } else {
                    self.kernel.sysctl_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.kernel.sysctl_selected = self.kernel.sysctl_selected.saturating_sub(1);
                        self.kernel.sysctl_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.kernel.sysctl_selected =
                                (self.kernel.sysctl_selected + 1).min(len - 1);
                            self.kernel.sysctl_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.kernel.sysctl_selected =
                            self.kernel.sysctl_selected.saturating_sub(10);
                        self.kernel.sysctl_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.kernel.sysctl_selected =
                                (self.kernel.sysctl_selected + 10).min(len - 1);
                            self.kernel.sysctl_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.kernel.sysctl_selected = 0;
                        self.kernel.sysctl_last_selected = None;
                    }
                    KeyCode::End => {
                        self.kernel.sysctl_selected = len.saturating_sub(1);
                        self.kernel.sysctl_last_selected = None;
                    }
                    KeyCode::Char('/') => {
                        self.kernel.filter_editing = true;
                        self.kernel.sysctl_selected = 0;
                        self.kernel.sysctl_last_selected = None;
                    }
                    KeyCode::Enter => {
                        if let Some(row) = rows.get(self.kernel.sysctl_selected).cloned() {
                            let title = format!("Sysctl {}", row.key);
                            let mut prompt = String::new();
                            if !row.desc.trim().is_empty() {
                                prompt.push_str(row.desc.trim());
                            }
                            if !row.default_val.trim().is_empty() {
                                prompt.push_str(&format!(" | default: {}", row.default_val.trim()));
                            }
                            if !row.recommended.trim().is_empty() {
                                prompt.push_str(&format!(
                                    " | recommended: {}",
                                    row.recommended.trim()
                                ));
                            }
                            if !row.tuned_owner.trim().is_empty() {
                                prompt.push_str(&format!(
                                    " | tuned owner: {}",
                                    row.tuned_owner.trim()
                                ));
                            }
                            if row.has_tuned_conflict() {
                                prompt.push_str(" | conflict: tuned also sets this key");
                            }
                            if !row.desc.trim().is_empty() {
                                prompt.push_str(" -> 99-temper-kernel.conf");
                            } else {
                                if !prompt.is_empty() {
                                    prompt.push_str(". ");
                                }
                                prompt.push_str(
                                    "New value (applied live with sysctl -w and persisted).",
                                );
                            }
                            let target = format!("sysctl-edit:{}", row.key);
                            let suffix = row.key.rsplit('.').next().unwrap_or(row.key.as_str());
                            let plain = |values: &[&str]| -> Vec<(String, String, String)> {
                                values
                                    .iter()
                                    .map(|v| ((*v).to_string(), (*v).to_string(), String::new()))
                                    .collect()
                            };
                            let closed =
                                |entries: &[(&str, &str, &str)]| -> Vec<(String, String, String)> {
                                    entries
                                        .iter()
                                        .map(|(v, l, d)| {
                                            ((*v).to_string(), (*l).to_string(), (*d).to_string())
                                        })
                                        .collect()
                                };
                            type ChoiceSpec = (Vec<(String, String, String)>, bool);
                            let choices: Option<ChoiceSpec> = match suffix {
                                "tcp_congestion_control" => {
                                    Some((plain(&["bbr", "cubic", "reno", "htcp"]), true))
                                }
                                "default_qdisc" => {
                                    Some((plain(&["fq", "fq_codel", "cake", "pfifo_fast"]), true))
                                }
                                "tcp_fastopen" => Some((
                                    closed(&[
                                        ("3", "3", "Client + server (recommended)"),
                                        ("1", "1", "Client only"),
                                        ("2", "2", "Server only"),
                                        ("0", "0", "Disabled"),
                                    ]),
                                    false,
                                )),
                                "tcp_tw_reuse" => Some((
                                    closed(&[
                                        ("2", "2", "Loopback only (Linux 4.12+ default)"),
                                        ("1", "1", "Enabled for all connections"),
                                        ("0", "0", "Disabled"),
                                    ]),
                                    false,
                                )),
                                "tcp_syncookies" => Some((
                                    closed(&[
                                        ("1", "1", "Protect against SYN floods (recommended)"),
                                        ("0", "0", "Disabled"),
                                    ]),
                                    false,
                                )),
                                "ip_forward" => Some((
                                    closed(&[
                                        ("1", "1", "Forward packets (required for VPN/containers)"),
                                        ("0", "0", "Disabled (default for standalone host)"),
                                    ]),
                                    false,
                                )),
                                "rp_filter" => Some((
                                    closed(&[
                                        ("2", "2", "Loose reverse-path filter (recommended)"),
                                        ("1", "1", "Strict reverse-path filter"),
                                        ("0", "0", "Disabled"),
                                    ]),
                                    false,
                                )),
                                "swappiness" => {
                                    Some((plain(&["100", "60", "10", "20", "180"]), true))
                                }
                                _ => None,
                            };
                            if let Some((options, allow_custom)) = choices {
                                self.overlay = Some(Overlay::Choice(make_choice_modal(
                                    &title,
                                    &prompt,
                                    &target,
                                    &row.value,
                                    options,
                                    allow_custom,
                                )));
                            } else {
                                self.overlay = Some(Overlay::Input(InputModal {
                                    title,
                                    prompt,
                                    input: TextInput::new(row.value),
                                    masked: false,
                                    multiline: false,
                                    key: target,
                                    env: None,
                                    default: None,
                                    hint: None,
                                }));
                            }
                        }
                    }
                    KeyCode::Char('a') => {
                        self.overlay = Some(Overlay::Input(InputModal {
                            title: "Add sysctl key".into(),
                            prompt: "key=value".into(),
                            input: TextInput::new(""),
                            masked: false,
                            multiline: false,
                            key: "sysctl-add".into(),
                            env: None,
                            default: None,
                            hint: None,
                        }));
                    }
                    KeyCode::Char('P') => self.open_kernel_sysctl_presets(),
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "kernel_sysctl",
                            self.kernel.sysctl_rx.is_some(),
                            Self::refresh_kernel_sysctl,
                        );
                    }
                    _ => {}
                }
            }
            1 => {
                let rows = self.module_rows();
                let len = rows.len();
                if len > 0 {
                    self.kernel.modules_selected = self.kernel.modules_selected.min(len - 1);
                } else {
                    self.kernel.modules_selected = 0;
                }
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.kernel.modules_selected =
                            self.kernel.modules_selected.saturating_sub(1);
                        self.kernel.modules_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 {
                            self.kernel.modules_selected =
                                (self.kernel.modules_selected + 1).min(len - 1);
                            self.kernel.modules_last_selected = None;
                        }
                    }
                    KeyCode::PageUp => {
                        self.kernel.modules_selected =
                            self.kernel.modules_selected.saturating_sub(10);
                        self.kernel.modules_last_selected = None;
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            self.kernel.modules_selected =
                                (self.kernel.modules_selected + 10).min(len - 1);
                            self.kernel.modules_last_selected = None;
                        }
                    }
                    KeyCode::Home => {
                        self.kernel.modules_selected = 0;
                        self.kernel.modules_last_selected = None;
                    }
                    KeyCode::End => {
                        self.kernel.modules_selected = len.saturating_sub(1);
                        self.kernel.modules_last_selected = None;
                    }
                    KeyCode::Char('/') => {
                        self.kernel.filter_editing = true;
                        self.kernel.modules_selected = 0;
                        self.kernel.modules_last_selected = None;
                    }
                    KeyCode::Char('l') => {
                        self.overlay = Some(Overlay::Choice(simple_choice_modal(
                            "Load kernel module",
                            "Module name for modprobe.",
                            "kernel-module-load",
                            "",
                            &[
                                "tcp_bbr",
                                "wireguard",
                                "overlay",
                                "br_netfilter",
                                "nf_conntrack",
                                "tun",
                                "zram",
                                "veth",
                            ],
                            true,
                        )));
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "kernel_modules",
                            self.kernel.modules_rx.is_some(),
                            Self::refresh_kernel_modules,
                        );
                    }
                    _ => {}
                }
            }
            _ => {
                self.kernel.limits_selected = self.kernel.limits_selected.min(3);
                match key.code {
                    KeyCode::Char('I') => {
                        if self.kernel_tuned_missing() {
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: "Install tuned".into(),
                                lines: vec![
                                    "Install tuned and enable its service?".to_string(),
                                    "Honors --dry-run and is recorded in the audit trail."
                                        .to_string(),
                                ],
                                action: ConfirmAction::TunedInstall,
                                scroll: 0,
                            }));
                        }
                    }
                    KeyCode::Char('p') => self.open_kernel_tuned_profile_choice(false),
                    KeyCode::Char('b') => {
                        let bbr_on = self
                            .kernel
                            .limits
                            .as_ref()
                            .map(|l| l.bbr_active)
                            .unwrap_or(false);
                        self.spawn_kernel_action(KernelAction::ToggleBbr(!bbr_on));
                    }
                    KeyCode::Char('J') => self.open_kernel_journald_choice(),
                    KeyCode::Char('l') => self.open_kernel_nofile_choice(),
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.kernel.limits_selected = self.kernel.limits_selected.saturating_sub(1);
                        self.kernel.limits_last_selected = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.kernel.limits_selected = (self.kernel.limits_selected + 1).min(3);
                        self.kernel.limits_last_selected = None;
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        self.activate_kernel_limit_row(self.kernel.limits_selected);
                    }
                    KeyCode::PageUp => {
                        self.kernel.limits_scroll = self.scroll_clamped(
                            self.kernel.limits_scroll,
                            -10,
                            ScrollArea::KernelLimits,
                        );
                    }
                    KeyCode::PageDown => {
                        self.kernel.limits_scroll = self.scroll_clamped(
                            self.kernel.limits_scroll,
                            10,
                            ScrollArea::KernelLimits,
                        );
                    }
                    KeyCode::Home => self.kernel.limits_scroll = 0,
                    KeyCode::End => {
                        self.kernel.limits_scroll = self.scroll_clamped(
                            self.kernel.limits_scroll,
                            100_000,
                            ScrollArea::KernelLimits,
                        );
                    }
                    KeyCode::Char('r') => {
                        self.refresh_single(
                            "kernel_limits",
                            self.kernel.limits_rx.is_some(),
                            Self::refresh_kernel_limits,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn refresh_storage(&mut self) {
        if self.storage.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::storage::StorageSnapshot>();
        self.storage.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::storage::collect_snapshot());
        });
    }

    fn refresh_routes(&mut self) {
        if self.network.routes_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::netcfg::RouteRow>>();
        self.network.routes_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::netcfg::collect_routes());
        });
    }

    fn refresh_arp(&mut self) {
        if self.network.arp_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::netcfg::ArpRow>>();
        self.network.arp_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::netcfg::collect_arp());
        });
    }

    fn spawn_net_action(&mut self, action: NetAction) {
        if self.network.net_action_rx.is_some() {
            self.network.message = Some("Another network action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.network.net_action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = match action {
                NetAction::Link { iface, up } => {
                    crate::netcfg::set_link_state(&mut ctx, &iface, up)
                }
                NetAction::AddIp { iface, cidr } => crate::netcfg::add_ip(&mut ctx, &iface, &cidr),
                NetAction::DelIp { iface, cidr } => crate::netcfg::del_ip(&mut ctx, &iface, &cidr),
                NetAction::AddRoute { spec } => crate::netcfg::add_route(&mut ctx, &spec),
                NetAction::DelRoute { route } => crate::netcfg::del_route(&mut ctx, &route),
                NetAction::ArpFlush => crate::netcfg::flush_stale_arp(&mut ctx),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_storage_action(&mut self, action: StorageAction) {
        if self.storage.action_rx.is_some() {
            self.storage.message = Some("Another storage action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.storage.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = match action {
                StorageAction::Mount(target) => crate::storage::mount_target(&mut ctx, &target),
                StorageAction::Umount(target) => crate::storage::umount_target(&mut ctx, &target),
                StorageAction::AddFstab(line) => crate::storage::add_fstab_entry(&mut ctx, &line),
                StorageAction::CreateSwap(path, mb) => {
                    crate::storage::create_swapfile(&mut ctx, &path, mb)
                }
                StorageAction::SwapToggle(path, enable) => {
                    crate::storage::toggle_swap(&mut ctx, &path, enable)
                }
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn refresh_dns_snapshot(&mut self) {
        if self.dns_hosts.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<DnsHostsLoaded>();
        self.dns_hosts.rx = Some(rx);
        std::thread::spawn(move || {
            let snapshot = crate::dns::collect_snapshot();
            let text = std::fs::read_to_string("/etc/hosts").unwrap_or_default();
            let entries = crate::quick::parse_hosts(&text)
                .into_iter()
                .enumerate()
                .filter_map(|(idx, line)| match line {
                    crate::quick::HostsLine::Entry(entry) => Some((idx, entry)),
                    _ => None,
                })
                .collect();
            let _ = tx.send(DnsHostsLoaded { snapshot, entries });
        });
    }

    pub fn dns_resolved_active(&self) -> bool {
        self.dns_hosts
            .snapshot
            .as_ref()
            .map(|s| s.resolved_active)
            .unwrap_or(true)
    }

    fn refresh_dns_hosts(&mut self) {
        // All file reads and `resolvectl` invocations happen on the worker
        // thread; the UI thread only drains the result in `poll_background`.
        self.refresh_dns_snapshot();
    }

    fn refresh_proxy_view(&mut self) {
        self.proxy_view.detected =
            crate::modules::proxy::detect_active_proxy_url().unwrap_or_default();
    }

    fn refresh_triage(&mut self) {
        if self.triage.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::triage::TriageReport>();
        self.triage.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::triage::collect_report());
        });
    }

    fn refresh_sec_audit(&mut self) {
        if self.secaudit.rx.is_some() {
            return;
        }
        let settings = self.settings.clone();
        let (tx, rx) = channel::<crate::secaudit::SecurityAuditReport>();
        self.secaudit.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::secaudit::run_audit(&settings));
        });
    }

    fn refresh_ssl(&mut self) {
        self.refresh_certbot_status();
        if self.ssl_view.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::ssl::CertInfo>>();
        self.ssl_view.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::ssl::discover_certificates());
        });
    }

    fn refresh_certbot_status(&mut self) {
        if self.ssl_view.certbot_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::ssl::CertbotStatus>();
        self.ssl_view.certbot_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::ssl::collect_certbot_status());
        });
    }

    fn spawn_certbot_action(&mut self, action: CertbotAction) {
        if self.ssl_view.action_rx.is_some() {
            self.ssl_view.message = Some("Another certificate action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.ssl_view.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = match action {
                CertbotAction::Issue {
                    domains,
                    email,
                    mode,
                } => crate::ssl::certbot_issue(&mut ctx, &domains, &email, &mode),
                CertbotAction::Renew => crate::ssl::certbot_renew(&mut ctx),
                CertbotAction::Delete(name) => crate::ssl::certbot_delete(&mut ctx, &name),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn refresh_vpn(&mut self) {
        if self.vpn.rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<crate::vpn::VpnSnapshot>();
        self.vpn.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::vpn::collect_snapshot());
        });
    }

    pub fn vpn_interface_rows(&self) -> Vec<VpnIfaceRow> {
        let Some(snap) = self.vpn.snapshot.as_ref() else {
            return Vec::new();
        };
        let mut names: Vec<String> = snap.configs.iter().map(|c| c.name.clone()).collect();
        for iface in &snap.wg {
            if !names.contains(&iface.name) {
                names.push(iface.name.clone());
            }
        }
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let cfg = snap.configs.iter().find(|c| c.name == name);
                let live = snap.wg.iter().find(|i| i.name == name);
                let up = live.is_some();
                let address = cfg
                    .map(|c| c.address.clone())
                    .filter(|a| !a.is_empty())
                    .unwrap_or_else(|| "-".to_string());
                let port = cfg
                    .map(|c| c.listen_port.clone())
                    .filter(|p| !p.is_empty())
                    .or_else(|| live.map(|l| l.listen_port.to_string()))
                    .unwrap_or_else(|| "-".to_string());
                let peers = live
                    .map(|l| l.peers.len())
                    .or_else(|| cfg.map(|c| c.peers.len()))
                    .unwrap_or(0);
                let boot = snap.boot_enabled.get(&name).copied().unwrap_or(false);
                let (rx, tx) = live
                    .map(|l| {
                        l.peers.iter().fold((0u64, 0u64), |acc, p| {
                            (acc.0 + p.rx_bytes, acc.1 + p.tx_bytes)
                        })
                    })
                    .unwrap_or((0, 0));
                (name, up, address, port, peers, boot, rx, tx)
            })
            .collect()
    }

    #[allow(dead_code)]
    pub fn vpn_peers(&self) -> Vec<(String, crate::vpn::WgPeer)> {
        self.vpn
            .snapshot
            .as_ref()
            .map(|s| {
                s.wg.iter()
                    .flat_map(|iface| {
                        iface
                            .peers
                            .iter()
                            .map(move |peer| (iface.name.clone(), peer.clone()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Config peers and live-only peers, unified so every view and key handler
    /// addresses the same row list.
    pub fn vpn_peer_rows(
        &self,
    ) -> Vec<(String, crate::vpn::WgPeerConfig, Option<crate::vpn::WgPeer>)> {
        let mut rows: Vec<(String, crate::vpn::WgPeerConfig, Option<crate::vpn::WgPeer>)> =
            Vec::new();
        let Some(snap) = self.vpn.snapshot.as_ref() else {
            return rows;
        };
        for cfg in &snap.configs {
            for peer in &cfg.peers {
                let live = snap
                    .wg
                    .iter()
                    .flat_map(|iface| iface.peers.iter())
                    .find(|p| p.public_key == peer.public_key)
                    .cloned();
                rows.push((cfg.name.clone(), peer.clone(), live));
            }
        }
        for iface in &snap.wg {
            for peer in &iface.peers {
                if rows
                    .iter()
                    .any(|(_, cfg, _)| cfg.public_key == peer.public_key)
                {
                    continue;
                }
                rows.push((
                    iface.name.clone(),
                    crate::vpn::WgPeerConfig {
                        public_key: peer.public_key.clone(),
                        allowed_ips: peer.allowed_ips.clone(),
                        endpoint: peer.endpoint.clone(),
                        persistent_keepalive: peer.persistent_keepalive.clone(),
                        ..Default::default()
                    },
                    Some(peer.clone()),
                ));
            }
        }
        rows
    }

    fn vpn_interface_config(&self, iface: &str) -> Option<crate::vpn::WgInterfaceConfig> {
        self.vpn
            .snapshot
            .as_ref()
            .and_then(|s| s.configs.iter().find(|c| c.name == iface).cloned())
    }

    fn vpn_interfaces_list(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        if let Some(snap) = self.vpn.snapshot.as_ref() {
            for cfg in &snap.configs {
                if !names.contains(&cfg.name) {
                    names.push(cfg.name.clone());
                }
            }
            for iface in &snap.wg {
                if !names.contains(&iface.name) {
                    names.push(iface.name.clone());
                }
            }
        }
        names.sort();
        if names.is_empty() {
            names.push("wg0".into());
        }
        names
    }

    fn spawn_wg_peer_op(
        &mut self,
        add: bool,
        iface: String,
        pubkey: String,
        allowed: String,
        endpoint: Option<String>,
    ) {
        if self.vpn.action_rx.is_some() {
            self.vpn.message = Some("Another VPN action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = if add {
                crate::vpn::wg_add_peer(&mut ctx, &iface, &pubkey, &allowed, endpoint.as_deref())
            } else {
                crate::vpn::wg_remove_peer(&mut ctx, &iface, &pubkey)
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_iface_op(&mut self, iface: String, up: bool) {
        if self.vpn.action_rx.is_some() {
            self.vpn.message = Some("Another VPN action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::vpn::wg_set_iface(&mut ctx, &iface, up).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_save_iface(
        &mut self,
        cfg: crate::vpn::WgInterfaceConfig,
        start_now: bool,
        enable_boot: bool,
    ) {
        if self.vpn.action_rx.is_some() {
            self.set_status("Another VPN action is still running", StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::vpn::wg_save_interface_config(&mut ctx, &cfg, start_now, enable_boot)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_delete_iface(&mut self, iface: String) {
        if self.vpn.action_rx.is_some() {
            self.vpn.message = Some("Another VPN action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::vpn::wg_delete_interface(&mut ctx, &iface).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_toggle_boot(&mut self, iface: String, enable: bool) {
        if self.vpn.action_rx.is_some() {
            self.vpn.message = Some("Another VPN action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res =
                crate::vpn::wg_toggle_boot(&mut ctx, &iface, enable).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_upsert_peer(
        &mut self,
        iface: String,
        original_pubkey: Option<String>,
        peer: crate::vpn::WgPeerConfig,
    ) {
        if self.vpn.action_rx.is_some() {
            self.set_status("Another VPN action is still running", StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res =
                crate::vpn::wg_upsert_peer(&mut ctx, &iface, original_pubkey.as_deref(), &peer)
                    .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_genkey(&mut self) {
        if self.vpn.gen_rx.is_some() {
            self.vpn.message = Some("Key generation is already running".into());
            return;
        }
        let (tx, rx) = channel::<Result<(String, String), String>>();
        self.vpn.gen_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::vpn::wg_generate_keypair().map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_wg_genpsk(&mut self) {
        if self.vpn.psk_rx.is_some() {
            self.vpn.message = Some("Preshared key generation is already running".into());
            return;
        }
        let (tx, rx) = channel::<Result<String, String>>();
        self.vpn.psk_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::vpn::wg_gen_psk().map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn open_wg_interface_wizard(&mut self, modal: WgInterfaceWizardModal) {
        self.vpn.message = None;
        self.overlay = Some(Overlay::WgInterfaceWizard(modal));
    }

    fn open_wg_peer_wizard(&mut self, editing: Option<(String, crate::vpn::WgPeerConfig)>) {
        let interfaces = self.vpn_interfaces_list();
        let mut modal = WgPeerWizardModal {
            interfaces,
            ..Default::default()
        };
        if let Some((iface, peer)) = editing {
            if let Some(pos) = modal.interfaces.iter().position(|i| *i == iface) {
                modal.iface_idx = pos;
            }
            modal.name = peer.name;
            modal.public_key = peer.public_key.clone();
            modal.preshared_key = peer.preshared_key;
            modal.allowed_ips = peer.allowed_ips;
            modal.endpoint = peer.endpoint;
            modal.persistent_keepalive = peer.persistent_keepalive;
            modal.original_pubkey = Some(peer.public_key);
        } else if let Some((iface, _, _)) =
            self.vpn_peer_rows().get(self.vpn.selected_peer).cloned()
        {
            if let Some(pos) = modal.interfaces.iter().position(|i| *i == iface) {
                modal.iface_idx = pos;
            }
        }
        self.vpn.generated_client_privkey = None;
        self.vpn.message = None;
        self.overlay = Some(Overlay::WgPeerWizard(modal));
    }

    fn open_wg_redacted_view(&mut self, iface: &str) {
        let Some(cfg) = self.vpn_interface_config(iface) else {
            self.set_status(
                format!("No saved WireGuard configuration for {}", iface),
                StatusKind::Warn,
            );
            return;
        };
        let text = crate::vpn::render_wg_config_redacted(&cfg);
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("WireGuard {} (redacted)", cfg.name),
            lines: text.lines().map(str::to_string).collect(),
            action: ConfirmAction::Noop,
            scroll: 0,
        }));
    }

    fn open_wg_client_config(&mut self, row_idx: usize) {
        let Some((iface_name, peer, _live)) = self.vpn_peer_rows().get(row_idx).cloned() else {
            self.set_status("No WireGuard peer selected", StatusKind::Warn);
            return;
        };
        let mut iface = self.vpn_interface_config(&iface_name).unwrap_or_default();
        if iface.name.is_empty() {
            iface.name = iface_name.clone();
        }
        if iface.public_key.is_empty() || iface.listen_port.is_empty() {
            if let Some(snap) = self.vpn.snapshot.as_ref() {
                if let Some(live) = snap.wg.iter().find(|w| w.name == iface_name) {
                    if iface.public_key.is_empty() {
                        iface.public_key = live.public_key.clone();
                    }
                    if iface.listen_port.is_empty() {
                        iface.listen_port = live.listen_port.to_string();
                    }
                }
            }
        }
        let server_ip = self
            .system_state
            .dashboard
            .as_ref()
            .map(|d| d.primary_ip.trim().to_string())
            .filter(|ip| !ip.is_empty() && ip != "none")
            .unwrap_or_else(|| "<SERVER_IP>".to_string());
        let port = if iface.listen_port.trim().is_empty() {
            "51820"
        } else {
            iface.listen_port.trim()
        };
        let endpoint = if server_ip.contains(':') && !server_ip.starts_with('[') {
            format!("[{}]:{}", server_ip, port)
        } else {
            format!("{}:{}", server_ip, port)
        };
        let privkey = match &self.vpn.generated_client_privkey {
            Some((pubkey, privkey)) if *pubkey == peer.public_key => privkey.clone(),
            _ => String::new(),
        };
        let rendered = crate::vpn::wg_render_client_config(&iface, &peer, &privkey, &endpoint);
        let label = if peer.name.is_empty() {
            iface_name.clone()
        } else {
            format!("{} / {}", iface_name, peer.name)
        };
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("WireGuard client config — {}", label),
            lines: rendered.lines().map(str::to_string).collect(),
            action: ConfirmAction::Noop,
            scroll: 0,
        }));
    }

    fn wg_install_overlay(&mut self) {
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: "Install WireGuard".into(),
            lines: vec![
                "Install wireguard-tools (`wg`)?".to_string(),
                "Honors --dry-run and is recorded in the audit trail.".to_string(),
            ],
            action: ConfirmAction::WireguardInstall,
            scroll: 0,
        }));
    }

    fn key_vpn(&mut self, key: KeyEvent) {
        let wg_missing = self
            .vpn
            .snapshot
            .as_ref()
            .map(|s| !s.wg_installed)
            .unwrap_or(false);
        if self.vpn_sub == 0 {
            let rows = self.vpn_interface_rows();
            let len = rows.len();
            if len > 0 {
                self.vpn.iface_selected = self.vpn.iface_selected.min(len - 1);
            } else {
                self.vpn.iface_selected = 0;
            }
            if key.code == KeyCode::Char('I') && wg_missing {
                self.wg_install_overlay();
                return;
            }
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.vpn.iface_selected = self.vpn.iface_selected.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if len > 0 {
                        self.vpn.iface_selected = (self.vpn.iface_selected + 1).min(len - 1);
                    }
                }
                KeyCode::Home => self.vpn.iface_selected = 0,
                KeyCode::End => self.vpn.iface_selected = len.saturating_sub(1),
                KeyCode::Char('n') if !wg_missing => {
                    self.open_wg_interface_wizard(WgInterfaceWizardModal::default());
                }
                KeyCode::Char('e') if !wg_missing => {
                    if let Some((iface, ..)) = rows.get(self.vpn.iface_selected) {
                        let iface = iface.clone();
                        let modal = match self.vpn_interface_config(&iface) {
                            Some(cfg) => WgInterfaceWizardModal::from_config(&iface, &cfg),
                            None => WgInterfaceWizardModal {
                                name: iface,
                                ..Default::default()
                            },
                        };
                        self.open_wg_interface_wizard(modal);
                    }
                }
                KeyCode::Char('s') if !wg_missing => {
                    if let Some((iface, row_up, ..)) = rows.get(self.vpn.iface_selected).cloned() {
                        let unit = format!("wg-quick@{}.service", iface);
                        let active = row_up
                            || self
                                .vpn
                                .snapshot
                                .as_ref()
                                .map(|s| {
                                    s.services
                                        .iter()
                                        .any(|svc| svc.unit == unit && svc.active == "active")
                                })
                                .unwrap_or(false);
                        let up = !active;
                        if !up {
                            let ssh_iface = crate::sys::current_ssh_client_ip()
                                .and_then(|ip| crate::netcfg::ssh_interface(&ip));
                            if let Err(e) = crate::vpn::guard_wg_down(&iface, ssh_iface.as_deref())
                            {
                                self.set_status(e.to_string(), StatusKind::Warn);
                                return;
                            }
                        }
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: format!(
                                "{} WireGuard interface {}",
                                if up { "Bring up" } else { "Bring down" },
                                iface
                            ),
                            lines: vec![
                                format!(
                                    "Run: wg-quick {} {}",
                                    if up { "up" } else { "down" },
                                    iface
                                ),
                                if up {
                                    "This starts the interface and its peers.".to_string()
                                } else {
                                    "Everything tunnelled through it stops; the SSH-carrying interface is refused."
                                        .to_string()
                                },
                            ],
                            action: ConfirmAction::WgIfaceToggle { iface, up },
                            scroll: 0,
                        }));
                    }
                }
                KeyCode::Char('E') if !wg_missing => {
                    if let Some((iface, ..)) = rows.get(self.vpn.iface_selected).cloned() {
                        let boot = self
                            .vpn
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.boot_enabled.get(&iface).copied())
                            .unwrap_or(false);
                        let enable = !boot;
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: format!(
                                "{} wg-quick@{} at boot",
                                if enable { "Enable" } else { "Disable" },
                                iface
                            ),
                            lines: vec![format!(
                                "Run: systemctl {} wg-quick@{}",
                                if enable { "enable" } else { "disable" },
                                iface
                            )],
                            action: ConfirmAction::WgIfaceBoot { iface, enable },
                            scroll: 0,
                        }));
                    }
                }
                KeyCode::Char('v') if !wg_missing => {
                    if let Some((iface, ..)) = rows.get(self.vpn.iface_selected).cloned() {
                        self.open_wg_redacted_view(&iface);
                    }
                }
                KeyCode::Char('x') if !wg_missing => {
                    if let Some((iface, ..)) = rows.get(self.vpn.iface_selected).cloned() {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: format!("Delete WireGuard interface {}", iface),
                            lines: vec![
                                format!("Delete /etc/wireguard/{}.conf and bring it down?", iface),
                                "Disabled at boot; the SSH-carrying interface is refused."
                                    .to_string(),
                            ],
                            action: ConfirmAction::WgIfaceDelete { iface },
                            scroll: 0,
                        }));
                    }
                }
                KeyCode::Char('r') => {
                    self.refresh_single("vpn", self.vpn.rx.is_some(), Self::refresh_vpn);
                }
                _ => {}
            }
            return;
        }
        if self.vpn_sub == 2 {
            if key.code == KeyCode::Char('r') {
                self.refresh_single("vpn", self.vpn.rx.is_some(), Self::refresh_vpn);
            }
            return;
        }
        if key.code == KeyCode::Char('I') && wg_missing {
            self.wg_install_overlay();
            return;
        }
        let rows = self.vpn_peer_rows();
        let len = rows.len();
        if len > 0 {
            self.vpn.selected_peer = self.vpn.selected_peer.min(len - 1);
        } else {
            self.vpn.selected_peer = 0;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.vpn.selected_peer = self.vpn.selected_peer.saturating_sub(1);
                self.vpn.last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.vpn.selected_peer = (self.vpn.selected_peer + 1).min(len - 1);
                    self.vpn.last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.vpn.selected_peer = self.vpn.selected_peer.saturating_sub(10);
                self.vpn.last_selected = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.vpn.selected_peer = (self.vpn.selected_peer + 10).min(len - 1);
                    self.vpn.last_selected = None;
                }
            }
            KeyCode::Home => {
                self.vpn.selected_peer = 0;
                self.vpn.last_selected = None;
            }
            KeyCode::End => {
                self.vpn.selected_peer = len.saturating_sub(1);
                self.vpn.last_selected = None;
            }
            KeyCode::Char('a') if !wg_missing => {
                self.open_wg_peer_wizard(None);
            }
            KeyCode::Char('e') if !wg_missing => {
                if let Some((iface, cfg, _)) = rows.get(self.vpn.selected_peer).cloned() {
                    self.open_wg_peer_wizard(Some((iface, cfg)));
                }
            }
            KeyCode::Char('c') if !wg_missing => {
                self.open_wg_client_config(self.vpn.selected_peer);
            }
            KeyCode::Char('x') if !wg_missing => {
                if let Some((iface, peer, _)) = rows.get(self.vpn.selected_peer).cloned() {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("Remove peer from {}", iface),
                        lines: vec![
                            format!("Peer: {}", peer.public_key),
                            format!("Allowed IPs: {}", peer.allowed_ips),
                            "Remove this WireGuard peer?".to_string(),
                        ],
                        action: ConfirmAction::WgPeerRemove {
                            iface,
                            pubkey: peer.public_key,
                        },
                        scroll: 0,
                    }));
                }
            }
            KeyCode::Char('g') if !wg_missing => self.spawn_wg_genkey(),
            KeyCode::Char('r') => {
                self.refresh_single("vpn", self.vpn.rx.is_some(), Self::refresh_vpn);
            }
            _ => {}
        }
    }

    fn key_sec_audit(&mut self, key: KeyEvent) {
        let len = self
            .secaudit
            .report
            .as_ref()
            .map(|r| r.checks.len())
            .unwrap_or(0);
        match key.code {
            KeyCode::Up => self.secaudit.selected = self.secaudit.selected.saturating_sub(1),
            KeyCode::Down => {
                if len > 0 {
                    self.secaudit.selected = (self.secaudit.selected + 1).min(len - 1);
                }
            }
            KeyCode::PageUp => self.secaudit.selected = self.secaudit.selected.saturating_sub(10),
            KeyCode::PageDown => {
                if len > 0 {
                    self.secaudit.selected = (self.secaudit.selected + 10).min(len - 1);
                }
            }
            KeyCode::Home => self.secaudit.selected = 0,
            KeyCode::End => self.secaudit.selected = len.saturating_sub(1),
            KeyCode::Char('f') => self.open_sec_audit_fix(),
            KeyCode::Char('r') => {
                self.refresh_single(
                    "secaudit",
                    self.secaudit.rx.is_some(),
                    Self::refresh_sec_audit,
                );
            }
            _ => {}
        }
    }

    fn open_sec_audit_fix(&mut self) {
        let Some(report) = &self.secaudit.report else {
            return;
        };
        let Some(check) = report.checks.get(self.secaudit.selected) else {
            return;
        };
        let Some(fix) = &check.fix else {
            self.secaudit.message = Some("This check has no automatic fix".into());
            return;
        };
        let ssh_port = if self.settings.ssh_port.trim().is_empty() {
            "22".to_string()
        } else {
            self.settings.ssh_port.trim().to_string()
        };
        if !crate::secaudit::fix_allowed(fix, &ssh_port) {
            self.secaudit.message = Some("Refusing to block the active SSH port".into());
            return;
        }
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("Fix: {}", check.title),
            lines: vec![
                check.detail.clone(),
                format!("Apply: {}", fix.label()),
                "This honors --dry-run and is recorded in the audit trail.".to_string(),
            ],
            action: ConfirmAction::SecAuditFix {
                idx: self.secaudit.selected,
            },
            scroll: 0,
        }));
    }

    fn key_ssl(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('I') => {
                let installed = self
                    .ssl_view
                    .certbot
                    .as_ref()
                    .map(|status| status.installed)
                    .unwrap_or_else(|| crate::sys::cmd::have("certbot"));
                if !installed {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: "Install certbot".into(),
                        lines: vec![
                            "Install certbot for Let's Encrypt issuance and auto-renewal?"
                                .to_string(),
                            "EPEL is enabled first on the RHEL family. Honors --dry-run."
                                .to_string(),
                        ],
                        action: ConfirmAction::CertbotInstall,
                        scroll: 0,
                    }));
                }
            }
            KeyCode::Up => self.ssl_view.selected = self.ssl_view.selected.saturating_sub(1),
            KeyCode::Down => {
                if !self.ssl_view.certs.is_empty() {
                    self.ssl_view.selected =
                        (self.ssl_view.selected + 1).min(self.ssl_view.certs.len() - 1);
                }
            }
            KeyCode::PageUp => self.ssl_view.scroll = self.ssl_view.scroll.saturating_sub(10),
            KeyCode::PageDown => self.ssl_view.scroll = self.ssl_view.scroll.saturating_add(10),
            KeyCode::Home => self.ssl_view.scroll = 0,
            KeyCode::Char('p') => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Probe TLS host".into(),
                    prompt: "Host or host:port (default port 443).".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "ssl-probe".into(),
                    env: None,
                    default: None,
                    hint: Some("5 second connect/read timeout.".into()),
                }));
            }
            KeyCode::Char('n') => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Issue certificate".into(),
                    prompt: "<domains> | <email> | <standalone|nginx|apache|/webroot>".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "certbot-issue".into(),
                    env: None,
                    default: None,
                    hint: Some("Comma-separated domains; certbot must be installed.".into()),
                }));
            }
            KeyCode::Char('R') => {
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Renew certificates".into(),
                    lines: vec![
                        "Run certbot renew --non-interactive?".to_string(),
                        "Only certificates near expiry are renewed.".to_string(),
                    ],
                    action: ConfirmAction::CertbotRenew,
                    scroll: 0,
                }));
            }
            KeyCode::Char('x') => {
                let cert_name = self
                    .ssl_view
                    .certs
                    .get(self.ssl_view.selected)
                    .and_then(|cert| crate::ssl::letsencrypt_cert_name(&cert.source));
                match cert_name {
                    Some(name) => {
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: format!("Delete certificate {}", name),
                            lines: vec![
                                format!("Delete the Let's Encrypt certificate '{}'?", name),
                                "certbot delete removes its renewal configuration.".to_string(),
                            ],
                            action: ConfirmAction::CertbotDelete { name },
                            scroll: 0,
                        }));
                    }
                    None => {
                        self.ssl_view.message =
                            Some("Selected certificate is not managed by Let's Encrypt".into());
                    }
                }
            }
            KeyCode::Char('r') => {
                self.refresh_single("ssl", self.ssl_view.rx.is_some(), Self::refresh_ssl);
            }
            _ => {}
        }
    }

    fn spawn_service_create(&mut self, spec: crate::services::ServiceSpec) {
        let mut ctx = self.make_action_ctx();
        let label = format!("Create {}", spec.unit_name());
        let (tx, rx) = channel::<Result<(), String>>();
        self.services.action_rx = Some(rx);
        self.services.action_label = Some(label);
        std::thread::spawn(move || {
            let res = crate::services::create_service(&mut ctx, &spec)
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
        self.overlay = None;
    }

    fn sync_open_name_modal(&mut self) {
        let current = self.settings.preset_name.clone();
        self.overlay = Some(Overlay::Input(InputModal {
            title: "Preset Name".into(),
            prompt: "Shown in the header badge and embedded in every export format.".into(),
            input: TextInput::new(current),
            masked: false,
            multiline: false,
            key: "preset_name".into(),
            env: Some("TEMPER_PRESET_NAME".into()),
            default: None,
            hint: None,
        }));
    }

    fn sync_toggle_secrets(&mut self) {
        if self.sync_view.include_secrets {
            self.sync_view.include_secrets = false;
            self.sync_view.message = Some("Secrets excluded from the export".into());
        } else {
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: "Include secrets?".into(),
                lines: vec![
                    "The export will contain passwords, SSH public keys and proxy credentials in plain text."
                        .to_string(),
                    "Only do this on a trusted machine and never paste it into a public place."
                        .to_string(),
                    "Continue with secrets included?".to_string(),
                ],
                action: ConfirmAction::SyncIncludeSecrets,
                scroll: 0,
            }));
        }
    }

    fn sync_copy(&mut self) {
        let payload = self.sync_payload();
        let seq = crate::sync::osc52(&payload);
        use std::io::Write;
        let mut out = std::io::stdout();
        let _ = out.write_all(seq.as_bytes());
        let _ = out.flush();
        self.sync_view.message = Some(format!(
            "Copied {} to clipboard (OSC 52)",
            self.sync_view.format.label()
        ));
    }

    fn sync_save(&mut self) {
        let preset = self.sync_preset();
        let (name, body) = match self.sync_view.format {
            SyncFormat::Json => ("temper-preset.json", preset.to_json()),
            SyncFormat::Env => ("temper-preset.env.sh", preset.to_env_command()),
            SyncFormat::B64 => ("temper-preset.b64.sh", preset.to_b64_command()),
        };
        let path = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(name);
        match fs::write(&path, body) {
            Ok(()) => {
                self.sync_view.message = Some(format!("Saved {}", path.display()));
            }
            Err(e) => {
                self.sync_view.message = Some(format!("Could not save {}: {}", path.display(), e));
            }
        }
    }

    fn sync_open_import(&mut self) {
        self.overlay = Some(Overlay::Input(InputModal {
            title: "Import preset".into(),
            prompt: "Paste JSON, a base64 --config-b64 payload or TEMPER_*=... lines.".into(),
            input: TextInput::multiline(""),
            masked: false,
            multiline: true,
            key: "sync-import".into(),
            env: None,
            default: None,
            hint: None,
        }));
    }

    fn sync_activate_row(&mut self) {
        match self.sync_view.selected {
            0 => self.sync_open_name_modal(),
            1 => self.sync_view.format = SyncFormat::Json,
            2 => self.sync_view.format = SyncFormat::Env,
            3 => self.sync_view.format = SyncFormat::B64,
            4 => self.sync_toggle_secrets(),
            5 => self.sync_copy(),
            6 => self.sync_save(),
            _ => self.sync_open_import(),
        }
    }

    fn key_sync(&mut self, key: KeyEvent) {
        let max = self
            .scroll_max
            .get(&ScrollArea::ToolsBody)
            .copied()
            .unwrap_or(0);
        match key.code {
            KeyCode::Tab => {
                self.sync_view.focus = match self.sync_view.focus {
                    SyncFocus::Controls => SyncFocus::Preview,
                    SyncFocus::Preview => SyncFocus::Controls,
                };
                return;
            }
            KeyCode::Right if self.sync_view.focus == SyncFocus::Controls => {
                self.sync_view.focus = SyncFocus::Preview;
                return;
            }
            KeyCode::Left | KeyCode::Esc if self.sync_view.focus == SyncFocus::Preview => {
                self.sync_view.focus = SyncFocus::Controls;
                return;
            }
            _ => {}
        }
        match self.sync_view.focus {
            SyncFocus::Controls => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.sync_view.selected = self.sync_view.selected.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.sync_view.selected = (self.sync_view.selected + 1).min(7)
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.sync_activate_row(),
                KeyCode::Char('1') => self.sync_view.format = SyncFormat::Json,
                KeyCode::Char('2') => self.sync_view.format = SyncFormat::Env,
                KeyCode::Char('3') => self.sync_view.format = SyncFormat::B64,
                KeyCode::Char('n') => self.sync_open_name_modal(),
                KeyCode::Char('t') => self.sync_toggle_secrets(),
                KeyCode::Char('c') => self.sync_copy(),
                KeyCode::Char('w') => self.sync_save(),
                KeyCode::Char('p') => self.sync_open_import(),
                _ => {}
            },
            SyncFocus::Preview => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.sync_view.scroll = self.sync_view.scroll.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.sync_view.scroll = (self.sync_view.scroll + 1).min(max)
                }
                KeyCode::PageUp => self.sync_view.scroll = self.sync_view.scroll.saturating_sub(10),
                KeyCode::PageDown => self.sync_view.scroll = (self.sync_view.scroll + 10).min(max),
                KeyCode::Home => self.sync_view.scroll = 0,
                KeyCode::End => self.sync_view.scroll = max,
                _ => {}
            },
        }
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
                // Never render a secret; NTP shows the configured servers.
                "password" => "(hidden)".to_string(),
                "ntp" => {
                    let current = self.quick_current_value("ntp");
                    if current.trim().is_empty() {
                        "(system default)".to_string()
                    } else {
                        current
                    }
                }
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
        if self.tools.cron.rx.is_none() {
            let (tx, rx) = channel::<Vec<crate::cronjobs::CronEntry>>();
            self.tools.cron.rx = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(crate::cronjobs::collect());
            });
        }
        if self.tools.cron.managed_rx.is_none() {
            let (tx, rx) = channel::<Vec<crate::cronjobs::ManagedCron>>();
            self.tools.cron.managed_rx = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(crate::cronjobs::collect_managed());
            });
        }
    }

    fn refresh_timers(&mut self) {
        if self.tools.cron.timers_rx.is_some() {
            return;
        }
        let (tx, rx) = channel::<Vec<crate::cronjobs::TimerRow>>();
        self.tools.cron.timers_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(crate::cronjobs::collect_timers());
        });
    }

    fn spawn_cron_run(&mut self, schedule: String, user: String, command: String) {
        if self.tools.cron.action_rx.is_some() {
            self.tools.cron.message = Some("Another cron action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.tools.cron.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::cronjobs::run_job_now(&mut ctx, &schedule, &user, &command)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn spawn_timer_action(&mut self, unit: String, verb: String) {
        if self.tools.cron.action_rx.is_some() {
            self.tools.cron.message = Some("Another timer action is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.tools.cron.action_rx = Some(rx);
        std::thread::spawn(move || {
            let res =
                crate::cronjobs::timer_action(&mut ctx, &unit, &verb).map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn open_cron_editor(&mut self, edit_slug: Option<String>) {
        let existing = edit_slug.as_deref().and_then(|slug| {
            self.tools
                .cron
                .managed
                .iter()
                .find(|job| job.slug == slug)
                .cloned()
        });
        let (title, key, initial) = match &existing {
            Some(job) => (
                format!("Edit cron job {}", job.slug),
                format!("cron-edit:{}", job.slug),
                format!("{} | {} | {}", job.schedule, job.user, job.command),
            ),
            None => (
                "New cron job".to_string(),
                "cron-new".to_string(),
                String::new(),
            ),
        };
        self.overlay = Some(Overlay::Input(InputModal {
            title,
            prompt: "<schedule> | <user> | <command>".into(),
            input: TextInput::new(initial),
            masked: false,
            multiline: false,
            key,
            env: None,
            default: None,
            hint: Some(
                "Five cron fields or @reboot|@hourly|@daily|@weekly|@monthly|@yearly.".into(),
            ),
        }));
    }

    fn apply_cron_input(&mut self, raw: &str, edit_slug: Option<&str>) {
        let passwd = fs::read_to_string("/etc/passwd").unwrap_or_default();
        let parsed = crate::cronjobs::parse_job_input(raw).and_then(|(schedule, user, command)| {
            crate::cronjobs::validate_job(&schedule, &user, &command, &passwd)?;
            Ok((schedule, user, command))
        });
        let (schedule, user, command) = match parsed {
            Ok(v) => v,
            Err(e) => {
                self.set_status(format!("Invalid cron job: {}", e), StatusKind::Error);
                self.tools.cron.message = Some(format!("Invalid cron job: {}", e));
                return;
            }
        };
        let (slug, enabled) = match edit_slug {
            Some(slug) => {
                let enabled = self
                    .tools
                    .cron
                    .managed
                    .iter()
                    .find(|j| j.slug == slug)
                    .map(|j| j.enabled)
                    .unwrap_or(true);
                (slug.to_string(), enabled)
            }
            None => {
                let existing: Vec<String> = self
                    .tools
                    .cron
                    .managed
                    .iter()
                    .map(|j| j.slug.clone())
                    .collect();
                (crate::cronjobs::slug_for_command(&existing, &command), true)
            }
        };
        if !crate::cronjobs::valid_slug(&slug) {
            let msg = format!("Invalid job slug '{}'", slug);
            self.set_status(msg.clone(), StatusKind::Error);
            self.tools.cron.message = Some(msg);
            return;
        }
        let job = crate::cronjobs::ManagedCron {
            path: crate::cronjobs::managed_path(&slug),
            slug,
            schedule,
            user,
            command,
            enabled,
        };
        let mut ctx = self.make_action_ctx();
        match crate::cronjobs::save_managed(&mut ctx, &job) {
            Ok(msg) => {
                self.tools.cron.message = Some(msg.clone());
                self.set_status(msg, StatusKind::Ok);
            }
            Err(e) => {
                self.tools.cron.message = Some(format!("Save failed: {}", e));
                self.set_status(format!("Save failed: {}", e), StatusKind::Error);
            }
        }
        self.refresh_if_idle(self.tools.cron.managed_rx.is_some(), Self::refresh_cron);
    }

    fn toggle_cron_job(&mut self) {
        let Some(job) = self
            .tools
            .cron
            .managed
            .get(self.tools.cron.selected)
            .cloned()
        else {
            return;
        };
        let toggled = crate::cronjobs::ManagedCron {
            enabled: !job.enabled,
            ..job.clone()
        };
        let mut ctx = self.make_action_ctx();
        match crate::cronjobs::save_managed(&mut ctx, &toggled) {
            Ok(msg) => {
                self.tools.cron.message = Some(msg.clone());
                self.set_status(msg, StatusKind::Ok);
            }
            Err(e) => {
                self.tools.cron.message = Some(format!("Toggle failed: {}", e));
                self.set_status(format!("Toggle failed: {}", e), StatusKind::Error);
            }
        }
        self.refresh_if_idle(self.tools.cron.managed_rx.is_some(), Self::refresh_cron);
    }

    fn delete_cron_job(&mut self, slug: &str) {
        let mut ctx = self.make_action_ctx();
        match crate::cronjobs::delete_managed(&mut ctx, slug) {
            Ok(msg) => {
                self.tools.cron.message = Some(msg.clone());
                self.set_status(msg, StatusKind::Ok);
            }
            Err(e) => {
                self.tools.cron.message = Some(format!("Delete failed: {}", e));
                self.set_status(format!("Delete failed: {}", e), StatusKind::Error);
            }
        }
        self.refresh_if_idle(self.tools.cron.managed_rx.is_some(), Self::refresh_cron);
    }

    fn run_cron_selected(&mut self) {
        let Some(job) = self
            .tools
            .cron
            .managed
            .get(self.tools.cron.selected)
            .cloned()
        else {
            self.set_status("Select a managed job first", StatusKind::Warn);
            return;
        };
        self.spawn_cron_run(job.schedule, job.user, job.command);
    }

    fn current_proxy(&self) -> Option<String> {
        if self.settings.flag("proxy_enabled") && !self.settings.proxy_url.trim().is_empty() {
            Some(self.settings.proxy_url.clone())
        } else {
            None
        }
    }

    fn refresh_applied_modules(&mut self) {
        let manifest = crate::manifest::Manifest::load();
        let last: Vec<String> = if self.state_loaded {
            self.settings
                .last_modules
                .split(',')
                .map(|m| m.trim().to_ascii_lowercase())
                .filter(|m| !m.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        for (idx, module) in MODULE_ORDER.iter().enumerate() {
            let has_managed_entries = manifest
                .modules
                .get(*module)
                .map(|entry| {
                    !entry.created.is_empty()
                        || !entry.modified.is_empty()
                        || !entry.packages.is_empty()
                })
                .unwrap_or(false);
            self.applied_modules[idx] =
                has_managed_entries || (self.state_loaded && last.iter().any(|m| m == module));
        }
    }

    fn refresh_install_status(&mut self) {
        let (status, current_exe) = crate::selfupdate::detect_install_status();
        self.tools.update.install_status = status;
        self.tools.update.current_exe = current_exe;
    }

    fn refresh_update_check(&mut self) {
        self.tools.update.silent_check = false;
        self.tools.update.checking = true;
        self.tools.update.message = "Checking GitHub releases…".into();
        if self.tools.update.rx.is_some() {
            return;
        }
        self.spawn_update_check();
    }

    #[cfg_attr(test, allow(dead_code))]
    fn refresh_update_check_silent(&mut self) {
        if self.tools.update.rx.is_some() {
            return;
        }
        self.tools.update.silent_check = true;
        self.tools.update.checking = true;
        self.tools.update.message.clear();
        self.spawn_update_check();
    }

    fn spawn_update_check(&mut self) {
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
            // console = false: nothing may write to the TUI's stdout/stderr.
            let log = crate::sys::Logger::new(None, false, false, None);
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
        self.poll_status();
        if let Some(rx) = &self.health_rx {
            match rx.try_recv() {
                Ok(report) => {
                    self.finish_status_tag("health", "Refreshed", StatusKind::Ok);
                    self.health.report = Some(report);
                    self.health_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("health");
                    self.health_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.stacks.rx {
            match rx.try_recv() {
                Ok(stacks) => {
                    self.finish_status_tag("stacks", "Refreshed", StatusKind::Ok);
                    self.stacks.stacks = stacks;
                    self.stacks.selected = self
                        .stacks
                        .selected
                        .min(self.stacks.stacks.len().saturating_sub(1));
                    self.stacks.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("stacks");
                    self.stacks.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut stack_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.stacks.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    stack_done = Some(res);
                    self.stacks.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.stacks.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = stack_done {
            match res {
                Ok(text) => {
                    if self.stacks.pending_logs {
                        self.stacks.logs = Some(text);
                        self.set_status("Stack logs loaded", StatusKind::Ok);
                    } else {
                        self.stacks.message = Some(text.clone());
                        self.set_status(text, StatusKind::Ok);
                        self.refresh_if_idle(self.stacks.rx.is_some(), Self::refresh_stacks);
                    }
                }
                Err(e) => {
                    let msg = format!("Stack action failed: {}", e);
                    self.stacks.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.fail2ban.rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("fail2ban", "Refreshed", StatusKind::Ok);
                    self.fail2ban.snapshot = Some(snapshot);
                    let jails = self
                        .fail2ban
                        .snapshot
                        .as_ref()
                        .map(|s| s.jails.len())
                        .unwrap_or(0);
                    self.fail2ban.selected = self.fail2ban.selected.min(jails.saturating_sub(1));
                    self.fail2ban.ip_selected = 0;
                    self.fail2ban.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("fail2ban");
                    self.fail2ban.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut fail2ban_done: Option<Result<(), String>> = None;
        if let Some(rx) = &self.fail2ban.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    fail2ban_done = Some(res);
                    self.fail2ban.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.fail2ban.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = fail2ban_done {
            match res {
                Ok(()) => {
                    self.fail2ban.message = Some("fail2ban action applied".into());
                    self.set_status("fail2ban action applied", StatusKind::Ok);
                }
                Err(e) => {
                    let msg = format!("fail2ban action failed: {}", e);
                    self.fail2ban.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Error);
                }
            }
            self.fail2ban.rx = None;
            self.refresh_fail2ban();
        }
        if let Some(rx) = &self.mac.rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("mac", "Refreshed", StatusKind::Ok);
                    self.mac_kind = snapshot.kind;
                    self.mac.snapshot = Some(snapshot);
                    self.mac.rx = None;
                    if self.mac_sub >= self.mac_tab_count() {
                        self.mac_sub = self.mac_tab_count().saturating_sub(1);
                    }
                    let status_len = self.mac_status_len();
                    self.mac.status_selected = self.mac.status_selected.min(status_len - 1);
                    let booleans = self.mac_filtered_booleans().len();
                    self.mac.booleans_selected =
                        self.mac.booleans_selected.min(booleans.saturating_sub(1));
                    let profiles = self.mac_filtered_profiles().len();
                    self.mac.profiles_selected =
                        self.mac.profiles_selected.min(profiles.saturating_sub(1));
                    let ports = self.mac_filtered_ports().len();
                    self.mac.ports_selected = self.mac.ports_selected.min(ports.saturating_sub(1));
                    let denials = self
                        .mac
                        .snapshot
                        .as_ref()
                        .map(|s| s.denials.len())
                        .unwrap_or(0);
                    self.mac.denials_selected =
                        self.mac.denials_selected.min(denials.saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("mac");
                    self.mac.rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut mac_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.mac.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    mac_done = Some(res);
                    self.mac.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.mac.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = mac_done {
            match res {
                Ok(msg) => {
                    self.mac.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                }
                Err(e) => {
                    let msg = format!("MAC action failed: {}", e);
                    self.mac.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Error);
                }
            }
            self.refresh_if_idle(self.mac.rx.is_some(), Self::refresh_mac);
            self.refresh_if_idle(
                self.system_state.dashboard_rx.is_some(),
                Self::refresh_dashboard,
            );
        }
        if let Some(rx) = &self.mac.explain_rx {
            match rx.try_recv() {
                Ok(Some(text)) => {
                    self.mac.explanation = Some(text);
                    self.set_status("audit2why explanation ready", StatusKind::Ok);
                    self.mac.explain_rx = None;
                }
                Ok(None) => {
                    self.set_status("audit2why returned no explanation", StatusKind::Warn);
                    self.mac.explain_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.mac.explain_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.containers.rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("containers", "Refreshed", StatusKind::Ok);
                    self.containers.rows = rows;
                    self.containers.selected = self
                        .containers
                        .selected
                        .min(self.containers.rows.len().saturating_sub(1));
                    self.containers.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("containers");
                    self.containers.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut container_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.containers.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    container_done = Some(res);
                    self.containers.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.containers.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = container_done {
            match res {
                Ok(text) => {
                    if self.containers.pending_logs {
                        self.containers.logs = Some(text);
                        self.containers.logs_scroll = 0;
                        self.set_status("Container logs loaded", StatusKind::Ok);
                    } else {
                        self.containers.message = Some(text.clone());
                        self.set_status(text, StatusKind::Ok);
                        self.refresh_if_idle(
                            self.containers.rx.is_some(),
                            Self::refresh_containers,
                        );
                    }
                }
                Err(e) => {
                    let msg = format!("Container action failed: {}", e);
                    self.containers.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Error);
                }
            }
            self.containers.pending_logs = false;
        }
        if let Some(rx) = &self.containers.images_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("images", "Refreshed", StatusKind::Ok);
                    self.containers.images = rows;
                    self.containers.images_loaded = true;
                    self.containers.images_rx = None;
                    self.containers.image_selected = self
                        .containers
                        .image_selected
                        .min(self.containers.images.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("images");
                    self.containers.images_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut image_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.containers.image_action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    image_done = Some(res);
                    self.containers.image_action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.containers.image_action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = image_done {
            match res {
                Ok(msg) => {
                    self.containers.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.containers.images_rx = None;
                    self.containers.images_loaded = false;
                    self.refresh_images();
                }
                Err(e) => {
                    self.containers.message = Some(format!("Image action failed: {}", e));
                    self.set_status(format!("Image action failed: {}", e), StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.containers.runtime_rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("runtime", "Refreshed", StatusKind::Ok);
                    self.containers.runtime = Some(snapshot);
                    self.containers.runtime_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("runtime");
                    self.containers.runtime_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.ssh_view.rx {
            match rx.try_recv() {
                Ok(load) => {
                    self.finish_status_tag("ssh", "Refreshed", StatusKind::Ok);
                    self.ssh_view.draft = load.config.clone();
                    self.ssh_view.loaded = load.config.clone();
                    self.ssh_view.load = Some(load);
                    let visible =
                        crate::sshcfg::visible_field_count(self.ssh_view.penalty_supported());
                    self.ssh_view.selected = self.ssh_view.selected.min(visible.saturating_sub(1));
                    self.ssh_view.last_selected = None;
                    self.ssh_view.apply_force = false;
                    self.ssh_view.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("ssh");
                    self.ssh_view.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut ssh_test: Option<Result<String, String>> = None;
        if let Some(rx) = &self.ssh_view.test_rx {
            match rx.try_recv() {
                Ok(res) => {
                    ssh_test = Some(res);
                    self.ssh_view.test_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.ssh_view.test_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = ssh_test {
            match res {
                Ok(msg) => {
                    self.ssh_view.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                }
                Err(e) => {
                    self.ssh_view.message = Some(e.clone());
                    self.set_status(e, StatusKind::Error);
                }
            }
        }
        let mut ssh_apply: Option<Result<String, String>> = None;
        if let Some(rx) = &self.ssh_view.apply_rx {
            match rx.try_recv() {
                Ok(res) => {
                    ssh_apply = Some(res);
                    self.ssh_view.apply_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.ssh_view.apply_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = ssh_apply {
            self.ssh_view.apply_force = false;
            match res {
                Ok(msg) => {
                    self.ssh_view.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.ssh_view.loaded = self.ssh_view.draft.clone();
                    self.refresh_if_idle(self.ssh_view.rx.is_some(), Self::refresh_ssh_config);
                    if !self.dry_run && modules::ssh::guard_active() {
                        let deadline = modules::ssh::guard_deadline_epoch()
                            .unwrap_or_else(|| epoch_now().saturating_add(120));
                        let port = self.ssh_view.draft.port.clone();
                        let user = self.resolved_target_user.name.clone();
                        let log_path = PathBuf::from("/var/log/temper.log");
                        let log_offset = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
                        self.overlay = Some(Overlay::SshGuard(SshGuardModal {
                            deadline_epoch: deadline,
                            port,
                            user,
                            log_offset,
                            log_file: Some(log_path),
                            status: SshGuardStatus::Active,
                            message: "Log in from a second terminal to verify the new SSH config."
                                .into(),
                        }));
                    }
                }
                Err(e) => {
                    self.ssh_view.message = Some(format!("Apply failed: {}", e));
                    self.set_status(format!("Apply failed: {}", e), StatusKind::Error);
                    self.refresh_if_idle(self.ssh_view.rx.is_some(), Self::refresh_ssh_config);
                }
            }
        }
        if let Some(rx) = &self.network.routes_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("routes", "Refreshed", StatusKind::Ok);
                    self.network.routes = rows;
                    self.network.routes_rx = None;
                    self.network.route_selected = self
                        .network
                        .route_selected
                        .min(self.network.routes.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("routes");
                    self.network.routes_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.network.arp_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("arp", "Refreshed", StatusKind::Ok);
                    self.network.arp = rows;
                    self.network.arp_rx = None;
                    self.network.arp_selected = self
                        .network
                        .arp_selected
                        .min(self.network.arp.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("arp");
                    self.network.arp_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut net_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.network.net_action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    net_done = Some(res);
                    self.network.net_action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.network.net_action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = net_done {
            match res {
                Ok(msg) => {
                    self.network.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
                    self.refresh_if_idle(self.network.routes_rx.is_some(), Self::refresh_routes);
                    self.refresh_if_idle(self.network.arp_rx.is_some(), Self::refresh_arp);
                }
                Err(e) => {
                    self.network.message = Some(format!("Network action failed: {}", e));
                    self.set_status(format!("Network action failed: {}", e), StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.packages.updates_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("pkg_updates", "Refreshed", StatusKind::Ok);
                    self.packages.updates = rows;
                    self.packages.updates_loaded = true;
                    self.packages.updates_rx = None;
                    self.packages.update_selected = self
                        .packages
                        .update_selected
                        .min(self.packages.updates.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("pkg_updates");
                    self.packages.updates_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.packages.installed_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("pkg_installed", "Refreshed", StatusKind::Ok);
                    self.packages.installed = rows;
                    self.packages.installed_loaded = true;
                    self.packages.installed_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("pkg_installed");
                    self.packages.installed_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.packages.repos_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("pkg_repos", "Refreshed", StatusKind::Ok);
                    self.packages.repos = rows;
                    self.packages.repos_loaded = true;
                    self.packages.repos_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("pkg_repos");
                    self.packages.repos_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut modal_done: Option<PkgModalResult> = None;
        if let Some(rx) = &self.packages.modal_rx {
            match rx.try_recv() {
                Ok(res) => {
                    modal_done = Some(res);
                    self.packages.modal_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.packages.modal_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = modal_done {
            match res {
                Ok((title, lines)) => {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title,
                        lines,
                        action: ConfirmAction::Noop,
                        scroll: 0,
                    }));
                }
                Err(e) => {
                    self.packages.message = Some(format!("Package query failed: {}", e));
                    self.set_status(format!("Package query failed: {}", e), StatusKind::Error);
                }
            }
        }
        let mut pkg_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.packages.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    pkg_done = Some(res);
                    self.packages.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.packages.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = pkg_done {
            match res {
                Ok(msg) => {
                    self.packages.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.packages.updates_rx = None;
                    self.packages.updates_loaded = false;
                    self.refresh_packages_updates();
                    self.packages.installed_rx = None;
                    self.packages.installed_loaded = false;
                    self.refresh_packages_installed();
                    self.packages.repos_rx = None;
                    self.packages.repos_loaded = false;
                    self.refresh_packages_repos();
                }
                Err(e) => {
                    self.packages.message = Some(format!("Package action failed: {}", e));
                    self.set_status(format!("Package action failed: {}", e), StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.kernel.sysctl_rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("kernel_sysctl", "Refreshed", StatusKind::Ok);
                    self.kernel.sysctl = snapshot.rows;
                    self.kernel.sysctl_active_tuned = snapshot.active_tuned;
                    self.kernel.sysctl_tuned_count = snapshot.tuned_sysctl_count;
                    self.kernel.sysctl_loaded = true;
                    self.kernel.sysctl_rx = None;
                    self.kernel.sysctl_selected = self
                        .kernel
                        .sysctl_selected
                        .min(self.kernel.sysctl.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("kernel_sysctl");
                    self.kernel.sysctl_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.kernel.modules_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("kernel_modules", "Refreshed", StatusKind::Ok);
                    self.kernel.modules = rows;
                    self.kernel.modules_loaded = true;
                    self.kernel.modules_rx = None;
                    self.kernel.modules_selected = self
                        .kernel
                        .modules_selected
                        .min(self.kernel.modules.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("kernel_modules");
                    self.kernel.modules_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.kernel.limits_rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("kernel_limits", "Refreshed", StatusKind::Ok);
                    self.kernel.limits = Some(snapshot);
                    self.kernel.limits_loaded = true;
                    self.kernel.limits_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("kernel_limits");
                    self.kernel.limits_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut kernel_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.kernel.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    kernel_done = Some(res);
                    self.kernel.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.kernel.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = kernel_done {
            match res {
                Ok(msg) => {
                    self.kernel.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.kernel.sysctl_rx = None;
                    self.kernel.sysctl_loaded = false;
                    self.refresh_kernel_sysctl();
                    self.kernel.modules_rx = None;
                    self.kernel.modules_loaded = false;
                    self.refresh_kernel_modules();
                    self.kernel.limits_rx = None;
                    self.kernel.limits_loaded = false;
                    self.refresh_kernel_limits();
                }
                Err(e) => {
                    self.kernel.message = Some(format!("Kernel action failed: {}", e));
                    self.set_status(format!("Kernel action failed: {}", e), StatusKind::Error);
                }
            }
        }
        let mut storage_loaded: Option<crate::storage::StorageSnapshot> = None;
        if let Some(rx) = &self.storage.rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("storage", "Refreshed", StatusKind::Ok);
                    storage_loaded = Some(snapshot);
                    self.storage.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("storage");
                    self.storage.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(snapshot) = storage_loaded {
            self.storage.snapshot = Some(snapshot);
            self.storage.loaded = true;
            let mounts_len = self.visible_mounts().len();
            let swaps_len = self
                .storage
                .snapshot
                .as_ref()
                .map(|s| s.swaps.len())
                .unwrap_or(0);
            self.storage.mounts_selected = self
                .storage
                .mounts_selected
                .min(mounts_len.saturating_sub(1));
            self.storage.swap_selected =
                self.storage.swap_selected.min(swaps_len.saturating_sub(1));
        }
        let mut storage_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.storage.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    storage_done = Some(res);
                    self.storage.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.storage.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = storage_done {
            match res {
                Ok(msg) => {
                    self.storage.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.storage.rx = None;
                    self.storage.loaded = false;
                    self.refresh_storage();
                }
                Err(e) => {
                    self.storage.message = Some(format!("Storage action failed: {}", e));
                    self.set_status(format!("Storage action failed: {}", e), StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.dns_hosts.rx {
            match rx.try_recv() {
                Ok(loaded) => {
                    self.finish_status_tag("dns_hosts", "Refreshed", StatusKind::Ok);
                    let snap = loaded.snapshot;
                    self.dns_hosts.backend = snap.backend.clone();
                    self.dns_hosts.dns_servers = snap.all_upstreams();
                    self.dns_hosts.resolved = snap.config.clone();
                    self.dns_hosts.loaded = snap.config.clone();
                    self.dns_hosts.resolv = snap.resolv_conf.clone();
                    self.dns_hosts.loaded_resolv = snap.resolv_conf.clone();
                    self.dns_hosts.snapshot = Some(snap);
                    if !loaded.entries.is_empty() || self.dns_hosts.entries.is_empty() {
                        self.dns_hosts.entries = loaded.entries;
                        self.dns_hosts.selected = self
                            .dns_hosts
                            .selected
                            .min(self.dns_hosts.entries.len().saturating_sub(1));
                    }
                    self.dns_hosts.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("dns_hosts");
                    self.dns_hosts.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut dns_action_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.dns_hosts.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    dns_action_done = Some(res);
                    self.dns_hosts.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.dns_hosts.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = dns_action_done {
            match res {
                Ok(msg) => {
                    self.dns_hosts.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                }
                Err(e) => {
                    self.dns_hosts.message = Some(format!("DNS mode switch failed: {}", e));
                    self.set_status(format!("DNS mode switch failed: {}", e), StatusKind::Error);
                }
            }
            self.refresh_if_idle(self.dns_hosts.rx.is_some(), Self::refresh_dns_hosts);
        }
        if let Some(rx) = &self.users.rx {
            match rx.try_recv() {
                Ok(accounts) => {
                    self.finish_status_tag("users", "Refreshed", StatusKind::Ok);
                    self.users.accounts = accounts;
                    self.users.selected = self
                        .users
                        .selected
                        .min(self.users.accounts.len().saturating_sub(1));
                    self.users.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("users");
                    self.users.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.system_state.dashboard_rx {
            match rx.try_recv() {
                Ok(dash) => {
                    self.finish_status_tag("dashboard", "Refreshed", StatusKind::Ok);
                    self.system_state.dashboard = Some(dash);
                    self.system_state.dashboard_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("dashboard");
                    self.system_state.dashboard_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.services.rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("services", "Refreshed", StatusKind::Ok);
                    self.services.rows = rows;
                    self.services.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("services");
                    self.services.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.network.rx {
            match rx.try_recv() {
                Ok(snap) => {
                    self.finish_status_tag("network", "Refreshed", StatusKind::Ok);
                    self.network.snapshot = Some(snap);
                    self.network.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("network");
                    self.network.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.logs.sources_rx {
            match rx.try_recv() {
                Ok(sources) => {
                    self.finish_status_tag("logs_sources", "Refreshed", StatusKind::Ok);
                    let current = self.logs.sources.get(self.logs.source_idx).cloned();
                    self.logs.sources = sources;
                    self.logs.source_idx = match current.as_ref() {
                        Some(cur) => {
                            if let Some(pos) = self.logs.sources.iter().position(|s| s.id == cur.id)
                            {
                                pos
                            } else if cur.id.starts_with("unit:") {
                                self.logs.sources.push(cur.clone());
                                self.logs.sources.len() - 1
                            } else {
                                0
                            }
                        }
                        None => 0,
                    };
                    self.logs.sources_rx = None;
                    if self.logs.lines.is_empty() {
                        self.refresh_logs();
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("logs_sources");
                    self.logs.sources_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.logs.rx {
            match rx.try_recv() {
                Ok((gen, lines)) => {
                    self.finish_status_tag("logs", "Refreshed", StatusKind::Ok);
                    self.logs.rx = None;
                    if gen == self.logs.load_gen {
                        self.logs.lines = lines;
                        self.logs.scroll = 0;
                    } else {
                        // A newer source/severity request superseded this read.
                        self.refresh_logs();
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("logs");
                    self.logs.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut incoming: Vec<String> = Vec::new();
        let mut live_closed = false;
        if let Some(rx) = &self.logs.live_rx {
            loop {
                match rx.try_recv() {
                    Ok(line) => incoming.push(line),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        live_closed = true;
                        break;
                    }
                }
            }
        }
        if !incoming.is_empty() {
            let journal = self
                .logs
                .sources
                .get(self.logs.source_idx)
                .map(|s| s.is_journal())
                .unwrap_or(false);
            for line in incoming {
                if !journal && !crate::logs::severity_matches(&line, self.logs.severity) {
                    continue;
                }
                self.logs.lines.push(line);
            }
            if self.logs.lines.len() > 5000 {
                let excess = self.logs.lines.len() - 5000;
                self.logs.lines.drain(0..excess);
            }
        }
        if live_closed {
            self.stop_live_follow();
        }
        if let Some(rx) = &self.triage.rx {
            match rx.try_recv() {
                Ok(report) => {
                    self.finish_status_tag("triage", "Refreshed", StatusKind::Ok);
                    self.triage.report = Some(report);
                    self.triage.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("triage");
                    self.triage.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.secaudit.rx {
            match rx.try_recv() {
                Ok(report) => {
                    self.finish_status_tag("secaudit", "Refreshed", StatusKind::Ok);
                    self.secaudit.report = Some(report);
                    self.secaudit.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("secaudit");
                    self.secaudit.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.ssl_view.certbot_rx {
            match rx.try_recv() {
                Ok(status) => {
                    self.ssl_view.certbot = Some(status);
                    self.ssl_view.certbot_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.ssl_view.certbot_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut cert_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.ssl_view.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    cert_done = Some(res);
                    self.ssl_view.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.ssl_view.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = cert_done {
            match res {
                Ok(msg) => {
                    self.ssl_view.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.refresh_if_idle(self.ssl_view.rx.is_some(), Self::refresh_ssl);
                }
                Err(e) => {
                    self.ssl_view.message = Some(format!("Certificate action failed: {}", e));
                    self.set_status(
                        format!("Certificate action failed: {}", e),
                        StatusKind::Error,
                    );
                }
            }
        }
        if let Some(rx) = &self.ssl_view.rx {
            match rx.try_recv() {
                Ok(certs) => {
                    self.finish_status_tag("ssl", "Refreshed", StatusKind::Ok);
                    self.ssl_view.certs = certs;
                    self.ssl_view.rx = None;
                    self.ssl_view.selected = self
                        .ssl_view
                        .selected
                        .min(self.ssl_view.certs.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("ssl");
                    self.ssl_view.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut probe: Option<Result<crate::ssl::CertInfo, String>> = None;
        if let Some(rx) = &self.ssl_view.probe_rx {
            match rx.try_recv() {
                Ok(res) => {
                    probe = Some(res);
                    self.ssl_view.probe_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.ssl_view.probe_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = probe {
            match res {
                Ok(cert) => {
                    self.ssl_view.message = Some(format!("Probed {}", cert.source));
                    self.set_status(format!("Probed {}", cert.source), StatusKind::Ok);
                    if let Some(existing) = self
                        .ssl_view
                        .certs
                        .iter_mut()
                        .find(|c| c.source == cert.source)
                    {
                        *existing = cert;
                    } else {
                        self.ssl_view.certs.push(cert);
                    }
                    self.ssl_view.certs.sort_by_key(|c| c.days_left);
                }
                Err(e) => {
                    let msg = format!("Probe failed: {}", e);
                    self.ssl_view.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.vpn.rx {
            match rx.try_recv() {
                Ok(snapshot) => {
                    self.finish_status_tag("vpn", "Refreshed", StatusKind::Ok);
                    self.vpn.snapshot = Some(snapshot);
                    self.vpn.rx = None;
                    let len = self.vpn_peer_rows().len();
                    self.vpn.selected_peer = self.vpn.selected_peer.min(len.saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("vpn");
                    self.vpn.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut vpn_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.vpn.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    vpn_done = Some(res);
                    self.vpn.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.vpn.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = vpn_done {
            match res {
                Ok(msg) => {
                    self.vpn.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.refresh_if_idle(self.vpn.rx.is_some(), Self::refresh_vpn);
                }
                Err(e) => {
                    self.vpn.message = Some(format!("VPN action failed: {}", e));
                    self.set_status(format!("VPN action failed: {}", e), StatusKind::Error);
                }
            }
        }
        let mut key_done: Option<Result<(String, String), String>> = None;
        if let Some(rx) = &self.vpn.gen_rx {
            match rx.try_recv() {
                Ok(res) => {
                    key_done = Some(res);
                    self.vpn.gen_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.vpn.gen_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = key_done {
            match res {
                Ok((public, private)) => {
                    let mut handled = false;
                    match self.overlay.as_mut() {
                        Some(Overlay::WgInterfaceWizard(modal)) => {
                            modal.private_key = private.clone();
                            modal.public_key = public.clone();
                            modal.error = None;
                            handled = true;
                        }
                        Some(Overlay::WgPeerWizard(modal)) => {
                            modal.public_key = public.clone();
                            modal.error = None;
                            self.vpn.generated_client_privkey =
                                Some((public.clone(), private.clone()));
                            handled = true;
                        }
                        _ => {}
                    }
                    if !handled {
                        // One-shot display only; nothing is written to disk or logs.
                        self.overlay = Some(Overlay::Confirm(ConfirmModal {
                            title: "Generated WireGuard keypair".into(),
                            lines: vec![
                                format!("Public key:  {}", public),
                                format!("Private key: {}", private),
                                "Shown once. Copy the private key now; it is never logged."
                                    .to_string(),
                            ],
                            action: ConfirmAction::Noop,
                            scroll: 0,
                        }));
                    }
                }
                Err(e) => {
                    let msg = format!("Key generation failed: {}", e);
                    if let Some(Overlay::WgInterfaceWizard(modal)) = self.overlay.as_mut() {
                        modal.error = Some(msg);
                    } else if let Some(Overlay::WgPeerWizard(modal)) = self.overlay.as_mut() {
                        modal.error = Some(msg);
                    } else {
                        self.vpn.message = Some(msg.clone());
                        self.set_status(msg, StatusKind::Error);
                    }
                }
            }
        }
        let mut psk_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.vpn.psk_rx {
            match rx.try_recv() {
                Ok(res) => {
                    psk_done = Some(res);
                    self.vpn.psk_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.vpn.psk_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = psk_done {
            match res {
                Ok(psk) => {
                    if let Some(Overlay::WgPeerWizard(modal)) = self.overlay.as_mut() {
                        modal.preshared_key = psk;
                        modal.error = None;
                    }
                }
                Err(e) => {
                    let msg = format!("Preshared key generation failed: {}", e);
                    if let Some(Overlay::WgPeerWizard(modal)) = self.overlay.as_mut() {
                        modal.error = Some(msg);
                    } else {
                        self.vpn.message = Some(msg.clone());
                        self.set_status(msg, StatusKind::Error);
                    }
                }
            }
        }
        if let Some(rx) = &self.tools.cleanup.rx {
            match rx.try_recv() {
                Ok(plan) => {
                    self.finish_status_tag("cleanup", "Refreshed", StatusKind::Ok);
                    self.tools.cleanup.plan = Some(plan);
                    self.tools.cleanup.rx = None;
                    self.tools.cleanup.cursor = 0;
                    self.tools.cleanup.scroll = 0;
                    self.tools.cleanup.last_cursor = usize::MAX;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("cleanup");
                    self.tools.cleanup.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools.cron.rx {
            match rx.try_recv() {
                Ok(entries) => {
                    self.finish_status_tag("cron_entries", "Refreshed", StatusKind::Ok);
                    self.tools.cron.entries = entries;
                    self.tools.cron.loaded = true;
                    self.tools.cron.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("cron_entries");
                    self.tools.cron.rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools.cron.managed_rx {
            match rx.try_recv() {
                Ok(jobs) => {
                    self.finish_status_tag("cron", "Refreshed", StatusKind::Ok);
                    self.tools.cron.managed = jobs;
                    self.tools.cron.managed_rx = None;
                    self.tools.cron.selected = self
                        .tools
                        .cron
                        .selected
                        .min(self.tools.cron.managed.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("cron");
                    self.tools.cron.managed_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.tools.cron.timers_rx {
            match rx.try_recv() {
                Ok(rows) => {
                    self.finish_status_tag("cron_timers", "Refreshed", StatusKind::Ok);
                    self.tools.cron.timers = rows;
                    self.tools.cron.timers_loaded = true;
                    self.tools.cron.timers_rx = None;
                    self.tools.cron.timer_selected = self
                        .tools
                        .cron
                        .timer_selected
                        .min(self.tools.cron.timers.len().saturating_sub(1));
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("cron_timers");
                    self.tools.cron.timers_rx = None
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut cron_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.tools.cron.action_rx {
            match rx.try_recv() {
                Ok(res) => {
                    cron_done = Some(res);
                    self.tools.cron.action_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.tools.cron.action_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = cron_done {
            match res {
                Ok(msg) => {
                    self.tools.cron.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                    self.tools.cron.rx = None;
                    self.refresh_if_idle(self.tools.cron.managed_rx.is_some(), Self::refresh_cron);
                    if self.cron_sub == 1 {
                        self.tools.cron.timers_rx = None;
                        self.tools.cron.timers_loaded = false;
                        self.refresh_timers();
                    }
                }
                Err(e) => {
                    self.tools.cron.message = Some(format!("Cron action failed: {}", e));
                    self.set_status(format!("Cron action failed: {}", e), StatusKind::Error);
                }
            }
        }
        if let Some(rx) = &self.tools.vps.rx {
            match rx.try_recv() {
                Ok(info) => {
                    self.finish_status_tag("vps", "Refreshed", StatusKind::Ok);
                    self.tools.vps.info = Some(info);
                    self.tools.vps.rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.clear_status_tag("vps");
                    self.tools.vps.rx = None
                }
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
                    self.refresh_if_idle(self.services.rx.is_some(), Self::refresh_services);
                }
                Err(e) => {
                    self.set_status(format!("{} failed: {}", label, e), StatusKind::Error);
                }
            }
        }
        let mut unit_view_done: Option<(String, Result<String, String>)> = None;
        if let Some(rx) = &self.services.unit_view_rx {
            match rx.try_recv() {
                Ok(res) => {
                    unit_view_done = Some(res);
                    self.services.unit_view_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.services.unit_view_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((unit, res)) = unit_view_done {
            match res {
                Ok(text) => {
                    let lines: Vec<String> = if text.trim().is_empty() {
                        vec!["(empty unit file)".to_string()]
                    } else {
                        text.lines().map(str::to_string).collect()
                    };
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("Unit {}", unit),
                        lines,
                        action: ConfirmAction::Noop,
                        scroll: 0,
                    }));
                }
                Err(e) => {
                    self.services.message = Some(format!("Could not read unit: {}", e));
                    self.set_status(format!("Could not read unit: {}", e), StatusKind::Error);
                }
            }
        }
        let mut backup_done: Option<Result<(String, usize), String>> = None;
        if let Some(rx) = &self.config_view.backup_rx {
            match rx.try_recv() {
                Ok(res) => {
                    backup_done = Some(res);
                    self.config_view.backup_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.config_view.backup_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = backup_done {
            match res {
                Ok((path, count)) => {
                    let msg = if self.dry_run {
                        format!("[dry-run] would back up {} file(s) to {}", count, path)
                    } else {
                        format!("Backed up {} file(s) to {}", count, path)
                    };
                    self.set_status(msg, StatusKind::Ok);
                }
                Err(e) => self.set_status(format!("Backup failed: {}", e), StatusKind::Error),
            }
        }
        let mut override_done: Option<Result<String, String>> = None;
        if let Some(rx) = &self.services.override_rx {
            match rx.try_recv() {
                Ok(res) => {
                    override_done = Some(res);
                    self.services.override_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.services.override_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = override_done {
            match res {
                Ok(msg) => {
                    self.services.message = Some(msg.clone());
                    self.set_status(msg, StatusKind::Ok);
                }
                Err(e) => {
                    self.services.message = Some(format!("Override failed: {}", e));
                    self.set_status(format!("Override failed: {}", e), StatusKind::Error);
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
            let silent = self.tools.update.silent_check;
            self.tools.update.checking = false;
            self.tools.update.silent_check = false;
            match res {
                Ok(Some(v)) => {
                    self.tools.update.message =
                        format!("Update available: v{} (press U to install)", v);
                    self.tools.update.latest = Some(v);
                }
                Ok(None) => {
                    if !silent {
                        self.tools.update.message =
                            format!("temper v{} is up to date", env!("CARGO_PKG_VERSION"));
                    }
                    self.tools.update.latest = None;
                }
                Err(e) => {
                    if !silent {
                        self.tools.update.message = format!("Update check failed: {}", e);
                    }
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
                    self.tools.update.latest = None;
                    self.refresh_install_status();
                    self.tools.update.message =
                        format!("Updated to v{} — restart temper to run the new version", v);
                    self.set_status(
                        format!("Updated to v{} — restart temper to run the new version", v),
                        StatusKind::Ok,
                    );
                }
                Err(e) => {
                    self.tools.update.message = format!("Update failed: {}", e);
                    self.set_status(format!("Update failed: {}", e), StatusKind::Error);
                }
            }
        }
        let mut binary_installed: Option<Result<String, String>> = None;
        if let Some(rx) = &self.tools.update.binary_install_rx {
            match rx.try_recv() {
                Ok(res) => {
                    binary_installed = Some(res);
                    self.tools.update.binary_install_rx = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.tools.update.installing_binary = false;
                    self.tools.update.binary_install_rx = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = binary_installed {
            self.tools.update.installing_binary = false;
            match res {
                Ok(path) => {
                    self.refresh_install_status();
                    self.tools.update.message = format!("Installed temper to {}", path);
                    self.set_status(format!("Installed temper to {}", path), StatusKind::Ok);
                }
                Err(e) => {
                    self.tools.update.message = format!("Install failed: {}", e);
                    self.set_status(format!("Install failed: {}", e), StatusKind::Error);
                }
            }
        }
        let mut guided_done: Option<Result<GuidedOutcome, String>> = None;
        if let Some(rx) = &self.guided_rx {
            match rx.try_recv() {
                Ok(res) => {
                    guided_done = Some(res);
                    self.guided_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.guided_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = guided_done {
            match res {
                Ok(outcome) => {
                    if let Some(zram) = outcome.zram {
                        self.settings.zram = zram.zram;
                        self.settings.zram_size = zram.size;
                        self.settings.zram_algo = zram.algo;
                        self.settings.zram_priority = zram.priority;
                    }
                    self.set_status(outcome.message, StatusKind::Ok);
                }
                Err(e) => self.set_status(format!("Action failed: {}", e), StatusKind::Error),
            }
            self.refresh_after_guided();
        }
    }

    /// Open About as a toggle: leaving it restores the exact section and pane
    /// focus the user came from, without resetting that view's scroll state.
    pub fn toggle_about(&mut self) {
        if self.section != Section::About {
            self.about_return = Some((self.section, self.nav_focus));
            self.switch_section(Section::About);
            return;
        }
        let (section, focus) = self
            .about_return
            .take()
            .unwrap_or((Section::Dashboard, NavFocus::Sidebar));
        self.section = section;
        self.active_tab = section.tab();
        self.nav_focus = focus;
        self.status = None;
    }

    fn clear_transient_view_messages(&mut self) {
        self.services.message = None;
        self.network.message = None;
        self.users.message = None;
        self.stacks.message = None;
        self.fail2ban.message = None;
        self.mac.message = None;
        self.containers.message = None;
        self.secaudit.message = None;
        self.ssl_view.message = None;
        self.vpn.message = None;
        self.storage.message = None;
        self.dns_hosts.message = None;
        self.proxy_view.message = None;
        self.sync_view.message = None;
        self.packages.message = None;
        self.kernel.message = None;
        self.tools.cron.message = None;
        self.ssh_view.message = None;
        self.tools.cleanup.message = None;
        self.tools.update.message.clear();
    }

    pub fn switch_section(&mut self, section: Section) {
        self.clear_transient_view_messages();
        if self.section == Section::Logs && section != Section::Logs {
            self.stop_live_follow();
        }
        if section != Section::About {
            self.about_return = None;
        }
        self.section = section;
        self.active_tab = section.tab();
        self.nav_focus = NavFocus::Content;
        self.status = None;
        if section == Section::About {
            self.refresh_install_status();
        }
        match section {
            Section::Dashboard => {
                self.system_state.subview = 0;
                self.system_state.scroll = 0;
                if self.system_state.dashboard.is_none() {
                    self.refresh_dashboard();
                }
            }
            Section::Diagnostics => {
                self.diagnostics_sub = 0;
                self.health.scroll = 0;
                if self.health.report.is_none() || self.health_rx.is_none() {
                    self.refresh_health();
                }
            }
            Section::Logs => {
                if self.logs.sources.is_empty() {
                    self.refresh_log_sources();
                } else if self.logs.lines.is_empty() && self.logs.rx.is_none() {
                    self.refresh_logs();
                }
            }
            Section::Host => self.open_tool(ToolKind::Quick),
            Section::Storage => self.open_tool(ToolKind::Storage),
            Section::Services => {
                if self.services.rows.is_empty() && self.services.rx.is_none() {
                    self.refresh_services();
                }
            }
            Section::Cron => {
                self.cron_sub = 0;
                self.open_tool(ToolKind::Cron);
            }
            Section::Containers => {
                self.open_tool(ToolKind::Stacks);
                match self.containers_sub {
                    1 => self.refresh_containers(),
                    2 => self.refresh_images(),
                    _ => {}
                }
                if self.containers.runtime.is_none() {
                    self.refresh_runtime();
                }
            }
            Section::Packages => {
                self.packages_sub = 0;
                self.open_tool(ToolKind::Packages);
            }
            Section::Kernel => {
                self.kernel_sub = 0;
                self.kernel.filter.clear();
                self.kernel.filter_editing = false;
                self.open_tool(ToolKind::Kernel);
            }
            Section::Interfaces => {
                self.network.subview = 0;
                self.network.selected = 0;
                self.network.scroll = 0;
                match self.interfaces_sub {
                    0 => self.ensure_network(),
                    1 => self.refresh_routes(),
                    _ => self.refresh_arp(),
                }
            }
            Section::Ports => {
                self.network.subview = 1 + self.ports_sub;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            Section::DnsHosts => {
                self.dns_sub = 0;
                self.open_tool(ToolKind::DnsHosts);
            }
            Section::Proxy => self.open_tool(ToolKind::Proxy),
            Section::Vpn => self.open_tool(ToolKind::Vpn),
            Section::Firewall => {
                self.network.subview = 3;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            Section::Fail2ban => self.open_tool(ToolKind::Fail2ban),
            Section::Mac => {
                self.mac_sub = 0;
                self.mac.filter.clear();
                self.mac.filter_editing = false;
                self.mac.explanation = None;
                self.mac.message = None;
                self.refresh_if_idle(self.mac.rx.is_some(), Self::refresh_mac);
            }
            Section::Ssh => {
                self.ssh_sub = 0;
                self.ssh_view.scroll = 0;
                self.refresh_if_idle(self.ssh_view.rx.is_some(), Self::refresh_ssh_config);
            }
            Section::Users => self.open_tool(ToolKind::Users),
            Section::Certs => self.open_tool(ToolKind::Ssl),
            Section::Audit => self.open_tool(ToolKind::SecurityAudit),
            Section::Setup => {}
            Section::Presets => self.open_tool(ToolKind::Sync),
            Section::Revert => {
                self.tools.active = Some(ToolKind::Revert);
                self.refresh_revert_state();
            }
            Section::State => self.open_tool(ToolKind::State),
            Section::About => {}
        }
    }

    fn switch_tab(&mut self, tab: Tab) {
        let section = match tab {
            Tab::System => Section::Dashboard,
            Tab::Setup => Section::Setup,
            Tab::Services => Section::Services,
            Tab::Network => Section::Interfaces,
            Tab::Logs => Section::Logs,
            Tab::Tools => Section::Host,
            Tab::About => Section::About,
        };
        if section == Section::About {
            self.toggle_about();
        } else {
            self.switch_section(section);
        }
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

    fn commit_choice_value(&mut self, target_key: &str, value: &str) {
        self.overlay = Some(Overlay::Input(InputModal {
            title: String::new(),
            prompt: String::new(),
            input: TextInput::new(value),
            masked: false,
            multiline: false,
            key: target_key.to_string(),
            env: None,
            default: None,
            hint: None,
        }));
        self.handle_overlay_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    fn open_choice_custom(&mut self, modal: &ChoiceModal) {
        let mut input = modal.custom_input.clone().unwrap_or_else(|| InputModal {
            title: modal.title.clone(),
            prompt: modal.prompt.clone(),
            input: TextInput::new(""),
            masked: false,
            multiline: false,
            key: modal.target_key.clone(),
            env: None,
            default: None,
            hint: None,
        });
        if input.key.is_empty() {
            input.key = modal.target_key.clone();
        }
        self.overlay = Some(Overlay::Input(input));
    }

    fn open_enum_picker(&mut self, meta: &'static SettingMeta) {
        let options = match meta.kind {
            SettingKind::Enum(options) | SettingKind::SelectOrCustom(options) => options,
            _ => return,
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
                    SettingKind::Enum(_) | SettingKind::SelectOrCustom(_) => {
                        self.open_enum_picker(meta)
                    }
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
                    } else if matches!(
                        meta.kind,
                        SettingKind::Enum(_) | SettingKind::SelectOrCustom(_)
                    ) {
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
                    SettingKind::Enum(_) | SettingKind::SelectOrCustom(_) => {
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
            let previous_admin = self.settings.admin_user.clone();
            let changed = meta::reset_setting(&mut self.settings, key);
            self.refresh_target_user_if_changed(&previous_admin);
            if changed {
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
        let count = meta::module_modified_count(&self.settings, &self.applied_settings, &module);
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

    pub fn refresh_target_user(&mut self) {
        self.resolved_target_user = crate::sys::TargetUser::resolve(&self.settings.admin_user);
        let target = &self.resolved_target_user;
        self.containers.podman_scope = if !target.is_root
            && target.exists
            && !target.name.trim().is_empty()
            && crate::containers::has_containers_user_config(&target.home)
        {
            Some(crate::containers::PodmanConfigScope::User(
                target.name.clone(),
            ))
        } else {
            None
        };
    }

    pub fn effective_podman_config_scope(&self) -> crate::containers::PodmanConfigScope {
        self.containers
            .podman_scope
            .clone()
            .unwrap_or(crate::containers::PodmanConfigScope::System)
    }

    fn podman_config_scope_options(&self) -> Vec<(String, String, String)> {
        let mut options = vec![(
            "system".to_string(),
            "System (/etc/containers)".to_string(),
            "Write /etc/containers drop-ins; rootless user overrides are reported as warnings"
                .to_string(),
        )];
        let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        if !self.resolved_target_user.is_root
            && self.resolved_target_user.exists
            && !self.resolved_target_user.name.trim().is_empty()
        {
            names.insert(self.resolved_target_user.name.clone());
        }
        if let Some(runtime) = &self.containers.runtime {
            for user in &runtime.rootless_users {
                names.insert(user.name.clone());
            }
        }
        for name in names {
            options.push((
                format!("user:{}", name),
                format!("User: {} (~/.config/containers)", name),
                format!("Write ~/.config/containers drop-ins for {}", name),
            ));
        }
        options
    }

    fn refresh_target_user_if_changed(&mut self, previous_admin_user: &str) {
        if previous_admin_user != self.settings.admin_user {
            self.refresh_target_user();
            self.refresh_target_user_views();
        }
    }

    pub fn refresh_target_user_views(&mut self) {
        self.stacks.rx = None;
        self.stacks.action_rx = None;
        self.stacks.pending_logs = false;
        self.stacks.logs = None;
        self.stacks.stacks.clear();
        self.stacks.selected = 0;
        self.refresh_stacks();

        self.containers.rx = None;
        self.containers.action_rx = None;
        self.containers.pending_logs = false;
        self.containers.logs = None;
        self.containers.rows.clear();
        self.containers.selected = 0;
        self.refresh_containers();

        self.containers.images_rx = None;
        self.containers.image_action_rx = None;
        self.containers.images.clear();
        self.containers.images_loaded = false;
        self.containers.image_selected = 0;
        self.containers.image_last_selected = None;
        self.refresh_images();

        self.containers.runtime_rx = None;
        self.containers.runtime = None;
        self.containers.runtime_last_selected = None;
        self.refresh_runtime();

        self.ssh_view.rx = None;
        self.ssh_view.load = None;
        self.ssh_view.draft = crate::sshcfg::SshConfig::default();
        self.ssh_view.loaded = crate::sshcfg::SshConfig::default();
        self.ssh_view.selected = 0;
        self.ssh_view.last_selected = None;
        self.refresh_ssh_config();
    }

    fn target_user_switcher_options(&self) -> Vec<(String, String, String)> {
        let mut options = vec![(
            "root".to_string(),
            "root (system / root account only)".to_string(),
            String::new(),
        )];
        let passwd_text = fs::read_to_string("/etc/passwd").unwrap_or_default();
        let group_text = fs::read_to_string("/etc/group").unwrap_or_default();
        let groups = crate::users::parse_group(&group_text);
        let current_login = crate::users::current_user();
        let subuid = fs::read_to_string("/etc/subuid").unwrap_or_default();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for entry in crate::users::parse_passwd(&passwd_text) {
            if entry.uid < 1000 || entry.uid == 65534 {
                continue;
            }
            if entry.name.eq_ignore_ascii_case("root") || !seen.insert(entry.name.clone()) {
                continue;
            }
            let mut tags: Vec<&str> = Vec::new();
            if !current_login.trim().is_empty() && entry.name == current_login.trim() {
                tags.push("current login");
            }
            let home = PathBuf::from(&entry.home);
            let has_podman = home.join(".config/containers").is_dir()
                || home.join(".local/share/containers").is_dir()
                || subuid
                    .lines()
                    .any(|line| line.trim_start().starts_with(&format!("{}:", entry.name)));
            if has_podman {
                tags.push("podman");
            }
            let user_groups = crate::users::groups_for(&entry.name, entry.gid, &groups);
            let has_sudoers =
                PathBuf::from(format!("/etc/sudoers.d/90-temper-{}", entry.name)).is_file();
            if user_groups.iter().any(|g| g == "sudo" || g == "wheel") || has_sudoers {
                tags.push("sudo");
            }
            let mut label = entry.name.clone();
            for tag in tags {
                label.push_str(&format!(" ({})", tag));
            }
            options.push((
                entry.name.clone(),
                label,
                format!("uid {} · {}", entry.uid, entry.home),
            ));
        }
        options
    }

    pub fn open_target_user_switcher(&mut self) {
        let current = if self.settings.admin_user.trim().is_empty() {
            self.resolved_target_user.name.clone()
        } else {
            self.settings.admin_user.trim().to_string()
        };
        let options = self.target_user_switcher_options();
        let modal = make_choice_modal(
            "Target User — active account for all modules",
            "All user-scoped settings (SSH, rootless Podman, ~/.config, shell) apply to this account.",
            "target_user",
            &current,
            options,
            true,
        );
        self.overlay = Some(Overlay::Choice(modal));
    }

    fn commit_target_user(&mut self, raw: &str) {
        let value = raw.trim().to_string();
        self.settings.set("target_user", value);
        self.refresh_target_user();
        let save_error = self.save_state_after_action().err();
        let name = self.resolved_target_user.name.clone();
        match save_error {
            Some(e) => self.set_status(
                format!("Target user set to {} (state not saved: {})", name, e),
                StatusKind::Warn,
            ),
            None => self.set_status(format!("Target user set to {}", name), StatusKind::Ok),
        }
        self.refresh_target_user_views();
    }

    fn make_action_ctx(&mut self) -> Ctx {
        let mut ctx = if let Some(mut c) = self.pending_ctx.take() {
            c.settings = self.settings.clone();
            c.target_user = crate::sys::TargetUser::resolve(&c.settings.admin_user);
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
        if self.current_module() != "proxy" && self.section != Section::Proxy {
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
                self.applied_settings = self.settings.clone();
                self.set_status(msg, StatusKind::Ok);
            }
            Err(e) => {
                self.set_status(format!("Proxy action failed: {}", e), StatusKind::Error);
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        if self.overlay.is_none() && self.active_tab == Tab::Logs && self.logs.search_editing {
            self.logs.search.handle_paste(text);
            return;
        }
        if self.overlay.is_none()
            && self.active_tab == Tab::Services
            && self.services.filter_editing
        {
            self.services.filter.handle_paste(text);
            self.services.selected = 0;
            self.services.last_selected = None;
            return;
        }
        if self.overlay.is_none()
            && self.section == Section::Packages
            && (self.packages_sub == 1 || self.packages_sub == 2)
            && self.packages.filter_editing
        {
            self.packages.filter.handle_paste(text);
            if self.packages_sub == 1 {
                self.packages.installed_selected = 0;
                self.packages.installed_last_selected = None;
            } else {
                self.packages.repo_selected = 0;
                self.packages.repo_last_selected = None;
            }
            return;
        }
        if self.overlay.is_none()
            && self.section == Section::Kernel
            && (self.kernel_sub == 0 || self.kernel_sub == 1)
            && self.kernel.filter_editing
        {
            self.kernel.filter.handle_paste(text);
            if self.kernel_sub == 0 {
                self.kernel.sysctl_selected = 0;
                self.kernel.sysctl_last_selected = None;
            } else {
                self.kernel.modules_selected = 0;
                self.kernel.modules_last_selected = None;
            }
            return;
        }
        if self.overlay.is_none() && self.section == Section::Mac && self.mac.filter_editing {
            self.mac.filter.handle_paste(text);
            self.reset_mac_filter_selection();
            return;
        }
        match self.overlay.as_mut() {
            Some(Overlay::ServiceWizard(modal)) => {
                if let Some(input) = modal.editing.as_mut() {
                    input.handle_paste(text);
                }
            }
            Some(Overlay::WgInterfaceWizard(modal)) => {
                if let Some(input) = modal.editing.as_mut() {
                    input.handle_paste(text);
                }
            }
            Some(Overlay::WgPeerWizard(modal)) => {
                if let Some(input) = modal.editing.as_mut() {
                    input.handle_paste(text);
                }
            }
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
        // While a text field is being edited (Setup filter or Logs search),
        // every key except Ctrl+C belongs to that field: q, i, ?, digits,
        // brackets and focus keys must never leak into global shortcuts.
        let editing_text = (self.active_tab == Tab::Setup && self.setup.filter_editing)
            || (self.active_tab == Tab::Logs && self.logs.search_editing)
            || (self.active_tab == Tab::Services && self.services.filter_editing)
            || (self.section == Section::Packages
                && (self.packages_sub == 1 || self.packages_sub == 2)
                && self.packages.filter_editing)
            || (self.section == Section::Kernel
                && (self.kernel_sub == 0 || self.kernel_sub == 1)
                && self.kernel.filter_editing)
            || (self.section == Section::Mac && self.mac.filter_editing);
        if editing_text {
            match self.active_tab {
                Tab::Setup => self.key_setup(key),
                Tab::Services => self.key_services(key),
                Tab::Logs => self.key_logs(key),
                _ => match self.section {
                    Section::Packages => self.key_packages(key),
                    Section::Kernel => self.key_kernel(key),
                    Section::Mac => self.key_mac(key),
                    _ => {}
                },
            }
            return;
        }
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
        if is_ctrl && matches!(key.code, KeyCode::Char('u') | KeyCode::Char('U')) {
            self.open_target_user_switcher();
            return;
        }
        if key.code == KeyCode::F(1) || (key.code == KeyCode::Char('i') && !is_ctrl && !is_alt) {
            self.toggle_about();
            return;
        }
        if matches!(key.code, KeyCode::Char('?')) {
            self.open_help();
            return;
        }
        // Sync and the Logs viewer own the 1/2/3 keys (format and severity
        // pills), so the legacy tab switcher must not steal them.
        let owns_digits = self.section == Section::Presets
            || (self.section == Section::Logs && self.logs.focus == LogsFocus::Viewer);
        if !owns_digits {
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
        if key.code == KeyCode::Char('q') {
            self.should_quit = true;
            self.aborted = self.last_run.is_none();
            return;
        }
        // Esc always walks one level out: filter -> tree -> modules -> sidebar,
        // or straight back to the sidebar from any other content view.
        if key.code == KeyCode::Esc {
            if self.section == Section::About {
                self.toggle_about();
                return;
            }
            if self.active_tab == Tab::Tools
                && self.tools.active == Some(ToolKind::Sync)
                && self.sync_view.focus == SyncFocus::Preview
            {
                self.sync_view.focus = SyncFocus::Controls;
                return;
            }
            if self.nav_focus == NavFocus::Sidebar {
                self.nav_focus = NavFocus::Content;
                return;
            }
            if self.active_tab == Tab::Setup {
                if self.setup.filter_editing || !self.setup.filter.is_empty() {
                    self.key_setup(key);
                    return;
                }
                if self.setup.focus == Focus::Tree {
                    self.setup.focus = Focus::Modules;
                    return;
                }
            }
            if self.active_tab == Tab::Tools
                && self.tools.active == Some(ToolKind::Users)
                && self.users.focus == UsersFocus::Details
            {
                self.users.focus = UsersFocus::Accounts;
                return;
            }
            if self.active_tab == Tab::Tools
                && self.tools.active == Some(ToolKind::Stacks)
                && self.stacks.focus == StacksFocus::Details
            {
                self.stacks.focus = StacksFocus::List;
                return;
            }
            if self.active_tab == Tab::Tools
                && self.tools.active == Some(ToolKind::Fail2ban)
                && self.fail2ban.focus == Fail2banFocus::BannedIps
            {
                self.fail2ban.focus = Fail2banFocus::Jails;
                return;
            }
            if self.active_tab == Tab::Logs {
                if self.logs.search_editing || !self.logs.search.value().is_empty() {
                    self.logs.search = TextInput::new("");
                    self.logs.search_editing = false;
                    return;
                }
                if self.logs.focus == LogsFocus::Viewer {
                    self.logs.focus = LogsFocus::Sources;
                    return;
                }
            }
            if self.section == Section::Packages
                && (self.packages_sub == 1 || self.packages_sub == 2)
                && !self.packages.filter.value().is_empty()
            {
                self.packages.filter.clear();
                if self.packages_sub == 1 {
                    self.packages.installed_selected = 0;
                    self.packages.installed_last_selected = None;
                } else {
                    self.packages.repo_selected = 0;
                    self.packages.repo_last_selected = None;
                }
                return;
            }
            if self.section == Section::Kernel
                && (self.kernel_sub == 0 || self.kernel_sub == 1)
                && !self.kernel.filter.value().is_empty()
            {
                self.kernel.filter.clear();
                if self.kernel_sub == 0 {
                    self.kernel.sysctl_selected = 0;
                    self.kernel.sysctl_last_selected = None;
                } else {
                    self.kernel.modules_selected = 0;
                    self.kernel.modules_last_selected = None;
                }
                return;
            }
            if self.active_tab == Tab::Services && !self.services.filter.value().is_empty() {
                self.services.filter.clear();
                self.services.selected = 0;
                self.services.last_selected = None;
                return;
            }
            if self.section == Section::Mac && !self.mac.filter.value().is_empty() {
                self.mac.filter.clear();
                self.mac.filter_editing = false;
                self.reset_mac_filter_selection();
                return;
            }
            self.focus_sidebar();
            return;
        }
        // ← at the left edge of content returns to the sidebar. Inner panes
        // (Setup tree, Network ports/connections, later log sources) keep it.
        if key.code == KeyCode::Left
            && !is_ctrl
            && !is_alt
            && self.nav_focus == NavFocus::Content
            && self.content_left_boundary()
        {
            self.focus_sidebar();
            return;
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
        if let Some(len) = self.subview_len() {
            if self.section == Section::Fail2ban && self.fail2ban_sub == 0 {
                match key.code {
                    KeyCode::Right if self.fail2ban.focus == Fail2banFocus::Jails => {
                        self.fail2ban.focus = Fail2banFocus::BannedIps;
                        self.fail2ban.ip_selected = 0;
                        return;
                    }
                    KeyCode::Left if self.fail2ban.focus == Fail2banFocus::BannedIps => {
                        self.fail2ban.focus = Fail2banFocus::Jails;
                        return;
                    }
                    _ => {}
                }
            }
            if self.section == Section::Vpn && key.code == KeyCode::Tab {
                self.set_active_sub((self.vpn_sub + 1) % 3);
                return;
            }
            match key.code {
                KeyCode::Left => {
                    // The Stacks sub-tab keeps its own two-pane navigation.
                    if self.section == Section::Containers
                        && self.containers_sub == 0
                        && self.stacks.focus == StacksFocus::Details
                    {
                        self.stacks.focus = StacksFocus::List;
                        return;
                    }
                    let current = self.active_sub();
                    if current == 0 {
                        self.focus_sidebar();
                    } else {
                        self.set_active_sub(current - 1);
                    }
                    return;
                }
                KeyCode::Right => {
                    if self.section == Section::Containers
                        && self.containers_sub == 0
                        && self.stacks.focus == StacksFocus::List
                    {
                        self.stacks.focus = StacksFocus::Details;
                        self.stacks.last_action = usize::MAX;
                        return;
                    }
                    self.set_active_sub((self.active_sub() + 1) % len);
                    return;
                }
                _ => {}
            }
            match self.section {
                Section::Diagnostics => self.key_diagnostics(key),
                Section::Storage => self.key_storage(key),
                Section::Ports => self.key_network(key),
                Section::DnsHosts => self.key_dns_hosts(key),
                Section::Interfaces => self.key_interfaces(key),
                Section::State => self.key_state(key),
                Section::Containers => self.key_containers(key),
                Section::Cron => self.key_cron(key),
                Section::Packages => self.key_packages(key),
                Section::Kernel => self.key_kernel(key),
                Section::Ssh => self.key_ssh(key),
                Section::Fail2ban => self.key_fail2ban(key),
                Section::Mac => self.key_mac(key),
                Section::Vpn => self.key_vpn(key),
                _ => {}
            }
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
            ScrollArea::System => {
                let next = self.scroll_clamped(self.system_state.scroll, delta, area);
                self.system_state.scroll = next;
            }
            ScrollArea::StacksList => {
                let len = self.stacks.stacks.len();
                if len > 0 {
                    let next = if delta >= 0 {
                        (self.stacks.selected + delta as usize).min(len - 1)
                    } else {
                        self.stacks.selected.saturating_sub(delta.unsigned_abs())
                    };
                    self.select_stack(next);
                }
            }
            ScrollArea::ContainersList => {
                let len = self.containers.rows.len();
                if len > 0 {
                    self.containers.selected = step_index(self.containers.selected, len, delta);
                    self.containers.logs = None;
                }
            }
            ScrollArea::ContainersRuntime => {
                let next = self.scroll_clamped(self.containers.runtime_scroll, delta, area);
                self.containers.runtime_scroll = next;
            }
            ScrollArea::Fail2banJails => {
                let len = self
                    .fail2ban
                    .snapshot
                    .as_ref()
                    .map(|s| s.jails.len())
                    .unwrap_or(0);
                if len > 0 {
                    self.fail2ban.selected = step_index(self.fail2ban.selected, len, delta);
                    self.fail2ban.ip_selected = 0;
                }
            }
            ScrollArea::Fail2banIps => {
                let len = self
                    .selected_jail()
                    .map(|j| j.banned_ips.len())
                    .unwrap_or(0);
                if len > 0 {
                    self.fail2ban.ip_selected = step_index(self.fail2ban.ip_selected, len, delta);
                }
            }
            ScrollArea::MacStatus => {
                let next = self.scroll_clamped(self.mac.status_scroll, delta, area);
                self.mac.status_scroll = next;
            }
            ScrollArea::MacList => {
                if self.mac_kind == crate::mac::MacKind::AppArmor {
                    match self.mac_sub {
                        1 => {
                            let len = self.mac_filtered_profiles().len();
                            if len > 0 {
                                self.mac.profiles_selected =
                                    step_index(self.mac.profiles_selected, len, delta);
                            }
                        }
                        _ => {
                            let len = self
                                .mac
                                .snapshot
                                .as_ref()
                                .map(|s| s.denials.len())
                                .unwrap_or(0);
                            if len > 0 {
                                self.mac.denials_selected =
                                    step_index(self.mac.denials_selected, len, delta);
                                self.mac.explanation = None;
                            }
                        }
                    }
                } else {
                    match self.mac_sub {
                        1 => {
                            let len = self.mac_filtered_booleans().len();
                            if len > 0 {
                                self.mac.booleans_selected =
                                    step_index(self.mac.booleans_selected, len, delta);
                            }
                        }
                        2 => {
                            let len = self.mac_filtered_ports().len();
                            if len > 0 {
                                self.mac.ports_selected =
                                    step_index(self.mac.ports_selected, len, delta);
                            }
                        }
                        _ => {
                            let len = self
                                .mac
                                .snapshot
                                .as_ref()
                                .map(|s| s.denials.len())
                                .unwrap_or(0);
                            if len > 0 {
                                self.mac.denials_selected =
                                    step_index(self.mac.denials_selected, len, delta);
                                self.mac.explanation = None;
                            }
                        }
                    }
                }
            }
            ScrollArea::NetInterfaces => {
                let next = self.scroll_clamped(self.network.iface_scroll, delta, area);
                self.network.iface_scroll = next;
            }
            ScrollArea::NetRoutes => {
                let next = self.scroll_clamped(self.network.route_scroll, delta, area);
                self.network.route_scroll = next;
            }
            ScrollArea::NetArp => {
                let next = self.scroll_clamped(self.network.arp_scroll, delta, area);
                self.network.arp_scroll = next;
            }
            ScrollArea::ContainersImages => {
                let len = self.containers.images.len();
                if len > 0 {
                    self.containers.image_selected =
                        step_index(self.containers.image_selected, len, delta);
                }
            }
            ScrollArea::PkgUpdates => {
                let len = self.packages.updates.len();
                if len > 0 {
                    self.packages.update_selected =
                        step_index(self.packages.update_selected, len, delta);
                }
            }
            ScrollArea::PkgInstalled => {
                let len = self.installed_rows().len();
                if len > 0 {
                    self.packages.installed_selected =
                        step_index(self.packages.installed_selected, len, delta);
                }
            }
            ScrollArea::PkgRepos => {
                let len = self.repo_rows().len();
                if len > 0 {
                    self.packages.repo_selected = if delta >= 0 {
                        (self.packages.repo_selected + delta as usize).min(len - 1)
                    } else {
                        self.packages
                            .repo_selected
                            .saturating_sub(delta.unsigned_abs())
                    };
                    self.packages.repo_last_selected = None;
                }
                let _ = area;
            }
            ScrollArea::KernelSysctl => {
                let len = self.sysctl_rows().len();
                if len > 0 {
                    self.kernel.sysctl_selected =
                        step_index(self.kernel.sysctl_selected, len, delta);
                }
            }
            ScrollArea::KernelModules => {
                let len = self.module_rows().len();
                if len > 0 {
                    self.kernel.modules_selected =
                        step_index(self.kernel.modules_selected, len, delta);
                }
            }
            ScrollArea::KernelLimits => {
                let next = self.scroll_clamped(self.kernel.limits_scroll, delta, area);
                self.kernel.limits_scroll = next;
            }
            ScrollArea::StorageDisks => {
                let next = self.scroll_clamped(self.storage.disks_scroll, delta, area);
                self.storage.disks_scroll = next;
            }
            ScrollArea::StorageMounts => {
                let len = self.visible_mounts().len();
                if len > 0 {
                    self.storage.mounts_selected =
                        step_index(self.storage.mounts_selected, len, delta);
                    self.storage.mounts_last_selected = None;
                }
            }
            ScrollArea::StorageSwaps => {
                let len = self
                    .storage
                    .snapshot
                    .as_ref()
                    .map(|s| s.swaps.len())
                    .unwrap_or(0);
                if len > 0 {
                    self.storage.swap_selected = step_index(self.storage.swap_selected, len, delta);
                    self.storage.swap_last_selected = None;
                }
            }
            ScrollArea::CronList => {
                let len = self.tools.cron.managed.len();
                if len > 0 {
                    self.tools.cron.selected = step_index(self.tools.cron.selected, len, delta);
                }
            }
            ScrollArea::TimersList => {
                let len = self.tools.cron.timers.len();
                if len > 0 {
                    self.tools.cron.timer_selected =
                        step_index(self.tools.cron.timer_selected, len, delta);
                }
            }
            ScrollArea::SshConfig => {
                let visible = crate::sshcfg::visible_field_count(self.ssh_view.penalty_supported());
                if visible > 0 {
                    self.ssh_view.selected = step_index(self.ssh_view.selected, visible, delta);
                }
            }
            ScrollArea::SshLogins => {
                let len = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| s.logins.len())
                    .unwrap_or(0);
                if len > 0 {
                    self.ssh_view.login_selected =
                        step_index(self.ssh_view.login_selected, len, delta);
                }
            }
            ScrollArea::SyncControls => {
                let next = self.scroll_clamped(self.sync_view.controls_scroll, delta, area);
                self.sync_view.controls_scroll = next;
            }
            ScrollArea::Triage => {
                let next = self.scroll_clamped(self.triage.scroll, delta, area);
                self.triage.scroll = next;
            }
            ScrollArea::Vpn => match self.vpn_sub {
                0 => {
                    let len = self.vpn_interface_rows().len();
                    if len > 0 {
                        let next = if delta >= 0 {
                            (self.vpn.iface_selected + delta as usize).min(len - 1)
                        } else {
                            self.vpn.iface_selected.saturating_sub(delta.unsigned_abs())
                        };
                        self.vpn.iface_selected = next;
                    }
                }
                1 => {
                    let len = self.vpn_peer_rows().len();
                    if len > 0 {
                        let next = if delta >= 0 {
                            (self.vpn.selected_peer + delta as usize).min(len - 1)
                        } else {
                            self.vpn.selected_peer.saturating_sub(delta.unsigned_abs())
                        };
                        self.vpn.selected_peer = next;
                        self.vpn.last_selected = None;
                    }
                }
                _ => {
                    let next = self.scroll_clamped(self.vpn.scroll, delta, area);
                    self.vpn.scroll = next;
                }
            },
            ScrollArea::UsersAccounts => {
                let len = self.users.accounts.len();
                if len > 0 {
                    let next = if delta >= 0 {
                        (self.users.selected + delta as usize).min(len - 1)
                    } else {
                        self.users.selected.saturating_sub(delta.unsigned_abs())
                    };
                    self.users.selected = next;
                }
            }
            ScrollArea::DashboardHw => {
                let next = self.scroll_clamped(self.system_state.hw_scroll, delta, area);
                self.system_state.hw_scroll = next;
            }
            ScrollArea::DashboardNet => {
                let next = self.scroll_clamped(self.system_state.net_scroll, delta, area);
                self.system_state.net_scroll = next;
            }
            ScrollArea::Health => {
                let next = self.scroll_clamped(self.health.scroll, delta, area);
                self.health.scroll = next;
            }
            ScrollArea::About => {
                let next = self.scroll_clamped(self.about_scroll, delta, area);
                self.about_scroll = next;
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
                let next = self.scroll_clamped(self.services.scroll, delta, area);
                self.services.scroll = next;
            }
            ScrollArea::Network => {
                let next = self.scroll_clamped(self.network.scroll, delta, area);
                self.network.scroll = next;
            }
            ScrollArea::Logs => {
                let next = self.scroll_clamped(self.logs.scroll, delta, area);
                self.logs.scroll = next;
                self.logs.auto_scroll = false;
            }
            ScrollArea::LogSources => {
                let max = self
                    .scroll_max
                    .get(&ScrollArea::LogSources)
                    .copied()
                    .unwrap_or(0);
                self.logs.sources_scroll =
                    HitMap::scroll_delta(self.logs.sources_scroll, delta, max);
            }
            ScrollArea::ToolsBody => {
                if self.section == Section::Diagnostics && self.diagnostics_sub == 2 {
                    let next = self.scroll_clamped(self.tools.vps.scroll, delta, area);
                    self.tools.vps.scroll = next;
                    return;
                }
                match self.tools.active {
                    Some(ToolKind::Vps) => {
                        let next = self.scroll_clamped(self.tools.vps.scroll, delta, area);
                        self.tools.vps.scroll = next;
                    }
                    Some(ToolKind::Config) => {
                        let next = self.scroll_clamped(self.config_view.scroll, delta, area);
                        self.config_view.scroll = next;
                    }
                    Some(ToolKind::Storage) => {
                        if self.storage_sub == 3 {
                            let next = self.scroll_clamped(self.tools.cleanup.scroll, delta, area);
                            self.tools.cleanup.scroll = next;
                        }
                    }
                    Some(ToolKind::DnsHosts) => {
                        if self.dns_sub == 0 {
                            let next = self.scroll_clamped(self.dns_hosts.dns_scroll, delta, area);
                            self.dns_hosts.dns_scroll = next;
                        } else {
                            let len = self.dns_hosts.entries.len();
                            if len > 0 {
                                self.dns_hosts.selected =
                                    step_index(self.dns_hosts.selected, len, delta);
                            }
                        }
                    }
                    Some(ToolKind::Proxy) => {
                        let next = self.scroll_clamped(self.proxy_view.scroll, delta, area);
                        self.proxy_view.scroll = next;
                    }
                    Some(ToolKind::State) => {
                        if self.state_sub == 2 {
                            let len = self.sorted_audit_records().len();
                            if len > 0 {
                                self.tools.audit.selected =
                                    step_index(self.tools.audit.selected, len, delta);
                            }
                        } else {
                            let next = self.scroll_clamped(self.config_view.scroll, delta, area);
                            self.config_view.scroll = next;
                        }
                    }
                    Some(ToolKind::Sync) => {
                        let next = self.scroll_clamped(self.sync_view.scroll, delta, area);
                        self.sync_view.scroll = next;
                    }
                    Some(ToolKind::Cleanup) => {
                        let next = self.scroll_clamped(self.tools.cleanup.scroll, delta, area);
                        self.tools.cleanup.scroll = next;
                    }
                    Some(ToolKind::Cron) => {
                        if self.cron_sub == 1 {
                            let len = self.tools.cron.timers.len();
                            if len > 0 {
                                self.tools.cron.timer_selected =
                                    step_index(self.tools.cron.timer_selected, len, delta);
                            }
                        } else {
                            let len = self.tools.cron.managed.len();
                            if len > 0 {
                                self.tools.cron.selected =
                                    step_index(self.tools.cron.selected, len, delta);
                            }
                        }
                    }
                    Some(ToolKind::Audit) => {
                        let len = self.sorted_audit_records().len();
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
                        let next = self.scroll_clamped(self.tools.quick.scroll, delta, area);
                        self.tools.quick.scroll = next;
                    }
                    Some(ToolKind::Users) => {
                        let next = self.scroll_clamped(self.users.detail_scroll, delta, area);
                        self.users.detail_scroll = next;
                    }
                    Some(ToolKind::Stacks) => {
                        if self.section == Section::Containers && self.containers_sub == 1 {
                            let max = self
                                .scroll_max
                                .get(&ScrollArea::ToolsBody)
                                .copied()
                                .unwrap_or(0);
                            self.containers.logs_scroll =
                                HitMap::scroll_delta(self.containers.logs_scroll, delta, max);
                        } else {
                            let next = self.scroll_clamped(self.stacks.detail_scroll, delta, area);
                            self.stacks.detail_scroll = next;
                        }
                    }
                    Some(ToolKind::Fail2ban) => {
                        let next = self.scroll_clamped(self.fail2ban.detail_scroll, delta, area);
                        self.fail2ban.detail_scroll = next;
                    }
                    Some(ToolKind::SecurityAudit) => {
                        let len = self
                            .secaudit
                            .report
                            .as_ref()
                            .map(|r| r.checks.len())
                            .unwrap_or(0);
                        if len > 0 {
                            self.secaudit.selected = step_index(self.secaudit.selected, len, delta);
                        }
                    }
                    Some(ToolKind::Ssl) => {
                        let len = self.ssl_view.certs.len();
                        if len > 0 {
                            self.ssl_view.selected = step_index(self.ssl_view.selected, len, delta);
                        }
                    }
                    _ => {}
                }
            }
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
                let dns_mode_len = self.dns_mode_options().len();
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
                            SettingKind::SelectOrCustom(options) => options.len() + 1,
                            _ => 0,
                        };
                        modal.selected = step_index(modal.selected, len, delta);
                    }
                    Overlay::Choice(modal) => {
                        let len = modal.options.len() + usize::from(modal.allow_custom);
                        modal.selected = step_index(modal.selected, len, delta);
                    }
                    Overlay::Presets(modal) => {
                        modal.selected = step_index(modal.selected, PRESETS.len(), delta);
                    }
                    Overlay::DnsPresets(modal) => {
                        modal.selected =
                            step_index(modal.selected, crate::dns::DNS_PRESETS.len(), delta);
                    }
                    Overlay::DnsMode(modal) => {
                        modal.selected = step_index(modal.selected, dns_mode_len, delta);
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
                        SettingKind::SelectOrCustom(options) => options.len() + 1,
                        _ => 0,
                    };
                    modal.selected = step_index(modal.selected, len, delta);
                }
            }
            ScrollArea::ChoiceList => {
                if let Some(Overlay::Choice(modal)) = self.overlay.as_mut() {
                    let len = modal.options.len() + usize::from(modal.allow_custom);
                    modal.selected = step_index(modal.selected, len, delta);
                }
            }
            ScrollArea::PickerList => {
                if let Some(Overlay::Picker(modal)) = self.overlay.as_mut() {
                    modal.selected = step_index(modal.selected, modal.items.len(), delta);
                }
            }
            ScrollArea::PresetsList => {
                if let Some(Overlay::Presets(modal)) = self.overlay.as_mut() {
                    modal.selected = step_index(modal.selected, PRESETS.len(), delta);
                }
                if let Some(Overlay::DnsPresets(modal)) = self.overlay.as_mut() {
                    modal.selected =
                        step_index(modal.selected, crate::dns::DNS_PRESETS.len(), delta);
                }
            }
        }
    }

    fn apply_sort_click(&mut self, idx: usize) {
        use crate::tui::hitmap::SortDir;
        match self.section {
            Section::Services => {
                let idx = idx.min(3);
                click_sort(
                    &mut self.services.sort_col,
                    &mut self.services.sort_dir,
                    idx,
                    |_| SortDir::Asc,
                );
                self.services.selected = 0;
                self.services.last_selected = None;
            }
            Section::Ports | Section::Firewall => match self.network.subview {
                1 => {
                    let idx = idx.min(5);
                    click_sort(
                        &mut self.network.port_sort_col,
                        &mut self.network.port_sort_dir,
                        idx,
                        |_| SortDir::Asc,
                    );
                }
                2 => {
                    let idx = idx.min(5);
                    click_sort(
                        &mut self.network.remote_sort_col,
                        &mut self.network.remote_sort_dir,
                        idx,
                        |i| {
                            if (1..=4).contains(&i) {
                                SortDir::Desc
                            } else {
                                SortDir::Asc
                            }
                        },
                    );
                }
                _ => {
                    let idx = idx.min(4);
                    click_sort(
                        &mut self.network.fw_sort_col,
                        &mut self.network.fw_sort_dir,
                        idx,
                        |_| SortDir::Asc,
                    );
                }
            },
            Section::Packages if self.packages_sub == 2 => {
                click_sort(
                    &mut self.packages.repo_sort_col,
                    &mut self.packages.repo_sort_dir,
                    idx.min(3),
                    |_| SortDir::Asc,
                );
                self.packages.repo_selected = 0;
                self.packages.repo_last_selected = None;
            }
            Section::State if self.state_sub == 2 => {
                self.apply_audit_sort_click(idx);
            }
            _ if self.tools.active == Some(ToolKind::Audit) => {
                self.apply_audit_sort_click(idx);
            }
            _ => {}
        }
    }

    fn apply_audit_sort_click(&mut self, idx: usize) {
        click_sort(
            &mut self.tools.audit.sort_col,
            &mut self.tools.audit.sort_dir,
            idx.min(5),
            |i| {
                if i == 0 {
                    crate::tui::hitmap::SortDir::Desc
                } else {
                    crate::tui::hitmap::SortDir::Asc
                }
            },
        );
        self.tools.audit.selected = 0;
        self.tools.audit.scroll = 0;
    }

    pub fn handle_hit(&mut self, action: HitAction) {
        // Any click on content or a footer key hands keyboard focus back to
        // the content pane; sidebar destinations keep their own routing. While
        // a modal is open, dismissing it must not steal focus from where the
        // user came from.
        if self.overlay.is_none()
            && matches!(
                &action,
                HitAction::LogSourceRow(_)
                    | HitAction::LogSeverity(_)
                    | HitAction::LogToggleLive
                    | HitAction::LogSearch
                    | HitAction::SetupModule(_)
                    | HitAction::SetupModuleToggle(_)
                    | HitAction::SetupRow(_)
                    | HitAction::ServiceRow(_)
                    | HitAction::NetworkRow(_)
                    | HitAction::QuickRow(_)
                    | HitAction::CronRow(_)
                    | HitAction::AuditRow(_)
                    | HitAction::CleanupRow(_)
                    | HitAction::RevertRow(_)
                    | HitAction::AccountRow(_)
                    | HitAction::UserAction(_)
                    | HitAction::StackRow(_)
                    | HitAction::StackActionRow(_)
                    | HitAction::ContainerRow(_)
                    | HitAction::ImageRow(_)
                    | HitAction::RuntimeSettingRow(_)
                    | HitAction::Fail2banConfigRow(_)
                    | HitAction::Fail2banJailRow(_)
                    | HitAction::Fail2banIpRow(_)
                    | HitAction::MacStatusRow(_)
                    | HitAction::MacBooleanRow(_)
                    | HitAction::MacProfileRow(_)
                    | HitAction::MacPortRow(_)
                    | HitAction::MacDenialRow(_)
                    | HitAction::TimerRow(_)
                    | HitAction::SshFieldRow(_)
                    | HitAction::SshLoginRow(_)
                    | HitAction::PkgUpdateRow(_)
                    | HitAction::PkgInstalledRow(_)
                    | HitAction::PkgRepoRow(_)
                    | HitAction::SysctlRow(_)
                    | HitAction::KernelModuleRow(_)
                    | HitAction::KernelLimitRow(_)
                    | HitAction::MountRow(_)
                    | HitAction::SwapRow(_)
                    | HitAction::IfaceRow(_)
                    | HitAction::RouteRow(_)
                    | HitAction::ArpRow(_)
                    | HitAction::VpnIfaceRow(_)
                    | HitAction::VpnPeerRow(_)
                    | HitAction::WgIfaceWizardRow(_)
                    | HitAction::WgIfaceWizardSave
                    | HitAction::WgPeerWizardRow(_)
                    | HitAction::WgPeerWizardSave
                    | HitAction::SecAuditRow(_)
                    | HitAction::SslRow(_)
                    | HitAction::SubView(_)
                    | HitAction::DnsHostRow(_)
                    | HitAction::DnsFieldRow(_)
                    | HitAction::ProxyRow(_)
                    | HitAction::PackageRow(_)
                    | HitAction::PackageAddCustom
                    | HitAction::ChecklistRow(_)
                    | HitAction::CommandRow(_)
                    | HitAction::SelectOption(_)
                    | HitAction::ChoiceOption(_)
                    | HitAction::PresetOption(_)
                    | HitAction::OpenProxyTargets
                    | HitAction::OpenPackages
                    | HitAction::OpenPresets
                    | HitAction::FooterKey(_)
                    | HitAction::SortColumn(_)
            )
        {
            self.nav_focus = NavFocus::Content;
        }
        match action {
            HitAction::Noop => {}
            HitAction::SortColumn(idx) => self.apply_sort_click(idx),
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
            HitAction::SubView(idx) => self.set_active_sub(idx),
            HitAction::LogSourceRow(idx) => {
                self.select_log_source(idx);
                self.logs.focus = LogsFocus::Viewer;
            }
            HitAction::LogSeverity(idx) => {
                let severity = match idx {
                    1 => crate::logs::SeverityFilter::Warn,
                    2 => crate::logs::SeverityFilter::Error,
                    _ => crate::logs::SeverityFilter::All,
                };
                self.set_log_severity(severity);
            }
            HitAction::LogToggleLive => self.toggle_live_follow(),
            HitAction::LogSearch => {
                self.logs.focus = LogsFocus::Viewer;
                self.logs.search_editing = true;
            }
            HitAction::FooterKey(key) => self.activate_footer_key(&key),
            HitAction::SelectOption(_)
            | HitAction::ChoiceOption(_)
            | HitAction::PresetOption(_) => {
                self.handle_modal_click(action);
            }
            HitAction::SecAuditRow(idx) => {
                if self
                    .secaudit
                    .report
                    .as_ref()
                    .map(|r| idx < r.checks.len())
                    .unwrap_or(false)
                {
                    self.secaudit.selected = idx;
                }
            }
            HitAction::DnsHostRow(pos) => {
                if pos < self.dns_hosts.entries.len() {
                    self.dns_hosts.selected = pos;
                }
            }
            HitAction::DnsFieldRow(idx) => {
                let len = if self.dns_resolved_active() {
                    crate::dns::FIELDS.len()
                } else {
                    crate::dns::RESOLV_FIELDS.len()
                };
                if idx < len {
                    self.dns_hosts.dns_selected = idx;
                    self.dns_activate_field();
                }
            }
            HitAction::DnsPresetOption(idx) => {
                self.overlay = None;
                self.dns_apply_preset(idx);
            }
            HitAction::DnsModeOption(idx) => {
                if let Some(Overlay::DnsMode(mut modal)) = self.overlay.take() {
                    let len = self.dns_mode_options().len();
                    modal.selected = idx.min(len.saturating_sub(1));
                    let selected = modal.selected;
                    self.overlay = Some(Overlay::DnsMode(modal));
                    self.activate_dns_mode_option(selected);
                }
            }
            HitAction::ProxyRow(idx) => {
                if idx <= 8 {
                    self.proxy_view.selected = idx;
                    self.proxy_view.last_selected = None;
                    self.activate_proxy_row(idx, false);
                }
            }
            HitAction::SslRow(idx) => {
                if idx < self.ssl_view.certs.len() {
                    self.ssl_view.selected = idx;
                }
            }
            HitAction::AccountRow(idx) => {
                if idx < self.users.accounts.len() {
                    self.users.selected = idx;
                    self.users.focus = UsersFocus::Details;
                    self.users.action = 0;
                }
            }
            HitAction::StackRow(idx) => {
                if idx < self.stacks.stacks.len() {
                    self.select_stack(idx);
                    self.stacks.focus = StacksFocus::Details;
                    self.stacks.last_action = usize::MAX;
                }
            }
            HitAction::StackActionRow(idx) => {
                if idx < Self::stack_actions().len() {
                    self.stacks.action = idx;
                    self.activate_stack_action();
                }
            }
            HitAction::ContainerRow(idx) => {
                if idx < self.containers.rows.len() {
                    self.containers.selected = idx;
                    self.containers.logs = None;
                }
            }
            HitAction::ImageRow(idx) => {
                if idx < self.containers.images.len() {
                    self.containers.image_selected = idx;
                    self.containers.image_last_selected = None;
                }
            }
            HitAction::RuntimeSettingRow(idx) => {
                let len = RUNTIME_SETTINGS.len();
                if len > 0 {
                    self.containers.runtime_selected = idx.min(len - 1);
                    self.containers.runtime_last_selected = None;
                }
            }
            HitAction::Fail2banConfigRow(idx) => {
                self.fail2ban_sub = 1;
                self.fail2ban.config_selected =
                    idx.min(crate::fail2ban::CONFIG_ROWS.len().saturating_sub(1));
                self.fail2ban.focus = Fail2banFocus::Jails;
            }
            HitAction::Fail2banJailRow(idx) => {
                if self
                    .fail2ban
                    .snapshot
                    .as_ref()
                    .map(|s| idx < s.jails.len())
                    .unwrap_or(false)
                {
                    self.fail2ban.selected = idx;
                    self.fail2ban.ip_selected = 0;
                    self.fail2ban.last_ip_selected = None;
                    self.fail2ban.detail_scroll = 0;
                    self.fail2ban.focus = Fail2banFocus::Jails;
                }
            }
            HitAction::Fail2banIpRow(idx) => {
                let len = self
                    .selected_jail()
                    .map(|j| j.banned_ips.len())
                    .unwrap_or(0);
                if idx < len {
                    self.fail2ban.ip_selected = idx;
                    self.fail2ban.focus = Fail2banFocus::BannedIps;
                }
            }
            HitAction::MacStatusRow(idx) => {
                if idx < self.mac_status_len() {
                    self.mac.status_selected = idx;
                    self.mac_activate_status_row(idx);
                }
            }
            HitAction::MacBooleanRow(idx) => {
                if idx < self.mac_filtered_booleans().len() {
                    self.mac.booleans_selected = idx;
                    self.mac.explanation = None;
                }
            }
            HitAction::MacProfileRow(idx) => {
                if idx < self.mac_filtered_profiles().len() {
                    self.mac.profiles_selected = idx;
                    self.mac.explanation = None;
                }
            }
            HitAction::MacPortRow(idx) => {
                if idx < self.mac_filtered_ports().len() {
                    self.mac.ports_selected = idx;
                    self.mac.explanation = None;
                }
            }
            HitAction::MacDenialRow(idx) => {
                let len = self
                    .mac
                    .snapshot
                    .as_ref()
                    .map(|s| s.denials.len())
                    .unwrap_or(0);
                if idx < len {
                    self.mac.denials_selected = idx;
                    self.mac.explanation = None;
                }
            }
            HitAction::TimerRow(idx) => {
                if idx < self.tools.cron.timers.len() {
                    self.tools.cron.timer_selected = idx;
                    self.tools.cron.timer_last_selected = None;
                }
            }
            HitAction::SshFieldRow(idx) => {
                if idx < crate::sshcfg::visible_field_count(self.ssh_view.penalty_supported()) {
                    self.ssh_view.selected = idx;
                    self.ssh_view.last_selected = None;
                }
            }
            HitAction::SshLoginRow(idx) => {
                let len = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| s.logins.len())
                    .unwrap_or(0);
                if idx < len {
                    self.ssh_view.login_selected = idx;
                    self.ssh_view.login_last_selected = None;
                }
            }
            HitAction::PkgUpdateRow(idx) => {
                if idx < self.packages.updates.len() {
                    self.packages.update_selected = idx;
                    self.packages.update_last_selected = None;
                }
            }
            HitAction::PkgInstalledRow(idx) => {
                if idx < self.installed_rows().len() {
                    self.packages.installed_selected = idx;
                    self.packages.installed_last_selected = None;
                }
            }
            HitAction::PkgRepoRow(idx) => {
                if idx < self.repo_rows().len() {
                    self.packages.repo_selected = idx;
                    self.packages.repo_last_selected = None;
                }
            }
            HitAction::SyncControlRow(idx) => {
                self.sync_view.focus = SyncFocus::Controls;
                self.sync_view.selected = idx.min(7);
                self.sync_activate_row();
            }
            HitAction::SysctlRow(idx) => {
                if idx < self.sysctl_rows().len() {
                    self.kernel.sysctl_selected = idx;
                    self.kernel.sysctl_last_selected = None;
                }
            }
            HitAction::KernelModuleRow(idx) => {
                if idx < self.module_rows().len() {
                    self.kernel.modules_selected = idx;
                    self.kernel.modules_last_selected = None;
                }
            }
            HitAction::KernelLimitRow(idx) => {
                if idx <= 3 {
                    self.kernel.limits_selected = idx;
                    self.kernel.limits_last_selected = None;
                    self.activate_kernel_limit_row(idx);
                }
            }
            HitAction::MountRow(idx) => {
                let len = self.visible_mounts().len();
                if idx < len {
                    self.storage.mounts_selected = idx;
                    self.storage.mounts_last_selected = None;
                }
            }
            HitAction::SwapRow(idx) => {
                let len = self
                    .storage
                    .snapshot
                    .as_ref()
                    .map(|s| s.swaps.len())
                    .unwrap_or(0);
                if idx < len {
                    self.storage.swap_selected = idx;
                    self.storage.swap_last_selected = None;
                }
            }
            HitAction::IfaceRow(idx) => {
                let len = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| s.interfaces.len())
                    .unwrap_or(0);
                if idx < len {
                    self.network.iface_selected = idx;
                    self.network.iface_last_selected = None;
                }
            }
            HitAction::RouteRow(idx) => {
                if idx < self.network.routes.len() {
                    self.network.route_selected = idx;
                    self.network.route_last_selected = None;
                }
            }
            HitAction::ArpRow(idx) => {
                if idx < self.network.arp.len() {
                    self.network.arp_selected = idx;
                    self.network.arp_last_selected = None;
                }
            }
            HitAction::VpnIfaceRow(idx) => {
                let len = self.vpn_interface_rows().len();
                if idx < len {
                    self.vpn.iface_selected = idx;
                }
            }
            HitAction::VpnPeerRow(idx) => {
                let len = self.vpn_peer_rows().len();
                if idx < len {
                    self.vpn.selected_peer = idx;
                    self.vpn.last_selected = None;
                }
            }
            HitAction::WgIfaceWizardRow(idx) => {
                if let Some(Overlay::WgInterfaceWizard(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    modal.commit_edit();
                    modal.selected = idx.min(WgInterfaceWizardModal::field_count() - 1);
                    match modal.selected {
                        11 => modal.save_config = !modal.save_config,
                        12 => modal.enable_start = !modal.enable_start,
                        0 if modal.editing_existing => {}
                        selected => {
                            modal.editing = Some(TextInput::new(modal.value(selected)));
                        }
                    }
                    self.overlay = Some(Overlay::WgInterfaceWizard(modal));
                }
            }
            HitAction::WgIfaceWizardSave => {
                if let Some(Overlay::WgInterfaceWizard(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    modal.commit_edit();
                    let cfg = modal.to_config();
                    match crate::vpn::validate_wg_iface_config(&cfg) {
                        Ok(()) => {
                            let start = modal.enable_start;
                            self.overlay = None;
                            self.spawn_wg_save_iface(cfg, start, start);
                        }
                        Err(e) => {
                            modal.error = Some(e.to_string());
                            self.overlay = Some(Overlay::WgInterfaceWizard(modal));
                        }
                    }
                }
            }
            HitAction::WgPeerWizardRow(idx) => {
                if let Some(Overlay::WgPeerWizard(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    modal.commit_edit();
                    modal.selected = idx.min(WgPeerWizardModal::field_count() - 1);
                    if modal.selected == 0 {
                        if !modal.interfaces.is_empty() {
                            modal.iface_idx = (modal.iface_idx + 1) % modal.interfaces.len();
                        }
                    } else {
                        modal.editing = Some(TextInput::new(modal.value(modal.selected)));
                    }
                    self.overlay = Some(Overlay::WgPeerWizard(modal));
                }
            }
            HitAction::WgPeerWizardSave => {
                if let Some(Overlay::WgPeerWizard(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    modal.commit_edit();
                    let iface = modal.interface();
                    let peer = modal.to_peer();
                    let check: Result<(), String> = if !crate::vpn::valid_wg_iface(&iface) {
                        Err(format!("invalid WireGuard interface '{}'", iface))
                    } else {
                        crate::vpn::validate_wg_peer(&peer).map_err(|e| e.to_string())
                    };
                    match check {
                        Ok(()) => {
                            let original = modal.original_pubkey.clone();
                            self.overlay = None;
                            self.spawn_wg_upsert_peer(iface, original, peer);
                        }
                        Err(e) => {
                            modal.error = Some(e.to_string());
                            self.overlay = Some(Overlay::WgPeerWizard(modal));
                        }
                    }
                }
            }
            HitAction::UserAction(idx) => {
                if idx < Self::user_actions().len() {
                    self.users.action = idx;
                    self.activate_user_action();
                }
            }
            HitAction::WizardCreate => {
                if let Some(Overlay::ServiceWizard(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    modal.commit_edit();
                    let spec = modal.spec();
                    let user_ok = spec.user.trim().is_empty()
                        || crate::users::parse_passwd(
                            &fs::read_to_string("/etc/passwd").unwrap_or_default(),
                        )
                        .iter()
                        .any(|e| e.name == spec.user.trim());
                    match crate::services::validate_spec(&spec, user_ok) {
                        Ok(()) => self.spawn_service_create(spec),
                        Err(e) => {
                            modal.error = Some(e.to_string());
                            self.overlay = Some(Overlay::ServiceWizard(modal));
                        }
                    }
                }
            }
            HitAction::WizardRow(idx) => {
                if let Some(Overlay::ServiceWizard(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    modal.commit_edit();
                    modal.selected = idx.min(ServiceWizardModal::field_count() - 1);
                    match modal.selected {
                        5 => {
                            modal.restart = match modal.restart.as_str() {
                                "on-failure" => "always".into(),
                                "always" => "no".into(),
                                _ => "on-failure".into(),
                            }
                        }
                        7 => modal.enable_now = !modal.enable_now,
                        selected => {
                            modal.editing = Some(TextInput::new(modal.value(selected)));
                        }
                    }
                    self.overlay = Some(Overlay::ServiceWizard(modal));
                }
            }
            HitAction::PickerRow(idx) => {
                if let Some(Overlay::Picker(modal)) = self.overlay.as_ref() {
                    let mut modal = modal.clone();
                    if !modal.items.is_empty() {
                        modal.selected = idx.min(modal.items.len() - 1);
                    }
                    match modal.action {
                        PickerAction::Groups => {
                            if let Some(on) = modal.checked.get_mut(modal.selected) {
                                *on = !*on;
                            }
                            self.overlay = Some(Overlay::Picker(modal));
                        }
                        PickerAction::Shell | PickerAction::Sudo => {
                            self.apply_picker(&modal);
                        }
                        PickerAction::Keys => {
                            self.overlay = Some(Overlay::Picker(modal));
                        }
                    }
                }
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
            HitAction::OpenProxyTargets => self.open_checklist(ChecklistKind::ProxyTargets),
            HitAction::OpenPackages => self.open_packages(),
            HitAction::ToggleAbout => self.toggle_about(),
            HitAction::OpenUpdate => self.switch_section(Section::About),
            HitAction::SelectTargetUser => self.open_target_user_switcher(),
            HitAction::OpenPresets => self.open_presets(),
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
                    self.setup.selected_row = idx;
                    self.setup.focus = Focus::Tree;
                    self.nav_focus = NavFocus::Content;
                    // First click activates: toggle/expand groups and booleans,
                    // open the picker or editor for everything else.
                    self.activate_tree_row();
                }
            }
            HitAction::ServiceRow(idx) => {
                if idx < self.visible_services().len() {
                    self.services.selected = idx;
                    self.services.last_selected = None;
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
                if idx < self.tools.cron.managed.len() {
                    self.tools.cron.selected = idx;
                    self.tools.cron.cron_last_selected = None;
                }
            }
            HitAction::AuditRow(idx) => {
                if idx < self.sorted_audit_records().len() {
                    self.tools.audit.selected = idx;
                }
            }
        }
    }

    fn activate_footer_key(&mut self, key: &str) {
        let event = match key {
            "Ctrl+K" => KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
            "Ctrl+B" => KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL),
            "Ctrl+U" => KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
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
                let picked = if let Some(Overlay::Select(modal)) = self.overlay.as_ref() {
                    match modal.meta.kind {
                        SettingKind::Enum(options) => options
                            .get(idx)
                            .map(|opt| Ok((modal.meta.key, opt.value.to_string()))),
                        SettingKind::SelectOrCustom(options) => {
                            if let Some(opt) = options.get(idx) {
                                Some(Ok((modal.meta.key, opt.value.to_string())))
                            } else if idx == options.len() {
                                Some(Err(modal.meta))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                match picked {
                    Some(Ok((key, value))) => {
                        self.settings.set(key, &value);
                        self.overlay = None;
                    }
                    Some(Err(meta)) => {
                        self.open_setting_input(meta);
                    }
                    None => {}
                }
            }
            HitAction::ChoiceOption(idx) => {
                let picked = if let Some(Overlay::Choice(modal)) = self.overlay.as_ref() {
                    if let Some((value, _, _)) = modal.options.get(idx) {
                        Some(Some((modal.target_key.clone(), value.clone())))
                    } else if modal.allow_custom && idx == modal.options.len() {
                        Some(None)
                    } else {
                        None
                    }
                } else {
                    None
                };
                match picked {
                    Some(Some((key, value))) => {
                        self.overlay = None;
                        self.commit_choice_value(&key, &value);
                    }
                    Some(None) => {
                        if let Some(Overlay::Choice(m)) = self.overlay.clone() {
                            self.overlay = None;
                            self.open_choice_custom(&m);
                        }
                    }
                    None => {}
                }
            }
            HitAction::DnsPresetOption(idx) => {
                self.overlay = None;
                self.dns_apply_preset(idx);
            }
            HitAction::PresetOption(idx) => {
                if let Some(preset) = PRESETS.get(idx) {
                    let previous_admin = self.settings.admin_user.clone();
                    meta::apply_preset(&mut self.settings, &mut self.selected, preset);
                    self.refresh_target_user_if_changed(&previous_admin);
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                    let modules = self.selection_count();
                    self.set_status(
                        format!(
                            "Preset '{}' loaded ({} modules) — press [r] Review & Apply",
                            preset.name, modules
                        ),
                        StatusKind::Ok,
                    );
                    self.overlay = None;
                }
            }
            _ => {}
        }
    }

    fn execute_command(&mut self, cmd: Command) {
        match cmd {
            Command::Section(section) => {
                if section == Section::About {
                    self.toggle_about();
                } else {
                    self.switch_section(section);
                }
            }
            Command::Refresh => {
                if self.section == Section::Mac {
                    self.refresh_single("mac", self.mac.rx.is_some(), Self::refresh_mac);
                    return;
                }
                match self.active_tab {
                    Tab::System if self.section == Section::Diagnostics => {
                        match self.diagnostics_sub {
                            0 => {
                                self.refresh_single(
                                    "health",
                                    self.health_rx.is_some(),
                                    Self::refresh_health,
                                );
                            }
                            1 => {
                                self.refresh_single(
                                    "triage",
                                    self.triage.rx.is_some(),
                                    Self::refresh_triage,
                                );
                            }
                            _ => {
                                self.refresh_single(
                                    "vps",
                                    self.tools.vps.rx.is_some(),
                                    Self::refresh_vps,
                                );
                            }
                        }
                    }
                    Tab::System => self.refresh_system_force(),
                    Tab::Services => {
                        self.refresh_single(
                            "services",
                            self.services.rx.is_some(),
                            Self::refresh_services,
                        );
                    }
                    Tab::Network => {
                        if self.section == Section::Ssh {
                            if self.ssh_sub == 0 {
                                self.refresh_single(
                                    "ssh",
                                    self.ssh_view.rx.is_some(),
                                    Self::refresh_ssh_config,
                                );
                            } else {
                                self.refresh_single(
                                    "network",
                                    self.network.rx.is_some(),
                                    Self::refresh_network,
                                );
                            }
                        } else if self.section == Section::Interfaces {
                            match self.interfaces_sub {
                                0 => {
                                    self.refresh_single(
                                        "network",
                                        self.network.rx.is_some(),
                                        Self::refresh_network,
                                    );
                                }
                                1 => {
                                    self.refresh_single(
                                        "routes",
                                        self.network.routes_rx.is_some(),
                                        Self::refresh_routes,
                                    );
                                }
                                _ => {
                                    self.refresh_single(
                                        "arp",
                                        self.network.arp_rx.is_some(),
                                        Self::refresh_arp,
                                    );
                                }
                            }
                        } else {
                            self.refresh_single(
                                "network",
                                self.network.rx.is_some(),
                                Self::refresh_network,
                            );
                        }
                    }
                    Tab::Logs => {
                        self.refresh_single("logs", self.logs.rx.is_some(), Self::refresh_logs);
                    }
                    Tab::Tools => match self.tools.active {
                        Some(ToolKind::Cleanup) => {
                            self.refresh_single(
                                "cleanup",
                                self.tools.cleanup.rx.is_some(),
                                Self::refresh_cleanup,
                            );
                        }
                        Some(ToolKind::Vps) => {
                            self.refresh_single(
                                "vps",
                                self.tools.vps.rx.is_some(),
                                Self::refresh_vps,
                            );
                        }
                        Some(ToolKind::Cron) => {
                            if self.cron_sub == 1 {
                                self.refresh_single(
                                    "cron_timers",
                                    self.tools.cron.timers_rx.is_some(),
                                    Self::refresh_timers,
                                );
                            } else {
                                self.refresh_single(
                                    "cron",
                                    self.tools.cron.rx.is_some()
                                        || self.tools.cron.managed_rx.is_some(),
                                    Self::refresh_cron,
                                );
                            }
                        }
                        Some(ToolKind::Quick) => self.refresh_quick_values(),
                        Some(ToolKind::Users) => {
                            self.refresh_single(
                                "users",
                                self.users.rx.is_some(),
                                Self::refresh_users,
                            );
                        }
                        Some(ToolKind::Stacks) => {
                            if self.section == Section::Containers {
                                match self.containers_sub {
                                    0 => {
                                        self.refresh_single(
                                            "stacks",
                                            self.stacks.rx.is_some(),
                                            Self::refresh_stacks,
                                        );
                                    }
                                    1 => {
                                        self.refresh_single(
                                            "containers",
                                            self.containers.rx.is_some(),
                                            Self::refresh_containers,
                                        );
                                    }
                                    2 => {
                                        self.refresh_single(
                                            "images",
                                            self.containers.images_rx.is_some(),
                                            Self::refresh_images,
                                        );
                                    }
                                    _ => {
                                        self.refresh_single(
                                            "runtime",
                                            self.containers.runtime_rx.is_some(),
                                            Self::refresh_runtime,
                                        );
                                    }
                                }
                            } else {
                                self.refresh_single(
                                    "stacks",
                                    self.stacks.rx.is_some(),
                                    Self::refresh_stacks,
                                );
                            }
                        }
                        Some(ToolKind::Fail2ban) => {
                            self.refresh_single(
                                "fail2ban",
                                self.fail2ban.rx.is_some(),
                                Self::refresh_fail2ban,
                            );
                        }
                        Some(ToolKind::Packages) => match self.packages_sub {
                            0 => {
                                self.refresh_single(
                                    "pkg_updates",
                                    self.packages.updates_rx.is_some(),
                                    Self::refresh_packages_updates,
                                );
                            }
                            1 => {
                                self.refresh_single(
                                    "pkg_installed",
                                    self.packages.installed_rx.is_some(),
                                    Self::refresh_packages_installed,
                                );
                            }
                            _ => {
                                self.refresh_single(
                                    "pkg_repos",
                                    self.packages.repos_rx.is_some(),
                                    Self::refresh_packages_repos,
                                );
                            }
                        },
                        Some(ToolKind::Kernel) => match self.kernel_sub {
                            0 => {
                                self.refresh_single(
                                    "kernel_sysctl",
                                    self.kernel.sysctl_rx.is_some(),
                                    Self::refresh_kernel_sysctl,
                                );
                            }
                            1 => {
                                self.refresh_single(
                                    "kernel_modules",
                                    self.kernel.modules_rx.is_some(),
                                    Self::refresh_kernel_modules,
                                );
                            }
                            _ => {
                                self.refresh_single(
                                    "kernel_limits",
                                    self.kernel.limits_rx.is_some(),
                                    Self::refresh_kernel_limits,
                                );
                            }
                        },
                        Some(ToolKind::Storage) => {
                            if self.storage_sub == 3 {
                                self.refresh_single(
                                    "cleanup",
                                    self.tools.cleanup.rx.is_some(),
                                    Self::refresh_cleanup,
                                );
                            } else {
                                self.refresh_single(
                                    "storage",
                                    self.storage.rx.is_some(),
                                    Self::refresh_storage,
                                );
                            }
                        }
                        Some(ToolKind::DnsHosts) => self.refresh_dns_hosts(),
                        Some(ToolKind::Proxy) => self.refresh_proxy_view(),
                        Some(ToolKind::State) => {
                            if self.state_sub == 2 {
                                self.tools.audit.records = crate::audit::read(500);
                            } else {
                                self.refresh_config_view();
                            }
                        }
                        Some(ToolKind::Vpn) => {
                            self.refresh_single("vpn", self.vpn.rx.is_some(), Self::refresh_vpn);
                        }
                        Some(ToolKind::SecurityAudit) => {
                            self.refresh_single(
                                "secaudit",
                                self.secaudit.rx.is_some(),
                                Self::refresh_sec_audit,
                            );
                        }
                        Some(ToolKind::Ssl) => {
                            self.refresh_single(
                                "ssl",
                                self.ssl_view.rx.is_some(),
                                Self::refresh_ssl,
                            );
                        }
                        Some(ToolKind::Revert) => self.refresh_revert_state(),
                        Some(ToolKind::Config) => self.refresh_config_view(),
                        Some(ToolKind::Audit) => {
                            self.tools.audit.records = crate::audit::read(500);
                        }
                        _ => {}
                    },
                    Tab::About => self.refresh_update_check(),
                    Tab::Setup => {}
                }
            }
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
            Command::NewService => self.open_service_wizard(),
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
                    } else if let Some(user) =
                        modal.key.strip_prefix("user-password:").map(str::to_string)
                    {
                        self.apply_user_password(&user, &raw);
                    } else if let Some(user) =
                        modal.key.strip_prefix("user-key:").map(str::to_string)
                    {
                        self.apply_user_key(&user, &raw);
                    } else if modal.key == "user-create" {
                        let mut ctx = self.make_action_ctx();
                        match crate::users::create_user(&mut ctx, &raw, None, &[], None) {
                            Ok(()) => {
                                self.set_status(format!("Created user {}", raw), StatusKind::Ok);
                            }
                            Err(e) => self.set_status(
                                format!("Could not create user: {}", e),
                                StatusKind::Error,
                            ),
                        }
                        self.refresh_users();
                    } else if let Some(idx) = modal
                        .key
                        .strip_prefix("stack-env:")
                        .and_then(|v| v.parse::<usize>().ok())
                    {
                        if let Some(stack) = self.stacks.stacks.get(idx).cloned() {
                            let body = if raw.is_empty() {
                                String::new()
                            } else {
                                format!("{}\n", raw)
                            };
                            let mut ctx = self.make_action_ctx();
                            match crate::stacks::write_env(&mut ctx, &stack, &body) {
                                Ok(()) => self.set_status(
                                    format!("Saved .env for {}", stack.name),
                                    StatusKind::Ok,
                                ),
                                Err(e) => self.set_status(
                                    format!("Could not save .env: {}", e),
                                    StatusKind::Error,
                                ),
                            }
                        }
                    } else if let Some(jail) = modal.key.strip_prefix("fail2ban-ban:") {
                        self.spawn_fail2ban_action(jail.to_string(), raw, true);
                    } else if modal.key == "cron-new" {
                        self.apply_cron_input(&raw, None);
                    } else if let Some(slug) = modal.key.strip_prefix("cron-edit:") {
                        self.apply_cron_input(&raw, Some(slug));
                    } else if modal.key == "fstab-add" {
                        match crate::storage::validate_fstab_line(&raw) {
                            Ok(()) => self.spawn_storage_action(StorageAction::AddFstab(raw)),
                            Err(e) => {
                                self.storage.message = Some(format!("Invalid fstab entry: {}", e));
                                self.set_status(
                                    format!("Invalid fstab entry: {}", e),
                                    StatusKind::Error,
                                );
                            }
                        }
                    } else if modal.key == "zram-config" {
                        let lower = raw.trim().to_ascii_lowercase();
                        let (enable, size, algo, priority) = if lower == "off" {
                            (false, String::new(), String::new(), String::new())
                        } else if lower == "on" || lower.is_empty() {
                            (true, String::new(), String::new(), String::new())
                        } else {
                            let mut parts = raw.split('|').map(str::trim);
                            (
                                true,
                                parts.next().unwrap_or("").to_string(),
                                parts.next().unwrap_or("").to_string(),
                                parts.next().unwrap_or("").to_string(),
                            )
                        };
                        self.spawn_guided(GuidedJob::Zram {
                            enable,
                            size,
                            algo,
                            priority,
                        });
                    } else if modal.key == "swap-create" {
                        match crate::storage::parse_swapfile_input(&raw) {
                            Ok((path, size_mb)) => {
                                self.spawn_storage_action(StorageAction::CreateSwap(path, size_mb))
                            }
                            Err(e) => {
                                self.storage.message = Some(format!("Invalid swapfile: {}", e));
                                self.set_status(
                                    format!("Invalid swapfile: {}", e),
                                    StatusKind::Error,
                                );
                            }
                        }
                    } else if let Some(unit) = modal.key.strip_prefix("service-override:") {
                        let unit = unit.to_string();
                        let content = if raw.is_empty() {
                            raw
                        } else {
                            format!("{}\n", raw)
                        };
                        self.spawn_service_override(unit, content);
                    } else if modal.key == "wg-iface-toggle" {
                        let tokens: Vec<&str> = raw.split_whitespace().collect();
                        if tokens.len() != 2
                            || !crate::vpn::valid_wg_iface(tokens[0])
                            || !matches!(tokens[1], "up" | "down")
                        {
                            self.vpn.message = Some("Expected: <iface> up|down".to_string());
                            self.set_status("Expected: <iface> up|down", StatusKind::Error);
                        } else {
                            let iface = tokens[0].to_string();
                            let up = tokens[1] == "up";
                            if !up {
                                let ssh_iface = crate::sys::current_ssh_client_ip()
                                    .and_then(|ip| crate::netcfg::ssh_interface(&ip));
                                if let Err(e) =
                                    crate::vpn::guard_wg_down(&iface, ssh_iface.as_deref())
                                {
                                    self.set_status(e.to_string(), StatusKind::Warn);
                                } else {
                                    self.spawn_wg_iface_op(iface, up);
                                }
                            } else {
                                self.spawn_wg_iface_op(iface, up);
                            }
                        }
                    } else if modal.key == "image-pull" {
                        let mut parts = raw.splitn(2, char::is_whitespace);
                        let runtime = parts.next().unwrap_or("").trim().to_string();
                        let reference = parts.next().unwrap_or("").trim().to_string();
                        if !matches!(runtime.as_str(), "docker" | "podman")
                            || !crate::containers::valid_image_ref(&reference)
                        {
                            let msg = "Expected: docker|podman <valid image:tag>".to_string();
                            self.containers.message = Some(msg.clone());
                            self.set_status(msg, StatusKind::Error);
                        } else {
                            let owner = self
                                .containers
                                .images
                                .get(self.containers.image_selected)
                                .map(|r| r.owner.clone())
                                .filter(|owner| !owner.trim().is_empty())
                                .unwrap_or_else(|| self.resolved_target_user.name.clone());
                            self.spawn_image_action(ImageAction::Pull {
                                runtime,
                                reference,
                                owner,
                            });
                        }
                    } else if modal.key == "certbot-issue" {
                        match crate::ssl::parse_issue_input(&raw) {
                            Ok((domains, email, mode)) => {
                                self.spawn_certbot_action(CertbotAction::Issue {
                                    domains,
                                    email,
                                    mode,
                                })
                            }
                            Err(e) => {
                                self.ssl_view.message = Some(format!("Invalid input: {}", e));
                                self.set_status(format!("Invalid input: {}", e), StatusKind::Error);
                            }
                        }
                    } else if modal.key == "wg-add-peer" {
                        match crate::vpn::parse_peer_input(&raw) {
                            Ok((iface, pubkey, allowed, endpoint)) => {
                                self.spawn_wg_peer_op(true, iface, pubkey, allowed, endpoint)
                            }
                            Err(e) => {
                                self.vpn.message = Some(format!("Invalid peer: {}", e));
                                self.set_status(format!("Invalid peer: {}", e), StatusKind::Error);
                            }
                        }
                    } else if let Some(iface) = modal.key.strip_prefix("iface-add-ip:") {
                        self.spawn_net_action(NetAction::AddIp {
                            iface: iface.to_string(),
                            cidr: raw,
                        });
                    } else if let Some(iface) = modal.key.strip_prefix("iface-del-ip:") {
                        self.spawn_net_action(NetAction::DelIp {
                            iface: iface.to_string(),
                            cidr: raw,
                        });
                    } else if modal.key == "route-add" {
                        self.spawn_net_action(NetAction::AddRoute { spec: raw });
                    } else if modal.key == "pkg-search" {
                        if raw.trim().is_empty() {
                            self.set_status("Enter a search query", StatusKind::Warn);
                        } else {
                            self.spawn_pkg_search(raw);
                        }
                    } else if modal.key == "pkg-repo-add" {
                        if raw.trim().is_empty() {
                            self.set_status("Enter a repository specification", StatusKind::Warn);
                        } else {
                            self.spawn_packages_action(PackagesAction::AddRepo(raw));
                        }
                    } else if modal.key == "pkg-install" {
                        match crate::packages::validate_pkg_name(&raw) {
                            Ok(()) => self.spawn_packages_action(PackagesAction::Install(raw)),
                            Err(e) => {
                                self.packages.message =
                                    Some(format!("Invalid package name: {}", e));
                                self.set_status(
                                    format!("Invalid package name: {}", e),
                                    StatusKind::Error,
                                );
                            }
                        }
                    } else if let Some(key) = modal.key.strip_prefix("sysctl-edit:") {
                        let key = key.to_string();
                        match crate::kernel::validate_sysctl_pair(&key, &raw) {
                            Ok(()) => self
                                .spawn_kernel_action(KernelAction::ApplySysctl { key, value: raw }),
                            Err(e) => {
                                self.kernel.message = Some(format!("Invalid sysctl: {}", e));
                                self.set_status(
                                    format!("Invalid sysctl: {}", e),
                                    StatusKind::Error,
                                );
                            }
                        }
                    } else if modal.key == "sysctl-preset" {
                        match raw.trim().parse::<usize>() {
                            Ok(idx) if idx < crate::kernel::SYSCTL_PRESETS.len() => {
                                self.spawn_kernel_action(KernelAction::ApplySysctlPreset(idx))
                            }
                            _ => {
                                let msg = "Invalid sysctl preset".to_string();
                                self.kernel.message = Some(msg.clone());
                                self.set_status(msg, StatusKind::Error);
                            }
                        }
                    } else if modal.key == "sysctl-add" {
                        match raw.split_once('=') {
                            Some((key, value)) => {
                                let key = key.trim().to_string();
                                let value = value.trim().to_string();
                                match crate::kernel::validate_sysctl_pair(&key, &value) {
                                    Ok(()) => self.spawn_kernel_action(KernelAction::ApplySysctl {
                                        key,
                                        value,
                                    }),
                                    Err(e) => {
                                        self.kernel.message =
                                            Some(format!("Invalid sysctl: {}", e));
                                        self.set_status(
                                            format!("Invalid sysctl: {}", e),
                                            StatusKind::Error,
                                        );
                                    }
                                }
                            }
                            None => {
                                let msg = "Expected key=value".to_string();
                                self.kernel.message = Some(msg.clone());
                                self.set_status(msg, StatusKind::Error);
                            }
                        }
                    } else if modal.key == "auto-updates" {
                        let mut parts = raw.split('|').map(str::trim);
                        let updates = parts.next().unwrap_or("on").to_ascii_lowercase();
                        let reboot = parts.next().unwrap_or("off").to_ascii_lowercase();
                        let time = parts.next().unwrap_or("03:30").to_string();
                        if !crate::modules::security::valid_reboot_time(&time) {
                            self.set_status(
                                "Invalid reboot time (expected HH:MM)",
                                StatusKind::Warn,
                            );
                        } else {
                            let updates_on =
                                !matches!(updates.as_str(), "off" | "0" | "no" | "false");
                            let reboot_on = reboot.contains("on")
                                || reboot.contains('1')
                                || reboot.contains("yes")
                                || reboot.contains("true");
                            self.settings.unattended_upgrades =
                                if updates_on { "1" } else { "0" }.into();
                            self.settings.unattended_auto_reboot =
                                if reboot_on { "1" } else { "0" }.into();
                            self.settings.unattended_reboot_time = time;
                            self.spawn_guided(GuidedJob::AutoUpdates);
                        }
                    } else if let Some(key) = modal.key.strip_prefix("runtime-setting:") {
                        let key = key.to_string();
                        self.settings.set(&key, &raw);
                    } else if let Some(idx) = modal.key.strip_prefix("fail2ban-config:") {
                        if let Ok(idx) = idx.parse::<usize>() {
                            self.fail2ban.config.set(idx, &raw);
                        }
                    } else if modal.key == "kernel-tuned-profile" {
                        self.spawn_kernel_action(KernelAction::TunedProfile(raw));
                    } else if modal.key == "kernel-journald" {
                        let (max_use, retention) = raw
                            .split_once('|')
                            .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
                            .unwrap_or((raw.trim().to_string(), "2weeks".to_string()));
                        self.spawn_kernel_action(KernelAction::JournaldLimits {
                            max_use,
                            retention,
                        });
                    } else if modal.key == "kernel-nofile" {
                        self.spawn_kernel_action(KernelAction::FileLimit(raw));
                    } else if modal.key == "kernel-module-load" {
                        match crate::kernel::validate_module_name(&raw) {
                            Ok(()) => self.spawn_kernel_action(KernelAction::LoadModule(raw)),
                            Err(e) => {
                                self.kernel.message = Some(format!("Invalid module name: {}", e));
                                self.set_status(
                                    format!("Invalid module name: {}", e),
                                    StatusKind::Error,
                                );
                            }
                        }
                    } else if let Some(field) = modal
                        .key
                        .strip_prefix("ssh-field:")
                        .and_then(|v| v.parse::<usize>().ok())
                    {
                        let mut candidate = self.ssh_view.draft.clone();
                        candidate.set(field, &raw);
                        let value = candidate.get(field);
                        match candidate.validate_field(field, &value) {
                            Ok(()) => {
                                self.ssh_view.draft = candidate;
                                self.ssh_view.apply_force = false;
                                self.ssh_view.message = Some(format!(
                                    "{} = {} (not yet applied)",
                                    crate::sshcfg::FIELDS[field].label,
                                    if value.is_empty() { "(unset)" } else { &value }
                                ));
                            }
                            Err(e) => {
                                self.ssh_view.message = Some(format!("Invalid value: {}", e));
                                self.set_status(format!("Invalid value: {}", e), StatusKind::Error);
                            }
                        }
                    } else if modal.key == "ssl-probe" {
                        if raw.trim().is_empty() {
                            self.ssl_view.message =
                                Some("Enter a host name (e.g. example.com)".into());
                        } else {
                            let (host, port) = crate::ssl::parse_host_port(&raw);
                            let (tx, rx) = channel::<Result<crate::ssl::CertInfo, String>>();
                            self.ssl_view.probe_rx = Some(rx);
                            std::thread::spawn(move || {
                                let _ = tx.send(
                                    crate::ssl::probe_tls(&host, port).map_err(|e| e.to_string()),
                                );
                            });
                        }
                    } else if let Some(field) = modal.key.strip_prefix("dns-field:") {
                        let value = raw.trim().to_string();
                        let validation = match field {
                            "dns" | "fallback_dns" | "dns_stub_listener_extra" => {
                                crate::dns::validate_resolved_dns_list(&value)
                            }
                            "domains" => crate::dns::validate_domains(&value),
                            "stale_retention_sec" => crate::dns::validate_duration(&value),
                            _ => Ok(()),
                        };
                        match validation {
                            Ok(()) => self.dns_hosts.resolved.set(field, &value),
                            Err(e) => {
                                self.set_status(format!("Invalid value: {}", e), StatusKind::Error)
                            }
                        }
                    } else if let Some(field) = modal.key.strip_prefix("resolv-field:") {
                        self.dns_hosts.resolv.set(field, raw.trim());
                    } else if modal.key == "dns-servers" {
                        match crate::quick::validate_dns_servers(&raw) {
                            Ok(servers) => {
                                let mut ctx = self.make_action_ctx();
                                match crate::quick::set_dns(&mut ctx, &servers) {
                                    Ok(()) => {
                                        self.set_status("DNS updated", StatusKind::Ok);
                                        self.refresh_dns_hosts();
                                    }
                                    Err(e) => self.set_status(
                                        format!("DNS update failed: {}", e),
                                        StatusKind::Error,
                                    ),
                                }
                            }
                            Err(e) => self.set_status(
                                format!("Invalid DNS servers: {}", e),
                                StatusKind::Error,
                            ),
                        }
                    } else if modal.key == "hosts-add" || modal.key.starts_with("hosts-edit:") {
                        let edit_line = modal
                            .key
                            .strip_prefix("hosts-edit:")
                            .and_then(|v| v.parse::<usize>().ok());
                        let entry =
                            crate::quick::parse_hosts(&raw)
                                .into_iter()
                                .find_map(|l| match l {
                                    crate::quick::HostsLine::Entry(e) => Some(e),
                                    _ => None,
                                });
                        match entry {
                            Some(entry)
                                if entry.ip.parse::<std::net::IpAddr>().is_ok()
                                    && !entry.names.is_empty() =>
                            {
                                let mut lines = crate::quick::parse_hosts(
                                    &fs::read_to_string("/etc/hosts").unwrap_or_default(),
                                );
                                if let Some(line_idx) = edit_line {
                                    if line_idx < lines.len() {
                                        lines[line_idx] = crate::quick::HostsLine::Entry(entry);
                                    }
                                } else {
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
                                }
                                let mut ctx = self.make_action_ctx();
                                match crate::quick::set_hosts(&mut ctx, &lines) {
                                    Ok(()) => {
                                        self.set_status("Hosts updated", StatusKind::Ok);
                                        self.refresh_dns_hosts();
                                    }
                                    Err(e) => self.set_status(
                                        format!("Hosts update failed: {}", e),
                                        StatusKind::Error,
                                    ),
                                }
                            }
                            _ => self.set_status(
                                "Expected '<ip> <hostname> [aliases...]' with a valid IP",
                                StatusKind::Error,
                            ),
                        }
                    } else if modal.key == "fw-add-rule" {
                        match crate::firewall::parse_rule_spec(&raw) {
                            Ok(spec) => {
                                let mut ctx = self.make_action_ctx();
                                match crate::firewall::apply_rule_spec(&mut ctx, &spec) {
                                    Ok(()) => {
                                        self.set_status(
                                            format!(
                                                "Firewall rule applied: {} {}",
                                                spec.action.word(),
                                                spec.port
                                            ),
                                            StatusKind::Ok,
                                        );
                                        self.network.snapshot = None;
                                        self.refresh_if_idle(
                                            self.network.rx.is_some(),
                                            Self::refresh_network,
                                        );
                                    }
                                    Err(e) => self.set_status(
                                        format!("Could not add rule: {}", e),
                                        StatusKind::Error,
                                    ),
                                }
                            }
                            Err(e) => {
                                self.set_status(format!("Invalid rule: {}", e), StatusKind::Error)
                            }
                        }
                    } else if modal.key == "fw-policy" {
                        let policy = raw.trim().to_ascii_lowercase();
                        if matches!(policy.as_str(), "deny" | "reject") {
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: "Default incoming policy".into(),
                                lines: vec![
                                    format!("Set the default incoming policy to {}?", policy),
                                    "Existing allow rules keep working; unmatched traffic is affected."
                                        .to_string(),
                                ],
                                action: ConfirmAction::FirewallPolicy { policy },
                                scroll: 0,
                            }));
                        } else {
                            self.set_status("Policy must be deny or reject", StatusKind::Error);
                        }
                    } else if modal.key == "fw-ban" {
                        self.ban_firewall_ip(&raw);
                    } else if modal.key == "fw-unban" {
                        let mut ctx = self.make_action_ctx();
                        match crate::firewall::unban_ip(&mut ctx, &raw) {
                            Ok(()) => {
                                self.set_status(format!("Unbanned {}", raw), StatusKind::Ok);
                                self.network.snapshot = None;
                                self.refresh_if_idle(
                                    self.network.rx.is_some(),
                                    Self::refresh_network,
                                );
                            }
                            Err(e) => {
                                self.set_status(format!("Unban failed: {}", e), StatusKind::Error)
                            }
                        }
                    } else if modal.key == "sync-import" {
                        let payload = if !raw.starts_with('{')
                            && !raw.contains("TEMPER_")
                            && std::path::Path::new(&raw).is_file()
                        {
                            fs::read_to_string(&raw).unwrap_or(raw.clone())
                        } else {
                            raw.clone()
                        };
                        match crate::sync::Preset::parse(&payload) {
                            Ok(preset) => {
                                let diff = preset.diff(&self.settings, &self.selected);
                                if diff.is_empty() {
                                    self.sync_view.message =
                                        Some("Nothing to import (already applied)".into());
                                } else {
                                    let lines = diff
                                        .iter()
                                        .map(|row| {
                                            format!(
                                                "{}: {} -> {}",
                                                row.label, row.current, row.incoming
                                            )
                                        })
                                        .collect();
                                    self.sync_view.pending_import = Some(preset);
                                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                        title: "Import preset".into(),
                                        lines,
                                        action: ConfirmAction::ApplyImport,
                                        scroll: 0,
                                    }));
                                }
                            }
                            Err(e) => {
                                self.sync_view.message = Some(format!("Import failed: {}", e));
                            }
                        }
                    } else if modal.key == "target_user" {
                        self.commit_target_user(&raw);
                    } else if modal.key == "podman-config-scope" {
                        self.containers.podman_scope =
                            crate::containers::PodmanConfigScope::from_choice_value(&raw);
                        self.containers.runtime_last_selected = None;
                        self.set_status(
                            format!(
                                "Podman config scope: {}",
                                self.effective_podman_config_scope().label()
                            ),
                            StatusKind::Info,
                        );
                    } else if modal.key == "mac-boot-mode" {
                        match crate::mac::validate_boot_mode(&raw) {
                            Ok(mode) => {
                                let old = self
                                    .mac
                                    .snapshot
                                    .as_ref()
                                    .and_then(|s| s.selinux.as_ref())
                                    .map(|s| s.boot_mode.clone())
                                    .unwrap_or_else(|| "unknown".into());
                                let mut lines =
                                    vec![format!("Write SELINUX={} to /etc/selinux/config?", mode)];
                                if old == "disabled"
                                    && matches!(mode.as_str(), "enforcing" | "permissive")
                                {
                                    lines.push(
                                        "A full filesystem relabel (/.autorelabel) will run on the next boot."
                                            .to_string(),
                                    );
                                }
                                lines.push(
                                    "Honors --dry-run and is recorded in the audit trail."
                                        .to_string(),
                                );
                                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                    title: "SELinux boot mode".into(),
                                    lines,
                                    action: ConfirmAction::MacSetBootMode { mode },
                                    scroll: 0,
                                }));
                            }
                            Err(e) => self.set_status(e.to_string(), StatusKind::Error),
                        }
                    } else if let Some(profile) = modal.key.strip_prefix("mac-profile-mode:") {
                        let profile = profile.to_string();
                        let mode = raw.trim().to_ascii_lowercase();
                        if !matches!(mode.as_str(), "enforce" | "complain" | "disable") {
                            self.set_status(
                                "Mode must be enforce, complain or disable",
                                StatusKind::Error,
                            );
                        } else if let Err(e) =
                            crate::mac::validate_apparmor_profile_public(&profile)
                        {
                            self.set_status(e.to_string(), StatusKind::Error);
                        } else {
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: format!("AppArmor profile {}", profile),
                                lines: vec![
                                    format!("Run aa-{} {}?", mode, profile),
                                    "Honors --dry-run and is recorded in the audit trail."
                                        .to_string(),
                                ],
                                action: ConfirmAction::MacSetProfile { profile, mode },
                                scroll: 0,
                            }));
                        }
                    } else if modal.key == "mac-add-port-type" {
                        let port_type = raw.trim().to_string();
                        if let Err(e) = crate::mac::validate_port_type_public(&port_type) {
                            self.set_status(e.to_string(), StatusKind::Error);
                        } else {
                            self.overlay = Some(Overlay::Input(InputModal {
                                title: format!("Add SELinux port — {}", port_type),
                                prompt: "Enter <tcp|udp> <port or range>".into(),
                                input: TextInput::new(""),
                                masked: false,
                                multiline: false,
                                key: format!("mac-add-port:{}", port_type),
                                env: None,
                                default: None,
                                hint: Some("Example: tcp 8080 or udp 5000-5010".into()),
                            }));
                        }
                    } else if let Some(port_type) = modal.key.strip_prefix("mac-add-port:") {
                        let port_type = port_type.to_string();
                        let tokens: Vec<&str> = raw.split_whitespace().collect();
                        if tokens.len() != 2 {
                            self.set_status(
                                "Expected: <tcp|udp> <port or range>",
                                StatusKind::Error,
                            );
                        } else {
                            match crate::mac::normalize_port_spec(tokens[0], tokens[1]) {
                                Ok((proto, port)) => self.spawn_mac_action(MacAction::AddPort {
                                    port_type,
                                    proto,
                                    port,
                                }),
                                Err(e) => self.set_status(e.to_string(), StatusKind::Error),
                            }
                        }
                    } else if let Some(rest) = modal.key.strip_prefix("mac-del-port:") {
                        if let Some((port_type, proto)) = rest.split_once(':') {
                            let port_type = port_type.to_string();
                            let proto = proto.to_string();
                            let port = raw.trim().to_string();
                            if let Err(e) = crate::mac::normalize_port_spec(&proto, &port) {
                                self.set_status(e.to_string(), StatusKind::Error);
                            } else if let Err(e) = crate::mac::selinux_port_delete_guard(
                                &port_type,
                                &proto,
                                &port,
                                &self.active_ssh_port_setting(),
                            ) {
                                self.set_status(e.to_string(), StatusKind::Warn);
                            } else {
                                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                    title: "Delete SELinux port".into(),
                                    lines: vec![
                                        format!(
                                            "Remove port {} from {} ({})?",
                                            port, port_type, proto
                                        ),
                                        "Honors --dry-run and is recorded in the audit trail."
                                            .to_string(),
                                    ],
                                    action: ConfirmAction::MacDelPort {
                                        port_type,
                                        proto,
                                        port,
                                    },
                                    scroll: 0,
                                }));
                            }
                        }
                    } else if modal.key == "mac-restorecon" {
                        match crate::mac::validate_restorecon_path(&raw) {
                            Ok(()) => {
                                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                    title: "Restore SELinux context".into(),
                                    lines: vec![
                                        format!("Run restorecon -Rv {}?", raw),
                                        "Recursively restores default SELinux file contexts."
                                            .to_string(),
                                        "Honors --dry-run and is recorded in the audit trail."
                                            .to_string(),
                                    ],
                                    action: ConfirmAction::MacRestorecon { path: raw },
                                    scroll: 0,
                                }));
                            }
                            Err(e) => self.set_status(e.to_string(), StatusKind::Error),
                        }
                    } else {
                        let key = modal.key.clone();
                        self.settings.set(&key, raw);
                        if crate::config::Settings::field_name(&key) == Some("admin_user") {
                            self.refresh_target_user();
                            self.refresh_target_user_views();
                        }
                    }
                }
                _ => {
                    let _ = modal.input.handle_key(key);
                    self.overlay = Some(Overlay::Input(modal));
                }
            },
            Overlay::Select(mut modal) => {
                let options = match modal.meta.kind {
                    SettingKind::Enum(options) | SettingKind::SelectOrCustom(options) => options,
                    _ => return,
                };
                let allow_custom = matches!(modal.meta.kind, SettingKind::SelectOrCustom(_));
                let len = options.len() + usize::from(allow_custom);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up | KeyCode::Left | KeyCode::Char('k') => {
                        if modal.selected > 0 {
                            modal.selected -= 1;
                        } else {
                            modal.selected = len.saturating_sub(1);
                        }
                        modal.scroll = modal.scroll.min(modal.selected);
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
                    KeyCode::PageUp => {
                        modal.selected = modal.selected.saturating_sub(10);
                        self.overlay = Some(Overlay::Select(modal));
                    }
                    KeyCode::PageDown => {
                        modal.selected = (modal.selected + 10).min(len.saturating_sub(1));
                        self.overlay = Some(Overlay::Select(modal));
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        if let Some(opt) = options.get(modal.selected) {
                            self.settings.set(modal.meta.key, opt.value);
                        } else if allow_custom && modal.selected == options.len() {
                            let meta = modal.meta;
                            self.open_setting_input(meta);
                        }
                    }
                    _ => self.overlay = Some(Overlay::Select(modal)),
                }
            }
            Overlay::Choice(mut modal) => {
                let len = modal.options.len() + usize::from(modal.allow_custom);
                if len == 0 {
                    return;
                }
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up | KeyCode::Left | KeyCode::Char('k') => {
                        if modal.selected > 0 {
                            modal.selected -= 1;
                        } else {
                            modal.selected = len - 1;
                        }
                        self.overlay = Some(Overlay::Choice(modal));
                    }
                    KeyCode::Down | KeyCode::Right | KeyCode::Tab | KeyCode::Char('j') => {
                        if modal.selected + 1 < len {
                            modal.selected += 1;
                        } else {
                            modal.selected = 0;
                        }
                        self.overlay = Some(Overlay::Choice(modal));
                    }
                    KeyCode::PageUp => {
                        modal.selected = modal.selected.saturating_sub(10);
                        self.overlay = Some(Overlay::Choice(modal));
                    }
                    KeyCode::PageDown => {
                        modal.selected = (modal.selected + 10).min(len - 1);
                        self.overlay = Some(Overlay::Choice(modal));
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        if let Some((value, _, _)) = modal.options.get(modal.selected) {
                            let value = value.clone();
                            let key = modal.target_key.clone();
                            self.commit_choice_value(&key, &value);
                        } else if modal.allow_custom && modal.selected == modal.options.len() {
                            self.open_choice_custom(&modal);
                        }
                    }
                    _ => self.overlay = Some(Overlay::Choice(modal)),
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
                        let previous_admin = self.settings.admin_user.clone();
                        meta::apply_preset(&mut self.settings, &mut self.selected, preset);
                        self.refresh_target_user_if_changed(&previous_admin);
                        self.ensure_visible_module();
                        self.clamp_tree_selection();
                        let modules = self.selection_count();
                        self.set_status(
                            format!(
                                "Preset '{}' loaded ({} modules) — press [r] Review & Apply",
                                preset.name, modules
                            ),
                            StatusKind::Ok,
                        );
                    }
                }
                KeyCode::Char('r') => {
                    if let Some(preset) = PRESETS.get(modal.selected) {
                        let previous_admin = self.settings.admin_user.clone();
                        meta::apply_preset(&mut self.settings, &mut self.selected, preset);
                        self.refresh_target_user_if_changed(&previous_admin);
                        self.ensure_visible_module();
                        self.clamp_tree_selection();
                        self.open_plan();
                    } else {
                        self.overlay = Some(Overlay::Presets(modal));
                    }
                }
                _ => self.overlay = Some(Overlay::Presets(modal)),
            },
            Overlay::DnsPresets(mut modal) => match key.code {
                KeyCode::Esc => {}
                KeyCode::Up => {
                    if modal.selected > 0 {
                        modal.selected -= 1;
                    }
                    self.overlay = Some(Overlay::DnsPresets(modal));
                }
                KeyCode::Down => {
                    if modal.selected + 1 < crate::dns::DNS_PRESETS.len() {
                        modal.selected += 1;
                    } else {
                        modal.selected = 0;
                    }
                    self.overlay = Some(Overlay::DnsPresets(modal));
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    let idx = modal.selected;
                    self.overlay = None;
                    self.dns_apply_preset(idx);
                }
                _ => self.overlay = Some(Overlay::DnsPresets(modal)),
            },
            Overlay::DnsMode(mut modal) => {
                let len = self.dns_mode_options().len();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up => {
                        modal.selected = modal.selected.saturating_sub(1);
                        self.overlay = Some(Overlay::DnsMode(modal));
                    }
                    KeyCode::Down => {
                        if len > 0 {
                            modal.selected = (modal.selected + 1).min(len - 1);
                        }
                        self.overlay = Some(Overlay::DnsMode(modal));
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        self.activate_dns_mode_option(modal.selected);
                    }
                    _ => self.overlay = Some(Overlay::DnsMode(modal)),
                }
            }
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
            Overlay::Confirm(mut modal) => {
                let max_scroll = self
                    .scroll_max
                    .get(&ScrollArea::Modal)
                    .copied()
                    .unwrap_or(0);
                modal.scroll = modal.scroll.min(max_scroll);
                if matches!(modal.action, ConfirmAction::Noop) {
                    let mut keep = true;
                    match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => keep = false,
                        KeyCode::Up | KeyCode::Char('k') => {
                            modal.scroll = modal.scroll.saturating_sub(1)
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            modal.scroll = (modal.scroll + 1).min(max_scroll)
                        }
                        KeyCode::PageUp => modal.scroll = modal.scroll.saturating_sub(10),
                        KeyCode::PageDown | KeyCode::Char(' ') => {
                            modal.scroll = (modal.scroll + 10).min(max_scroll)
                        }
                        KeyCode::Home => modal.scroll = 0,
                        KeyCode::End => modal.scroll = max_scroll,
                        _ => {}
                    }
                    if keep {
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    return;
                }
                match key.code {
                    KeyCode::Char(' ')
                        if matches!(modal.action, ConfirmAction::UserDelete { .. }) =>
                    {
                        self.delete_home = !self.delete_home;
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    KeyCode::Char('y')
                    | KeyCode::Char('Y')
                    | KeyCode::Enter
                    | KeyCode::Char(' ') => {
                        self.execute_confirm(modal.action);
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                        if modal.action == ConfirmAction::ApplyImport {
                            self.sync_view.pending_import = None;
                        }
                        self.set_status("Cancelled", StatusKind::Info);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.scroll = modal.scroll.saturating_sub(1);
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        modal.scroll = (modal.scroll + 1).min(max_scroll);
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    KeyCode::PageUp => {
                        modal.scroll = modal.scroll.saturating_sub(10);
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    KeyCode::PageDown => {
                        modal.scroll = (modal.scroll + 10).min(max_scroll);
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    KeyCode::Home => {
                        modal.scroll = 0;
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    KeyCode::End => {
                        modal.scroll = max_scroll;
                        self.overlay = Some(Overlay::Confirm(modal));
                    }
                    _ => self.overlay = Some(Overlay::Confirm(modal)),
                }
            }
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
                        let mut install: Vec<String> = modal.selected.iter().cloned().collect();
                        for name in &modal.custom {
                            if !install.contains(name) {
                                install.push(name.clone());
                            }
                        }
                        if modal.install_on_confirm && !install.is_empty() {
                            self.spawn_packages_action(PackagesAction::InstallMany(install));
                        } else {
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
            Overlay::Picker(mut modal) => {
                let len = modal.items.len();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.selected = modal.selected.saturating_sub(1);
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if len > 0 && modal.selected + 1 < len {
                            modal.selected += 1;
                        }
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::PageUp => {
                        modal.selected = modal.selected.saturating_sub(10);
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::PageDown => {
                        if len > 0 {
                            modal.selected = (modal.selected + 10).min(len - 1);
                        }
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::Home => {
                        modal.selected = 0;
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::End => {
                        modal.selected = len.saturating_sub(1);
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::Char(' ') => match modal.action {
                        PickerAction::Groups => {
                            if let Some(on) = modal.checked.get_mut(modal.selected) {
                                *on = !*on;
                            }
                            self.overlay = Some(Overlay::Picker(modal));
                        }
                        PickerAction::Shell | PickerAction::Sudo => {
                            self.apply_picker(&modal);
                        }
                        PickerAction::Keys => {
                            self.overlay = Some(Overlay::Picker(modal));
                        }
                    },
                    KeyCode::Enter => match modal.action {
                        PickerAction::Keys => {
                            self.overlay = Some(Overlay::Picker(modal));
                        }
                        _ => self.apply_picker(&modal),
                    },
                    KeyCode::Char('a') => match modal.action {
                        PickerAction::Groups => {
                            modal.checked.iter_mut().for_each(|on| *on = true);
                            self.overlay = Some(Overlay::Picker(modal));
                        }
                        PickerAction::Keys => {
                            self.overlay = Some(Overlay::Input(InputModal {
                                title: format!("Add SSH key for {}", modal.user),
                                prompt: "Paste one OpenSSH public key line.".into(),
                                input: TextInput::multiline(""),
                                masked: false,
                                multiline: true,
                                key: format!("user-key:{}", modal.user),
                                env: None,
                                default: None,
                                hint: Some("Validated before writing 0600 authorized_keys.".into()),
                            }));
                        }
                        _ => self.overlay = Some(Overlay::Picker(modal)),
                    },
                    KeyCode::Char('n') if modal.action == PickerAction::Groups => {
                        modal.checked.iter_mut().for_each(|on| *on = false);
                        self.overlay = Some(Overlay::Picker(modal));
                    }
                    KeyCode::Char('d') if modal.action == PickerAction::Keys => {
                        if !modal.items.is_empty() {
                            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                                title: format!("Remove SSH key from {}", modal.user),
                                lines: vec![
                                    modal.items[modal.selected].clone(),
                                    "Remove this key from authorized_keys?".to_string(),
                                ],
                                action: ConfirmAction::UserKeyRemove {
                                    account_idx: self.users.selected,
                                    key_idx: modal.selected,
                                },
                                scroll: 0,
                            }));
                        }
                    }
                    _ => self.overlay = Some(Overlay::Picker(modal)),
                }
            }
            Overlay::ServiceWizard(mut modal) => {
                if modal.editing.is_some() {
                    match key.code {
                        KeyCode::Esc => modal.editing = None,
                        KeyCode::Enter => modal.commit_edit(),
                        _ => {
                            if let Some(input) = modal.editing.as_mut() {
                                let _ = input.handle_key(key);
                            }
                        }
                    }
                    self.overlay = Some(Overlay::ServiceWizard(modal));
                    return;
                }
                let mut keep = true;
                match key.code {
                    KeyCode::Up => modal.selected = modal.selected.saturating_sub(1),
                    KeyCode::Down => {
                        if modal.selected + 1 < ServiceWizardModal::field_count() {
                            modal.selected += 1;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => match modal.selected {
                        5 => {
                            modal.restart = match modal.restart.as_str() {
                                "on-failure" => "always".into(),
                                "always" => "no".into(),
                                _ => "on-failure".into(),
                            }
                        }
                        7 => modal.enable_now = !modal.enable_now,
                        idx => modal.editing = Some(TextInput::new(modal.value(idx))),
                    },
                    KeyCode::Char('c') | KeyCode::Char('s')
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            || key.code == KeyCode::Char('c') =>
                    {
                        let spec = modal.spec();
                        let user_ok = spec.user.trim().is_empty()
                            || crate::users::parse_passwd(
                                &fs::read_to_string("/etc/passwd").unwrap_or_default(),
                            )
                            .iter()
                            .any(|e| e.name == spec.user.trim());
                        match crate::services::validate_spec(&spec, user_ok) {
                            Ok(()) => {
                                self.spawn_service_create(spec);
                                keep = false;
                            }
                            Err(e) => modal.error = Some(e.to_string()),
                        }
                    }
                    KeyCode::Esc => keep = false,
                    _ => {}
                }
                if keep {
                    self.overlay = Some(Overlay::ServiceWizard(modal));
                }
            }
            Overlay::WgInterfaceWizard(mut modal) => {
                if modal.editing.is_some() {
                    match key.code {
                        KeyCode::Esc => modal.editing = None,
                        KeyCode::Enter => modal.commit_edit(),
                        _ => {
                            if let Some(input) = modal.editing.as_mut() {
                                let _ = input.handle_key(key);
                            }
                        }
                    }
                    self.overlay = Some(Overlay::WgInterfaceWizard(modal));
                    return;
                }
                let mut keep = true;
                match key.code {
                    KeyCode::Up => modal.selected = modal.selected.saturating_sub(1),
                    KeyCode::Down => {
                        if modal.selected + 1 < WgInterfaceWizardModal::field_count() {
                            modal.selected += 1;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => match modal.selected {
                        11 => modal.save_config = !modal.save_config,
                        12 => modal.enable_start = !modal.enable_start,
                        0 if modal.editing_existing => {}
                        idx => modal.editing = Some(TextInput::new(modal.value(idx))),
                    },
                    KeyCode::Char('g') => self.spawn_wg_genkey(),
                    KeyCode::Char('c') | KeyCode::Char('s')
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            || key.code == KeyCode::Char('c') =>
                    {
                        let cfg = modal.to_config();
                        match crate::vpn::validate_wg_iface_config(&cfg) {
                            Ok(()) => {
                                let start = modal.enable_start;
                                self.spawn_wg_save_iface(cfg, start, start);
                                keep = false;
                            }
                            Err(e) => modal.error = Some(e.to_string()),
                        }
                    }
                    KeyCode::Esc => keep = false,
                    _ => {}
                }
                if keep {
                    self.overlay = Some(Overlay::WgInterfaceWizard(modal));
                }
            }
            Overlay::WgPeerWizard(mut modal) => {
                if modal.editing.is_some() {
                    match key.code {
                        KeyCode::Esc => modal.editing = None,
                        KeyCode::Enter => modal.commit_edit(),
                        _ => {
                            if let Some(input) = modal.editing.as_mut() {
                                let _ = input.handle_key(key);
                            }
                        }
                    }
                    self.overlay = Some(Overlay::WgPeerWizard(modal));
                    return;
                }
                let mut keep = true;
                match key.code {
                    KeyCode::Up => modal.selected = modal.selected.saturating_sub(1),
                    KeyCode::Down => {
                        if modal.selected + 1 < WgPeerWizardModal::field_count() {
                            modal.selected += 1;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => match modal.selected {
                        0 => {
                            if !modal.interfaces.is_empty() {
                                modal.iface_idx = (modal.iface_idx + 1) % modal.interfaces.len();
                            }
                        }
                        idx => modal.editing = Some(TextInput::new(modal.value(idx))),
                    },
                    KeyCode::Char('g') => self.spawn_wg_genkey(),
                    KeyCode::Char('p') => self.spawn_wg_genpsk(),
                    KeyCode::Char('c') | KeyCode::Char('s')
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            || key.code == KeyCode::Char('c') =>
                    {
                        let iface = modal.interface();
                        let peer = modal.to_peer();
                        let check: Result<(), String> = if !crate::vpn::valid_wg_iface(&iface) {
                            Err(format!("invalid WireGuard interface '{}'", iface))
                        } else {
                            crate::vpn::validate_wg_peer(&peer).map_err(|e| e.to_string())
                        };
                        match check {
                            Ok(()) => {
                                let original = modal.original_pubkey.clone();
                                self.spawn_wg_upsert_peer(iface, original, peer);
                                keep = false;
                            }
                            Err(e) => modal.error = Some(e),
                        }
                    }
                    KeyCode::Esc => keep = false,
                    _ => {}
                }
                if keep {
                    self.overlay = Some(Overlay::WgPeerWizard(modal));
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
                let previous_admin = self.settings.admin_user.clone();
                let changed = meta::reset_module(&mut self.settings, &module);
                self.refresh_target_user_if_changed(&previous_admin);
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
            ConfirmAction::SyncIncludeSecrets => {
                self.sync_view.include_secrets = true;
                self.sync_view.message = Some("Secrets INCLUDED in the export".into());
                self.set_status(
                    "Export now includes secrets in plain text",
                    StatusKind::Warn,
                );
            }
            ConfirmAction::UserLock { idx, lock, force } => {
                self.run_user_lock(idx, lock, force);
            }
            ConfirmAction::UserDelete { idx } => {
                let Some(name) = self.users.accounts.get(idx).map(|a| a.name.clone()) else {
                    return;
                };
                let mut ctx = self.make_action_ctx();
                match crate::users::delete_user(&mut ctx, &name, self.delete_home) {
                    Ok(()) => {
                        self.users.message = Some(format!("Deleted {}", name));
                        self.set_status(format!("Deleted {}", name), StatusKind::Ok);
                    }
                    Err(e) => {
                        self.users.message = Some(format!("Delete failed: {}", e));
                        self.set_status(format!("Delete failed: {}", e), StatusKind::Error);
                    }
                }
                self.refresh_users();
            }
            ConfirmAction::UserKeyRemove {
                account_idx,
                key_idx,
            } => {
                let Some((name, raw)) = self
                    .users
                    .accounts
                    .get(account_idx)
                    .and_then(|a| a.keys.get(key_idx).map(|k| (a.name.clone(), k.raw.clone())))
                else {
                    return;
                };
                let mut ctx = self.make_action_ctx();
                match crate::users::remove_ssh_key(&mut ctx, &name, &raw) {
                    Ok(()) => {
                        self.users.message = Some(format!("Removed key from {}", name));
                        self.set_status(format!("Removed key from {}", name), StatusKind::Ok);
                    }
                    Err(e) => {
                        self.users.message = Some(format!("Key removal failed: {}", e));
                        self.set_status(format!("Key removal failed: {}", e), StatusKind::Error);
                    }
                }
                self.refresh_users();
            }
            ConfirmAction::HostsDelete { line_idx } => {
                let text = std::fs::read_to_string("/etc/hosts").unwrap_or_default();
                let mut lines = crate::quick::parse_hosts(&text);
                let guard = lines.get(line_idx).and_then(|line| match line {
                    crate::quick::HostsLine::Entry(e) => Some(e.ip.clone()),
                    _ => None,
                });
                if guard
                    .as_deref()
                    .map(crate::quick::is_protected_host_ip)
                    .unwrap_or(false)
                {
                    self.set_status("Refusing to delete the localhost entry", StatusKind::Warn);
                } else if line_idx < lines.len() {
                    lines.remove(line_idx);
                    let mut ctx = self.make_action_ctx();
                    match crate::quick::set_hosts(&mut ctx, &lines) {
                        Ok(()) => {
                            self.set_status("Host entry deleted", StatusKind::Ok);
                            self.refresh_dns_hosts();
                        }
                        Err(e) => self.set_status(
                            format!("Could not delete host entry: {}", e),
                            StatusKind::Error,
                        ),
                    }
                }
            }
            ConfirmAction::SecAuditFix { idx } => {
                let fix = self
                    .secaudit
                    .report
                    .as_ref()
                    .and_then(|r| r.checks.get(idx))
                    .and_then(|c| c.fix.clone());
                if let Some(fix) = fix {
                    let ssh_port = if self.settings.ssh_port.trim().is_empty() {
                        "22".to_string()
                    } else {
                        self.settings.ssh_port.trim().to_string()
                    };
                    let mut ctx = self.make_action_ctx();
                    match crate::secaudit::apply_fix(&mut ctx, &fix, &ssh_port) {
                        Ok(()) => {
                            self.secaudit.message = Some(format!("Applied: {}", fix.label()));
                            self.refresh_if_idle(
                                self.secaudit.rx.is_some(),
                                Self::refresh_sec_audit,
                            );
                        }
                        Err(e) => {
                            self.secaudit.message = Some(format!("Fix failed: {}", e));
                        }
                    }
                }
            }
            ConfirmAction::FirewallDeleteRule { idx } => {
                let rule = self.sorted_firewall_rules().get(idx).cloned();
                if let Some(rule) = rule {
                    let mut ctx = self.make_action_ctx();
                    match crate::firewall::delete_rule(&mut ctx, &rule) {
                        Ok(()) => {
                            self.set_status(
                                format!("Deleted firewall rule #{}", rule.num),
                                StatusKind::Ok,
                            );
                            self.network.snapshot = None;
                            self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
                        }
                        Err(e) => {
                            self.set_status(format!("Delete failed: {}", e), StatusKind::Error)
                        }
                    }
                }
            }
            ConfirmAction::TogglePing => {
                let disable = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| !s.ping_disabled)
                    .unwrap_or(true);
                let mut ctx = self.make_action_ctx();
                match crate::firewall::set_ping_disabled(&mut ctx, disable) {
                    Ok(()) => {
                        self.set_status(
                            if disable {
                                "ICMP echo replies disabled"
                            } else {
                                "ICMP echo replies enabled"
                            },
                            StatusKind::Ok,
                        );
                        self.network.snapshot = None;
                        self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
                    }
                    Err(e) => {
                        self.set_status(format!("ICMP change failed: {}", e), StatusKind::Error)
                    }
                }
            }
            ConfirmAction::StackDown { idx } => {
                self.spawn_stack_action(crate::stacks::StackAction::Down, idx);
            }
            ConfirmAction::Fail2banUnban { jail, ip } => {
                self.spawn_fail2ban_action(jail, ip, false);
            }
            ConfirmAction::ContainerStop { idx } => {
                self.spawn_container_action(crate::containers::ContainerAction::Stop, idx);
            }
            ConfirmAction::TimerAction { unit, verb } => {
                self.spawn_timer_action(unit, verb);
            }
            ConfirmAction::CronDelete { slug } => {
                self.delete_cron_job(&slug);
            }
            ConfirmAction::SshApplyForce => {
                self.ssh_view.apply_force = true;
                self.start_ssh_apply();
            }
            ConfirmAction::PackagesUpgradeAll => {
                self.spawn_packages_action(PackagesAction::UpgradeAll);
            }
            ConfirmAction::PackagesRemove { name } => {
                self.spawn_packages_action(PackagesAction::Remove(name));
            }
            ConfirmAction::StorageMount { target } => {
                self.spawn_storage_action(StorageAction::Mount(target));
            }
            ConfirmAction::StorageUmount { target } => {
                self.spawn_storage_action(StorageAction::Umount(target));
            }
            ConfirmAction::SwapToggle { path, enable } => {
                self.spawn_storage_action(StorageAction::SwapToggle(path, enable));
            }
            ConfirmAction::HostReboot => {
                let mut ctx = self.make_action_ctx();
                match crate::quick::reboot(&mut ctx) {
                    Ok(()) => self.set_status(
                        if self.dry_run {
                            "[dry-run] would reboot the server"
                        } else {
                            "Reboot command issued"
                        },
                        StatusKind::Ok,
                    ),
                    Err(e) => self.set_status(format!("Reboot failed: {}", e), StatusKind::Error),
                }
            }
            ConfirmAction::IfaceToggle { iface, up } => {
                self.spawn_net_action(NetAction::Link { iface, up });
            }
            ConfirmAction::RouteDelete { raw, dest } => {
                let route = crate::netcfg::RouteRow {
                    dest,
                    raw,
                    ..crate::netcfg::RouteRow::default()
                };
                if let Err(e) = crate::netcfg::guard_route_delete(&route) {
                    self.set_status(e.to_string(), StatusKind::Warn);
                } else {
                    self.spawn_net_action(NetAction::DelRoute { route });
                }
            }
            ConfirmAction::ArpFlush => {
                self.spawn_net_action(NetAction::ArpFlush);
            }
            ConfirmAction::FirewallToggle { enable } => {
                let ssh_port = if self.settings.ssh_port.trim().is_empty() {
                    "22".to_string()
                } else {
                    self.settings.ssh_port.trim().to_string()
                };
                let mut ctx = self.make_action_ctx();
                match crate::firewall::set_firewall_enabled(&mut ctx, enable, &ssh_port) {
                    Ok(()) => self.set_status(
                        if enable {
                            "Firewall enabled"
                        } else {
                            "Firewall disabled"
                        },
                        StatusKind::Ok,
                    ),
                    Err(e) => {
                        self.set_status(format!("Firewall change failed: {}", e), StatusKind::Error)
                    }
                }
                self.network.snapshot = None;
                self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
            }
            ConfirmAction::FirewallPolicy { policy } => {
                let mut ctx = self.make_action_ctx();
                match crate::firewall::set_default_incoming(&mut ctx, &policy) {
                    Ok(()) => self.set_status(
                        format!("Default incoming policy: {}", policy),
                        StatusKind::Ok,
                    ),
                    Err(e) => {
                        self.set_status(format!("Policy change failed: {}", e), StatusKind::Error)
                    }
                }
                self.network.snapshot = None;
                self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
            }
            ConfirmAction::CertbotRenew => {
                self.spawn_certbot_action(CertbotAction::Renew);
            }
            ConfirmAction::CertbotDelete { name } => {
                self.spawn_certbot_action(CertbotAction::Delete(name));
            }
            ConfirmAction::WgPeerRemove { iface, pubkey } => {
                self.spawn_wg_peer_op(false, iface, pubkey, String::new(), None);
            }
            ConfirmAction::WgIfaceToggle { iface, up } => {
                self.spawn_wg_iface_op(iface, up);
            }
            ConfirmAction::WgIfaceDelete { iface } => {
                self.spawn_wg_delete_iface(iface);
            }
            ConfirmAction::WgIfaceBoot { iface, enable } => {
                self.spawn_wg_toggle_boot(iface, enable);
            }
            ConfirmAction::ImageRemove { runtime, owner, id } => {
                if let Some(row) = self
                    .containers
                    .images
                    .iter()
                    .find(|r| r.id == id && r.runtime == runtime && r.owner == owner)
                    .cloned()
                {
                    self.spawn_image_action(ImageAction::Remove { row });
                }
            }
            ConfirmAction::ImagePrune { runtime, owner } => {
                self.spawn_image_action(ImageAction::Prune { runtime, owner });
            }
            ConfirmAction::MacSetRuntime { enforcing } => {
                self.spawn_mac_action(MacAction::SetRuntime(enforcing));
            }
            ConfirmAction::MacSetBootMode { mode } => {
                self.spawn_mac_action(MacAction::SetBootMode(mode));
            }
            ConfirmAction::MacSetBoolean { name, enabled } => {
                self.spawn_mac_action(MacAction::SetBoolean { name, enabled });
            }
            ConfirmAction::MacSetProfile { profile, mode } => {
                self.spawn_mac_action(MacAction::SetProfile { profile, mode });
            }
            ConfirmAction::MacDelPort {
                port_type,
                proto,
                port,
            } => {
                self.spawn_mac_action(MacAction::DelPort {
                    port_type,
                    proto,
                    port,
                });
            }
            ConfirmAction::MacRestorecon { path } => {
                self.spawn_mac_action(MacAction::Restorecon(path));
            }
            ConfirmAction::MacInstallSemanage => {
                self.spawn_mac_action(MacAction::InstallSemanage);
            }
            ConfirmAction::MacInstallAppArmorUtils => {
                self.spawn_mac_action(MacAction::InstallAppArmorUtils);
            }
            ConfirmAction::Noop => {}
            ConfirmAction::Fail2banInstall => self.spawn_guided(GuidedJob::Fail2banInstall),
            ConfirmAction::Fail2banStart => self.spawn_guided(GuidedJob::Fail2banStart),
            ConfirmAction::FirewallInstall => self.spawn_guided(GuidedJob::FirewallInstall),
            ConfirmAction::CertbotInstall => self.spawn_guided(GuidedJob::CertbotInstall),
            ConfirmAction::WireguardInstall => self.spawn_guided(GuidedJob::WireguardInstall),
            ConfirmAction::TunedInstall => self.spawn_guided(GuidedJob::TunedInstall),
            ConfirmAction::ContainerRuntimeInstall { runtime } => {
                self.spawn_guided(GuidedJob::ContainerRuntime(runtime))
            }
            ConfirmAction::EnableEpel => self.spawn_guided(GuidedJob::EnableEpel),
            ConfirmAction::RepoToggle { idx, enable } => {
                if let Some(repo) = self.repo_rows().get(idx).cloned() {
                    self.spawn_packages_action(PackagesAction::ToggleRepo { repo, enable });
                } else {
                    self.set_status("Repository is no longer listed", StatusKind::Warn);
                }
            }
            ConfirmAction::RepoRemove { idx } => {
                if let Some(repo) = self.repo_rows().get(idx).cloned() {
                    self.spawn_packages_action(PackagesAction::RemoveRepo(repo));
                } else {
                    self.set_status("Repository is no longer listed", StatusKind::Warn);
                }
            }
            ConfirmAction::InstallBinary => {
                if self.tools.update.binary_install_rx.is_some() {
                    self.set_status("An install is already running", StatusKind::Warn);
                } else {
                    self.tools.update.installing_binary = true;
                    let dry_run = self.dry_run;
                    let (tx, rx) = channel::<Result<String, String>>();
                    self.tools.update.binary_install_rx = Some(rx);
                    std::thread::spawn(move || {
                        let res = crate::selfupdate::install_current_binary(dry_run)
                            .map(|p| p.display().to_string())
                            .map_err(|e| e.to_string());
                        let _ = tx.send(res);
                    });
                }
            }
            ConfirmAction::BackupEtcConfigs => {
                if self.config_view.backup_rx.is_some() {
                    self.set_status("A backup is already running", StatusKind::Warn);
                } else {
                    let dest = self.backup_base();
                    let mut ctx = self.make_action_ctx();
                    let (tx, rx) = channel::<Result<(String, usize), String>>();
                    self.config_view.backup_rx = Some(rx);
                    std::thread::spawn(move || {
                        let res = crate::cfgbackup::create_etc_backup(&mut ctx, &dest)
                            .map(|(path, count)| (path.to_string_lossy().to_string(), count))
                            .map_err(|e| e.to_string());
                        let _ = tx.send(res);
                    });
                }
            }
            ConfirmAction::HostPoweroff => {
                let mut ctx = self.make_action_ctx();
                match crate::quick::poweroff(&mut ctx) {
                    Ok(()) => self.set_status(
                        if self.dry_run {
                            "[dry-run] would power off the server"
                        } else {
                            "Poweroff command issued"
                        },
                        StatusKind::Ok,
                    ),
                    Err(e) => self.set_status(format!("Poweroff failed: {}", e), StatusKind::Error),
                }
            }
            ConfirmAction::PortAllow => {
                if let Some(port) = self.selected_listen_port() {
                    let mut ctx = self.make_action_ctx();
                    let result = crate::firewall::add_rule(
                        &mut ctx,
                        &port.port.to_string(),
                        &port.proto,
                        None,
                    );
                    self.report_port_action("Allow", &port, result);
                }
            }
            ConfirmAction::PortBlock => {
                if let Some(port) = self.selected_listen_port() {
                    let mut ctx = self.make_action_ctx();
                    let result = crate::firewall::block_port(&mut ctx, port.port, &port.proto);
                    self.report_port_action("Block", &port, result);
                }
            }
            ConfirmAction::PortRemoveRule => {
                if let Some(port) = self.selected_listen_port() {
                    let rule = self
                        .network
                        .snapshot
                        .as_ref()
                        .and_then(|snap| {
                            snap.firewall.iter().find(|r| {
                                r.allows()
                                    && r.port() == Some(port.port)
                                    && (r.proto() == port.proto || r.proto() == "any")
                            })
                        })
                        .cloned();
                    if let Some(rule) = rule {
                        let mut ctx = self.make_action_ctx();
                        let result = crate::firewall::delete_rule(&mut ctx, &rule);
                        self.report_port_action("Remove rule", &port, result);
                    }
                }
            }
            ConfirmAction::PortKill => {
                if let Some(port) = self.selected_listen_port() {
                    if let Err(e) = crate::procs::guard_kill(port.pid, &port.process) {
                        self.set_status(e, StatusKind::Warn);
                        return;
                    }
                    match crate::procs::send_signal(port.pid, libc::SIGTERM) {
                        Ok(()) => self.set_status(
                            format!("Sent SIGTERM to {} ({})", port.process, port.pid),
                            StatusKind::Ok,
                        ),
                        Err(e) => self.set_status(
                            format!("Could not signal {}: {}", port.pid, e),
                            StatusKind::Error,
                        ),
                    }
                    self.network.snapshot = None;
                    self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
                }
            }
            ConfirmAction::ApplyImport => {
                if let Some(preset) = self.sync_view.pending_import.take() {
                    let previous_admin = self.settings.admin_user.clone();
                    preset.apply(&mut self.settings);
                    self.refresh_target_user_if_changed(&previous_admin);
                    preset.apply_selection(&mut self.selected);
                    self.ensure_visible_module();
                    self.clamp_tree_selection();
                    let name = if self.settings.preset_name.is_empty() {
                        "imported preset".to_string()
                    } else {
                        self.settings.preset_name.clone()
                    };
                    self.sync_view.message = Some(format!("Imported {}", name));
                    self.set_status(format!("Imported {}", name), StatusKind::Ok);
                    self.refresh_if_idle(self.health_rx.is_some(), Self::refresh_health);
                    self.refresh_if_idle(
                        self.system_state.dashboard_rx.is_some(),
                        Self::refresh_dashboard,
                    );
                }
            }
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
            KeyCode::Char('a') => {
                self.selected = [true; 9];
                self.set_status("All modules selected", StatusKind::Info);
            }
            KeyCode::Char('n') => {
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
            KeyCode::Char('r') => {
                self.refresh_system_force();
            }
            KeyCode::Up => self.scroll_system(-1),
            KeyCode::Down => self.scroll_system(1),
            KeyCode::PageUp => self.scroll_system(-10),
            KeyCode::PageDown => self.scroll_system(10),
            KeyCode::Home => self.scroll_system_to(0),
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
        match self.system_state.subview {
            1 => self.health.scroll = value,
            _ => self.system_state.scroll = value,
        }
    }

    fn refresh_system_force(&mut self) {
        match self.system_state.subview {
            0 => {
                self.refresh_single(
                    "dashboard",
                    self.system_state.dashboard_rx.is_some(),
                    Self::refresh_dashboard,
                );
            }
            1 => {
                self.refresh_single("health", self.health_rx.is_some(), Self::refresh_health);
            }
            _ => {
                self.refresh_single("triage", self.triage.rx.is_some(), Self::refresh_triage);
            }
        }
    }

    pub fn visible_services(&self) -> Vec<crate::services::ServiceRow> {
        let q = self.services.filter.value().trim().to_ascii_lowercase();
        let mut rows: Vec<crate::services::ServiceRow> = self
            .services
            .rows
            .iter()
            .filter(|row| {
                self.services.state_filter.matches(row)
                    && (q.is_empty()
                        || row.unit.to_ascii_lowercase().contains(&q)
                        || row.description.to_ascii_lowercase().contains(&q))
            })
            .cloned()
            .collect();
        let col = self.services.sort_col;
        let dir = self.services.sort_dir;
        rows.sort_by(|a, b| {
            let ord = match col {
                1 => a.active.cmp(&b.active),
                2 => a.sub.cmp(&b.sub),
                3 => a.enabled.cmp(&b.enabled),
                _ => a.unit.to_lowercase().cmp(&b.unit.to_lowercase()),
            };
            let ord = if dir == crate::tui::hitmap::SortDir::Desc {
                ord.reverse()
            } else {
                ord
            };
            ord.then_with(|| a.unit.cmp(&b.unit))
        });
        rows
    }

    fn key_services(&mut self, key: KeyEvent) {
        if self.services.filter_editing {
            match key.code {
                KeyCode::Esc => {
                    self.services.filter.clear();
                    self.services.filter_editing = false;
                    self.services.selected = 0;
                    self.services.last_selected = None;
                }
                KeyCode::Enter => self.services.filter_editing = false,
                _ => {
                    let _ = self.services.filter.handle_key(key);
                    self.services.selected = 0;
                    self.services.last_selected = None;
                }
            }
            return;
        }
        let rows = self.visible_services();
        let len = rows.len();
        if len > 0 {
            self.services.selected = self.services.selected.min(len - 1);
        } else {
            self.services.selected = 0;
        }
        match key.code {
            KeyCode::Up => {
                self.services.selected = self.services.selected.saturating_sub(1);
                self.services.last_selected = None;
            }
            KeyCode::Down => {
                if self.services.selected + 1 < len {
                    self.services.selected += 1;
                    self.services.last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.services.selected = self.services.selected.saturating_sub(10);
                self.services.last_selected = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.services.selected = (self.services.selected + 10).min(len - 1);
                    self.services.last_selected = None;
                }
            }
            KeyCode::Home => {
                self.services.selected = 0;
                self.services.last_selected = None;
            }
            KeyCode::End => {
                self.services.selected = len.saturating_sub(1);
                self.services.last_selected = None;
            }
            KeyCode::Char('/') => {
                self.services.filter_editing = true;
                self.services.selected = 0;
                self.services.last_selected = None;
            }
            KeyCode::Char('f') => {
                self.services.state_filter = self.services.state_filter.next();
                self.services.selected = 0;
                self.services.last_selected = None;
                self.set_status(
                    format!("Service filter: {}", self.services.state_filter.label()),
                    StatusKind::Info,
                );
            }
            KeyCode::Char('s') => {
                let verb = match rows.get(self.services.selected) {
                    Some(row) if row.is_active() => "stop",
                    Some(_) => "start",
                    None => return,
                };
                self.service_action(verb);
            }
            KeyCode::Char('e') => {
                let verb = match rows.get(self.services.selected) {
                    Some(row) if row.is_enabled() => "disable",
                    Some(_) => "enable",
                    None => return,
                };
                self.service_action(verb);
            }
            KeyCode::Char('R') => self.service_action("restart"),
            KeyCode::Char('o') => {
                if let Some(row) = rows.get(self.services.selected) {
                    let unit = row.unit.clone();
                    if !crate::services::valid_unit(&unit) {
                        self.set_status(format!("Invalid unit name: {}", unit), StatusKind::Error);
                        return;
                    }
                    let path = crate::services::override_path(&unit);
                    let existing = crate::services::load_override(&unit);
                    self.overlay = Some(Overlay::Input(InputModal {
                        title: format!("Override {}", unit),
                        prompt: format!("systemd drop-in {}", path),
                        input: TextInput::multiline(existing),
                        masked: false,
                        multiline: true,
                        key: format!("service-override:{}", unit),
                        env: None,
                        default: None,
                        hint: None,
                    }));
                }
            }
            KeyCode::Char('m') => {
                if let Some(row) = rows.get(self.services.selected) {
                    let verb = if row.is_masked() { "unmask" } else { "mask" };
                    self.service_action(verb);
                }
            }
            KeyCode::Char('l') => {
                if let Some(row) = rows.get(self.services.selected) {
                    self.open_service_logs(row.unit.clone());
                }
            }
            KeyCode::Char('v') => {
                if let Some(row) = rows.get(self.services.selected) {
                    self.spawn_unit_view(row.unit.clone());
                }
            }
            KeyCode::Char('n') => self.open_service_wizard(),
            KeyCode::Char('r') => {
                self.refresh_single(
                    "services",
                    self.services.rx.is_some(),
                    Self::refresh_services,
                );
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn open_service_logs(&mut self, unit: String) {
        if !crate::services::valid_unit(&unit) {
            self.set_status(format!("Invalid unit name: {}", unit), StatusKind::Error);
            return;
        }
        let id = format!("unit:{}", unit);
        self.switch_section(Section::Logs);
        self.logs.focus = LogsFocus::Viewer;
        if let Some(pos) = self.logs.sources.iter().position(|s| s.id == id) {
            self.logs.source_idx = pos;
        } else {
            self.logs.sources.push(crate::logs::LogSource {
                id,
                title: unit.clone(),
                category: crate::logs::LogCategory::Service,
                target: crate::logs::LogTarget::Journal {
                    units: vec![unit.clone()],
                    kernel: false,
                },
                failed: false,
                detail: "service journal".into(),
            });
            self.logs.source_idx = self.logs.sources.len() - 1;
        }
        self.logs.lines.clear();
        self.logs.scroll = 0;
        self.logs.auto_scroll = true;
        self.logs.search = TextInput::new("");
        self.logs.search_editing = false;
        self.refresh_logs();
        self.set_status(format!("Loading logs for {}", unit), StatusKind::Info);
    }

    fn spawn_unit_view(&mut self, unit: String) {
        if self.services.unit_view_rx.is_some() {
            self.services.message = Some("A unit view is already loading".into());
            return;
        }
        let (tx, rx) = channel::<(String, Result<String, String>)>();
        self.services.unit_view_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::services::read_unit_file(&unit).map_err(|e| e.to_string());
            let _ = tx.send((unit, res));
        });
    }

    fn spawn_service_override(&mut self, unit: String, content: String) {
        if self.services.override_rx.is_some() {
            self.services.message = Some("Another override save is still running".into());
            return;
        }
        let mut ctx = self.make_action_ctx();
        let (tx, rx) = channel::<Result<String, String>>();
        self.services.override_rx = Some(rx);
        std::thread::spawn(move || {
            let res = crate::services::write_override(&mut ctx, &unit, &content)
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    }

    fn open_service_wizard(&mut self) {
        self.overlay = Some(Overlay::ServiceWizard(ServiceWizardModal::default()));
    }

    fn service_action(&mut self, verb: &str) {
        let Some(row) = self.visible_services().get(self.services.selected).cloned() else {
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
        if crate::services::requires_confirmation_for(&row.unit, verb) {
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
            // Only the Network item owns internal sub-views; Firewall and SSH
            // Access are separate sidebar destinations and do not cycle.
            KeyCode::Left | KeyCode::Right if self.section == Section::Ports => {
                if key.code == KeyCode::Left {
                    self.ports_sub = self.ports_sub.saturating_sub(1);
                } else {
                    self.ports_sub = (self.ports_sub + 1) % 2;
                }
                self.network.subview = 1 + self.ports_sub;
                self.network.selected = 0;
                self.network.scroll = 0;
                self.ensure_network();
            }
            KeyCode::Up => self.network.selected = self.network.selected.saturating_sub(1),
            KeyCode::Down => self.network_move_selection(1),
            KeyCode::PageUp => self.network_move_selection(-10),
            KeyCode::PageDown => self.network_move_selection(10),
            KeyCode::Home => self.network.selected = 0,
            KeyCode::Char('d') => self.network_delete_selected(),
            KeyCode::Char('b') => self.network_ban_selected(),
            KeyCode::Char('a') if self.network.subview == 1 => self.confirm_port_allow(),
            KeyCode::Char('x') if self.network.subview == 1 => self.confirm_port_block(),
            KeyCode::Char('k') if self.network.subview == 1 => self.confirm_port_kill(),
            KeyCode::Char('I') if self.network.subview == 3 => {
                let installed = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| {
                        let backend = s.firewall_backend.trim();
                        !backend.is_empty() && !backend.eq_ignore_ascii_case("none")
                    })
                    .unwrap_or_else(crate::firewall::available);
                if !installed {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: "Install firewall".into(),
                        lines: vec![
                            "Install and enable ufw (Debian/Ubuntu) or firewalld (RHEL family)?"
                                .to_string(),
                            "The active SSH port is allowed before the firewall starts."
                                .to_string(),
                            "Honors --dry-run and is recorded in the audit trail.".to_string(),
                        ],
                        action: ConfirmAction::FirewallInstall,
                        scroll: 0,
                    }));
                }
            }
            KeyCode::Char('p') if self.network.subview == 3 => {
                self.open_checklist(ChecklistKind::FirewallPresets);
            }
            KeyCode::Char('a') if self.network.subview == 3 => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Add firewall rule".into(),
                    prompt: "<port>[/proto] [from <src>], or deny/limit <port>[/proto]".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "fw-add-rule".into(),
                    env: None,
                    default: None,
                    hint: Some(
                        "Examples: 443/tcp, deny 8080/tcp, limit 22/tcp, 5432/tcp from 10.0.0.0/24"
                            .into(),
                    ),
                }));
            }
            KeyCode::Char('u') if self.network.subview == 3 => {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Unban IP".into(),
                    prompt: "Remove the deny/drop rule for this address.".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "fw-unban".into(),
                    env: None,
                    default: None,
                    hint: None,
                }));
            }
            KeyCode::Char('t') if self.network.subview == 3 => {
                let enable = !crate::firewall::is_active();
                let ssh_port = if self.settings.ssh_port.trim().is_empty() {
                    "22".to_string()
                } else {
                    self.settings.ssh_port.trim().to_string()
                };
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: if enable {
                        "Enable firewall".into()
                    } else {
                        "Disable firewall".into()
                    },
                    lines: vec![
                        if enable {
                            format!(
                                "Enable the firewall? SSH port {}/tcp is allowed first.",
                                ssh_port
                            )
                        } else {
                            "Disable the firewall? All rules stop being enforced.".to_string()
                        },
                        "This is audited and honours --dry-run.".to_string(),
                    ],
                    action: ConfirmAction::FirewallToggle { enable },
                    scroll: 0,
                }));
            }
            KeyCode::Char('D') if self.network.subview == 3 => {
                self.overlay = Some(Overlay::Choice(simple_choice_modal(
                    "Default incoming policy",
                    "deny or reject",
                    "fw-policy",
                    "deny",
                    &["deny", "reject"],
                    false,
                )));
            }
            KeyCode::Char('s') if self.network.subview == 3 => {
                let disable = self
                    .network
                    .snapshot
                    .as_ref()
                    .map(|s| !s.ping_disabled)
                    .unwrap_or(true);
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: if disable {
                        "Disable ICMP ping".into()
                    } else {
                        "Enable ICMP ping".into()
                    },
                    lines: vec![
                        if disable {
                            "Block ICMP echo requests (ping) system-wide?".to_string()
                        } else {
                            "Allow ICMP echo requests (ping) again?".to_string()
                        },
                        "This is audited and honours --dry-run.".to_string(),
                    ],
                    action: ConfirmAction::TogglePing,
                    scroll: 0,
                }));
            }
            KeyCode::Char('g') if self.network.subview == 3 => {
                let mut ctx = self.make_action_ctx();
                if crate::firewall::docker_guard_status().contains("not installed") {
                    self.set_status("Container port guard is not installed", StatusKind::Info);
                } else {
                    match ctx.run_cmd(
                        "Restart the container port guard",
                        &["systemctl", "restart", "temper-docker-firewall.service"],
                    ) {
                        Ok(()) => {
                            self.set_status("Container port guard restarted", StatusKind::Ok);
                            self.network.snapshot = None;
                            self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
                        }
                        Err(e) => self.set_status(
                            format!("Could not restart the guard: {}", e),
                            StatusKind::Error,
                        ),
                    }
                }
            }
            KeyCode::Tab if self.section == Section::Ports && self.network.subview <= 2 => {
                self.set_active_sub((self.ports_sub + 1) % 2);
            }
            KeyCode::Char('o') if matches!(self.network.subview, 1..=3) => {
                match self.network.subview {
                    1 => self.network.port_sort_col = (self.network.port_sort_col + 1) % 6,
                    2 => self.network.remote_sort_col = (self.network.remote_sort_col + 1) % 6,
                    _ => self.network.fw_sort_col = (self.network.fw_sort_col + 1) % 5,
                }
                self.network.selected = 0;
                self.network.last_selected = usize::MAX;
            }
            KeyCode::Char('O') if matches!(self.network.subview, 1..=3) => {
                match self.network.subview {
                    1 => self.network.port_sort_dir = self.network.port_sort_dir.toggle(),
                    2 => self.network.remote_sort_dir = self.network.remote_sort_dir.toggle(),
                    _ => self.network.fw_sort_dir = self.network.fw_sort_dir.toggle(),
                }
                self.network.last_selected = usize::MAX;
            }
            KeyCode::Char('r') => {
                self.refresh_single("network", self.network.rx.is_some(), Self::refresh_network);
            }
            _ => {}
        }
    }

    fn ensure_network(&mut self) {
        if self.network.snapshot.is_none() && self.network.rx.is_none() {
            self.refresh_network();
        }
    }

    fn selected_listen_port(&self) -> Option<crate::netinfo::ListenPort> {
        self.sorted_ports().get(self.network.selected).cloned()
    }

    fn report_port_action(
        &mut self,
        verb: &str,
        port: &crate::netinfo::ListenPort,
        result: anyhow::Result<()>,
    ) {
        match result {
            Ok(()) => {
                self.set_status(
                    format!("{} ok: {}/{}", verb, port.port, port.proto),
                    StatusKind::Ok,
                );
                self.network.snapshot = None;
                self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
            }
            Err(e) => self.set_status(format!("{} failed: {}", verb, e), StatusKind::Error),
        }
    }

    fn confirm_port_allow(&mut self) {
        let Some(port) = self.selected_listen_port() else {
            self.set_status("No listening port selected", StatusKind::Warn);
            return;
        };
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("Allow {}/{}", port.port, port.proto),
            lines: vec![
                format!(
                    "Add a firewall allow rule for {}/{}?",
                    port.port, port.proto
                ),
                format!("Process: {}", port.process),
            ],
            action: ConfirmAction::PortAllow,
            scroll: 0,
        }));
    }

    fn confirm_port_block(&mut self) {
        let Some(port) = self.selected_listen_port() else {
            self.set_status("No listening port selected", StatusKind::Warn);
            return;
        };
        let ssh_port = if self.settings.ssh_port.trim().is_empty() {
            "22".to_string()
        } else {
            self.settings.ssh_port.trim().to_string()
        };
        if port.port.to_string() == ssh_port {
            self.set_status(
                format!(
                    "Refusing to block port {}: it carries your SSH session",
                    port.port
                ),
                StatusKind::Error,
            );
            return;
        }
        let existing_allow = self.network.snapshot.as_ref().and_then(|snap| {
            snap.firewall.iter().find(|r| {
                r.allows()
                    && r.port() == Some(port.port)
                    && (r.proto() == port.proto || r.proto() == "any")
            })
        });
        if existing_allow.is_some() {
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: format!("Remove allow rule for {}/{}", port.port, port.proto),
                lines: vec![
                    format!(
                        "Remove the firewall allow rule for {}/{}?",
                        port.port, port.proto
                    ),
                    "The port will stop being reachable until another rule allows it.".into(),
                ],
                action: ConfirmAction::PortRemoveRule,
                scroll: 0,
            }));
        } else {
            self.overlay = Some(Overlay::Confirm(ConfirmModal {
                title: format!("Block {}/{}", port.port, port.proto),
                lines: vec![
                    format!(
                        "Add a firewall block rule for {}/{}?",
                        port.port, port.proto
                    ),
                    "Existing connections may keep running until they close.".into(),
                ],
                action: ConfirmAction::PortBlock,
                scroll: 0,
            }));
        }
    }

    fn confirm_port_kill(&mut self) {
        let Some(port) = self.selected_listen_port() else {
            self.set_status("No listening port selected", StatusKind::Warn);
            return;
        };
        if let Err(e) = crate::procs::guard_kill(port.pid, &port.process) {
            self.set_status(e, StatusKind::Warn);
            return;
        }
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("Kill process on port {}", port.port),
            lines: vec![
                format!("Send SIGTERM to {} (PID {})?", port.process, port.pid),
                "Only the selected listening process is signalled.".into(),
            ],
            action: ConfirmAction::PortKill,
            scroll: 0,
        }));
    }

    pub fn sorted_ports(&self) -> Vec<crate::netinfo::ListenPort> {
        let mut rows = self
            .network
            .snapshot
            .as_ref()
            .map(|s| s.ports.clone())
            .unwrap_or_default();
        let col = self.network.port_sort_col;
        let dir = self.network.port_sort_dir;
        rows.sort_by(|a, b| {
            let ord = match col {
                1 => a.proto.cmp(&b.proto),
                2 => a.bind.cmp(&b.bind),
                3 => a.process.cmp(&b.process),
                4 => a.container.cmp(&b.container),
                5 => a.firewall.cmp(&b.firewall),
                _ => a.port.cmp(&b.port),
            };
            let ord = if dir == crate::tui::hitmap::SortDir::Desc {
                ord.reverse()
            } else {
                ord
            };
            ord.then_with(|| a.port.cmp(&b.port))
        });
        rows
    }

    pub fn sorted_remotes(&self) -> Vec<crate::netinfo::RemoteActivity> {
        let mut rows = self
            .network
            .snapshot
            .as_ref()
            .map(|s| s.remotes.clone())
            .unwrap_or_default();
        let col = self.network.remote_sort_col;
        let dir = self.network.remote_sort_dir;
        rows.sort_by(|a, b| {
            let ord = match col {
                0 => a.ip.cmp(&b.ip),
                2 => a.established.cmp(&b.established),
                3 => a.syn_recv.cmp(&b.syn_recv),
                4 => a.time_wait.cmp(&b.time_wait),
                5 => a.level.label().cmp(b.level.label()),
                _ => a.total.cmp(&b.total),
            };
            let ord = if dir == crate::tui::hitmap::SortDir::Desc {
                ord.reverse()
            } else {
                ord
            };
            ord.then_with(|| a.ip.cmp(&b.ip))
        });
        rows
    }

    pub fn sorted_firewall_rules(&self) -> Vec<crate::firewall::Rule> {
        let Some(snap) = self.network.snapshot.as_ref() else {
            return Vec::new();
        };
        let mut rows = snap.firewall.clone();
        let ports = snap.ports.clone();
        let col = self.network.fw_sort_col;
        let dir = self.network.fw_sort_dir;
        rows.sort_by(|a, b| {
            let ord = match col {
                1 => a.action.cmp(&b.action),
                2 => a.to.cmp(&b.to),
                3 => a.from.cmp(&b.from),
                4 => crate::netinfo::usage_for_rule(a, &ports)
                    .cmp(&crate::netinfo::usage_for_rule(b, &ports)),
                _ => a.num.cmp(&b.num),
            };
            let ord = if dir == crate::tui::hitmap::SortDir::Desc {
                ord.reverse()
            } else {
                ord
            };
            ord.then_with(|| a.num.cmp(&b.num))
        });
        rows
    }

    pub fn sorted_audit_records(&self) -> Vec<crate::audit::AuditRecord> {
        let mut rows: Vec<crate::audit::AuditRecord> =
            crate::audit::filter(&self.tools.audit.records, "", self.tools.audit.filter)
                .into_iter()
                .cloned()
                .collect();
        let col = self.tools.audit.sort_col;
        let dir = self.tools.audit.sort_dir;
        rows.sort_by(|a, b| {
            let ord = match col {
                1 => a.status.cmp(&b.status),
                2 => a.category.cmp(&b.category),
                3 => a.action.cmp(&b.action),
                4 => a.target.cmp(&b.target),
                5 => a.detail.cmp(&b.detail),
                _ => a.timestamp.cmp(&b.timestamp),
            };
            let ord = if dir == crate::tui::hitmap::SortDir::Desc {
                ord.reverse()
            } else {
                ord
            };
            ord.then_with(|| a.timestamp.cmp(&b.timestamp))
        });
        rows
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
            .sorted_firewall_rules()
            .get(self.network.selected)
            .cloned()
        else {
            self.set_status("No firewall rule selected", StatusKind::Warn);
            return;
        };
        if let Some(note) = crate::firewall::manage_note() {
            self.set_status(note, StatusKind::Info);
            return;
        }
        let port = if self.settings.ssh_port.trim().is_empty() {
            "22".to_string()
        } else {
            self.settings.ssh_port.trim().to_string()
        };
        let client = self
            .network
            .snapshot
            .as_ref()
            .and_then(|s| s.ssh_client.as_deref())
            .and_then(|raw| raw.split_whitespace().next())
            .map(str::to_string);
        if let Err(e) = crate::firewall::guard_delete(&rule, &port, client.as_deref()) {
            self.set_status(e.to_string(), StatusKind::Warn);
            return;
        }
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: format!("Delete firewall rule #{}", rule.num),
            lines: vec![
                format!("Delete {} {} from {}?", rule.to, rule.action, rule.from),
                "Re-read and guarded again before the actual deletion.".to_string(),
            ],
            action: ConfirmAction::FirewallDeleteRule {
                idx: self.network.selected,
            },
            scroll: 0,
        }));
    }

    fn network_ban_selected(&mut self) {
        let ip = match self.network.subview {
            2 => self
                .sorted_remotes()
                .get(self.network.selected)
                .map(|r| r.ip.clone()),
            3 => self
                .sorted_firewall_rules()
                .get(self.network.selected)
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
            if self.network.subview == 3 {
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Ban IP".into(),
                    prompt: "IP address or CIDR to ban in the firewall.".into(),
                    input: TextInput::new(""),
                    masked: false,
                    multiline: false,
                    key: "fw-ban".into(),
                    env: None,
                    default: None,
                    hint: None,
                }));
            } else {
                self.set_status("No remote IP selected", StatusKind::Warn);
            }
            return;
        };
        self.ban_firewall_ip(&ip);
    }

    fn ban_firewall_ip(&mut self, ip: &str) {
        if let Some(note) = crate::firewall::manage_note() {
            self.set_status(note, StatusKind::Info);
            return;
        }
        let client = self
            .network
            .snapshot
            .as_ref()
            .and_then(|s| s.ssh_client.as_deref())
            .and_then(|raw| raw.split_whitespace().next())
            .map(str::to_string);
        if let Err(e) = crate::firewall::guard_ban(ip, client.as_deref()) {
            self.set_status(e.to_string(), StatusKind::Warn);
            return;
        }
        let mut ctx = self.make_action_ctx();
        match crate::firewall::ban_ip(&mut ctx, ip) {
            Ok(()) => {
                self.set_status(format!("Banned {}", ip), StatusKind::Ok);
                self.network.snapshot = None;
                self.refresh_if_idle(self.network.rx.is_some(), Self::refresh_network);
            }
            Err(e) => self.set_status(format!("Ban failed: {}", e), StatusKind::Error),
        }
    }

    fn key_logs(&mut self, key: KeyEvent) {
        if self.logs.search_editing {
            match key.code {
                KeyCode::Esc => {
                    self.logs.search = TextInput::new("");
                    self.logs.search_editing = false;
                }
                KeyCode::Enter => self.logs.search_editing = false,
                KeyCode::Up => self.logs.scroll = self.logs.scroll.saturating_sub(1),
                KeyCode::Down => self.logs.scroll = self.logs.scroll.saturating_add(1),
                _ => {
                    let _ = self.logs.search.handle_key(key);
                }
            }
            return;
        }
        match self.logs.focus {
            LogsFocus::Sources => match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.logs.source_idx > 0 {
                        self.select_log_source(self.logs.source_idx - 1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.logs.source_idx + 1 < self.logs.sources.len() {
                        self.select_log_source(self.logs.source_idx + 1);
                    }
                }
                KeyCode::PageUp => {
                    let next = self.logs.source_idx.saturating_sub(10);
                    self.select_log_source(next);
                }
                KeyCode::PageDown => {
                    let next =
                        (self.logs.source_idx + 10).min(self.logs.sources.len().saturating_sub(1));
                    self.select_log_source(next);
                }
                KeyCode::Home => self.select_log_source(0),
                KeyCode::End => {
                    let last = self.logs.sources.len().saturating_sub(1);
                    self.select_log_source(last);
                }
                KeyCode::Enter | KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => {
                    self.logs.focus = LogsFocus::Viewer
                }
                KeyCode::Char('r') => {
                    self.refresh_log_sources();
                }
                _ => {}
            },
            LogsFocus::Viewer => match key.code {
                KeyCode::Up => {
                    self.logs.auto_scroll = false;
                    self.logs.scroll = self.logs.scroll.saturating_sub(1);
                }
                KeyCode::Down => {
                    self.logs.auto_scroll = false;
                    self.logs.scroll = self.logs.scroll.saturating_add(1);
                }
                KeyCode::PageUp => {
                    self.logs.auto_scroll = false;
                    self.logs.scroll = self.logs.scroll.saturating_sub(10);
                }
                KeyCode::PageDown => {
                    self.logs.auto_scroll = false;
                    self.logs.scroll = self.logs.scroll.saturating_add(10);
                }
                KeyCode::Home => {
                    self.logs.auto_scroll = false;
                    self.logs.scroll = 0;
                }
                KeyCode::End => self.logs.auto_scroll = true,
                KeyCode::Char('s') | KeyCode::Char('f') => {
                    let next = self.logs.severity.next();
                    self.set_log_severity(next);
                    self.set_status(
                        format!("Severity filter: {}", next.label()),
                        StatusKind::Info,
                    );
                }
                KeyCode::Char('1') => self.set_log_severity(crate::logs::SeverityFilter::All),
                KeyCode::Char('2') => self.set_log_severity(crate::logs::SeverityFilter::Warn),
                KeyCode::Char('3') => self.set_log_severity(crate::logs::SeverityFilter::Error),
                KeyCode::Char('L') | KeyCode::Char('l') => self.toggle_live_follow(),
                KeyCode::Char('/') => self.logs.search_editing = true,
                KeyCode::Char('r') => self.refresh_logs(),
                KeyCode::Left | KeyCode::Tab | KeyCode::Char('h') => {
                    self.logs.focus = LogsFocus::Sources
                }
                _ => {}
            },
        }
    }

    fn key_tools(&mut self, key: KeyEvent) {
        let Some(kind) = self.tools.active else {
            return;
        };
        match kind {
            ToolKind::Quick => self.key_quick(key),
            ToolKind::Cron => self.key_cron(key),
            ToolKind::Cleanup => self.key_cleanup(key),
            ToolKind::Vps => self.key_vps(key),
            ToolKind::Users => self.key_users(key),
            ToolKind::Stacks => self.key_containers(key),
            ToolKind::Fail2ban => self.key_fail2ban(key),
            ToolKind::Packages => self.key_packages(key),
            ToolKind::Kernel => self.key_kernel(key),
            ToolKind::Storage => self.key_storage(key),
            ToolKind::DnsHosts => self.key_dns_hosts(key),
            ToolKind::Proxy => self.key_proxy(key),
            ToolKind::State => self.key_state(key),
            ToolKind::Vpn => self.key_vpn(key),
            ToolKind::SecurityAudit => self.key_sec_audit(key),
            ToolKind::Ssl => self.key_ssl(key),
            ToolKind::Revert => self.key_revert(key),
            ToolKind::Sync => self.key_sync(key),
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
                self.tools.quick.last_selected = None;
            }
            ToolKind::Cron => {
                self.tools.cron.scroll = 0;
                if !self.tools.cron.loaded || self.tools.cron.managed.is_empty() {
                    self.refresh_cron();
                }
                if self.cron_sub == 1 && !self.tools.cron.timers_loaded {
                    self.refresh_timers();
                }
            }
            ToolKind::Cleanup => {
                self.tools.cleanup.cursor = 0;
                self.tools.cleanup.scroll = 0;
                self.tools.cleanup.last_cursor = usize::MAX;
                self.refresh_if_idle(self.tools.cleanup.rx.is_some(), Self::refresh_cleanup);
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
            ToolKind::Users => self.refresh_users(),
            ToolKind::Stacks => self.refresh_stacks(),
            ToolKind::Fail2ban => self.refresh_fail2ban(),
            ToolKind::Packages => match self.packages_sub {
                0 => {
                    if !self.packages.updates_loaded {
                        self.refresh_packages_updates();
                    }
                }
                1 => {
                    if !self.packages.installed_loaded {
                        self.refresh_packages_installed();
                    }
                }
                _ => {
                    if !self.packages.repos_loaded {
                        self.refresh_packages_repos();
                    }
                }
            },
            ToolKind::Kernel => match self.kernel_sub {
                0 => {
                    if !self.kernel.sysctl_loaded {
                        self.refresh_kernel_sysctl();
                    }
                }
                1 => {
                    if !self.kernel.modules_loaded {
                        self.refresh_kernel_modules();
                    }
                }
                _ => {
                    if !self.kernel.limits_loaded {
                        self.refresh_kernel_limits();
                    }
                }
            },
            ToolKind::Storage => {
                if self.storage_sub == 3 {
                    if self.tools.cleanup.plan.is_none() {
                        self.refresh_cleanup();
                    }
                } else {
                    self.refresh_storage();
                }
            }
            ToolKind::DnsHosts => self.refresh_dns_hosts(),
            ToolKind::Proxy => self.refresh_proxy_view(),
            ToolKind::State => {
                self.config_view.file = if self.state_sub == 1 {
                    ConfigFile::Manifest
                } else {
                    ConfigFile::Config
                };
                self.refresh_config_view();
                self.tools.audit.records = crate::audit::read(500);
            }
            ToolKind::Vpn => self.refresh_vpn(),
            ToolKind::SecurityAudit => self.refresh_sec_audit(),
            ToolKind::Ssl => self.refresh_ssl(),
            ToolKind::Revert => self.refresh_revert_state(),
            ToolKind::Sync => {
                self.sync_view.message = None;
                self.sync_view.pending_import = None;
            }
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
            KeyCode::Char(' ') => self.quick_activate_selected(),
            KeyCode::Char('s') => self.quick_sync_now(),
            KeyCode::Char('R') => {
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Reboot server".into(),
                    lines: vec![
                        "Reboot this server now?".to_string(),
                        "All sessions will disconnect.".to_string(),
                    ],
                    action: ConfirmAction::HostReboot,
                    scroll: 0,
                }));
            }
            KeyCode::Char('P') => {
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Power off server".into(),
                    lines: vec![
                        "Power off this server now?".to_string(),
                        "The server will stay offline until started from the provider console."
                            .to_string(),
                    ],
                    action: ConfirmAction::HostPoweroff,
                    scroll: 0,
                }));
            }
            KeyCode::Char('r') => {
                self.refresh_quick_values();
            }
            _ => {}
        }
    }

    fn quick_prefill_selected(&mut self) {}

    fn quick_activate_selected(&mut self) {
        self.quick_prefill_selected();
        if let Some((field, label, desc)) = QUICK_FIELDS.get(self.tools.quick.selected) {
            let field = *field;
            let value = self.quick_current_value(field);
            let title = format!("Quick Host Settings — {}", label);
            let key = format!("quick:{}", field);
            let choices: Option<&[&str]> = match field {
                "timezone" => Some(&[
                    "UTC",
                    "Asia/Tehran",
                    "Europe/Berlin",
                    "Europe/London",
                    "America/New_York",
                    "America/Los_Angeles",
                    "Asia/Dubai",
                    "Asia/Singapore",
                ]),
                "locale" => Some(&["en_US.UTF-8", "C.UTF-8", "en_GB.UTF-8", "de_DE.UTF-8"]),
                "ntp" => Some(&[
                    "pool.ntp.org",
                    "time.cloudflare.com",
                    "time.google.com",
                    "ir.pool.ntp.org",
                    "time.ir",
                ]),
                _ => None,
            };
            if let Some(values) = choices {
                self.overlay = Some(Overlay::Choice(simple_choice_modal(
                    &title, desc, &key, &value, values, true,
                )));
            } else {
                self.overlay = Some(Overlay::Input(InputModal {
                    title,
                    prompt: desc.to_string(),
                    input: TextInput::new(value),
                    masked: field == "password",
                    multiline: false,
                    key,
                    env: None,
                    default: None,
                    hint: None,
                }));
            }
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
            "locale" => crate::quick::read_locale(),
            "ntp" => String::new(),
            _ => String::new(),
        }
    }

    fn quick_sync_now(&mut self) {
        let mut ctx = self.make_action_ctx();
        match crate::quick::sync_now(&mut ctx) {
            Ok(()) => {
                self.set_status("Clock sync triggered", StatusKind::Ok);
                self.refresh_if_idle(self.health_rx.is_some(), Self::refresh_health);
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
            "locale" => crate::quick::set_locale(&mut ctx, value),
            "ntp" => crate::quick::set_ntp(&mut ctx, value),
            "password" => {
                let user = self.resolved_target_user.name.clone();
                crate::quick::change_password(&mut ctx, &user, value)
            }
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                self.set_status(format!("Updated {}", field), StatusKind::Ok);
                self.refresh_if_idle(self.health_rx.is_some(), Self::refresh_health);
                self.refresh_if_idle(
                    self.system_state.dashboard_rx.is_some(),
                    Self::refresh_dashboard,
                );
            }
            Err(e) => self.set_status(format!("{} failed: {}", field, e), StatusKind::Error),
        }
        self.refresh_quick_values();
    }

    fn apply_user_key(&mut self, user: &str, key: &str) {
        let mut ctx = self.make_action_ctx();
        match crate::users::add_ssh_key(&mut ctx, user, key) {
            Ok(()) => {
                self.users.message = Some(format!("Added SSH key to {}", user));
                self.set_status(format!("Added SSH key to {}", user), StatusKind::Ok);
            }
            Err(e) => {
                self.users.message = Some(format!("Could not add key: {}", e));
                self.set_status(format!("Could not add key: {}", e), StatusKind::Error);
            }
        }
        self.refresh_users();
    }

    fn apply_user_password(&mut self, user: &str, password: &str) {
        let mut ctx = self.make_action_ctx();
        match crate::users::change_password(&mut ctx, user, password) {
            Ok(()) => {
                self.users.message = Some(format!("Password changed for {}", user));
                self.set_status(format!("Password changed for {}", user), StatusKind::Ok);
                self.refresh_users();
            }
            Err(e) => {
                self.users.message = Some(format!("Password change failed: {}", e));
                self.set_status(format!("Password change failed: {}", e), StatusKind::Error);
            }
        }
    }

    fn key_cron(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Tab {
            self.set_active_sub((self.cron_sub + 1) % 2);
            return;
        }
        if self.cron_sub == 1 {
            self.key_timers(key);
            return;
        }
        let len = self.tools.cron.managed.len();
        if len > 0 {
            self.tools.cron.selected = self.tools.cron.selected.min(len - 1);
        } else {
            self.tools.cron.selected = 0;
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.tools.cron.selected = self.tools.cron.selected.saturating_sub(1);
                self.tools.cron.cron_last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.tools.cron.selected = (self.tools.cron.selected + 1).min(len - 1);
                    self.tools.cron.cron_last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.tools.cron.selected = self.tools.cron.selected.saturating_sub(10);
                self.tools.cron.cron_last_selected = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.tools.cron.selected = (self.tools.cron.selected + 10).min(len - 1);
                    self.tools.cron.cron_last_selected = None;
                }
            }
            KeyCode::Home => {
                self.tools.cron.selected = 0;
                self.tools.cron.cron_last_selected = None;
            }
            KeyCode::End => {
                self.tools.cron.selected = len.saturating_sub(1);
                self.tools.cron.cron_last_selected = None;
            }
            KeyCode::Char('a') => self.open_cron_editor(None),
            KeyCode::Char('e') | KeyCode::Enter => {
                if let Some(job) = self.tools.cron.managed.get(self.tools.cron.selected) {
                    let slug = job.slug.clone();
                    self.open_cron_editor(Some(slug));
                } else {
                    self.set_status("Select a managed cron job to edit", StatusKind::Warn);
                }
            }
            KeyCode::Char('t') => self.toggle_cron_job(),
            KeyCode::Char('R') => self.run_cron_selected(),
            KeyCode::Char('x') => {
                if let Some(job) = self
                    .tools
                    .cron
                    .managed
                    .get(self.tools.cron.selected)
                    .cloned()
                {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("Delete cron job {}", job.slug),
                        lines: vec![
                            format!(
                                "Remove {} ({} {} {})?",
                                job.path, job.schedule, job.user, job.command
                            ),
                            "The managed file is deleted and the action is audited.".into(),
                        ],
                        action: ConfirmAction::CronDelete { slug: job.slug },
                        scroll: 0,
                    }));
                }
            }
            KeyCode::Char('r') => {
                self.refresh_single(
                    "cron",
                    self.tools.cron.rx.is_some() || self.tools.cron.managed_rx.is_some(),
                    Self::refresh_cron,
                );
            }
            _ => {}
        }
    }

    fn key_timers(&mut self, key: KeyEvent) {
        let len = self.tools.cron.timers.len();
        if len > 0 {
            self.tools.cron.timer_selected = self.tools.cron.timer_selected.min(len - 1);
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.tools.cron.timer_selected = self.tools.cron.timer_selected.saturating_sub(1);
                self.tools.cron.timer_last_selected = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.tools.cron.timer_selected =
                        (self.tools.cron.timer_selected + 1).min(len - 1);
                    self.tools.cron.timer_last_selected = None;
                }
            }
            KeyCode::PageUp => {
                self.tools.cron.timer_selected = self.tools.cron.timer_selected.saturating_sub(10);
                self.tools.cron.timer_last_selected = None;
            }
            KeyCode::PageDown => {
                if len > 0 {
                    self.tools.cron.timer_selected =
                        (self.tools.cron.timer_selected + 10).min(len - 1);
                    self.tools.cron.timer_last_selected = None;
                }
            }
            KeyCode::Home => {
                self.tools.cron.timer_selected = 0;
                self.tools.cron.timer_last_selected = None;
            }
            KeyCode::End => {
                self.tools.cron.timer_selected = len.saturating_sub(1);
                self.tools.cron.timer_last_selected = None;
            }
            KeyCode::Char('s') => {
                let Some(row) = self
                    .tools
                    .cron
                    .timers
                    .get(self.tools.cron.timer_selected)
                    .cloned()
                else {
                    return;
                };
                let verb = if row.active { "stop" } else { "start" }.to_string();
                if crate::services::is_critical_unit(&row.unit)
                    || crate::services::is_critical_unit(&row.activates)
                {
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: format!("Critical timer: {} {}", verb, row.unit),
                        lines: vec![
                            format!("This will run: systemctl {} {}", verb, row.unit),
                            "Stopping a critical timer can lock you out or break logging."
                                .to_string(),
                            format!("Really {} {}?", verb, row.unit),
                        ],
                        action: ConfirmAction::TimerAction {
                            unit: row.unit,
                            verb,
                        },
                        scroll: 0,
                    }));
                } else {
                    self.spawn_timer_action(row.unit, verb);
                }
            }
            KeyCode::Char('e') => {
                let Some(row) = self
                    .tools
                    .cron
                    .timers
                    .get(self.tools.cron.timer_selected)
                    .cloned()
                else {
                    return;
                };
                let verb = if row.enabled { "disable" } else { "enable" }.to_string();
                self.spawn_timer_action(row.unit, verb);
            }
            KeyCode::Char('R') => {
                let Some(row) = self
                    .tools
                    .cron
                    .timers
                    .get(self.tools.cron.timer_selected)
                    .cloned()
                else {
                    return;
                };
                if row.activates.is_empty() || !crate::services::valid_unit(&row.activates) {
                    self.tools.cron.message = Some("No valid activates unit for this timer".into());
                    return;
                }
                self.spawn_timer_action(row.activates, "start".into());
            }
            KeyCode::Char('r') => {
                self.refresh_single(
                    "cron_timers",
                    self.tools.cron.timers_rx.is_some(),
                    Self::refresh_timers,
                );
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
                self.refresh_single(
                    "cleanup",
                    self.tools.cleanup.rx.is_some(),
                    Self::refresh_cleanup,
                );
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
                self.refresh_if_idle(self.tools.cleanup.rx.is_some(), Self::refresh_cleanup);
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
                self.refresh_single("vps", self.tools.vps.rx.is_some(), Self::refresh_vps);
            }
            _ => {}
        }
    }

    fn key_audit(&mut self, key: KeyEvent) {
        let len = self.sorted_audit_records().len();
        match key.code {
            KeyCode::Char('o') => {
                self.tools.audit.sort_col = (self.tools.audit.sort_col + 1) % 6;
                self.tools.audit.selected = 0;
                self.tools.audit.scroll = 0;
            }
            KeyCode::Char('O') => {
                self.tools.audit.sort_dir = self.tools.audit.sort_dir.toggle();
                self.tools.audit.scroll = 0;
            }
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
            KeyCode::Char('n') => {
                let current = self.settings.preset_name.clone();
                self.overlay = Some(Overlay::Input(InputModal {
                    title: "Preset Name".into(),
                    prompt: "Shown in the header badge and embedded in exports.".into(),
                    input: TextInput::new(current),
                    masked: false,
                    multiline: false,
                    key: "preset_name".into(),
                    env: Some("TEMPER_PRESET_NAME".into()),
                    default: None,
                    hint: None,
                }));
            }
            KeyCode::Tab | KeyCode::Char('m') => {
                self.config_view.file = self.config_view.file.toggle();
                self.config_view.scroll = 0;
                self.refresh_config_view();
            }
            KeyCode::Char('b') => {
                self.overlay = Some(Overlay::Confirm(ConfirmModal {
                    title: "Backup /etc configuration".into(),
                    lines: vec![
                        "Create a timestamped .tar.gz snapshot of safe server config files?".to_string(),
                        "Secrets (shadow, private keys, authorized_keys, proxy credentials) are always excluded."
                            .to_string(),
                        "The archive is written with mode 0600 and the action is audited."
                            .to_string(),
                    ],
                    action: ConfirmAction::BackupEtcConfigs,
                    scroll: 0,
                }));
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
            KeyCode::Char('r') => self.refresh_config_view(),
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn key_about(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Up => self.about_scroll = self.about_scroll.saturating_sub(1),
            KeyCode::Down => self.about_scroll = self.about_scroll.saturating_add(1),
            KeyCode::PageUp => self.about_scroll = self.about_scroll.saturating_sub(10),
            KeyCode::PageDown => self.about_scroll = self.about_scroll.saturating_add(10),
            KeyCode::Home => self.about_scroll = 0,
            KeyCode::Char('u') => self.refresh_update_check(),
            KeyCode::Char('a') => {
                let enabled = is_truthy(&self.settings.auto_update_check);
                self.settings.auto_update_check = if enabled { "0" } else { "1" }.into();
                let save_note = match self.save_state_after_action() {
                    Ok(()) => String::new(),
                    Err(e) => format!(" (state not saved: {})", e),
                };
                if enabled {
                    self.set_status(
                        format!("Auto update check off{}", save_note),
                        StatusKind::Info,
                    );
                } else {
                    self.set_status(
                        format!("Auto update check on{}", save_note),
                        StatusKind::Info,
                    );
                    if self.tools.update.latest.is_none() {
                        self.refresh_update_check();
                    }
                }
            }
            KeyCode::Char('I') => {
                if matches!(
                    self.tools.update.install_status,
                    crate::selfupdate::InstallStatus::NotInstalled
                        | crate::selfupdate::InstallStatus::InstalledDifferent
                ) {
                    let path = crate::selfupdate::INSTALL_PATH;
                    self.overlay = Some(Overlay::Confirm(ConfirmModal {
                        title: "Install temper".into(),
                        lines: vec![
                            format!("Install the running binary to {}?", path),
                            format!("Running from: {}", self.tools.update.current_exe),
                            "The file is staged beside the target and renamed atomically.".into(),
                            format!(
                                "A compatibility link {} is created when the path is free.",
                                crate::selfupdate::USR_BIN_LINK
                            ),
                        ],
                        action: ConfirmAction::InstallBinary,
                        scroll: 0,
                    }));
                }
            }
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
        let max_scroll = self
            .scroll_max
            .get(&ScrollArea::Runner)
            .copied()
            .unwrap_or(0);
        let Some(r) = self.runner.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Up => {
                if r.auto_scroll {
                    r.log_scroll = max_scroll;
                }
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
            c.target_user = crate::sys::TargetUser::resolve(&c.settings.admin_user);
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
                    ctx.settings.modules = selected.join(",");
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
        if finished.all_ok {
            if finished.revert {
                self.applied_settings = Settings::default();
            } else {
                self.applied_settings = self.settings.clone();
            }
            self.refresh_applied_modules();
        }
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
        let user = self.resolved_target_user.name.clone();
        let full_uninstall = finished.full_uninstall;
        self.last_run = Some(finished.clone());
        self.runner = None;
        // A run may have changed files, packages and saved config: drop the
        // cached views so the next frame shows the real state.
        self.refresh_revert_state();
        self.refresh_quick_values();
        self.refresh_config_view();
        self.active_tab = Tab::System;
        self.section = Section::Diagnostics;
        self.diagnostics_sub = 0;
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
        self.stop_live_follow();
        if !self.no_state {
            let section = if self.section == Section::About {
                self.about_return
                    .map(|(s, _)| s)
                    .unwrap_or(Section::Dashboard)
            } else {
                self.section
            };
            let sub = if self.section == Section::About {
                match section {
                    Section::Diagnostics => self.diagnostics_sub,
                    Section::Storage => self.storage_sub,
                    Section::Ports => self.ports_sub,
                    Section::DnsHosts => self.dns_sub,
                    Section::State => self.state_sub,
                    Section::Containers => self.containers_sub,
                    Section::Cron => self.cron_sub,
                    Section::Interfaces => self.interfaces_sub,
                    Section::Packages => self.packages_sub,
                    Section::Kernel => self.kernel_sub,
                    Section::Ssh => self.ssh_sub,
                    Section::Fail2ban => self.fail2ban_sub,
                    Section::Mac => self.mac_sub,
                    Section::Vpn => self.vpn_sub,
                    _ => 0,
                }
            } else {
                self.active_sub()
            };
            let state = crate::uistate::UiState {
                section: section.id().to_string(),
                sub,
                sidebar_collapsed: self.sidebar_collapsed,
            };
            let _ = crate::uistate::save(&state);
        }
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
    fn refresh_if_idle_is_silent_and_manual_refresh_keeps_its_toast_lifecycle() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn refresh(_: &mut App) {
            CALLS.fetch_add(1, Ordering::SeqCst);
        }
        let ctx = crate::sys::Ctx::new(crate::config::Settings::default(), false, true, false);
        let mut app = App::new(
            ctx,
            TuiOptions {
                dry_run: true,
                verbose: false,
                no_state: true,
                state_loaded: false,
                config_set_proxy_url: false,
            },
        );
        CALLS.store(0, Ordering::SeqCst);
        app.set_status_tagged("kept toast", StatusKind::Info, "kernel_sysctl");

        // Busy idle refresh is a no-op and never touches the live toast.
        app.refresh_if_idle(true, refresh);
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(
            app.status.as_ref().map(|s| s.text.as_str()),
            Some("kept toast")
        );
        assert_eq!(
            app.status.as_ref().and_then(|s| s.tag),
            Some("kernel_sysctl")
        );

        // Non-busy idle refresh runs silently and preserves the toast.
        app.refresh_if_idle(false, refresh);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(
            app.status.as_ref().map(|s| s.text.as_str()),
            Some("kept toast")
        );

        // Manual refresh keeps the loud "Refreshing…" / busy lifecycle.
        app.refresh_single("manual", true, refresh);
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(
            app.status.as_ref().map(|s| s.text.as_str()),
            Some("Refresh already in progress…")
        );
        app.refresh_single("manual", false, refresh);
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
        let status = app.status.as_ref().expect("manual refreshing toast");
        assert_eq!(status.text, "Refreshing…");
        assert_eq!(status.tag, Some("manual"));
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

    #[test]
    fn container_apply_resolves_runtime_instead_of_skipping_none() {
        let system = crate::containers::PodmanConfigScope::System;
        let user = crate::containers::PodmanConfigScope::User("alice".into());
        assert_eq!(
            resolve_container_apply_runtime("", &system, true, false, false).unwrap(),
            "podman"
        );
        assert_eq!(
            resolve_container_apply_runtime("none", &system, false, true, false).unwrap(),
            "docker"
        );
        assert_eq!(
            resolve_container_apply_runtime("none", &system, false, true, true)
                .unwrap_err()
                .to_string(),
            "no container runtime installed"
        );
        assert_eq!(
            resolve_container_apply_runtime("none", &user, false, false, false).unwrap(),
            "podman"
        );
        assert_eq!(
            resolve_container_apply_runtime("docker", &system, true, true, false).unwrap(),
            "docker"
        );
        assert_eq!(
            resolve_container_apply_runtime("none", &system, false, false, false)
                .unwrap_err()
                .to_string(),
            "no container runtime installed"
        );
    }

    #[test]
    fn default_pull_runtime_avoids_podman_docker_shim() {
        assert_eq!(default_pull_runtime(true, false), "docker");
        assert_eq!(default_pull_runtime(true, true), "podman");
        assert_eq!(default_pull_runtime(false, false), "podman");
    }

    fn test_app() -> App {
        let ctx = crate::sys::Ctx::new(crate::config::Settings::default(), false, true, false);
        App::new(
            ctx,
            TuiOptions {
                dry_run: true,
                verbose: false,
                no_state: true,
                state_loaded: false,
                config_set_proxy_url: false,
            },
        )
    }

    #[test]
    fn map_install_names_maps_rhel_packages() {
        let names = vec![
            "dnsutils".to_string(),
            "iproute2".to_string(),
            "gnupg".to_string(),
        ];
        assert_eq!(
            map_install_names("rhel", &names),
            vec![
                "bind-utils".to_string(),
                "iproute".to_string(),
                "gnupg2".to_string(),
            ]
        );
    }

    #[test]
    fn firewall_ban_prompt_opens_for_blanket_rule() {
        let mut app = test_app();
        let snapshot = crate::netinfo::NetworkSnapshot {
            firewall: vec![crate::firewall::Rule {
                num: 1,
                to: "22/tcp".into(),
                action: "ALLOW".into(),
                from: "Anywhere".into(),
                kind: crate::firewall::RuleKind::Ufw,
            }],
            ..Default::default()
        };
        app.network.snapshot = Some(snapshot);
        app.network.subview = 3;
        app.network.selected = 0;
        app.section = Section::Firewall;
        app.active_tab = Section::Firewall.tab();
        app.nav_focus = NavFocus::Content;

        app.handle_key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        match &app.overlay {
            Some(Overlay::Input(modal)) => assert_eq!(modal.key, "fw-ban"),
            other => panic!("expected fw-ban input modal, got {other:?}"),
        }
    }

    #[test]
    fn container_install_shortcuts_skip_when_runtime_installed() {
        let mut app = test_app();
        let mut runtime = crate::containers::RuntimeSnapshot::default();
        runtime.podman.installed = true;
        runtime.docker.installed = true;
        app.containers.runtime = Some(runtime);
        app.section = Section::Containers;
        app.active_tab = Section::Containers.tab();
        app.nav_focus = NavFocus::Content;

        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(app.overlay.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Char('D'), KeyModifiers::NONE));
        assert!(app.overlay.is_none());
    }

    #[test]
    fn firewall_install_shortcut_skips_when_backend_present() {
        let mut app = test_app();
        let snapshot = crate::netinfo::NetworkSnapshot {
            firewall_backend: "ufw".into(),
            ..Default::default()
        };
        app.network.snapshot = Some(snapshot);
        app.network.subview = 3;
        app.section = Section::Firewall;
        app.active_tab = Section::Firewall.tab();
        app.nav_focus = NavFocus::Content;

        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(app.overlay.is_none());
    }

    #[test]
    fn certbot_install_shortcut_skips_when_installed() {
        let mut app = test_app();
        app.ssl_view.certbot = Some(crate::ssl::CertbotStatus {
            installed: true,
            timer_active: true,
        });
        app.section = Section::Certs;
        app.active_tab = Section::Certs.tab();
        app.nav_focus = NavFocus::Content;
        app.tools.active = Some(ToolKind::Ssl);

        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(app.overlay.is_none());
    }

    #[test]
    fn tuned_install_shortcut_skips_when_installed() {
        let mut app = test_app();
        let limits = crate::kernel::LimitsSnapshot {
            tuned_installed: true,
            tuned: "current active profile: virtual-guest".into(),
            ..Default::default()
        };
        app.kernel.limits = Some(limits);
        app.kernel_sub = 2;
        app.section = Section::Kernel;
        app.active_tab = Section::Kernel.tab();
        app.nav_focus = NavFocus::Content;

        app.handle_key(KeyEvent::new(KeyCode::Char('I'), KeyModifiers::NONE));
        assert!(app.overlay.is_none());
    }
}
