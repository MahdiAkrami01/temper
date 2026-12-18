// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{self, is_truthy, Settings};
use crate::health::{self, HealthReport};
use crate::modules::{self, ModuleOutcome};
use crate::sys::{valid_proxy_url, Ctx, EnvInfo, LogLevel, MODULE_ORDER};
use crate::tui::glyphs::Glyphs;
use crate::tui::meta::{self, build_tree, SettingKind, SettingMeta, TreeRow, PRESETS};
use crate::tui::views::system::SystemDashboard;
use crate::tui::TuiOptions;
use crate::uninstall;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Setup,
    System,
    Health,
    Revert,
    Config,
    About,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Setup,
        Tab::System,
        Tab::Health,
        Tab::Revert,
        Tab::Config,
        Tab::About,
    ];

    pub fn index(self) -> usize {
        match self {
            Tab::Setup => 0,
            Tab::System => 1,
            Tab::Health => 2,
            Tab::Revert => 3,
            Tab::Config => 4,
            Tab::About => 5,
        }
    }

    pub fn from_index(idx: usize) -> Tab {
        Self::ALL
            .get(idx % Self::ALL.len())
            .copied()
            .unwrap_or(Tab::Setup)
    }

    pub fn title(self) -> &'static str {
        meta::TABS.get(self.index()).copied().unwrap_or("Setup")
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

#[derive(Debug, Clone)]
pub struct SetupState {
    pub module_idx: usize,
    pub focus: Focus,
    pub selected_row: usize,
    pub tree_scroll: usize,
    pub module_scroll: usize,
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
    pub value: String,
    pub masked: bool,
    pub multiline: bool,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct SelectModal {
    pub title: String,
    pub meta: &'static SettingMeta,
    pub selected: usize,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    ResetModule,
    ResetConfig,
    RevertSelected,
    FullUninstall,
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
}

impl Default for ConfigState {
    fn default() -> Self {
        Self {
            file: ConfigFile::Config,
            scroll: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RevertState {
    pub index: usize,
    pub selected: [bool; 9],
    pub purge_packages: bool,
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
    pub system: Option<SystemDashboard>,
    pub health: HealthState,
    pub health_rx: Option<Receiver<HealthReport>>,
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
    pub tab_rects: Vec<Rect>,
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
    let Some(path) = path else {
        return (String::new(), offset);
    };
    let Ok(data) = fs::read(path) else {
        return (String::new(), offset);
    };
    let len = data.len() as u64;
    if len <= offset {
        return (String::new(), offset);
    }
    let start = offset as usize;
    (String::from_utf8_lossy(&data[start..]).into_owned(), len)
}

impl App {
    pub fn new(ctx: Ctx, opts: TuiOptions) -> Self {
        let settings = ctx.settings.clone();
        let env = ctx.env.clone();
        let selected = initial_selection(&settings);
        let first_selected = selected.iter().position(|b| *b).unwrap_or(1);
        let temp_dirs = vec![ctx.tmpdir.clone()];
        Self {
            settings,
            env,
            glyphs: Glyphs::detect(),
            dry_run: opts.dry_run,
            verbose: opts.verbose,
            no_state: opts.no_state,
            state_loaded: opts.state_loaded,
            config_set_proxy_url: opts.config_set_proxy_url,
            proxy_disabled_for_run: false,
            active_tab: Tab::Setup,
            selected,
            setup: SetupState {
                module_idx: first_selected,
                ..SetupState::default()
            },
            system: None,
            health: HealthState::default(),
            health_rx: None,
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
            tab_rects: Vec::new(),
        }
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
        let received = self.health_rx.as_ref().map(|rx| rx.try_recv());
        match received {
            Some(Ok(report)) => {
                self.health.report = Some(report);
                self.health_rx = None;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.health_rx = None;
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
    }

    fn refresh_system(&mut self) {
        self.system = Some(SystemDashboard::collect());
    }

    fn switch_tab(&mut self, tab: Tab) {
        self.active_tab = tab;
        self.status = None;
        match tab {
            Tab::System => {
                if self.system.is_none() {
                    self.refresh_system();
                }
            }
            Tab::Health => self.refresh_health(),
            _ => {}
        }
    }

    fn open_help(&mut self) {
        self.overlay = Some(Overlay::Help(HelpModal::default()));
    }

    fn open_presets(&mut self) {
        self.overlay = Some(Overlay::Presets(PresetModal { selected: 0 }));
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
            value: self.settings.get(meta.key).to_string(),
            masked: matches!(meta.kind, SettingKind::Password),
            multiline: matches!(meta.kind, SettingKind::MultilineText),
            key: meta.key.to_string(),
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
            TreeRow::Setting { meta, .. } => match meta.kind {
                SettingKind::Bool => self.toggle_bool_key(meta.key),
                SettingKind::Enum(_) => self.open_enum_picker(meta),
                SettingKind::Text | SettingKind::Password | SettingKind::MultilineText => {
                    self.open_setting_input(meta)
                }
            },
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
            TreeRow::Setting { meta, .. } => match meta.kind {
                SettingKind::Bool => self.toggle_bool_key(meta.key),
                SettingKind::Enum(_) => {
                    meta::cycle_enum(&mut self.settings, meta, true);
                }
                SettingKind::Text | SettingKind::Password | SettingKind::MultilineText => {
                    self.open_setting_input(meta)
                }
            },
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
        if let Some(Overlay::Input(modal)) = self.overlay.as_mut() {
            let mut cleaned = text.to_string();
            if !modal.multiline {
                cleaned = cleaned.replace(['\r', '\n'], " ");
            } else {
                cleaned = cleaned.trim_end_matches(['\r', '\n']).to_string();
            }
            modal.value.push_str(&cleaned);
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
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
        if matches!(key.code, KeyCode::Char('?')) {
            self.open_help();
            return;
        }
        let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char(c @ '1'..='6') if !is_ctrl => {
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
        match self.active_tab {
            Tab::Setup => self.key_setup(key),
            Tab::System => self.key_system(key),
            Tab::Health => self.key_health(key),
            Tab::Revert => self.key_revert(key),
            Tab::Config => self.key_config(key),
            Tab::About => self.key_about(key),
        }
    }

    pub fn handle_mouse(&mut self, event: MouseEvent) {
        if event.kind != MouseEventKind::Down(MouseButton::Left)
            || self.overlay.is_some()
            || self.runner.is_some()
        {
            return;
        }
        for (idx, rect) in self.tab_rects.iter().enumerate() {
            if event.column >= rect.x
                && event.column < rect.x + rect.width
                && event.row >= rect.y
                && event.row < rect.y + rect.height
            {
                self.switch_tab(Tab::from_index(idx));
                return;
            }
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
            Overlay::Input(mut modal) => {
                let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Enter => {
                        let value = modal.value.trim().to_string();
                        self.settings.set(&modal.key, value);
                    }
                    KeyCode::Backspace => {
                        modal.value.pop();
                        self.overlay = Some(Overlay::Input(modal));
                    }
                    KeyCode::Char('u') | KeyCode::Char('U') if is_ctrl => {
                        modal.value.clear();
                        self.overlay = Some(Overlay::Input(modal));
                    }
                    KeyCode::Char(c) if !is_ctrl => {
                        modal.value.push(c);
                        self.overlay = Some(Overlay::Input(modal));
                    }
                    _ => self.overlay = Some(Overlay::Input(modal)),
                }
            }
            Overlay::Select(mut modal) => {
                let SettingKind::Enum(options) = modal.meta.kind else {
                    return;
                };
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up | KeyCode::Left => {
                        if modal.selected > 0 {
                            modal.selected -= 1;
                        }
                        self.overlay = Some(Overlay::Select(modal));
                    }
                    KeyCode::Down | KeyCode::Right | KeyCode::Tab => {
                        if modal.selected + 1 < options.len() {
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
            KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.open_reset_module_confirm();
            }
            KeyCode::Char('r') => self.open_plan(),
            KeyCode::Char('R') => self.open_reset_module_confirm(),
            KeyCode::Char('o') => self.proxy_quick_action(true),
            KeyCode::Char('f') => self.proxy_quick_action(false),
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
            KeyCode::Left => match self.setup.focus {
                Focus::Tree => {
                    let is_group = matches!(
                        self.current_tree_rows().get(self.setup.selected_row),
                        Some(TreeRow::Group { .. })
                    );
                    if is_group {
                        if let Some(TreeRow::Group { group, .. }) = self
                            .current_tree_rows()
                            .get(self.setup.selected_row)
                            .cloned()
                        {
                            self.setup.collapsed.insert(group.id.to_string());
                            self.clamp_tree_selection();
                        }
                    } else {
                        self.setup.focus = Focus::Modules;
                    }
                }
                Focus::Modules => {}
            },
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
            KeyCode::Char('r') => {
                self.refresh_system();
                self.set_status("System metrics refreshed", StatusKind::Ok);
            }
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            _ => {}
        }
    }

    fn key_health(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('r') => {
                self.refresh_health();
                self.set_status("Health report refreshed", StatusKind::Ok);
            }
            KeyCode::Up => self.health.scroll = self.health.scroll.saturating_sub(1),
            KeyCode::Down => self.health.scroll = self.health.scroll.saturating_add(1),
            KeyCode::PageUp => self.health.scroll = self.health.scroll.saturating_sub(10),
            KeyCode::PageDown => self.health.scroll = self.health.scroll.saturating_add(10),
            KeyCode::Home => self.health.scroll = 0,
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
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
        self.active_tab = Tab::Health;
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
        let _ = full_uninstall;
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
