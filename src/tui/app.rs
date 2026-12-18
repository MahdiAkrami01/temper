// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::{self, is_truthy, Settings};
use crate::health::{self, HealthReport};
use crate::modules::{self, ModuleOutcome};
use crate::sys::{valid_port, valid_proxy_url, Ctx, EnvInfo, LogLevel, MODULE_ORDER};
use crate::tui::views::setup::{module_fields, FieldKind};
use crate::tui::TuiOptions;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Dashboard,
    Quick,
    Setup,
    Proxy,
    Plan,
    Runner,
    Health,
    Config,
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
pub enum KeyMode {
    Paste,
    Import,
    Skip,
}

impl KeyMode {
    pub fn label(self) -> &'static str {
        match self {
            KeyMode::Paste => "Paste key now",
            KeyMode::Import => "Import /root/.ssh/authorized_keys",
            KeyMode::Skip => "Skip (password login stays on)",
        }
    }
    fn cycle(self, forward: bool) -> Self {
        let list = [KeyMode::Paste, KeyMode::Import, KeyMode::Skip];
        let idx = list.iter().position(|k| *k == self).unwrap_or(0);
        if forward {
            list[(idx + 1) % list.len()]
        } else {
            list[(idx + list.len() - 1) % list.len()]
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickField {
    AdminUser,
    KeyMode,
    SshPubkey,
    SshPort,
    Runtime,
    Continue,
}

impl QuickField {
    pub const ALL: [QuickField; 6] = [
        QuickField::AdminUser,
        QuickField::KeyMode,
        QuickField::SshPubkey,
        QuickField::SshPort,
        QuickField::Runtime,
        QuickField::Continue,
    ];
    pub fn from_index(idx: usize) -> Self {
        Self::ALL
            .get(idx % Self::ALL.len())
            .copied()
            .unwrap_or(QuickField::AdminUser)
    }
}

#[derive(Debug, Clone)]
pub struct QuickState {
    pub index: usize,
    pub key_mode: KeyMode,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SetupState {
    pub module: usize,
    pub editor_focus: bool,
    pub editor_index: usize,
    pub editor_scroll: usize,
}

#[derive(Debug, Clone)]
pub struct PlanState {
    pub return_screen: Screen,
    pub scroll: usize,
}

impl Default for PlanState {
    fn default() -> Self {
        Self {
            return_screen: Screen::Dashboard,
            scroll: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HealthState {
    pub report: Option<HealthReport>,
    pub scroll: usize,
    pub reminder: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigState {
    pub scroll: usize,
    pub confirm_reset: bool,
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

#[derive(Debug, Clone)]
pub enum ModalAction {
    SetupField(usize),
    QuickField(QuickField),
    ProxyUrl,
}

#[derive(Debug, Clone)]
pub struct InputModal {
    pub title: String,
    pub prompt: String,
    pub value: String,
    pub masked: bool,
    pub action: ModalAction,
}

pub struct TuiOutcome {
    pub aborted: bool,
    pub last_run: Option<RunFinished>,
    pub temp_dirs: Vec<PathBuf>,
}

pub struct App {
    pub settings: Settings,
    pub env: EnvInfo,
    pub dry_run: bool,
    pub verbose: bool,
    pub no_state: bool,
    pub state_loaded: bool,
    pub config_set_proxy_url: bool,
    pub proxy_disabled_for_run: bool,
    pub screen: Screen,
    pub selected: [bool; 9],
    pub dashboard_index: usize,
    pub setup: SetupState,
    pub quick: QuickState,
    pub plan: PlanState,
    pub runner: Option<RunnerState>,
    pub health: HealthState,
    pub config_view: ConfigState,
    pub modal: Option<InputModal>,
    pub status: Option<StatusMsg>,
    pub last_run: Option<RunFinished>,
    pub temp_dirs: Vec<PathBuf>,
    pending_ctx: Option<Ctx>,
    pub should_quit: bool,
    pub aborted: bool,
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

impl App {
    pub fn new(ctx: Ctx, opts: TuiOptions) -> Self {
        let settings = ctx.settings.clone();
        let env = ctx.env.clone();
        let selected = initial_selection(&settings);
        let first_selected = selected
            .iter()
            .position(|b| *b)
            .unwrap_or(1.min(MODULE_ORDER.len() - 1));
        let key_mode = if is_truthy(&settings.ssh_import_root_keys) {
            KeyMode::Import
        } else {
            KeyMode::Paste
        };
        let temp_dirs = vec![ctx.tmpdir.clone()];
        Self {
            settings,
            env,
            dry_run: opts.dry_run,
            verbose: opts.verbose,
            no_state: opts.no_state,
            state_loaded: opts.state_loaded,
            config_set_proxy_url: opts.config_set_proxy_url,
            proxy_disabled_for_run: false,
            screen: Screen::Dashboard,
            selected,
            dashboard_index: 0,
            setup: SetupState {
                module: first_selected,
                editor_focus: false,
                editor_index: 0,
                editor_scroll: 0,
            },
            quick: QuickState {
                index: 0,
                key_mode,
                error: None,
            },
            plan: PlanState::default(),
            runner: None,
            health: HealthState::default(),
            config_view: ConfigState::default(),
            modal: None,
            status: None,
            last_run: None,
            temp_dirs,
            pending_ctx: Some(ctx),
            should_quit: false,
            aborted: false,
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

    pub fn selected_screen_module(&self) -> &'static str {
        MODULE_ORDER
            .get(self.setup.module)
            .copied()
            .unwrap_or(MODULE_ORDER[0])
    }

    fn set_selection_from_spec(&mut self, spec: &str) {
        self.selected = [false; 9];
        for token in spec.split(|c: char| c == ',' || c.is_whitespace()) {
            let token = token.to_ascii_lowercase();
            if let Some(idx) = MODULE_ORDER.iter().position(|m| *m == token) {
                self.selected[idx] = true;
            }
        }
    }

    pub fn plan_text(&self) -> String {
        let ctx = Ctx::preview(self.settings.clone(), self.dry_run);
        let selected = self.selected_modules();
        format!(
            "{}\nNothing has been changed yet.",
            modules::plan_summary(&ctx, &selected)
        )
    }

    fn refresh_health(&mut self) {
        self.health.report = Some(health::collect(&self.settings));
    }

    fn open_quick(&mut self) {
        self.quick.index = 0;
        self.quick.error = None;
        self.quick.key_mode = if is_truthy(&self.settings.ssh_import_root_keys) {
            KeyMode::Import
        } else {
            KeyMode::Paste
        };
        self.screen = Screen::Quick;
        self.status = None;
    }

    fn open_setup(&mut self, module: usize, editor_focus: bool) {
        self.setup.module = module.min(MODULE_ORDER.len() - 1);
        self.setup.editor_focus = editor_focus;
        self.setup.editor_index = 0;
        self.setup.editor_scroll = 0;
        self.screen = Screen::Setup;
        self.status = None;
    }

    fn open_health_manual(&mut self) {
        self.health.reminder.clear();
        self.health.scroll = 0;
        self.refresh_health();
        self.screen = Screen::Health;
        self.status = None;
    }

    fn open_config(&mut self) {
        self.config_view.scroll = 0;
        self.config_view.confirm_reset = false;
        self.screen = Screen::Config;
        self.status = None;
    }

    fn open_proxy(&mut self) {
        self.screen = Screen::Proxy;
        self.status = None;
    }

    fn open_plan(&mut self, return_screen: Screen) {
        if self.selection_count() == 0 {
            self.set_status("Select at least one module first", StatusKind::Warn);
            return;
        }
        self.plan.return_screen = return_screen;
        self.plan.scroll = 0;
        self.screen = Screen::Plan;
        self.status = None;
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

    fn proxy_turn_on(&mut self, session_only: bool) {
        let url = self.settings.proxy_url.trim().to_string();
        if url.is_empty() {
            self.set_status("Set a proxy URL first (press e to edit)", StatusKind::Warn);
            return;
        }
        if !valid_proxy_url(&url) {
            self.set_status(format!("Invalid proxy URL: {}", url), StatusKind::Error);
            return;
        }
        self.settings.proxy_url = url;
        if session_only {
            self.settings.proxy_scope = "session".into();
        }
        self.settings.proxy_enabled = "1".into();
        self.proxy_disabled_for_run = false;
        let mut ctx = self.make_action_ctx();
        let result = modules::proxy::run(&mut ctx);
        match result {
            Ok(()) => {
                self.settings = ctx.settings;
                let badge = modules::proxy::proxy_badge_text(&self.settings);
                let save_note = match self.save_state_after_action() {
                    Ok(()) => String::new(),
                    Err(e) => format!(" (state not saved: {})", e),
                };
                let msg = if session_only {
                    format!("Proxy exported for this run only: {}{}", badge, save_note)
                } else {
                    format!("Proxy is ON: {}{}", badge, save_note)
                };
                self.set_status(msg, StatusKind::Ok);
            }
            Err(e) => {
                self.set_status(format!("Could not apply proxy: {}", e), StatusKind::Error);
            }
        }
    }

    fn proxy_turn_off(&mut self) {
        let mut ctx = self.make_action_ctx();
        match modules::proxy::proxy_remove_all(&mut ctx) {
            Ok(()) => {
                ctx.settings.proxy_enabled = "0".into();
                self.settings = ctx.settings;
                self.proxy_disabled_for_run = true;
                let badge = modules::proxy::proxy_badge_text(&self.settings);
                let save_note = match self.save_state_after_action() {
                    Ok(()) => String::new(),
                    Err(e) => format!(" (state not saved: {})", e),
                };
                self.set_status(
                    format!("Proxy is OFF (URL kept saved): {}{}", badge, save_note),
                    StatusKind::Ok,
                );
            }
            Err(e) => {
                self.set_status(format!("Could not remove proxy: {}", e), StatusKind::Error);
            }
        }
    }

    fn toggle_proxy_scope(&mut self) {
        let next = if self.settings.proxy_scope.eq_ignore_ascii_case("session") {
            "persistent"
        } else {
            "session"
        };
        self.settings.proxy_scope = next.into();
        let save_note = match self.save_state_after_action() {
            Ok(()) => String::new(),
            Err(e) => format!(" (state not saved: {})", e),
        };
        self.set_status(
            format!("Proxy scope set to {}{}", next, save_note),
            StatusKind::Info,
        );
    }

    fn open_setup_field_modal(&mut self, idx: usize) {
        let module = self.selected_screen_module();
        let fields = module_fields(module);
        let Some(def) = fields.get(idx) else { return };
        let current = self.settings.get(def.key).to_string();
        let masked = matches!(def.kind, FieldKind::Password);
        self.modal = Some(InputModal {
            title: format!("{} - {}", module, def.label),
            prompt: format!("Edit {}", def.label),
            value: current,
            masked,
            action: ModalAction::SetupField(idx),
        });
    }

    fn edit_or_toggle_setup_field(&mut self) {
        let module = self.selected_screen_module();
        let fields = module_fields(module);
        let Some(def) = fields.get(self.setup.editor_index) else {
            return;
        };
        if matches!(def.kind, FieldKind::Bool) {
            let next = if is_truthy(self.settings.get(def.key)) {
                "0"
            } else {
                "1"
            };
            self.settings.set(def.key, next);
        } else {
            self.open_setup_field_modal(self.setup.editor_index);
        }
    }

    fn open_quick_modal(&mut self, field: QuickField) {
        let (title, prompt, value, masked) = match field {
            QuickField::AdminUser => (
                "Admin user",
                "Non-root sudo admin username (leave empty to use root)",
                self.settings.admin_user.clone(),
                false,
            ),
            QuickField::SshPubkey => (
                "SSH public key",
                "Paste one OpenSSH public key (ssh-ed25519 / ssh-rsa / ecdsa-sha2-...)",
                self.settings.ssh_pubkey.clone(),
                false,
            ),
            QuickField::SshPort => (
                "SSH port",
                "SSH listening port (1-65535)",
                self.settings.ssh_port.clone(),
                false,
            ),
            _ => return,
        };
        self.modal = Some(InputModal {
            title: title.into(),
            prompt: prompt.into(),
            value,
            masked,
            action: ModalAction::QuickField(field),
        });
    }

    fn cycle_quick_option(&mut self, forward: bool) {
        match QuickField::from_index(self.quick.index) {
            QuickField::KeyMode => self.quick.key_mode = self.quick.key_mode.cycle(forward),
            QuickField::Runtime => {
                let opts = ["none", "docker", "podman"];
                let cur = self.settings.container_runtime.to_ascii_lowercase();
                let idx = opts.iter().position(|o| *o == cur).unwrap_or(0);
                let next = if forward {
                    (idx + 1) % opts.len()
                } else {
                    (idx + opts.len() - 1) % opts.len()
                };
                self.settings.container_runtime = opts[next].into();
            }
            _ => {}
        }
    }

    fn quick_continue(&mut self) {
        let port = self.settings.ssh_port.trim().to_string();
        if !valid_port(&port) {
            self.quick.error = Some("Enter a port between 1 and 65535".into());
            self.set_status("Invalid SSH port", StatusKind::Error);
            return;
        }
        self.quick.error = None;
        self.settings.ssh_port = port;
        match self.quick.key_mode {
            KeyMode::Paste => {
                self.settings.ssh_import_root_keys = "0".into();
            }
            KeyMode::Import => {
                self.settings.ssh_import_root_keys = "1".into();
                self.settings.ssh_pubkey.clear();
            }
            KeyMode::Skip => {
                self.settings.ssh_import_root_keys = "0".into();
                self.settings.ssh_pubkey.clear();
                self.settings.ssh_password_auth = "yes".into();
            }
        }
        let mut modules = vec![
            "system", "packages", "memory", "tuned", "systemd", "ssh", "security",
        ];
        let runtime = self.settings.container_runtime.to_ascii_lowercase();
        if runtime == "docker" || runtime == "podman" {
            modules.push("containers");
        }
        if modules::proxy::proxy_is_active() || is_truthy(&self.settings.proxy_enabled) {
            modules.push("proxy");
        }
        let spec = modules.join(",");
        self.set_selection_from_spec(&spec);
        self.open_plan(Screen::Quick);
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.modal = None;
            }
            KeyCode::Enter => {
                if self.commit_modal() {
                    self.modal = None;
                }
            }
            KeyCode::Backspace => {
                if let Some(m) = self.modal.as_mut() {
                    m.value.pop();
                }
            }
            KeyCode::Char('u') | KeyCode::Char('U') if is_ctrl => {
                if let Some(m) = self.modal.as_mut() {
                    m.value.clear();
                }
            }
            KeyCode::Char(c) if !is_ctrl => {
                if let Some(m) = self.modal.as_mut() {
                    m.value.push(c);
                }
            }
            _ => {}
        }
    }

    fn commit_modal(&mut self) -> bool {
        let Some(modal) = self.modal.clone() else {
            return true;
        };
        match modal.action {
            ModalAction::SetupField(idx) => {
                let module = self.selected_screen_module();
                if let Some(def) = module_fields(module).get(idx) {
                    let value = if matches!(def.kind, FieldKind::Password) {
                        modal.value
                    } else {
                        modal.value.trim().to_string()
                    };
                    self.settings.set(def.key, value);
                }
                true
            }
            ModalAction::QuickField(field) => match field {
                QuickField::AdminUser => {
                    self.settings.admin_user = modal.value.trim().to_string();
                    true
                }
                QuickField::SshPubkey => {
                    self.settings.ssh_pubkey = modal.value.trim().to_string();
                    true
                }
                QuickField::SshPort => {
                    let value = modal.value.trim().to_string();
                    if !valid_port(&value) {
                        self.quick.error = Some("Enter a port between 1 and 65535".into());
                        self.set_status("Invalid SSH port", StatusKind::Error);
                        false
                    } else {
                        self.settings.ssh_port = value;
                        self.quick.error = None;
                        true
                    }
                }
                _ => true,
            },
            ModalAction::ProxyUrl => {
                let value = modal.value.trim().to_string();
                if !value.is_empty() && !valid_proxy_url(&value) {
                    self.set_status(format!("Invalid proxy URL: {}", value), StatusKind::Error);
                    false
                } else {
                    self.settings.proxy_url = value;
                    self.set_status("Proxy URL updated", StatusKind::Ok);
                    true
                }
            }
        }
    }

    pub fn handle_paste(&mut self, text: &str) {
        let Some(modal) = self.modal.as_mut() else {
            return;
        };
        let multiline = match &modal.action {
            ModalAction::QuickField(QuickField::SshPubkey) => true,
            ModalAction::SetupField(_) => {
                let module = MODULE_ORDER
                    .get(self.setup.module)
                    .copied()
                    .unwrap_or(MODULE_ORDER[0]);
                let fields = module_fields(module);
                match &modal.action {
                    ModalAction::SetupField(idx) => fields
                        .get(*idx)
                        .map(|d| d.key == "TEMPER_SSH_PUBKEY")
                        .unwrap_or(false),
                    _ => false,
                }
            }
            _ => false,
        };
        if multiline {
            modal.value.push_str(text.trim_end_matches(['\r', '\n']));
        } else {
            let cleaned: String = text
                .chars()
                .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
                .collect();
            modal.value.push_str(cleaned.trim_end());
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
        if self.modal.is_some() {
            self.handle_modal_key(key);
            return;
        }
        match self.screen {
            Screen::Dashboard => self.key_dashboard(key),
            Screen::Quick => self.key_quick(key),
            Screen::Setup => self.key_setup(key),
            Screen::Proxy => self.key_proxy(key),
            Screen::Plan => self.key_plan(key),
            Screen::Runner => self.key_runner(key),
            Screen::Health => self.key_health(key),
            Screen::Config => self.key_config(key),
        }
    }

    fn key_dashboard(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.should_quit = true;
                self.aborted = self.last_run.is_none();
            }
            KeyCode::Char('1') => self.open_quick(),
            KeyCode::Char('2') => self.open_setup(self.dashboard_index, false),
            KeyCode::Char('3') => self.open_proxy(),
            KeyCode::Char('4') => self.open_health_manual(),
            KeyCode::Char('5') => self.open_config(),
            KeyCode::Enter => self.open_setup(self.dashboard_index, true),
            KeyCode::Left if self.dashboard_index % 3 > 0 => {
                self.dashboard_index -= 1;
            }
            KeyCode::Right
                if self.dashboard_index % 3 < 2
                    && self.dashboard_index + 1 < MODULE_ORDER.len() =>
            {
                self.dashboard_index += 1;
            }
            KeyCode::Up if self.dashboard_index >= 3 => {
                self.dashboard_index -= 3;
            }
            KeyCode::Down if self.dashboard_index + 3 < MODULE_ORDER.len() => {
                self.dashboard_index += 3;
            }
            _ => {}
        }
    }

    fn key_quick(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.screen = Screen::Dashboard;
                self.status = None;
            }
            KeyCode::Up => {
                if self.quick.index > 0 {
                    self.quick.index -= 1;
                }
            }
            KeyCode::Down => {
                if self.quick.index + 1 < QuickField::ALL.len() {
                    self.quick.index += 1;
                }
            }
            KeyCode::Left => self.cycle_quick_option(false),
            KeyCode::Right => self.cycle_quick_option(true),
            KeyCode::Enter | KeyCode::Char(' ') => match QuickField::from_index(self.quick.index) {
                QuickField::AdminUser => self.open_quick_modal(QuickField::AdminUser),
                QuickField::KeyMode => self.cycle_quick_option(true),
                QuickField::SshPubkey => match self.quick.key_mode {
                    KeyMode::Paste => self.open_quick_modal(QuickField::SshPubkey),
                    KeyMode::Import => self.set_status(
                        "Importing /root/.ssh/authorized_keys at run time",
                        StatusKind::Info,
                    ),
                    KeyMode::Skip => self
                        .set_status("SSH key skipped; password login stays on", StatusKind::Info),
                },
                QuickField::SshPort => self.open_quick_modal(QuickField::SshPort),
                QuickField::Runtime => self.cycle_quick_option(true),
                QuickField::Continue => self.quick_continue(),
            },
            _ => {}
        }
    }

    fn key_setup(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                if self.setup.editor_focus {
                    self.setup.editor_focus = false;
                } else {
                    self.screen = Screen::Dashboard;
                }
                self.status = None;
            }
            KeyCode::Tab => {
                self.setup.editor_focus = !self.setup.editor_focus;
                self.status = None;
            }
            KeyCode::Right => {
                if !self.setup.editor_focus {
                    self.setup.editor_focus = true;
                }
            }
            KeyCode::Left => {
                if self.setup.editor_focus {
                    self.setup.editor_focus = false;
                }
            }
            KeyCode::Up => {
                if self.setup.editor_focus {
                    if self.setup.editor_index > 0 {
                        self.setup.editor_index -= 1;
                    }
                } else if self.setup.module > 0 {
                    self.setup.module -= 1;
                    self.setup.editor_index = 0;
                    self.setup.editor_scroll = 0;
                }
            }
            KeyCode::Down => {
                if self.setup.editor_focus {
                    let len = module_fields(self.selected_screen_module()).len();
                    if self.setup.editor_index + 1 < len {
                        self.setup.editor_index += 1;
                    }
                } else if self.setup.module + 1 < MODULE_ORDER.len() {
                    self.setup.module += 1;
                    self.setup.editor_index = 0;
                    self.setup.editor_scroll = 0;
                }
            }
            KeyCode::Char(' ') => {
                if self.setup.editor_focus {
                    let module = self.selected_screen_module();
                    let fields = module_fields(module);
                    if let Some(def) = fields.get(self.setup.editor_index) {
                        if matches!(def.kind, FieldKind::Bool) {
                            self.edit_or_toggle_setup_field();
                        } else {
                            self.open_setup_field_modal(self.setup.editor_index);
                        }
                    }
                } else {
                    self.selected[self.setup.module] = !self.selected[self.setup.module];
                }
            }
            KeyCode::Enter => {
                if self.setup.editor_focus {
                    self.edit_or_toggle_setup_field();
                } else {
                    self.setup.editor_focus = true;
                }
            }
            KeyCode::Char('r') => self.open_plan(Screen::Setup),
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

    fn key_proxy(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.screen = Screen::Dashboard;
                self.status = None;
            }
            KeyCode::Char('o') => self.proxy_turn_on(false),
            KeyCode::Char('f') => self.proxy_turn_off(),
            KeyCode::Char('e') => {
                self.modal = Some(InputModal {
                    title: "Proxy URL".into(),
                    prompt: "Proxy URL (http://, https://, socks5://, socks5h://; optional user:pass@host:port)"
                        .into(),
                    value: self.settings.proxy_url.clone(),
                    masked: false,
                    action: ModalAction::ProxyUrl,
                });
            }
            KeyCode::Char('t') => self.toggle_proxy_scope(),
            KeyCode::Char('s') => self.proxy_turn_on(true),
            _ => {}
        }
    }

    fn key_plan(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('b') => {
                self.screen = self.plan.return_screen;
                self.status = None;
            }
            KeyCode::Char('q') => {
                self.screen = Screen::Dashboard;
                self.set_status("Aborted without making any changes", StatusKind::Warn);
            }
            KeyCode::Enter | KeyCode::Char('y') => self.start_runner(),
            KeyCode::Up => self.plan.scroll = self.plan.scroll.saturating_sub(1),
            KeyCode::Down => self.plan.scroll = self.plan.scroll.saturating_add(1),
            KeyCode::PageUp => self.plan.scroll = self.plan.scroll.saturating_sub(10),
            KeyCode::PageDown => self.plan.scroll = self.plan.scroll.saturating_add(10),
            KeyCode::Home => self.plan.scroll = 0,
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

    fn key_health(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.screen = Screen::Dashboard;
                self.status = None;
            }
            KeyCode::Char('r') => {
                self.refresh_health();
                self.set_status("Health report refreshed", StatusKind::Ok);
            }
            KeyCode::Up => self.health.scroll = self.health.scroll.saturating_sub(1),
            KeyCode::Down => self.health.scroll = self.health.scroll.saturating_add(1),
            KeyCode::PageUp => self.health.scroll = self.health.scroll.saturating_sub(10),
            KeyCode::PageDown => self.health.scroll = self.health.scroll.saturating_add(10),
            KeyCode::Home => self.health.scroll = 0,
            _ => {}
        }
    }

    fn key_config(&mut self, key: KeyEvent) {
        if self.config_view.confirm_reset {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    match config::delete_state(self.dry_run) {
                        Ok(()) => {
                            self.state_loaded = false;
                            self.config_view.confirm_reset = false;
                            let msg = if self.dry_run {
                                format!(
                                    "[dry-run] would delete saved config {}",
                                    config::default_state_path().display()
                                )
                            } else {
                                format!(
                                    "Deleted saved config {}; next run starts from defaults",
                                    config::default_state_path().display()
                                )
                            };
                            self.set_status(msg, StatusKind::Ok);
                        }
                        Err(e) => {
                            self.config_view.confirm_reset = false;
                            self.set_status(
                                format!("Could not delete saved config: {}", e),
                                StatusKind::Error,
                            );
                        }
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    self.config_view.confirm_reset = false;
                    self.set_status("Reset cancelled", StatusKind::Info);
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.screen = Screen::Dashboard;
                self.status = None;
            }
            KeyCode::Char('d') => {
                self.config_view.confirm_reset = true;
                self.set_status(
                    "Delete saved config? Press y to confirm or n to cancel",
                    StatusKind::Warn,
                );
            }
            KeyCode::Up => {
                self.config_view.scroll = self.config_view.scroll.saturating_sub(1);
            }
            KeyCode::Down => {
                self.config_view.scroll = self.config_view.scroll.saturating_add(1);
            }
            KeyCode::PageUp => {
                self.config_view.scroll = self.config_view.scroll.saturating_sub(10);
            }
            KeyCode::PageDown => {
                self.config_view.scroll = self.config_view.scroll.saturating_add(10);
            }
            KeyCode::Home => self.config_view.scroll = 0,
            _ => {}
        }
    }

    fn start_runner(&mut self) {
        let selected = self.selected_modules();
        if selected.is_empty() {
            self.set_status("No modules selected", StatusKind::Warn);
            return;
        }
        self.settings.last_modules = selected.join(",");
        if !self.dry_run && !self.no_state {
            if let Err(e) = config::save_state(&mut self.settings, false, false) {
                self.set_status(
                    format!("Saved config could not be written: {}", e),
                    StatusKind::Warn,
                );
            }
        }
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
        self.screen = Screen::Runner;
        self.status = None;

        let selected_thread = selected.clone();
        std::thread::spawn(move || {
            let tx_start = msg_tx.clone();
            let tx_finish = msg_tx.clone();
            let (outcomes, all_ok) = modules::run_selected(
                &mut ctx,
                &selected_thread,
                move |idx, total, module| {
                    let _ = tx_start.send(RunnerMsg::Started {
                        index: idx,
                        total,
                        module: module.to_string(),
                    });
                },
                move |idx, ok, elapsed_ms| {
                    let _ = tx_finish.send(RunnerMsg::Finished {
                        index: idx,
                        ok,
                        elapsed_ms,
                    });
                },
            );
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
        if finished.all_ok {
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
        if finished.backup_initialized {
            reminder.push(format!(
                "Backups of modified files: {}",
                finished.backup_root.display()
            ));
        } else {
            reminder.push("No system files were modified (nothing to back up)".into());
        }
        if let Some(log_file) = &finished.log_file {
            reminder.push(format!("Full log: {}", log_file.display()));
        }
        if finished.reboot_required {
            reminder
                .push("REBOOT REQUIRED: reboot manually during a maintenance window.".to_string());
        }
        reminder.push(format!(
            "IMPORTANT: keep this session open and verify a NEW SSH login (port {}) before closing it.",
            if finished.ssh_port_effective.is_empty() {
                "22"
            } else {
                &finished.ssh_port_effective
            }
        ));
        self.health.reminder = reminder;
        self.health.scroll = 0;
        self.refresh_health();
        self.last_run = Some(finished.clone());
        if finished.all_ok {
            self.set_status("Health check ready", StatusKind::Ok);
        } else {
            self.set_status("Run completed with errors", StatusKind::Error);
        }
        self.runner = None;
        self.screen = Screen::Health;
    }

    pub fn take_outcome(mut self) -> TuiOutcome {
        TuiOutcome {
            aborted: self.aborted || (self.last_run.is_none() && self.should_quit),
            last_run: self.last_run.take(),
            temp_dirs: std::mem::take(&mut self.temp_dirs),
        }
    }
}
